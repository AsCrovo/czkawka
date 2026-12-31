use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::callbacks::selection_ops::{
    select_all_except_highest_resolution, select_all_except_largest, select_all_except_lowest_resolution, select_all_except_smallest, select_except_one_per_group,
    select_highest_resolution_per_group, select_largest_per_group, select_lowest_resolution_per_group, select_smallest_per_group, set_all_checked, vm_of,
};
use crate::callbacks::smart_select::{FolderMode, SmartItem, SmartSelectPlan, SmartSelectRule, Tiebreaker, evaluate_smart_select, extract_extensions, extract_folders};
use crate::file_actions::{DeleteEvent, delete_path, execute_clean_exif_selected, execute_delete_selected, execute_rename_bad_names, execute_rename_selected};
use crate::model::{count_checked, sum_checked_bytes, toggle_row, update_selected_summary};
use crate::{ActiveTool, AppState, ConfirmPopupAction, FileEntry, MainWindow, SimilarGroupCard, SimilarImageItem, SmartExtensionEntry, SmartFolderEntry};

thread_local! {
    /// Cached snapshot of the active tool's `SmartItem` rows while the Smart Selection
    /// sheet is open, avoiding repeated full `ModelRc<FileEntry>` copies on every tap.
    static SMART_CACHE: std::cell::RefCell<Option<(ActiveTool, Vec<SmartItem>)>> = const { std::cell::RefCell::new(None) };
}

macro_rules! wire_select {
    ($window:expr, $setter:ident, $action:expr) => {{
        let weak = $window.as_weak();
        $window.global::<AppState>().$setter(move || {
            let win = weak.upgrade().expect(concat!("MainWindow dropped in ", stringify!($setter)));
            let tool = win.global::<AppState>().get_active_tool();
            let model = get_model_for_tool(&win, tool);
            let action = $action;
            action(&model);
            sync_gallery_if_similar(&win, tool);
            update_selected_summary(&win, &model);
            crate::jump_selected::reset_jump_state(&win);
        });
    }};
}

fn count_unsafe_groups_in_model(model: &ModelRc<FileEntry>) -> i32 {
    let items: Vec<FileEntry> = model.iter().collect();
    let mut unsafe_groups = 0i32;
    let mut i = 0;
    while i < items.len() {
        if items[i].is_header {
            let group_end = items[i + 1..].iter().position(|e| e.is_header).map_or(items.len(), |p| i + 1 + p);
            let slice = &items[i + 1..group_end];
            let has_ref = slice.iter().any(|e| e.is_reference);
            let non_ref: Vec<&FileEntry> = slice.iter().filter(|e| !e.is_header && !e.is_reference).collect();
            if !has_ref && !non_ref.is_empty() && non_ref.iter().all(|e| e.checked) {
                unsafe_groups += 1;
            }
            i = group_end;
            continue;
        }
        i += 1;
    }
    unsafe_groups
}

