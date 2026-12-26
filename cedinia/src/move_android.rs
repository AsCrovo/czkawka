//! Move-to-folder support for Cedinia (plan 3).
//!
//! Execution strategy, in order of preference:
//!
//! 1. **MediaStore (Android only)** - the Java helper relocates the file with
//!    `ContentResolver.update(RELATIVE_PATH, DISPLAY_NAME)`. This is an atomic
//!    re-index rather than a delete + create, so cloud-sync providers such as the
//!    Xiaomi gallery never observe the file disappearing and therefore never
//!    re-upload a second copy from the cloud.
//! 2. **Plain file move** - used on desktop, for cross-volume moves, for
//!    directories outside the standard media trees, and for files that are not
//!    indexed by MediaStore. `rename` first, then a stream copy that verifies the
//!    byte length before the source is removed.
//!
//! Everything that does not need JNI lives in this module so it is unit-testable
//! on desktop (`cargo test -p cedinia`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use slint::{ComponentHandle, Model, SharedString};

use crate::model::rebuild_similar_images_after_move;
use crate::{ActiveTool, AppState, MainWindow};

/// Field separator used by the Java side when it joins several paths.
#[cfg(any(target_os = "android", test))]
const PATH_SEP: char = '\u{1}';
/// Record separator used by the Java side in the result payload.
#[cfg(any(target_os = "android", test))]
const RECORD_SEP: char = '\u{2}';

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested on every platform)
// ---------------------------------------------------------------------------

/// Strip a trailing separator so `/a/b/` and `/a/b` compare equal.
pub(crate) fn normalize_dir(dir: &str) -> String {
    let mut p = dir.trim().replace('\\', "/");
    while p.len() > 1 && p.ends_with('/') {
        p.pop();
    }
    p
}

/// `true` when both paths resolve to the same directory.
///
/// Compares the canonicalized forms when the filesystem can resolve them and
/// falls back to the lexical form otherwise (the target folder often does not
/// exist yet, so canonicalization is not always possible).
pub(crate) fn same_directory(a: &str, b: &str) -> bool {
    let na = normalize_dir(a);
    let nb = normalize_dir(b);
    if na == nb {
        return true;
    }
    let ca = canonical_or_original(&na);
    let cb = canonical_or_original(&nb);
    ca == cb
}

/// Canonicalize when possible, otherwise return the input unchanged.
pub(crate) fn canonical_or_original(path: &str) -> String {
    match std::fs::canonicalize(path) {
        Ok(p) => {
            let s = p.to_string_lossy().to_string();
            // Strip the Windows verbatim prefix so the two sides stay comparable.
            s.strip_prefix(r"\\?\").map_or(s.clone(), ToString::to_string)
        }
        Err(_) => normalize_dir(path),
    }
}

/// Validate a user-supplied sub-folder name.
///
/// Rejects anything that could escape the chosen parent directory or that no
/// filesystem would accept. Returns the trimmed name on success.
pub(crate) fn validate_subfolder_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("empty".to_string());
    }
    if trimmed.len() > 128 {
        return Err("too_long".to_string());
    }
    // Path traversal and separator smuggling.
    if trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\\') {
        return Err("invalid_chars".to_string());
    }
    // Characters Windows forbids; keeping the rule cross-platform avoids
    // creating folders that cannot be moved to a PC later.
    const FORBIDDEN: &[char] = &['<', '>', ':', '"', '|', '?', '*'];
    if trimmed.chars().any(|c| FORBIDDEN.contains(&c) || (c as u32) < 0x20) {
        return Err("invalid_chars".to_string());
    }
    // Windows reserves these device names regardless of extension.
    const RESERVED: &[&str] = &["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3"];
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        return Err("reserved_name".to_string());
    }
    // A name that ends with '.' or ' ' is silently trimmed by Windows.
    if trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err("invalid_chars".to_string());
    }
    Ok(trimmed.to_string())
}

/// Join a parent directory and a validated sub-folder name.
pub(crate) fn join_subfolder(parent: &str, name: &str) -> Result<String, String> {
    let name = validate_subfolder_name(name)?;
    let base = normalize_dir(parent);
    if base.is_empty() {
        return Err("empty_parent".to_string());
    }
    Ok(format!("{base}/{name}"))
}

/// Outcome of interpreting the string the Java picker handed back.
#[cfg(any(target_os = "android", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickedTarget {
    /// The user dismissed the picker; the previous destination stays active.
    Cancelled,
    /// Something was picked but it is not a usable local directory.
    Unusable,
    /// A normalised absolute local directory.
    Usable(String),
}

