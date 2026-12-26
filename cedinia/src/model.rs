use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::scan_runner::FileItem;
use crate::{AppState, FileEntry, MainWindow, SimilarGroupCard, SimilarImageItem};

pub fn make_file_model(items: Vec<FileItem>) -> ModelRc<FileEntry> {
    let entries: Vec<FileEntry> = items
        .into_iter()
        .map(|item| {
            let val_str: Vec<SharedString> = item.val_str.into_iter().map(SharedString::from).collect();
            let val_int: Vec<i32> = item.val_int;
            FileEntry {
                checked: false,
                is_header: item.is_header,
                is_reference: item.is_reference,
                val_str: ModelRc::new(VecModel::from(val_str)),
                val_int: ModelRc::new(VecModel::from(val_int)),
            }
        })
        .collect();

    ModelRc::new(VecModel::from(entries))
}

pub fn toggle_row(model: &ModelRc<FileEntry>, index: usize) {
    let mut entry = model
        .row_data(index)
        .unwrap_or_else(|| panic!("toggle_row: index {index} out of bounds (row_count={})", model.row_count()));
    if !entry.is_header && !entry.is_reference {
        entry.checked = !entry.checked;
        model.set_row_data(index, entry);
    }
}

pub fn count_checked(model: &ModelRc<FileEntry>) -> i32 {
    model.iter().filter(|e: &FileEntry| e.checked).count() as i32
}

/// Sum the byte sizes of all checked non-header, non-reference rows in `model`.
pub fn sum_checked_bytes(model: &ModelRc<FileEntry>) -> u64 {
    use crate::common::{INT_IDX_SIZE_HI, INT_IDX_SIZE_LO};
    model
        .iter()
        .filter(|e: &FileEntry| e.checked && !e.is_header && !e.is_reference)
        .map(|e: FileEntry| {
            let hi = e.val_int.row_data(INT_IDX_SIZE_HI).unwrap_or(0) as u64;
            let lo = e.val_int.row_data(INT_IDX_SIZE_LO).unwrap_or(0) as u64;
            (hi << 32) | (lo & 0xFFFF_FFFF)
        })
        .sum()
}

pub fn update_selected_summary(win: &MainWindow, model: &ModelRc<FileEntry>) {
    let count = count_checked(model);
    let state = win.global::<AppState>();
    state.set_selected_count(count);
    if count > 0 {
        let bytes = sum_checked_bytes(model);
        if bytes > 0 {
            state.set_selected_size_text(SharedString::from(humansize::format_size(bytes, humansize::BINARY)));
        } else {
            state.set_selected_size_text(SharedString::default());
        }
    } else {
        state.set_selected_size_text(SharedString::default());
    }
}

pub(crate) fn build_gallery_groups(items: &[FileItem], placeholder: &slint::Image) -> Vec<SimilarGroupCard> {
    use slint::{ModelRc, SharedString, VecModel};

    use crate::common::{STR_IDX_NAME, STR_IDX_PATH, STR_IDX_SIZE};
    let mut groups: Vec<SimilarGroupCard> = Vec::new();
    let mut cur_label = String::new();
    let mut cur_items: Vec<SimilarImageItem> = Vec::new();

    for (flat_idx, item) in items.iter().enumerate() {
        if item.is_header {
            if !cur_items.is_empty() {
                groups.push(SimilarGroupCard {
                    label: SharedString::from(&cur_label),
                    items: ModelRc::new(VecModel::from(std::mem::take(&mut cur_items))),
                });
            }
            cur_label = item.val_str[STR_IDX_NAME].clone();
        } else {
            let name = &item.val_str[STR_IDX_NAME];
            let path = &item.val_str[STR_IDX_PATH];
            let size = &item.val_str[STR_IDX_SIZE];
            let full_path = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
            cur_items.push(SimilarImageItem {
                full_path: SharedString::from(full_path),
                name: SharedString::from(name),
                size: SharedString::from(size),
                val_str: ModelRc::new(VecModel::from(item.val_str.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>())),
                val_int: ModelRc::new(VecModel::from(item.val_int.clone())),
                flat_idx: flat_idx as i32,
                thumbnail: placeholder.clone(),
                checked: false,
                is_reference: item.is_reference,
            });
        }
    }
    if !cur_items.is_empty() {
        groups.push(SimilarGroupCard {
            label: SharedString::from(&cur_label),
            items: ModelRc::new(VecModel::from(cur_items)),
        });
    }
    groups
}

pub(crate) fn rebuild_similar_images_after_delete(win: &MainWindow, deleted: &std::collections::HashSet<String>) {
    rebuild_similar_images_pruning(win, deleted);
}

