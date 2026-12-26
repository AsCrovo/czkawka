use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use czkawka_core::common::image::{ImgResizeOptions, LoadedImage, get_dynamic_image_from_path};
use czkawka_core::re_exported::FirFilterType;
use log::trace;

use crate::scan_runner::FileItem;

pub enum ThumbnailData {
    Loaded(Vec<u8>, u32, u32),
    Placeholder,
}

pub struct ThumbnailResult {
    pub scan_id: u32,
    pub thumb_gen: u32,
    pub group_idx: usize,
    pub item_idx: usize,
    pub full_path: String,
    pub data: ThumbnailData,
}

/// Hard cap on on-disk thumbnail cache to prevent unbounded storage growth.
pub const DISK_CACHE_LIMIT_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum number of decoded thumbnails applied per 50ms UI timer tick.
pub const UI_THUMB_BATCH_LIMIT: usize = 12;

pub fn cache_limit_bytes_for_ram_mb(ram_mb: u64) -> u64 {
    let limit_mb: u64 = if ram_mb <= 2048 {
        64
    } else if ram_mb <= 4096 {
        128
    } else if ram_mb <= 8192 {
        192
    } else {
        256
    };
    limit_mb * 1024 * 1024
}

pub fn cache_limit_bytes() -> u64 {
    cache_limit_bytes_for_ram_mb(get_total_ram_mb())
}

pub fn thumbnail_cache_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        let base = crate::android_cache_path().unwrap_or("/data/data/io.github.qarmin.cedinia/cache");
        PathBuf::from(base).join("img_thumbnails")
    }
    #[cfg(not(target_os = "android"))]
    {
        let base = std::env::var("XDG_CACHE_HOME").map_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache"), PathBuf::from);
        base.join("cedinia").join("img_thumbnails")
    }
}

fn get_total_ram_mb() -> u64 {
    if let Ok(content) = std::fs::read_to_string("/proc/meminfo") {
        for line in content.lines() {
            if line.starts_with("MemTotal:")
                && let Some(kb_str) = line.split_whitespace().nth(1)
                && let Ok(kb) = kb_str.parse::<u64>()
            {
                return kb / 1024;
            }
        }
    }
    4096
}

fn cache_key(path: &str, mtime_secs: u64, file_size: u64) -> String {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    path.hash(&mut h);
    mtime_secs.hash(&mut h);
    file_size.hash(&mut h);
    format!("{:016x}.jpg", h.finish())
}

fn try_read_jpeg_cache(cache_path: &Path) -> Option<(Vec<u8>, u32, u32)> {
    let data = std::fs::read(cache_path).ok()?;
    let img = image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg).ok()?;
    let rgba = img.into_rgba8();
    let w = rgba.width();
    let h = rgba.height();
    Some((rgba.into_raw(), w, h))
}

fn try_write_jpeg_cache(cache_path: &Path, rgba: &[u8], w: u32, h: u32) {
    let tmp = cache_path.with_extension("tmp");
    let write = || -> image::ImageResult<()> {
        // Convert RGBA -> RGB for compact JPEG thumbnails (much faster and smaller than PNG).
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for px in rgba.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[px[0], px[1], px[2]]);
        }
        let f = std::fs::File::create(&tmp).map_err(image::ImageError::IoError)?;
        image::codecs::jpeg::JpegEncoder::new_with_quality(f, 85).encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
    };
    if write().is_ok() {
        let _ = std::fs::rename(&tmp, cache_path);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

pub fn make_placeholder_image() -> slint::Image {
    const W: u32 = 32;
    const H: u32 = 32;
    const CELL: u32 = 16;
    let mut rgba = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let off = ((y * W + x) * 4) as usize;
            let v = if ((x / CELL) + (y / CELL)).is_multiple_of(2) { 160u8 } else { 80u8 };
            rgba[off] = v;
            rgba[off + 1] = v;
            rgba[off + 2] = v;
            rgba[off + 3] = 255;
        }
    }
    rgba_to_slint_image(&rgba, W, H)
}