/// Map every `/sdcard`-style spelling of shared storage onto
/// `/storage/emulated/0`, so the value matches MediaStore's `_DATA` column and
/// the same-directory check cannot be fooled by two spellings of one folder.
#[cfg(any(target_os = "android", test))]
pub(crate) fn canonical_primary_storage(path: &str) -> String {
    const PRIMARY: &str = "/storage/emulated/0";
    let p = normalize_dir(path);
    // Whole prefixes only: "/sdcard2" or "/storage/self/primaryfoo" must not match.
    for alias in ["/sdcard", "/storage/self/primary"] {
        if p == alias {
            return PRIMARY.to_string();
        }
        if let Some(rest) = p.strip_prefix(alias)
            && rest.starts_with('/')
        {
            return format!("{PRIMARY}{rest}");
        }
    }
    p
}

/// Interpret the value produced by the SAF tree picker or the text-entry dialog.
///
/// Third-party DocumentProviders (cloud drives) return `content://...` which no
/// local move can target, so those are rejected rather than silently stored as
/// a destination that every later move would fail on.
#[cfg(any(target_os = "android", test))]
pub(crate) fn validate_picked_target(path: &str) -> PickedTarget {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return PickedTarget::Cancelled;
    }
    if !trimmed.starts_with('/') {
        return PickedTarget::Unusable;
    }
    PickedTarget::Usable(canonical_primary_storage(trimmed))
}

/// Compute a destination path that does not collide with an existing file.
///
/// Tries `name.ext`, then `name (1).ext` ... `name (999).ext`. Returns `None`
/// when every candidate is taken.
pub(crate) fn unique_target_path(dir: &Path, file_name: &str) -> Option<PathBuf> {
    let direct = dir.join(file_name);
    if !direct.exists() {
        return Some(direct);
    }
    // Split on the last '.' that is followed by an extension, using char
    // boundaries so multi-byte names (CJK, emoji) cannot panic on slicing.
    // A leading dot means a hidden file, not an extension.
    let (stem, ext) = match file_name.rfind('.') {
        Some(idx) if idx > 0 => file_name.split_at(idx),
        _ => (file_name, ""),
    };
    for n in 1..=999 {
        let cand = dir.join(format!("{stem} ({n}){ext}"));
        if !cand.exists() {
            return Some(cand);
        }
    }
    None
}

/// Move a single file with the plain file API.
///
/// Tries `rename` first. When that fails (typically `EXDEV` across volumes) it
/// falls back to a stream copy that checks the byte length, preserves the
/// modification time and only then removes the source. A partially written
/// destination is always cleaned up so the user never sees a truncated image.
pub(crate) fn move_path_fs(src: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    if !src.exists() {
        return Err("source does not exist".to_string());
    }
    if !src.is_file() {
        return Err("source is not a regular file".to_string());
    }
    std::fs::create_dir_all(target_dir).map_err(|e| format!("cannot create target directory: {e}"))?;

    let name = src
        .file_name()
        .ok_or_else(|| "source has no file name".to_string())?
        .to_string_lossy()
        .to_string();
    let dest = unique_target_path(target_dir, &name).ok_or_else(|| "too many name collisions in target directory".to_string())?;

    if std::fs::rename(src, &dest).is_ok() {
        return Ok(dest);
    }

    // Cross-volume or otherwise un-renameable: copy, verify, delete.
    let src_len = std::fs::metadata(src).map_err(|e| format!("cannot stat source: {e}"))?.len();
    let src_modified = std::fs::metadata(src).ok().and_then(|m| m.modified().ok());

    let copy_result = (|| -> std::io::Result<u64> {
        let mut input = std::fs::File::open(src)?;
        let mut output = std::fs::File::create(&dest)?;
        let copied = std::io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        Ok(copied)
    })();

    match copy_result {
        Ok(_) => {}
        Err(e) => {
            // Remove the half-written destination; the source is still intact.
            let _ = std::fs::remove_file(&dest);
            return Err(format!("copy failed: {e}"));
        }
    }

    let dest_len = std::fs::metadata(&dest).map_or(0, |m| m.len());
    if dest_len != src_len {
        let _ = std::fs::remove_file(&dest);
        return Err(format!("size mismatch after copy ({dest_len} != {src_len})"));
    }
    if let Some(modified) = src_modified
        && let Ok(file) = std::fs::File::options().write(true).open(&dest)
    {
        let _ = file.set_modified(modified);
    }
    if let Err(e) = std::fs::remove_file(src) {
        // The copy is complete, so report the leftover instead of deleting data.
        return Err(format!("copied but could not remove source: {e}"));
    }
    Ok(dest)
}