/// Prune the gallery after a move. Identical bookkeeping to deletion: the moved
/// images no longer live at their old path, so they must leave both models.
pub(crate) fn rebuild_similar_images_after_move(win: &MainWindow, moved: &std::collections::HashSet<String>) {
    rebuild_similar_images_pruning(win, moved);
}

/// Drop every image whose full path is in `removed` from the gallery groups and
/// the flat list model, and discard groups that can no longer be compared.
fn rebuild_similar_images_pruning(win: &MainWindow, removed: &std::collections::HashSet<String>) {
    // Cancel in-flight thumbnail workers before group/item indices shift.
    crate::app::invalidate_thumbnails();

    let groups: Vec<SimilarGroupCard> = win.get_similar_images_groups().iter().collect();
    let (new_groups, new_flat) = prune_gallery_groups(&groups, removed);

    win.set_similar_images_model(ModelRc::new(VecModel::from(new_flat)));
    win.set_similar_images_groups(ModelRc::new(VecModel::from(new_groups)));
    let state = win.global::<AppState>();
    state.set_selected_count(0);
    state.set_selected_size_text(SharedString::default());
    crate::jump_selected::reset_jump_state(win);
}

/// Pure core of the gallery rebuild: returns the surviving groups plus the
/// flattened list model that mirrors them.
///
/// A group that keeps fewer than two images is dropped entirely. Keeping a lone
/// image produced a one-item "similar group" card that could not be compared and
/// could never be cleaned up from the gallery - the bug this fixes.
pub(crate) fn prune_gallery_groups(groups: &[SimilarGroupCard], removed: &std::collections::HashSet<String>) -> (Vec<SimilarGroupCard>, Vec<FileEntry>) {
    let mut new_groups: Vec<SimilarGroupCard> = Vec::new();
    let mut new_flat: Vec<FileEntry> = Vec::new();

    for group in groups {
        let surviving: Vec<SimilarImageItem> = group
            .items
            .iter()
            .filter(|item| !removed.contains(item.full_path.as_str()))
            .map(|mut item| {
                item.checked = false;
                item
            })
            .collect();

        if surviving.len() < 2 {
            continue;
        }

        new_flat.push(FileEntry {
            checked: false,
            is_header: true,
            is_reference: false,
            val_str: ModelRc::new(VecModel::from(vec![
                group.label.clone(),
                SharedString::default(),
                SharedString::default(),
                SharedString::default(),
            ])),
            val_int: ModelRc::new(VecModel::from(Vec::new())),
        });

        let mut final_items: Vec<SimilarImageItem> = Vec::new();
        for mut item in surviving {
            item.flat_idx = new_flat.len() as i32;
            new_flat.push(FileEntry {
                checked: false,
                is_header: false,
                is_reference: item.is_reference,
                val_str: item.val_str.clone(),
                val_int: item.val_int.clone(),
            });
            final_items.push(item);
        }

        new_groups.push(SimilarGroupCard {
            label: group.label.clone(),
            items: ModelRc::new(VecModel::from(final_items)),
        });
    }

    (new_groups, new_flat)
}

#[cfg(test)]
mod tests {
    use slint::Model;

    use super::*;
    use crate::scan_runner::FileItem;

    fn make_entry(checked: bool, is_header: bool, is_reference: bool) -> FileEntry {
        FileEntry {
            checked,
            is_header,
            is_reference,
            val_str: ModelRc::new(VecModel::from(vec![SharedString::from("test")])),
            val_int: ModelRc::new(VecModel::from(Vec::new())),
        }
    }

    fn make_model(entries: Vec<FileEntry>) -> ModelRc<FileEntry> {
        ModelRc::new(VecModel::from(entries))
    }

    #[test]
    fn count_checked_empty_model() {
        assert_eq!(count_checked(&make_model(Vec::new())), 0);
    }

    #[test]
    fn count_checked_none_selected() {
        let model = make_model(vec![make_entry(false, false, false), make_entry(false, false, false)]);
        assert_eq!(count_checked(&model), 0);
    }

    #[test]
    fn count_checked_some_selected() {
        let model = make_model(vec![make_entry(true, false, false), make_entry(false, false, false), make_entry(true, false, false)]);
        assert_eq!(count_checked(&model), 2);
    }

    #[test]
    fn count_checked_headers_are_included_if_checked() {
        let model = make_model(vec![make_entry(true, true, false), make_entry(true, false, false)]);
        assert_eq!(count_checked(&model), 2);
    }

    #[test]
    fn toggle_row_checks_unchecked_entry() {
        let model = make_model(vec![make_entry(false, false, false)]);
        toggle_row(&model, 0);
        assert!(model.as_any().downcast_ref::<VecModel<FileEntry>>().unwrap().row_data(0).unwrap().checked);
    }