pub fn rgba_to_slint_image(rgba: &[u8], width: u32, height: u32) -> slint::Image {
    let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba, width, height);
    slint::Image::from_rgba8(buffer)
}

pub fn load_and_resize_thumbnail(path: &str, cache_dir: &Path) -> Option<(Vec<u8>, u32, u32)> {
    let meta = std::fs::metadata(path).ok();
    let (mtime_secs, file_size) = meta.as_ref().map_or((0, 0), |m| {
        let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        (mtime, m.len())
    });

    let cache_file = cache_dir.join(cache_key(path, mtime_secs, file_size));

    if let Some(cached) = try_read_jpeg_cache(&cache_file) {
        let now = filetime::FileTime::now();
        let _ = filetime::set_file_mtime(&cache_file, now);
        trace!("Loaded thumbnail from cache for {path} ({file_size} bytes)");
        return Some(cached);
    }
    trace!("Generating thumbnail for {path} ({file_size} bytes)");
    let loaded_data = get_dynamic_image_from_path(
        path,
        Some(ImgResizeOptions {
            max_width: 256,
            max_height: 256,
            filter: FirFilterType::Bilinear,
        }),
    )
    .ok()?;

    let LoadedImage {
        image,
        original_width,
        original_height,
    } = loaded_data;

    let should_cache = original_width >= 256 || original_height >= 256;

    let rgba = image.into_rgba8();
    let w = rgba.width();
    let h = rgba.height();
    let raw = rgba.into_raw();

    if should_cache {
        trace!("Caching thumbnail for {path} at {w}x{h}");
        try_write_jpeg_cache(&cache_file, &raw, w, h);
    } else {
        trace!("Not caching thumbnail for {path} since it's smaller than 256x256 ({original_width}x{original_height})");
    }

    Some((raw, w, h))
}

pub fn collect_thumb_tasks(items: &[FileItem]) -> Vec<(usize, usize, String)> {
    use crate::common::{STR_IDX_NAME, STR_IDX_PATH};
    let mut tasks = Vec::new();
    // Advance group_idx lazily on the first item of a run, to mirror `build_gallery_groups` skipping empty groups.
    let mut group_idx: i32 = -1;
    let mut item_idx = 0usize;
    let mut group_has_items = false;
    for item in items {
        if item.is_header {
            group_has_items = false;
            item_idx = 0;
        } else {
            if !group_has_items {
                group_idx += 1;
                group_has_items = true;
            }
            let name = &item.val_str[STR_IDX_NAME];
            let path = &item.val_str[STR_IDX_PATH];
            let full = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
            tasks.push((group_idx as usize, item_idx, full));
            item_idx += 1;
        }
    }
    tasks
}

/// Evict stale thumbnails older than 30 days and enforce a hard LRU disk cap.
pub fn cleanup_old_thumbnails() {
    let cache_dir = thumbnail_cache_dir();
    cleanup_thumbnails_in(&cache_dir, DISK_CACHE_LIMIT_BYTES, Duration::from_secs(30 * 24 * 3600));
}

pub(crate) fn cleanup_thumbnails_in(cache_dir: &Path, max_bytes: u64, max_age: Duration) {
    let cutoff = SystemTime::now().checked_sub(max_age).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut survivors: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;

    if let Ok(entries) = std::fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                if mtime < cutoff {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                let len = meta.len();
                total_bytes = total_bytes.saturating_add(len);
                survivors.push((path, len, mtime));
            }
        }
    }

    if total_bytes > max_bytes {
        // Oldest mtime evicted first.
        survivors.sort_by_key(|(_, _, mtime)| *mtime);
        for (path, len, _) in survivors {
            if total_bytes <= max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total_bytes = total_bytes.saturating_sub(len);
            }
        }
    }
}