/// Parse the payload produced by `CediniaFilePicker.finishBatch`.
///
/// Format: `moved\u{1}failed\u{1}skipped\u{1}cancelled\u{1}movedCount`
/// followed by `movedCount` moved source paths and then any number of error
/// records, each introduced by `\u{2}`.
#[cfg(any(target_os = "android", test))]
pub(crate) fn parse_move_result(payload: &str) -> MoveOutcome {
    let mut parts = payload.split(RECORD_SEP);
    let head = parts.next().unwrap_or("");
    let mut fields = head.split(PATH_SEP);
    let moved = fields.next().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0);
    let failed = fields.next().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0);
    let skipped_same_dir = fields.next().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0);
    let cancelled = fields.next().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0) != 0;
    // Older/partial payloads may omit moved_count or fallback_count; treat as zero.
    let moved_count = fields.next().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0);
    let fallback_moved = fields.next().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0);

    let rest: Vec<String> = parts.filter(|s| !s.is_empty()).map(ToString::to_string).collect();
    let moved_paths: Vec<String> = rest.iter().take(moved_count).cloned().collect();
    let errors: Vec<String> = rest.into_iter().skip(moved_count).collect();

    MoveOutcome {
        moved,
        failed,
        skipped_same_dir,
        fallback_moved,
        cancelled,
        moved_paths,
        errors,
    }
}

/// Decoded result of one move batch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveOutcome {
    pub moved: usize,
    pub failed: usize,
    pub skipped_same_dir: usize,
    /// Items that fell back from MediaStore to plain file move on Android.
    pub fallback_moved: usize,
    pub cancelled: bool,
    /// Exact source paths that were relocated (used to prune the UI model).
    pub moved_paths: Vec<String>,
    pub errors: Vec<String>,
}