    #[test]
    fn toggle_row_unchecks_checked_entry() {
        let model = make_model(vec![make_entry(true, false, false)]);
        toggle_row(&model, 0);
        assert!(!model.as_any().downcast_ref::<VecModel<FileEntry>>().unwrap().row_data(0).unwrap().checked);
    }

    #[test]
    fn toggle_row_skips_header() {
        let model = make_model(vec![make_entry(false, true, false)]);
        toggle_row(&model, 0);
        assert!(!model.as_any().downcast_ref::<VecModel<FileEntry>>().unwrap().row_data(0).unwrap().checked);
    }

    #[test]
    fn toggle_row_skips_reference() {
        let model = make_model(vec![make_entry(false, false, true)]);
        toggle_row(&model, 0);
        assert!(!model.as_any().downcast_ref::<VecModel<FileEntry>>().unwrap().row_data(0).unwrap().checked);
    }

    #[test]
    #[should_panic(expected = "toggle_row: index 99 out of bounds")]
    fn toggle_row_out_of_bounds_panics() {
        let model = make_model(vec![make_entry(false, false, false)]);
        toggle_row(&model, 99);
    }

    fn make_group_item(full_path: &str, flat_idx: i32) -> SimilarImageItem {
        let name = full_path.rsplit('/').next().unwrap_or(full_path);
        SimilarImageItem {
            full_path: SharedString::from(full_path),
            name: SharedString::from(name),
            size: SharedString::from("1 KB"),
            val_str: ModelRc::new(VecModel::from(vec![
                SharedString::from(name),
                SharedString::from("/dir"),
                SharedString::from("1 KB"),
                SharedString::default(),
            ])),
            val_int: ModelRc::new(VecModel::from(vec![0, 100, 0, 1024, 1920, 1080, 2])),
            flat_idx,
            thumbnail: slint::Image::default(),
            checked: true,
            is_reference: false,
        }
    }