pub(crate) fn wire_selection(window: &MainWindow, delete_tx: std::sync::mpsc::Sender<DeleteEvent>, delete_stop: Rc<std::cell::RefCell<Arc<AtomicBool>>>) {
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_clean_exif_selected(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_clean_exif_selected");
            let model = win.get_exif_remover_model();
            let n = count_checked(&model);
            if n == 0 {
                return;
            }
            let state = win.global::<AppState>();
            state.set_confirm_popup_message(slint::SharedString::from(crate::flc!("confirm_clean_exif", n = n)));
            state.set_confirm_popup_warning(SharedString::default());
            state.set_confirm_popup_action(ConfirmPopupAction::CleanExif);
            state.set_confirm_popup_visible(true);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_delete_selected(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_delete_selected");
            let tool = win.global::<AppState>().get_active_tool();
            let model = get_model_for_tool(&win, tool);
            let n = count_checked(&model);
            if n == 0 {
                return;
            }
            let bytes = sum_checked_bytes(&model);
            let mut msg = crate::flc!("confirm_delete_items", n = n);
            if bytes > 0 {
                let size_str = humansize::format_size(bytes, humansize::BINARY);
                msg.push_str(&format!("\n({size_str})"));
            }
            let warn = if is_grouped_tool(tool) {
                let unsafe_groups = count_unsafe_groups_in_model(&model);
                if unsafe_groups > 0 {
                    SharedString::from(crate::flc!("gallery_confirm_delete_warning", unsafe_groups = unsafe_groups))
                } else {
                    SharedString::default()
                }
            } else {
                SharedString::default()
            };
            let state = win.global::<AppState>();
            state.set_confirm_popup_message(SharedString::from(msg));
            state.set_confirm_popup_warning(warn);
            state.set_confirm_popup_action(ConfirmPopupAction::Delete);
            state.set_confirm_popup_visible(true);
        });
    }
    wire_select!(window, on_select_all, |m: &ModelRc<FileEntry>| set_all_checked(m, true));
    wire_select!(window, on_deselect_all, |m: &ModelRc<FileEntry>| set_all_checked(m, false));
    wire_select!(window, on_select_all_except_one, |m: &ModelRc<FileEntry>| select_except_one_per_group(m, true));
    wire_select!(window, on_deselect_all_except_one, |m: &ModelRc<FileEntry>| select_except_one_per_group(m, false));
    wire_select!(window, on_invert_selection, |m: &ModelRc<FileEntry>| {
        let vm = vm_of(m);
        let mut items: Vec<FileEntry> = vm.iter().collect::<Vec<_>>();
        for e in &mut items {
            if !e.is_header && !e.is_reference {
                e.checked = !e.checked;
            }
        }
        vm.set_vec(items);
    });
    wire_select!(window, on_select_largest_per_group, select_largest_per_group);
    wire_select!(window, on_select_all_except_largest, select_all_except_largest);
    wire_select!(window, on_select_smallest_per_group, select_smallest_per_group);
    wire_select!(window, on_select_all_except_smallest, select_all_except_smallest);
    wire_select!(window, on_select_highest_resolution_per_group, select_highest_resolution_per_group);
    wire_select!(window, on_select_all_except_highest_resolution, select_all_except_highest_resolution);
    wire_select!(window, on_select_lowest_resolution_per_group, select_lowest_resolution_per_group);
    wire_select!(window, on_select_all_except_lowest_resolution, select_all_except_lowest_resolution);
    wire_smart_select(window);
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_toggle_file_checked(move |idx| {
            let win = weak.upgrade().expect("MainWindow dropped in on_toggle_file_checked");
            let tool = win.global::<AppState>().get_active_tool();
            let model = get_model_for_tool(&win, tool);
            toggle_row(&model, idx as usize);
            if tool == ActiveTool::SimilarImages {
                sync_gallery_checked_from_flat(&win);
            }
            update_selected_summary(&win, &model);
            let count = win.global::<AppState>().get_selected_count();
            crate::jump_selected::invalidate_jump_position(&win, count);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_request_gallery_delete(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_request_gallery_delete");
            let groups: Vec<SimilarGroupCard> = win.get_similar_images_groups().iter().collect::<Vec<_>>();

            let mut total_images = 0i32;
            let mut total_groups = 0i32;
            let mut unsafe_groups = 0i32;

            for group in &groups {
                let items: Vec<SimilarImageItem> = group.items.iter().collect::<Vec<_>>();
                let has_ref = items.iter().any(|it| it.is_reference);
                let checked = items.iter().filter(|it| it.checked && !it.is_reference).count();
                if checked > 0 {
                    total_groups += 1;
                    total_images += checked as i32;
                    let non_ref_len = items.iter().filter(|it| !it.is_reference).count();
                    if !has_ref && checked == non_ref_len {
                        unsafe_groups += 1;
                    }
                }
            }

            let bytes = sum_checked_bytes(&win.get_similar_images_model());
            let mut msg_str = crate::flc!("gallery_confirm_delete_msg", total_images = total_images, total_groups = total_groups);
            if bytes > 0 {
                msg_str.push_str(&format!("\n({})", humansize::format_size(bytes, humansize::BINARY)));
            }
            let msg = slint::SharedString::from(msg_str);
            let warn = if unsafe_groups > 0 {
                slint::SharedString::from(crate::flc!("gallery_confirm_delete_warning", unsafe_groups = unsafe_groups))
            } else {
                slint::SharedString::default()
            };

            let state = win.global::<AppState>();
            state.set_gallery_delete_message(msg);
            state.set_gallery_delete_warning(warn);
            state.set_gallery_delete_popup_visible(true);
        });
    }
    {
        let weak = window.as_weak();
        let tx = delete_tx.clone();
        let stop_cell = Rc::clone(&delete_stop);
        window.global::<AppState>().on_confirm_gallery_delete(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_confirm_gallery_delete");

            let files: Vec<String> = win
                .get_similar_images_groups()
                .iter()
                .flat_map(|g: SimilarGroupCard| {
                    g.items
                        .iter()
                        .filter(|it: &SimilarImageItem| it.checked && !it.is_reference)
                        .map(|it: SimilarImageItem| it.full_path.to_string())
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();

            if files.is_empty() {
                win.global::<AppState>().set_gallery_delete_popup_visible(false);
                return;
            }

            let new_stop = Arc::new(AtomicBool::new(false));
            *stop_cell.borrow_mut() = new_stop.clone();

            let state = win.global::<AppState>();
            state.set_gallery_delete_popup_visible(false);
            state.set_delete_running(true);
            state.set_delete_progress_text(slint::SharedString::from(format!("0 / {}", files.len())));

            let tx = tx.clone();
            let total = files.len();
            std::thread::spawn(move || {
                let mut deleted: Vec<String> = Vec::new();
                let mut errors: Vec<String> = Vec::new();

                for (i, path) in files.iter().enumerate() {
                    if new_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    match delete_path(path) {
                        Ok(()) => deleted.push(path.clone()),
                        Err(e) => errors.push(format!("{path}\n  {e}")),
                    }
                    if i % 5 == 4 || i + 1 == total {
                        let _ = tx.send(DeleteEvent::Progress(i + 1, total));
                    }
                }
                let _ = tx.send(DeleteEvent::Finished(deleted, errors));
            });
        });
    }
    {
        let stop_req = Rc::clone(&delete_stop);
        window.global::<AppState>().on_delete_stop_requested(move || {
            stop_req.borrow().store(true, Ordering::Relaxed);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_rename_selected(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_rename_selected");
            let tool = win.global::<AppState>().get_active_tool();
            let model = get_model_for_tool(&win, tool);
            let n = count_checked(&model);
            if n == 0 {
                return;
            }
            let state = win.global::<AppState>();
            state.set_confirm_popup_message(slint::SharedString::from(crate::flc!("confirm_rename_items", n = n)));
            state.set_confirm_popup_warning(SharedString::default());
            let action = if tool == ActiveTool::BadNames {
                ConfirmPopupAction::RenameBadNames
            } else {
                ConfirmPopupAction::Rename
            };
            state.set_confirm_popup_action(action);
            state.set_confirm_popup_visible(true);
        });
    }
    {
        let weak = window.as_weak();
        let tx_confirm = delete_tx;
        let stop_confirm = delete_stop;
        window.global::<AppState>().on_confirm_popup_ok(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_confirm_popup_ok");
            let action = win.global::<AppState>().get_confirm_popup_action();
            win.global::<AppState>().set_confirm_popup_visible(false);
            match action {
                ConfirmPopupAction::Delete => {
                    let new_stop = Arc::new(AtomicBool::new(false));
                    *stop_confirm.borrow_mut() = new_stop.clone();
                    execute_delete_selected(&win, tx_confirm.clone(), new_stop);
                }
                ConfirmPopupAction::Rename => execute_rename_selected(&win, tx_confirm.clone()),
                ConfirmPopupAction::RenameBadNames => execute_rename_bad_names(&win, tx_confirm.clone()),
                ConfirmPopupAction::CleanExif => execute_clean_exif_selected(&win, tx_confirm.clone()),
                ConfirmPopupAction::None => {}
            }
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_confirm_popup_cancel(move || {
            weak.upgrade()
                .expect("MainWindow dropped in on_confirm_popup_cancel")
                .global::<AppState>()
                .set_confirm_popup_visible(false);
        });
    }
}

pub(crate) fn get_model_for_tool(win: &MainWindow, tool: ActiveTool) -> ModelRc<FileEntry> {
    match tool {
        ActiveTool::DuplicateFiles => win.get_duplicate_files_model(),
        ActiveTool::EmptyFolders => win.get_empty_folder_model(),
        ActiveTool::SimilarImages => win.get_similar_images_model(),
        ActiveTool::EmptyFiles => win.get_empty_files_model(),
        ActiveTool::TemporaryFiles => win.get_temporary_files_model(),
        ActiveTool::BigFiles => win.get_big_files_model(),
        ActiveTool::BrokenFiles => win.get_broken_files_model(),
        ActiveTool::BadExtensions => win.get_bad_extensions_model(),
        ActiveTool::SameMusic => win.get_same_music_model(),
        ActiveTool::BadNames => win.get_bad_names_model(),
        ActiveTool::ExifRemover => win.get_exif_remover_model(),
        ActiveTool::SimilarVideos => win.get_similar_videos_model(),
        ActiveTool::Home | ActiveTool::DiskUsage | ActiveTool::Directories | ActiveTool::Settings => ModelRc::new(VecModel::from(Vec::new())),
    }
}

fn sync_gallery_if_similar(win: &MainWindow, tool: ActiveTool) {
    if tool == ActiveTool::SimilarImages {
        sync_gallery_checked_from_flat(win);
    }
}

fn is_grouped_tool(tool: ActiveTool) -> bool {
    matches!(tool, ActiveTool::DuplicateFiles | ActiveTool::SimilarImages | ActiveTool::SameMusic | ActiveTool::SimilarVideos)
}

fn tiebreaker_label(tb: Tiebreaker) -> String {
    match tb {
        Tiebreaker::ResolutionHighestKeep => crate::flc!("smart_select_tb_res_high"),
        Tiebreaker::ResolutionLowestKeep => crate::flc!("smart_select_tb_res_low"),
        Tiebreaker::SizeLargestKeep => crate::flc!("smart_select_tb_size_large"),
        Tiebreaker::SizeSmallestKeep => crate::flc!("smart_select_tb_size_small"),
        Tiebreaker::DateNewestKeep => crate::flc!("smart_select_tb_date_new"),
        Tiebreaker::DateOldestKeep => crate::flc!("smart_select_tb_date_old"),
        Tiebreaker::NameShortestKeep => crate::flc!("smart_select_tb_name_short"),
        Tiebreaker::NameLongestKeep => crate::flc!("smart_select_tb_name_long"),
        Tiebreaker::ExtensionPreference => crate::flc!("smart_select_tb_ext"),
    }
}

fn extension_display_label(ext: &str) -> String {
    if ext.is_empty() {
        crate::flc!("smart_select_no_ext")
    } else {
        format!(".{ext}")
    }
}

fn selected_tiebreakers(win: &MainWindow, has_resolution: bool) -> (Tiebreaker, Option<Tiebreaker>) {
    let state = win.global::<AppState>();
    Tiebreaker::resolve_indices(has_resolution, state.get_smart_select_primary_idx(), state.get_smart_select_secondary_idx())
}

fn sync_extension_panel_visibility(win: &MainWindow, has_resolution: bool) {
    let (primary, secondary) = selected_tiebreakers(win, has_resolution);
    let show = primary == Tiebreaker::ExtensionPreference || secondary == Some(Tiebreaker::ExtensionPreference);
    win.global::<AppState>().set_smart_select_show_extensions(show);
}

fn build_smart_items(win: &MainWindow, tool: ActiveTool) -> (ModelRc<FileEntry>, Vec<SmartItem>, bool) {
    let has_resolution = tool == ActiveTool::SimilarImages;
    let model = get_model_for_tool(win, tool);
    let items: Vec<SmartItem> = model.iter().map(|e| SmartItem::from_file_entry(&e, has_resolution)).collect();
    (model, items, has_resolution)
}

fn current_smart_rule(win: &MainWindow, has_resolution: bool) -> SmartSelectRule {
    let state = win.global::<AppState>();
    let mut folder_modes: HashMap<String, FolderMode> = HashMap::new();
    for f in state.get_smart_select_folders().iter() {
        let mode = FolderMode::from_i32(f.mode);
        if mode != FolderMode::Neutral {
            folder_modes.insert(f.path.to_string(), mode);
        }
    }

    let mut extension_modes: HashMap<String, FolderMode> = HashMap::new();
    for e in state.get_smart_select_extensions().iter() {
        let mode = FolderMode::from_i32(e.mode);
        if mode != FolderMode::Neutral {
            extension_modes.insert(e.ext.to_string(), mode);
        }
    }

    let (primary, secondary) = selected_tiebreakers(win, has_resolution);
    let mut tiebreakers = vec![primary];
    if let Some(sec) = secondary
        && sec != primary
    {
        tiebreakers.push(sec);
    }

    SmartSelectRule {
        folder_modes,
        extension_modes,
        tiebreakers,
        // Use draft flags while the sheet is open so Cancel cleanly discards edits.
        keep_at_least_one: state.get_smart_select_draft_keep_one(),
        keep_folder_no_dedup: state.get_smart_select_draft_keep_no_dedup(),
    }
}

fn with_cached_smart_items<R>(win: &MainWindow, tool: ActiveTool, f: impl FnOnce(&[SmartItem], bool) -> R) -> R {
    let has_resolution = tool == ActiveTool::SimilarImages;
    let cached = SMART_CACHE.with(|cell| {
        let guard = cell.borrow();
        guard.as_ref().filter(|(t, _)| *t == tool).map(|(_, items)| items.clone())
    });
    if let Some(items) = cached {
        f(&items, has_resolution)
    } else {
        let (_model, items, has_res) = build_smart_items(win, tool);
        f(&items, has_res)
    }
}

fn compute_and_update_preview(win: &MainWindow) -> Option<(ActiveTool, SmartSelectPlan)> {
    let tool = win.global::<AppState>().get_active_tool();
    if !is_grouped_tool(tool) {
        return None;
    }
    let plan = with_cached_smart_items(win, tool, |items, has_resolution| {
        let rule = current_smart_rule(win, has_resolution);
        evaluate_smart_select(items, &rule)
    });

    let state = win.global::<AppState>();
    state.set_smart_select_preview_count(plan.selected_count as i32);
    state.set_smart_select_preview_groups(plan.affected_groups as i32);
    Some((tool, plan))
}

fn wire_smart_select(window: &MainWindow) {
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_open_smart_select(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_open_smart_select");
            let tool = win.global::<AppState>().get_active_tool();
            if !is_grouped_tool(tool) {
                return;
            }
            let (_model, items, has_resolution) = build_smart_items(&win, tool);
            let folders: Vec<SmartFolderEntry> = extract_folders(&items)
                .into_iter()
                .map(|f| SmartFolderEntry {
                    path: SharedString::from(f.path),
                    display_name: SharedString::from(f.display_name),
                    short_parent: SharedString::from(f.short_parent),
                    group_count: f.group_count as i32,
                    mode: FolderMode::Neutral.to_i32(),
                })
                .collect();

            let extensions: Vec<SmartExtensionEntry> = extract_extensions(&items)
                .into_iter()
                .map(|e| SmartExtensionEntry {
                    label: SharedString::from(extension_display_label(&e.ext)),
                    ext: SharedString::from(e.ext),
                    group_count: e.group_count as i32,
                    item_count: e.item_count as i32,
                    mode: FolderMode::Neutral.to_i32(),
                })
                .collect();

            SMART_CACHE.with(|cell| *cell.borrow_mut() = Some((tool, items)));

            let opts = Tiebreaker::options_for(has_resolution);
            let primary_labels: Vec<SharedString> = opts.iter().map(|&tb| SharedString::from(tiebreaker_label(tb))).collect();
            let mut secondary_labels: Vec<SharedString> = Vec::with_capacity(opts.len() + 1);
            secondary_labels.push(SharedString::from(crate::flc!("smart_select_tb_none")));
            secondary_labels.extend(primary_labels.iter().cloned());

            let state = win.global::<AppState>();
            let (primary_idx, secondary_idx) = Tiebreaker::indices_from_config(
                has_resolution,
                state.get_smart_select_primary_value().as_str(),
                state.get_smart_select_secondary_value().as_str(),
            );

            state.set_smart_select_has_resolution(has_resolution);
            state.set_smart_select_draft_keep_one(state.get_smart_select_keep_at_least_one());
            state.set_smart_select_draft_keep_no_dedup(state.get_smart_select_keep_folder_no_dedup());
            state.set_smart_select_folders(ModelRc::new(VecModel::from(folders)));
            state.set_smart_select_extensions(ModelRc::new(VecModel::from(extensions)));
            state.set_smart_select_primary_options(ModelRc::new(VecModel::from(primary_labels)));
            state.set_smart_select_secondary_options(ModelRc::new(VecModel::from(secondary_labels)));
            state.set_smart_select_primary_idx(primary_idx);
            state.set_smart_select_secondary_idx(secondary_idx);
            sync_extension_panel_visibility(&win, has_resolution);
            let _ = compute_and_update_preview(&win);
            state.set_smart_select_visible(true);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_cancel_smart_select(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_cancel_smart_select");
            SMART_CACHE.with(|cell| *cell.borrow_mut() = None);
            let state = win.global::<AppState>();
            // Roll back draft switches so Cancel never alters saved preferences.
            state.set_smart_select_draft_keep_one(state.get_smart_select_keep_at_least_one());
            state.set_smart_select_draft_keep_no_dedup(state.get_smart_select_keep_folder_no_dedup());
            state.set_smart_select_visible(false);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_smart_select_cycle_folder(move |idx| {
            let win = weak.upgrade().expect("MainWindow dropped in on_smart_select_cycle_folder");
            let state = win.global::<AppState>();
            let folders = state.get_smart_select_folders();
            let mut entry = folders
                .row_data(idx as usize)
                .unwrap_or_else(|| panic!("smart_select_cycle_folder: index {idx} out of bounds (row_count={})", folders.row_count()));
            entry.mode = FolderMode::from_i32(entry.mode).next().to_i32();
            folders.set_row_data(idx as usize, entry);
            let _ = compute_and_update_preview(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_smart_select_reset_folders(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_smart_select_reset_folders");
            let state = win.global::<AppState>();
            let folders = state.get_smart_select_folders();
            let mut updated: Vec<SmartFolderEntry> = folders.iter().collect();
            for f in &mut updated {
                f.mode = FolderMode::Neutral.to_i32();
            }
            state.set_smart_select_folders(ModelRc::new(VecModel::from(updated)));
            let _ = compute_and_update_preview(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_smart_select_cycle_extension(move |idx| {
            let win = weak.upgrade().expect("MainWindow dropped in on_smart_select_cycle_extension");
            let state = win.global::<AppState>();
            let exts = state.get_smart_select_extensions();
            let mut entry = exts
                .row_data(idx as usize)
                .unwrap_or_else(|| panic!("smart_select_cycle_extension: index {idx} out of bounds (row_count={})", exts.row_count()));
            entry.mode = FolderMode::from_i32(entry.mode).next().to_i32();
            exts.set_row_data(idx as usize, entry);
            let _ = compute_and_update_preview(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_smart_select_reset_extensions(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_smart_select_reset_extensions");
            let state = win.global::<AppState>();
            let exts = state.get_smart_select_extensions();
            let mut updated: Vec<SmartExtensionEntry> = exts.iter().collect();
            for e in &mut updated {
                e.mode = FolderMode::Neutral.to_i32();
            }
            state.set_smart_select_extensions(ModelRc::new(VecModel::from(updated)));
            let _ = compute_and_update_preview(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_smart_select_rule_changed(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_smart_select_rule_changed");
            let has_resolution = win.global::<AppState>().get_active_tool() == ActiveTool::SimilarImages;
            sync_extension_panel_visibility(&win, has_resolution);
            let _ = compute_and_update_preview(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_apply_smart_select(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_apply_smart_select");
            if let Some((tool, plan)) = compute_and_update_preview(&win) {
                let model = get_model_for_tool(&win, tool);
                let vm = vm_of(&model);
                let mut entries: Vec<FileEntry> = vm.iter().collect();
                for (entry, target_checked) in entries.iter_mut().zip(plan.checked.into_iter()) {
                    if !entry.is_header && !entry.is_reference {
                        entry.checked = target_checked;
                    }
                }
                vm.set_vec(entries);
                sync_gallery_if_similar(&win, tool);

                let state = win.global::<AppState>();
                // Commit draft switches only on Apply.
                state.set_smart_select_keep_at_least_one(state.get_smart_select_draft_keep_one());
                state.set_smart_select_keep_folder_no_dedup(state.get_smart_select_draft_keep_no_dedup());

                update_selected_summary(&win, &model);
                crate::jump_selected::reset_jump_state(&win);

                let has_resolution = tool == ActiveTool::SimilarImages;
                let opts = Tiebreaker::options_for(has_resolution);
                let p_idx = state.get_smart_select_primary_idx().max(0) as usize;
                if let Some(&tb) = opts.get(p_idx)
                    && (has_resolution || !Tiebreaker::from_config_name(state.get_smart_select_primary_value().as_str()).is_some_and(Tiebreaker::is_resolution))
                {
                    state.set_smart_select_primary_value(SharedString::from(tb.config_name()));
                }
                let s_idx = state.get_smart_select_secondary_idx().max(0) as usize;
                let saved_sec_is_res = Tiebreaker::from_config_name(state.get_smart_select_secondary_value().as_str()).is_some_and(Tiebreaker::is_resolution);
                if has_resolution || !saved_sec_is_res {
                    if s_idx == 0 {
                        state.set_smart_select_secondary_value(SharedString::from("none"));
                    } else if let Some(&tb) = opts.get(s_idx - 1) {
                        state.set_smart_select_secondary_value(SharedString::from(tb.config_name()));
                    }
                }

                SMART_CACHE.with(|cell| *cell.borrow_mut() = None);
                let settings = crate::settings::collect_settings_from_gui(&win);
                crate::settings::save_settings(&settings);
                state.set_smart_select_visible(false);
            }
        });
    }
}

pub(crate) fn sync_gallery_checked_from_flat(win: &MainWindow) {
    let flat: Vec<FileEntry> = win.get_similar_images_model().iter().collect::<Vec<_>>();
    let groups: Vec<SimilarGroupCard> = win.get_similar_images_groups().iter().collect::<Vec<_>>();

    for group in &groups {
        let mut items: Vec<SimilarImageItem> = group.items.iter().collect::<Vec<_>>();
        let mut changed = false;
        for item in &mut items {
            if let Some(entry) = flat.get(item.flat_idx as usize)
                && item.checked != entry.checked
            {
                item.checked = entry.checked;
                changed = true;
            }
        }
        if changed {
            let vm = group
                .items
                .as_any()
                .downcast_ref::<VecModel<SimilarImageItem>>()
                .expect("SimilarImageItem model must be backed by a VecModel");
            vm.set_vec(items);
        }
    }
}

#[cfg(test)]
mod tests {
    const SMART_SHEET_SLINT: &str = include_str!("../../ui/components/smart_selection_sheet.slint");

    #[test]
    fn compact_rule_picker_uses_readonly_expanded_and_inline_list() {
        let picker_start = SMART_SHEET_SLINT
            .find("component CompactRulePicker")
            .expect("CompactRulePicker definition missing");
        let picker_end = SMART_SHEET_SLINT
            .find("export component SmartSelectionSheet")
            .expect("SmartSelectionSheet definition missing");
        let picker = &SMART_SHEET_SLINT[picker_start..picker_end];

        // Guard against mutating a one-way-bound `expanded` property from the child.
        assert!(picker.contains("in property <bool>     expanded: false;") || picker.contains("in property <bool> expanded: false;"));
        assert!(!picker.contains("in-out property <bool> expanded"));
        assert!(!picker.contains("root.expanded ="));

        // Guard against reintroducing a nested ListView inside the outer Flickable.
        let picker_code: String = picker
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!picker_code.contains("ListView"));
        assert!(picker_code.contains("opt_vl := VerticalLayout"));
        assert!(picker_code.contains("_opt_moved"));
        assert!(picker_code.contains("_opt_start_y"));

        // Parent must close the corresponding picker in option_selected.
        let sheet = &SMART_SHEET_SLINT[picker_end..];
        assert!(sheet.contains("root.primary_expanded = false;"));
        assert!(sheet.contains("root.secondary_expanded = false;"));
        assert!(sheet.contains("interactive: body_vl.preferred-height > self.height;"));
        assert!(sheet.contains("_row_moved"));
        assert!(sheet.contains("_row_start_y"));
    }
}