/// Split the `\u{1}`-joined path list used by the JNI bridge.
#[cfg(test)]
pub(crate) fn split_joined_paths(joined: &str) -> Vec<String> {
    joined
        .split(PATH_SEP)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

// ---------------------------------------------------------------------------
// Event plumbing
// ---------------------------------------------------------------------------

pub(crate) enum MoveEvent {
    Progress(usize, usize),
    Finished(MoveOutcome),
}

/// Session state that has to survive between the "pick a target" dialog and the
/// eventual batch execution.
#[derive(Default)]
struct MoveSession {
    /// Absolute paths selected when the user opened the move sheet.
    pending: Vec<String>,
    /// Full paths of every image inside the groups that own a selected item.
    /// Used to warn when a whole group would be emptied.
    group_members: Vec<String>,
}

thread_local! {
    static SESSION: std::cell::RefCell<MoveSession> = std::cell::RefCell::new(MoveSession::default());
}

/// Files selected for the move, gathered from whichever view is active.
pub(crate) fn collect_selected_paths(win: &MainWindow) -> Vec<String> {
    let tool = win.global::<AppState>().get_active_tool();
    let mut out: Vec<String> = Vec::new();

    if tool == ActiveTool::SimilarImages && win.global::<AppState>().get_similar_images_gallery_mode() {
        for gi in 0..win.get_similar_images_groups().row_count() {
            if let Some(group) = win.get_similar_images_groups().row_data(gi) {
                for ii in 0..group.items.row_count() {
                    if let Some(item) = group.items.row_data(ii)
                        && item.checked
                        && !item.is_reference
                    {
                        out.push(item.full_path.to_string());
                    }
                }
            }
        }
    } else {
        let model = crate::callbacks::get_model_for_tool(win, tool);
        for entry in model.iter() {
            if entry.checked && !entry.is_header && !entry.is_reference {
                out.push(crate::callbacks::selection_ops::full_path_of(&entry));
            }
        }
    }
    out.retain(|p| !p.is_empty());
    out.dedup();
    out
}

/// Count how many of the given groups would lose *all* of their images.
///
/// A group reduced to a single image is just as useless as an empty one, so the
/// caller is told about both.
pub(crate) fn count_emptied_groups(win: &MainWindow, moving: &[String]) -> usize {
    let moving_set: HashSet<&str> = moving.iter().map(String::as_str).collect();
    let groups = win.get_similar_images_groups();
    let mut emptied = 0usize;
    for gi in 0..groups.row_count() {
        let Some(group) = groups.row_data(gi) else { continue };
        let total = group.items.row_count();
        if total == 0 {
            continue;
        }
        let remaining = (0..total)
            .filter_map(|ii| group.items.row_data(ii))
            .filter(|item| !moving_set.contains(item.full_path.as_str()))
            .count();
        if remaining < 2 {
            emptied += 1;
        }
    }
    emptied
}

/// Open the move sheet: remember the selection and compute the group warning.
pub(crate) fn request_move(win: &MainWindow) {
    let selected = collect_selected_paths(win);
    if selected.is_empty() {
        return;
    }
    let emptied = count_emptied_groups(win, &selected);
    let last_target = win.global::<AppState>().get_move_last_target().to_string();

    SESSION.with(|s| {
        let mut s = s.borrow_mut();
        s.pending = selected.clone();
        s.group_members.clear();
    });

    let state = win.global::<AppState>();
    state.set_move_selected_count(selected.len() as i32);
    state.set_move_emptied_groups(emptied as i32);
    state.set_move_target_input(SharedString::default());
    state.set_move_in_progress(false);
    state.set_move_status_text(SharedString::default());
    state.set_move_errors_visible(false);
    if last_target.is_empty() {
        state.set_move_last_target(SharedString::default());
    }
    state.set_move_sheet_visible(true);
}

/// Cancel the move sheet and forget the pending selection.
pub(crate) fn cancel_move(win: &MainWindow) {
    SESSION.with(|s| {
        let mut s = s.borrow_mut();
        s.pending.clear();
        s.group_members.clear();
    });
    win.global::<AppState>().set_move_sheet_visible(false);
}

/// Register every move-related Slint callback on the main window.
pub(crate) fn wire_move(window: &MainWindow, tx: std::sync::mpsc::Sender<MoveEvent>) {
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_request_move(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_request_move");
            request_move(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_cancel_move(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_cancel_move");
            cancel_move(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_pick_move_target(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_pick_move_target");
            pick_move_target(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_create_move_subfolder(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_create_move_subfolder");
            create_move_subfolder(&win);
        });
    }
    {
        let weak = window.as_weak();
        let tx = tx.clone();
        window.global::<AppState>().on_confirm_move(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_confirm_move");
            let target = win.global::<AppState>().get_move_last_target().to_string();
            confirm_move(&win, target, tx.clone());
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_confirm_move_to(move |target| {
            let win = weak.upgrade().expect("MainWindow dropped in on_confirm_move_to");
            confirm_move(&win, target.to_string(), tx.clone());
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_dismiss_move_errors(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_dismiss_move_errors");
            win.global::<AppState>().set_move_errors_visible(false);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_move_use_mediastore_changed(move |enabled| {
            let win = weak.upgrade().expect("MainWindow dropped in on_move_use_mediastore_changed");
            win.global::<AppState>().set_move_use_mediastore(enabled);
            let mut settings = crate::settings::load_settings();
            settings.move_use_mediastore = enabled;
            crate::settings::save_settings(&settings);
        });
    }
}

/// Launch the SAF folder picker for a move destination.
pub(crate) fn pick_move_target(win: &MainWindow) {
    // Start the picker at the current destination so the user is not dropped
    // into an unrelated part of the filesystem.
    let start = win.global::<AppState>().get_move_last_target().to_string();
    #[cfg(target_os = "android")]
    crate::file_picker_android::launch_pick_move_target(&start);
    #[cfg(not(target_os = "android"))]
    {
        let _ = start;
        if let Some(dir) = rfd::FileDialog::new().set_title("Select destination folder").pick_folder() {
            let path = dir.to_string_lossy().to_string();
            win.global::<AppState>().set_move_last_target(SharedString::from(path));
        }
    }
}

/// Create a sub-folder below the current target (or last target).
pub(crate) fn create_move_subfolder(win: &MainWindow) {
    let name = win.global::<AppState>().get_move_target_input().to_string();
    let parent = win.global::<AppState>().get_move_last_target().to_string();
    let state = win.global::<AppState>();

    if parent.is_empty() {
        state.set_move_status_text(SharedString::from(crate::flc!("move_error_no_parent")));
        return;
    }
    match join_subfolder(&parent, &name) {
        Ok(path) => {
            let p = Path::new(&path);
            if let Err(e) = std::fs::create_dir_all(p) {
                state.set_move_status_text(SharedString::from(crate::flc!("move_error_create_dir", error = e.to_string())));
                return;
            }
            state.set_move_last_target(SharedString::from(path));
            state.set_move_target_input(SharedString::default());
            state.set_move_status_text(SharedString::default());
            persist_last_target(win);
        }
        Err(reason) => {
            let msg = match reason.as_str() {
                "empty" => crate::flc!("move_error_empty_name"),
                "too_long" => crate::flc!("move_error_name_too_long"),
                "reserved_name" => crate::flc!("move_error_name_reserved"),
                "empty_parent" => crate::flc!("move_error_no_parent"),
                _ => crate::flc!("move_error_invalid_name"),
            };
            state.set_move_status_text(SharedString::from(msg));
        }
    }
}

/// Start the move into `target`, using the pending selection.
pub(crate) fn confirm_move(win: &MainWindow, target: String, tx: std::sync::mpsc::Sender<MoveEvent>) {
    let target = normalize_dir(&target);
    let state = win.global::<AppState>();
    if target.is_empty() {
        state.set_move_status_text(SharedString::from(crate::flc!("move_error_no_target")));
        return;
    }

    let pending = SESSION.with(|s| std::mem::take(&mut s.borrow_mut().pending));
    if pending.is_empty() {
        state.set_move_status_text(SharedString::from(crate::flc!("move_error_no_selection")));
        return;
    }

    let use_media_store = state.get_move_use_mediastore();
    state.set_move_last_target(SharedString::from(target.clone()));
    state.set_move_sheet_visible(false);
    state.set_move_in_progress(true);
    state.set_move_progress_text(SharedString::from(format!("0 / {}", pending.len())));

    let total = pending.len();
    std::thread::spawn(move || {
        run_move_batch(pending, target, use_media_store, total, tx);
    });
}

fn run_move_batch(paths: Vec<String>, target: String, use_media_store: bool, total: usize, tx: std::sync::mpsc::Sender<MoveEvent>) {
    #[cfg(target_os = "android")]
    {
        if use_media_store {
            // The Java layer performs the whole batch (MediaStore first, file layer
            // second) and reports once through on_move_finished. Keep progress at 0
            // until completion so the overlay never falsely displays 100% up front.
            let _ = tx.send(MoveEvent::Progress(0, total));
            crate::file_picker_android::move_to_folder(&paths, &target, true);
            return;
        }
        let _ = tx.send(MoveEvent::Progress(0, total));
        let outcome = move_batch_fs(&paths, &target, |done| {
            let _ = tx.send(MoveEvent::Progress(done, total));
        });
        let _ = tx.send(MoveEvent::Finished(outcome));
        return;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = use_media_store;
        let _ = tx.send(MoveEvent::Progress(0, total));
        let outcome = move_batch_fs(&paths, &target, |done| {
            let _ = tx.send(MoveEvent::Progress(done, total));
        });
        let _ = tx.send(MoveEvent::Finished(outcome));
    }
}

/// Pure-Rust batch move used on desktop and for the non-MediaStore Android path.
pub(crate) fn move_batch_fs<F: FnMut(usize)>(paths: &[String], target: &str, mut on_progress: F) -> MoveOutcome {
    let target_dir = Path::new(target);
    let mut outcome = MoveOutcome::default();
    for (i, src) in paths.iter().enumerate() {
        let src_path = Path::new(src);
        let parent = src_path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        if same_directory(&parent, target) {
            outcome.skipped_same_dir += 1;
        } else {
            match move_path_fs(src_path, target_dir) {
                Ok(dest) => {
                    outcome.moved += 1;
                    outcome.moved_paths.push(src.clone());
                    log::info!("moved {} -> {}", src, dest.display());
                }
                Err(e) => {
                    outcome.failed += 1;
                    outcome.errors.push(format!("{src}\n  {e}"));
                }
            }
        }
        if i % 5 == 4 || i + 1 == paths.len() {
            on_progress(i + 1);
        }
    }
    outcome
}

// ---------------------------------------------------------------------------
// Java callbacks
// ---------------------------------------------------------------------------

/// The SAF picker returned a destination folder (empty string means cancelled).
#[cfg(target_os = "android")]
#[expect(clippy::needless_pass_by_value, reason = "the JNI callback hands over an owned String and there is nothing to give back")]
pub(crate) fn handle_move_target_picked(path: String) {
    match validate_picked_target(&path) {
        PickedTarget::Cancelled => {
            // Cancelled: keep whatever destination was already selected.
        }
        PickedTarget::Unusable => {
            // A third-party DocumentProvider that cannot be mapped to a local
            // directory (content://...) never becomes a destination - say why
            // instead of leaving the sheet unchanged with no explanation.
            crate::app::with_main_window(|win| {
                win.global::<AppState>()
                    .set_move_status_text(SharedString::from(crate::flc!("move_error_target_not_local")));
            });
        }
        PickedTarget::Usable(dir) => {
            // A freshly picked folder becomes the active destination, so the
            // confirm button immediately targets it.
            crate::app::with_main_window(move |win| {
                win.global::<AppState>().set_move_last_target(SharedString::from(dir));
                win.global::<AppState>().set_move_status_text(SharedString::default());
                persist_last_target(win);
            });
        }
    }
}

#[cfg(not(target_os = "android"))]
#[expect(dead_code, reason = "only reachable from the Android JNI callback")]
pub(crate) fn handle_move_target_picked(_path: String) {}

/// The Java move batch finished; decode and hand it to the UI thread.
#[cfg(target_os = "android")]
pub(crate) fn handle_move_finished(payload: String) {
    crate::app::with_main_window(|win| {
        let outcome = parse_move_result(&payload);
        crate::file_actions::handle_move_event(&win, MoveEvent::Finished(outcome));
    });
}

#[cfg(not(target_os = "android"))]
#[expect(dead_code, reason = "only reachable from the Android JNI callback")]
pub(crate) fn handle_move_finished(_payload: String) {}

// ---------------------------------------------------------------------------
// Result application
// ---------------------------------------------------------------------------

/// Remove the successfully moved images from the gallery groups and the flat
/// model, then report the outcome.
pub(crate) fn apply_move_result(win: &MainWindow, outcome: &MoveOutcome) {
    win.global::<AppState>().set_move_in_progress(false);

    let state = win.global::<AppState>();
    if outcome.cancelled {
        state.set_status_message(SharedString::from(crate::flc!("status_move_cancelled")));
        state.set_move_status_text(SharedString::from(crate::flc!("status_move_cancelled")));
        return;
    }

    // The Java layer reports exactly which sources it relocated, so the UI model
    // is pruned precisely and any failures stay visible in the list.
    let moved_set: HashSet<String> = if outcome.moved_paths.is_empty() {
        Vec::new().into_iter().collect()
    } else {
        outcome.moved_paths.iter().cloned().collect()
    };

    if !moved_set.is_empty() {
        rebuild_similar_images_after_move(win, &moved_set);
    }

    crate::file_actions::show_move_summary(win, outcome);

    let status = win.global::<AppState>().get_status_message();
    win.global::<AppState>().set_move_status_text(status);
}

/// Persist the last used destination so the next move is one tap away.
pub(crate) fn persist_last_target(win: &MainWindow) {
    let last = win.global::<AppState>().get_move_last_target().to_string();
    if last.is_empty() {
        return;
    }
    let mut settings = crate::settings::load_settings();
    if settings.move_last_target == last {
        return;
    }
    settings.move_last_target = last;
    crate::settings::save_settings(&settings);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("cedinia_move_test_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn normalize_dir_strips_trailing_separators() {
        assert_eq!(normalize_dir("/a/b/"), "/a/b");
        assert_eq!(normalize_dir("/a/b///"), "/a/b");
        assert_eq!(normalize_dir("/"), "/");
        assert_eq!(normalize_dir("  /a/b  "), "/a/b");
        assert_eq!(normalize_dir(r"C:\a\b"), "C:/a/b");
    }

    #[test]
    fn same_directory_matches_lexically_and_canonically() {
        let dir = temp_dir("same");
        let a = dir.to_string_lossy().to_string();
        let b = format!("{a}/");
        assert!(same_directory(&a, &b));
        assert!(!same_directory(&a, &format!("{a}/sub")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_subfolder_name_rejects_traversal() {
        for bad in ["..", ".", "a/b", "a\\b", "", "   ", "../evil", "a:b", "CON", "name."] {
            assert!(validate_subfolder_name(bad).is_err(), "must reject {bad:?}");
        }
        let too_long = "x".repeat(129);
        assert!(validate_subfolder_name(&too_long).is_err(), "must reject a 129-char name");
    }

    #[test]
    fn validate_subfolder_name_accepts_normal_names() {
        assert_eq!(validate_subfolder_name("Sorted").unwrap(), "Sorted");
        assert_eq!(validate_subfolder_name("  照片 2024 ").unwrap(), "照片 2024");
        assert_eq!(validate_subfolder_name("keep.me").unwrap(), "keep.me");
    }

    #[test]
    fn join_subfolder_rejects_bad_names() {
        assert!(join_subfolder("/tmp/base", "..").is_err(), "must reject traversal");
        assert_eq!(join_subfolder("/tmp/base/", "sub").unwrap(), "/tmp/base/sub");
    }

    #[test]
    fn unique_target_path_increments_on_collision() {
        let dir = temp_dir("unique");
        let first = unique_target_path(&dir, "photo.jpg").unwrap();
        assert_eq!(first, dir.join("photo.jpg"));
        std::fs::write(&first, b"x").unwrap();
        let second = unique_target_path(&dir, "photo.jpg").unwrap();
        assert_eq!(second, dir.join("photo (1).jpg"));
        std::fs::write(&second, b"x").unwrap();
        let third = unique_target_path(&dir, "photo.jpg").unwrap();
        assert_eq!(third, dir.join("photo (2).jpg"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_target_path_handles_hidden_files_without_extension() {
        let dir = temp_dir("hidden");
        let f = dir.join(".nomedia");
        std::fs::write(&f, b"x").unwrap();
        let next = unique_target_path(&dir, ".nomedia").unwrap();
        assert_eq!(next, dir.join(".nomedia (1)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_path_fs_renames_and_preserves_content() {
        let base = temp_dir("move_ok");
        let src = base.join("a.jpg");
        std::fs::write(&src, b"hello").unwrap();
        let target = base.join("dest");
        let dest = move_path_fs(&src, &target).unwrap();
        assert!(!src.exists());
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn move_path_fs_avoids_overwriting_an_existing_file() {
        let base = temp_dir("move_collide");
        let src = base.join("a.jpg");
        std::fs::write(&src, b"new").unwrap();
        let target = base.join("dest");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("a.jpg"), b"old").unwrap();
        let dest = move_path_fs(&src, &target).unwrap();
        assert_eq!(dest.file_name().unwrap().to_string_lossy(), "a (1).jpg");
        assert_eq!(std::fs::read(target.join("a.jpg")).unwrap(), b"old");
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn move_path_fs_rejects_missing_source() {
        let base = temp_dir("move_missing");
        let err = move_path_fs(&base.join("nope.jpg"), &base.join("dest")).unwrap_err();
        assert!(err.contains("does not exist"), "unexpected error: {err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn move_batch_fs_skips_same_directory() {
        let base = temp_dir("batch_same");
        let src = base.join("a.jpg");
        std::fs::write(&src, b"data").unwrap();
        let target = base.to_string_lossy().to_string();
        let outcome = move_batch_fs(&[src.to_string_lossy().to_string()], &target, |_| {});
        assert_eq!(outcome.moved, 0);
        assert_eq!(outcome.skipped_same_dir, 1);
        assert!(outcome.errors.is_empty(), "skipped same-dir items must not be treated as errors");
        assert!(src.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn move_batch_fs_moves_multiple_files() {
        let base = temp_dir("batch_multi");
        let target = base.join("out");
        let paths: Vec<String> = (0..3)
            .map(|i| {
                let p = base.join(format!("f{i}.jpg"));
                std::fs::write(&p, format!("data{i}")).unwrap();
                p.to_string_lossy().to_string()
            })
            .collect();
        let mut ticks = Vec::new();
        let outcome = move_batch_fs(&paths, &target.to_string_lossy(), |d| ticks.push(d));
        assert_eq!(outcome.moved, 3);
        assert_eq!(outcome.failed, 0);
        assert_eq!(ticks.last().copied(), Some(3));
        // Every moved source must be reported so the UI can prune exactly those rows.
        assert_eq!(outcome.moved_paths.len(), 3);
        for p in &paths {
            assert!(outcome.moved_paths.contains(p), "missing moved path {p}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn move_batch_fs_reports_only_successful_paths() {
        let base = temp_dir("batch_partial");
        let target = base.join("out");
        let good = base.join("good.jpg");
        std::fs::write(&good, b"ok").unwrap();
        let missing = base.join("missing.jpg");
        let paths = vec![good.to_string_lossy().to_string(), missing.to_string_lossy().to_string()];
        let outcome = move_batch_fs(&paths, &target.to_string_lossy(), |_| {});
        assert_eq!(outcome.moved, 1);
        assert_eq!(outcome.failed, 1);
        assert_eq!(outcome.moved_paths, vec![good.to_string_lossy().to_string()]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parse_move_result_reads_fallback_moved_count() {
        let payload = "3\u{1}0\u{1}1\u{1}0\u{1}3\u{1}2\u{2}/a.jpg\u{2}/b.jpg\u{2}/c.jpg".to_string();
        let out = parse_move_result(&payload);
        assert_eq!(out.moved, 3);
        assert_eq!(out.skipped_same_dir, 1);
        assert_eq!(out.fallback_moved, 2);
        assert_eq!(out.moved_paths.len(), 3);
        assert!(out.errors.is_empty());
    }

    #[test]
    fn parse_move_result_reads_counts_and_errors() {
        // moved=2 failed=1 skipped=0 cancelled=0, 2 moved paths, then 1 error
        let payload = "2\u{1}1\u{1}0\u{1}0\u{1}2\u{2}/a.jpg\u{2}/b.jpg\u{2}/c.jpg\n  boom".to_string();
        let out = parse_move_result(&payload);
        assert_eq!(out.moved, 2);
        assert_eq!(out.failed, 1);
        assert_eq!(out.skipped_same_dir, 0);
        assert!(!out.cancelled);
        assert_eq!(out.moved_paths, vec!["/a.jpg".to_string(), "/b.jpg".to_string()]);
        assert_eq!(out.errors.len(), 1);
        assert!(out.errors[0].contains("boom"));
    }

    #[test]
    fn parse_move_result_detects_cancellation() {
        let payload = "0\u{1}3\u{1}0\u{1}1\u{1}0".to_string();
        let out = parse_move_result(&payload);
        assert!(out.cancelled);
        assert_eq!(out.failed, 3);
        assert!(out.errors.is_empty());
        assert!(out.moved_paths.is_empty());
    }

    #[test]
    fn parse_move_result_handles_empty_payload() {
        let out = parse_move_result("");
        assert_eq!(out, MoveOutcome::default());
    }

    #[test]
    fn parse_move_result_with_no_moved_and_errors_only() {
        let payload = "0\u{1}1\u{1}1\u{1}0\u{1}0\u{2}/x.jpg\n  already in the target directory";
        let out = parse_move_result(payload);
        assert_eq!(out.moved, 0);
        assert_eq!(out.failed, 1);
        assert_eq!(out.skipped_same_dir, 1);
        assert!(out.moved_paths.is_empty());
        assert_eq!(out.errors.len(), 1);
    }

    #[test]
    fn split_joined_paths_round_trips() {
        let joined = "/a/1.jpg\u{1}/b/2 3.jpg\u{1}".to_string();
        let got = split_joined_paths(&joined);
        assert_eq!(got, vec!["/a/1.jpg".to_string(), "/b/2 3.jpg".to_string()]);
        assert!(split_joined_paths("").is_empty());
    }

    #[test]
    fn canonical_primary_storage_unifies_every_spelling() {
        assert_eq!(canonical_primary_storage("/sdcard"), "/storage/emulated/0");
        assert_eq!(canonical_primary_storage("/sdcard/"), "/storage/emulated/0");
        assert_eq!(canonical_primary_storage("/sdcard/DCIM/"), "/storage/emulated/0/DCIM");
        assert_eq!(canonical_primary_storage("/storage/self/primary"), "/storage/emulated/0");
        assert_eq!(canonical_primary_storage("/storage/self/primary/Pictures"), "/storage/emulated/0/Pictures");
        // Already canonical values are untouched.
        assert_eq!(canonical_primary_storage("/storage/emulated/0/DCIM"), "/storage/emulated/0/DCIM");
        // Other volumes keep their mount point.
        assert_eq!(canonical_primary_storage("/storage/FAEB-190A/Photos"), "/storage/FAEB-190A/Photos");
    }

    #[test]
    fn canonical_primary_storage_does_not_touch_lookalike_prefixes() {
        // "/sdcard2" and "/storage/self/primaryx" are different folders.
        assert_eq!(canonical_primary_storage("/sdcard2"), "/sdcard2");
        assert_eq!(canonical_primary_storage("/sdcard2/DCIM"), "/sdcard2/DCIM");
        assert_eq!(canonical_primary_storage("/storage/self/primaryx"), "/storage/self/primaryx");
    }

    #[test]
    fn validate_picked_target_treats_empty_as_cancelled() {
        assert_eq!(validate_picked_target(""), PickedTarget::Cancelled);
        assert_eq!(validate_picked_target("   "), PickedTarget::Cancelled);
    }

    #[test]
    fn validate_picked_target_rejects_non_local_uris() {
        for uri in [
            "content://com.android.externalstorage.documents/tree/primary%3ADCIM",
            "content://com.google.android.apps.docs.storage/document/acc%3D1",
            "file:///storage/emulated/0/DCIM",
            "Downloads/Camera",
        ] {
            assert_eq!(validate_picked_target(uri), PickedTarget::Unusable, "must reject {uri:?}");
        }
    }

    #[test]
    fn validate_picked_target_normalises_local_paths() {
        assert_eq!(
            validate_picked_target("  /sdcard/Pictures/  "),
            PickedTarget::Usable("/storage/emulated/0/Pictures".to_string())
        );
        assert_eq!(
            validate_picked_target("/storage/emulated/0/DCIM/Camera"),
            PickedTarget::Usable("/storage/emulated/0/DCIM/Camera".to_string())
        );
        assert_eq!(
            validate_picked_target("/storage/FAEB-190A/Photos"),
            PickedTarget::Usable("/storage/FAEB-190A/Photos".to_string())
        );
    }
}