    fn make_group(label: &str, paths: &[&str]) -> SimilarGroupCard {
        let items: Vec<SimilarImageItem> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| make_group_item(p, i as i32))
            .collect();
        SimilarGroupCard {
            label: SharedString::from(label),
            items: ModelRc::new(VecModel::from(items)),
        }
    }

    fn set_of(paths: &[&str]) -> std::collections::HashSet<String> {
        paths.iter().map(|p| (*p).to_string()).collect()
    }

    #[test]
    fn prune_keeps_group_with_two_survivors() {
        let groups = vec![make_group("g1", &["/a/1.jpg", "/a/2.jpg", "/a/3.jpg"])];
        let (out_groups, out_flat) = prune_gallery_groups(&groups, &set_of(&["/a/3.jpg"]));
        assert_eq!(out_groups.len(), 1);
        assert_eq!(out_groups[0].items.row_count(), 2);
        // 1 header + 2 images
        assert_eq!(out_flat.len(), 3);
        assert!(out_flat[0].is_header);
        assert!(!out_flat[1].is_header);
    }

    #[test]
    fn prune_drops_group_left_with_one_image() {
        // Regression guard: the old `surviving.is_empty()` check let a single
        // orphan image survive as a one-item group that could never be cleaned up.
        let groups = vec![make_group("g1", &["/a/1.jpg", "/a/2.jpg"])];
        let (out_groups, out_flat) = prune_gallery_groups(&groups, &set_of(&["/a/2.jpg"]));
        assert!(out_groups.is_empty(), "one-image group must be dropped");
        assert!(out_flat.is_empty(), "flat model must not keep an orphan");
    }

    #[test]
    fn prune_drops_fully_deleted_group() {
        let groups = vec![make_group("g1", &["/a/1.jpg", "/a/2.jpg"])];
        let (out_groups, out_flat) = prune_gallery_groups(&groups, &set_of(&["/a/1.jpg", "/a/2.jpg"]));
        assert!(out_groups.is_empty());
        assert!(out_flat.is_empty());
    }

    #[test]
    fn prune_keeps_untouched_groups() {
        let groups = vec![
            make_group("g1", &["/a/1.jpg", "/a/2.jpg"]),
            make_group("g2", &["/b/1.jpg", "/b/2.jpg", "/b/3.jpg"]),
        ];
        let (out_groups, out_flat) = prune_gallery_groups(&groups, &set_of(&["/a/1.jpg"]));
        assert_eq!(out_groups.len(), 1);
        assert_eq!(out_groups[0].label.as_str(), "g2");
        // 1 header + 3 images
        assert_eq!(out_flat.len(), 4);
    }

    #[test]
    fn prune_reassigns_flat_idx_contiguously() {
        let groups = vec![
            make_group("g1", &["/a/1.jpg", "/a/2.jpg", "/a/3.jpg"]),
            make_group("g2", &["/b/1.jpg", "/b/2.jpg"]),
        ];
        let (out_groups, out_flat) = prune_gallery_groups(&groups, &set_of(&["/a/2.jpg"]));
        assert_eq!(out_groups.len(), 2);
        // Every item's flat_idx must point at its own row in the flat model.
        for g in &out_groups {
            for ii in 0..g.items.row_count() {
                let item = g.items.row_data(ii).unwrap();
                let row = &out_flat[item.flat_idx as usize];
                assert!(!row.is_header);
                assert_eq!(row.val_str.row_data(0).unwrap().as_str(), item.name.as_str());
            }
        }
    }

    #[test]
    fn prune_clears_checked_flags() {
        let groups = vec![make_group("g1", &["/a/1.jpg", "/a/2.jpg", "/a/3.jpg"])];
        let (out_groups, out_flat) = prune_gallery_groups(&groups, &set_of(&["/a/1.jpg"]));
        assert_eq!(out_groups[0].items.row_count(), 2);
        for ii in 0..out_groups[0].items.row_count() {
            assert!(!out_groups[0].items.row_data(ii).unwrap().checked);
        }
        assert!(out_flat.iter().all(|e| !e.checked));
    }

    #[test]
    fn prune_preserves_val_int_and_is_reference() {
        let mut ref_it = make_group_item("/ref/r.jpg", 0);
        ref_it.is_reference = true;
        ref_it.val_int = ModelRc::new(VecModel::from(vec![0, 50, 0, 2048, 4000, 3000, 0]));
        let mut a = make_group_item("/a/1.jpg", 1);
        a.val_int = ModelRc::new(VecModel::from(vec![0, 80, 0, 1024, 1920, 1080, 3]));
        let mut b = make_group_item("/a/2.jpg", 2);
        b.val_int = ModelRc::new(VecModel::from(vec![0, 90, 0, 512, 800, 600, 5]));
        let groups = vec![SimilarGroupCard {
            label: SharedString::from("g1"),
            items: ModelRc::new(VecModel::from(vec![ref_it, a, b])),
        }];

        let (out_groups, out_flat) = prune_gallery_groups(&groups, &set_of(&["/a/2.jpg"]));
        assert_eq!(out_groups.len(), 1);
        assert_eq!(out_flat.len(), 3); // header + ref + a
        assert!(out_flat[1].is_reference);
        assert_eq!(out_flat[1].val_int.iter().collect::<Vec<_>>(), vec![0, 50, 0, 2048, 4000, 3000, 0]);
        assert!(!out_flat[2].is_reference);
        assert_eq!(out_flat[2].val_int.iter().collect::<Vec<_>>(), vec![0, 80, 0, 1024, 1920, 1080, 3]);
    }

    #[test]
    fn sum_checked_bytes_skips_headers_and_references() {
        let mk = |checked: bool, is_header: bool, is_reference: bool, size: u64| FileEntry {
            checked,
            is_header,
            is_reference,
            val_str: ModelRc::new(VecModel::from(vec![SharedString::from("f")])),
            val_int: ModelRc::new(VecModel::from(vec![0, 0, (size >> 32) as i32, (size & 0xFFFF_FFFF) as i32])),
        };
        let model = make_model(vec![
            mk(true, true, false, 999),
            mk(true, false, true, 500),
            mk(true, false, false, 1024),
            mk(false, false, false, 2048),
            mk(true, false, false, (1u64 << 32) + 256),
        ]);
        assert_eq!(sum_checked_bytes(&model), (1u64 << 32) + 1280);
    }

    #[test]
    fn make_file_model_converts_items_correctly() {
        let items = vec![
            FileItem {
                is_header: true,
                is_reference: false,
                val_str: vec!["Group 1".to_string()],
                val_int: Vec::new(),
            },
            FileItem {
                is_header: false,
                is_reference: false,
                val_str: vec!["file.txt".to_string(), "/home/user".to_string()],
                val_int: vec![42],
            },
        ];
        let model = make_file_model(items);
        assert_eq!(model.row_count(), 2);
        let header = model.row_data(0).unwrap();
        assert!(header.is_header);
        assert!(!header.checked);
        let file = model.row_data(1).unwrap();
        assert!(!file.is_header);
        assert!(!file.checked);
        assert_eq!(file.val_str.row_data(0).unwrap().as_str(), "file.txt");
        assert_eq!(file.val_int.row_data(0).unwrap(), 42);
    }
}