pub fn spawn_thumbnail_loader(
    tasks: Vec<(usize, usize, String)>,
    tx: std::sync::mpsc::Sender<ThumbnailResult>,
    cancel: Arc<AtomicBool>,
    scan_id: u32,
    thumb_gen: u32,
) {
    let cache_dir = thumbnail_cache_dir();
    let _ = std::fs::create_dir_all(&cache_dir);
    let cache_dir = Arc::new(cache_dir);

    std::thread::spawn(move || {
        if tasks.is_empty() {
            return;
        }

        let num_workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));

        let limit = cache_limit_bytes();
        let used_bytes = Arc::new(AtomicU64::new(0));
        let next_idx = Arc::new(AtomicUsize::new(0));
        let tasks = Arc::new(tasks);
        let mut handles = Vec::with_capacity(num_workers);

        for _ in 0..num_workers {
            let tasks = tasks.clone();
            let tx = tx.clone();
            let cancel = cancel.clone();
            let used_bytes = used_bytes.clone();
            let next_idx = next_idx.clone();
            let cache_dir = cache_dir.clone();

            handles.push(std::thread::spawn(move || {
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= tasks.len() || cancel.load(Ordering::Relaxed) {
                        break;
                    }

                    let (group_idx, item_idx, ref path) = tasks[idx];
                    let cur = used_bytes.load(Ordering::Relaxed);
                    let data = if cur >= limit {
                        ThumbnailData::Placeholder
                    } else {
                        // Re-check right before the expensive decode so a superseded loader doesn't burn CPU/IO.
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        match load_and_resize_thumbnail(path, &cache_dir) {
                            Some((rgba, w, h)) => {
                                let size = rgba.len() as u64;
                                let prev = used_bytes.fetch_add(size, Ordering::SeqCst);
                                if prev + size <= limit {
                                    ThumbnailData::Loaded(rgba, w, h)
                                } else {
                                    used_bytes.fetch_sub(size, Ordering::SeqCst);
                                    ThumbnailData::Placeholder
                                }
                            }
                            None => ThumbnailData::Placeholder,
                        }
                    };

                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }

                    if tx
                        .send(ThumbnailResult {
                            scan_id,
                            thumb_gen,
                            group_idx,
                            item_idx,
                            full_path: path.clone(),
                            data,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }

        for h in handles {
            if h.join().is_err() {
                log::warn!("Thumbnail loader worker thread panicked");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_limit_caps_mobile_memory_conservatively() {
        assert_eq!(cache_limit_bytes_for_ram_mb(1024), 64 * 1024 * 1024);
        assert_eq!(cache_limit_bytes_for_ram_mb(4096), 128 * 1024 * 1024);
        assert_eq!(cache_limit_bytes_for_ram_mb(8192), 192 * 1024 * 1024);
        assert_eq!(cache_limit_bytes_for_ram_mb(16384), 256 * 1024 * 1024);
    }

    #[test]
    fn cache_key_uses_jpg_extension_and_varies_with_metadata() {
        let k1 = cache_key("/a/b.jpg", 100, 200);
        let k2 = cache_key("/a/b.jpg", 101, 200);
        assert!(k1.ends_with(".jpg"));
        assert_ne!(k1, k2);
    }

    #[test]
    fn cleanup_thumbnails_enforces_lru_size_cap() {
        let dir = std::env::temp_dir().join(format!("cedinia_thumb_lru_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let old_f = dir.join("old.jpg");
        let mid_f = dir.join("mid.jpg");
        let new_f = dir.join("new.jpg");
        std::fs::write(&old_f, vec![1u8; 400]).unwrap();
        std::fs::write(&mid_f, vec![2u8; 400]).unwrap();
        std::fs::write(&new_f, vec![3u8; 400]).unwrap();

        let base = SystemTime::now();
        let _ = filetime::set_file_mtime(&old_f, filetime::FileTime::from_system_time(base - Duration::from_secs(300)));
        let _ = filetime::set_file_mtime(&mid_f, filetime::FileTime::from_system_time(base - Duration::from_secs(200)));
        let _ = filetime::set_file_mtime(&new_f, filetime::FileTime::from_system_time(base - Duration::from_secs(10)));

        cleanup_thumbnails_in(&dir, 850, Duration::from_secs(3600));
        assert!(!old_f.exists(), "oldest file must be evicted first");
        assert!(mid_f.exists(), "newer files must remain within cap");
        assert!(new_f.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
