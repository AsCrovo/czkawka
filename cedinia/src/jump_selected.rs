use slint::{ComponentHandle, Model};

use crate::callbacks::get_model_for_tool;
use crate::{ActiveTool, AppState, MainWindow};

pub(crate) const LIST_HEADER_HEIGHT: f32 = 36.0;
pub(crate) const LIST_ROW_HEIGHT: f32 = 80.0;
pub(crate) const LIST_ANCHOR_RATIO: f32 = 0.25;

// Must match SimilarImagesGallery group card layout:
// padding_top (8) + header (34) + spacing (6) + swipe_row (244) + spacing (6) + divider (1) + padding_bottom (4) = 303.
pub(crate) const GALLERY_GROUP_HEIGHT: f32 = 303.0;
pub(crate) const GALLERY_ITEM_WIDTH: f32 = 170.0;
pub(crate) const GALLERY_ITEM_SPACING: f32 = 6.0;
pub(crate) const GALLERY_ANCHOR_RATIO: f32 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JumpTarget {
    pub index: usize,
    pub position_1based: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GalleryJumpCoord {
    pub group_idx: usize,
    pub item_idx: usize,
    pub flat_idx: usize,
    pub group_item_count: usize,
}

/// Filter flat list entries `(checked, is_header, is_reference)` down to sorted selectable checked row indices.
pub(crate) fn list_row_checked_indices(flags: &[(bool, bool, bool)]) -> Vec<usize> {
    flags
        .iter()
        .enumerate()
        .filter_map(|(idx, &(checked, is_header, is_reference))| (checked && !is_header && !is_reference).then_some(idx))
        .collect()
}

/// Advance circularly through a sorted list of checked indices, starting strictly after `cursor`.
///
/// Wraps to the first checked item when reaching the end or when `cursor` is stale/out of bounds.
/// When only one item is checked, every call returns that item so the UI can scroll back to it.
pub(crate) fn find_next_selected_index(checked_indices: &[usize], cursor: Option<usize>) -> Option<JumpTarget> {
    if checked_indices.is_empty() {
        return None;
    }

    let pos = match cursor {
        Some(cur) => checked_indices.iter().position(|&idx| idx > cur).unwrap_or(0),
        None => 0,
    };

    Some(JumpTarget {
        index: checked_indices[pos],
        position_1based: pos + 1,
        total: checked_indices.len(),
    })
}

/// Step backward circularly through a sorted list of checked indices, ending strictly before `cursor`.
pub(crate) fn find_prev_selected_index(checked_indices: &[usize], cursor: Option<usize>) -> Option<JumpTarget> {
    if checked_indices.is_empty() {
        return None;
    }

    let last = checked_indices.len() - 1;
    let pos = match cursor {
        Some(cur) => checked_indices.iter().rposition(|&idx| idx < cur).unwrap_or(last),
        None => last,
    };

    Some(JumpTarget {
        index: checked_indices[pos],
        position_1based: pos + 1,
        total: checked_indices.len(),
    })
}

/// Compute `(item_top, total_height)` in logical pixels for a flat `ResultsList`.
pub(crate) fn list_item_top_and_total(is_headers: &[bool], target_idx: usize) -> (f32, f32) {
    let mut top = 0.0f32;
    let mut total = 0.0f32;
    for (idx, &is_header) in is_headers.iter().enumerate() {
        let h = if is_header { LIST_HEADER_HEIGHT } else { LIST_ROW_HEIGHT };
        if idx < target_idx {
            top += h;
        }
        total += h;
    }
    (top, total)
}

/// Compute a clamped non-negative scroll offset so `item_top` sits near `viewport_height * anchor_ratio`.
///
/// Slint `ListView.content-y` uses negative values for scrolling downward, so callers assign `-offset`.
pub(crate) fn compute_scroll_offset(item_top: f32, total_height: f32, viewport_height: f32, anchor_ratio: f32) -> f32 {
    if !total_height.is_finite() || total_height <= 0.0 {
        return 0.0;
    }
    let ratio = if anchor_ratio.is_finite() { anchor_ratio.clamp(0.0, 1.0) } else { 0.0 };
    if !viewport_height.is_finite() || viewport_height <= 0.0 {
        return item_top.clamp(0.0, total_height);
    }
    let max_scroll = (total_height - viewport_height).max(0.0);
    if max_scroll <= 0.0 {
        return 0.0;
    }
    let anchor = viewport_height * ratio;
    (item_top - anchor).clamp(0.0, max_scroll)
}

/// Compute the vertical scroll offset for `target_idx` inside `ResultsList`.
pub(crate) fn list_scroll_y_for_target(is_headers: &[bool], target_idx: usize, viewport_height: f32) -> f32 {
    if is_headers.is_empty() {
        return 0.0;
    }
    let clamped_idx = target_idx.min(is_headers.len().saturating_sub(1));
    let (item_top, total_height) = list_item_top_and_total(is_headers, clamped_idx);
    compute_scroll_offset(item_top, total_height, viewport_height, LIST_ANCHOR_RATIO)
}

/// Collect all checked non-reference gallery images in `(group_idx, item_idx)` order.
///
/// Each element of `groups` is a list of `(checked, is_reference, flat_idx)` tuples.
pub(crate) fn gallery_checked_coords(groups: &[Vec<(bool, bool, i32)>]) -> Vec<GalleryJumpCoord> {
    let mut coords = Vec::new();
    for (group_idx, items) in groups.iter().enumerate() {
        let group_item_count = items.len();
        for (item_idx, &(checked, is_reference, flat_idx)) in items.iter().enumerate() {
            if checked && !is_reference {
                coords.push(GalleryJumpCoord {
                    group_idx,
                    item_idx,
                    flat_idx: flat_idx.max(0) as usize,
                    group_item_count,
                });
            }
        }
    }
    coords
}

/// Advance circularly through gallery checked coordinates strictly after `(group_idx, item_idx)`.
pub(crate) fn find_next_gallery_target(coords: &[GalleryJumpCoord], cursor: Option<(usize, usize)>) -> Option<(GalleryJumpCoord, usize, usize)> {
    if coords.is_empty() {
        return None;
    }

    let pos = match cursor {
        Some(cur) => coords.iter().position(|c| (c.group_idx, c.item_idx) > cur).unwrap_or(0),
        None => 0,
    };

    Some((coords[pos], pos + 1, coords.len()))
}

/// Step backward circularly through gallery checked coordinates strictly before `(group_idx, item_idx)`.
pub(crate) fn find_prev_gallery_target(coords: &[GalleryJumpCoord], cursor: Option<(usize, usize)>) -> Option<(GalleryJumpCoord, usize, usize)> {
    if coords.is_empty() {
        return None;
    }

    let last = coords.len() - 1;
    let pos = match cursor {
        Some(cur) => coords.iter().rposition(|c| (c.group_idx, c.item_idx) < cur).unwrap_or(last),
        None => last,
    };

    Some((coords[pos], pos + 1, coords.len()))
}

/// Compute the vertical scroll offset for `group_idx` inside `SimilarImagesGallery`.
pub(crate) fn gallery_scroll_y_for_group(group_count: usize, group_idx: usize, viewport_height: f32) -> f32 {
    if group_count == 0 {
        return 0.0;
    }
    let clamped_idx = group_idx.min(group_count.saturating_sub(1));
    let item_top = clamped_idx as f32 * GALLERY_GROUP_HEIGHT;
    let total_height = group_count as f32 * GALLERY_GROUP_HEIGHT;
    compute_scroll_offset(item_top, total_height, viewport_height, GALLERY_ANCHOR_RATIO)
}

/// Compute a clamped non-negative horizontal scroll offset to center `item_idx` in a gallery row.
pub(crate) fn gallery_scroll_x_for_item(item_count: usize, item_idx: usize, viewport_width: f32) -> f32 {
    if item_count == 0 || !viewport_width.is_finite() || viewport_width <= 0.0 {
        return 0.0;
    }
    let total_width = item_count as f32 * GALLERY_ITEM_WIDTH + item_count.saturating_sub(1) as f32 * GALLERY_ITEM_SPACING;
    let max_scroll = (total_width - viewport_width).max(0.0);
    if max_scroll <= 0.0 {
        return 0.0;
    }
    let clamped_idx = item_idx.min(item_count.saturating_sub(1));
    let stride = GALLERY_ITEM_WIDTH + GALLERY_ITEM_SPACING;
    let item_left = clamped_idx as f32 * stride;
    let desired = item_left - (viewport_width - GALLERY_ITEM_WIDTH) * 0.5;
    desired.clamp(0.0, max_scroll)
}

/// Reset the jump-to-selected cursor and highlight state.
pub(crate) fn reset_jump_state(win: &MainWindow) {
    let state = win.global::<AppState>();
    state.set_jump_selected_idx(-1);
    state.set_jump_gallery_group_idx(-1);
    state.set_jump_gallery_item_idx(-1);
    state.set_jump_selected_pos(0);
    state.set_jump_scroll_y(0.0);
    state.set_jump_scroll_x(0.0);
    state.set_jump_highlight_active(false);
}

/// Clear only the displayed ordinal after a single checkbox toggle so the badge never shows a stale position.
pub(crate) fn invalidate_jump_position(win: &MainWindow, new_selected_count: i32) {
    if new_selected_count <= 0 {
        reset_jump_state(win);
    } else {
        let state = win.global::<AppState>();
        state.set_jump_selected_pos(0);
        state.set_jump_highlight_active(false);
    }
}

fn perform_jump(win: &MainWindow, viewport_height: f32, viewport_width: f32, forward: bool) {
    let state = win.global::<AppState>();
    let tool = state.get_active_tool();

    if tool == ActiveTool::SimilarImages && state.get_similar_images_gallery_mode() {
        let groups_raw: Vec<Vec<(bool, bool, i32)>> = win
            .get_similar_images_groups()
            .iter()
            .map(|g| g.items.iter().map(|it| (it.checked, it.is_reference, it.flat_idx)).collect())
            .collect();
        let coords = gallery_checked_coords(&groups_raw);
        let g_cur = state.get_jump_gallery_group_idx();
        let i_cur = state.get_jump_gallery_item_idx();
        let cursor = (g_cur >= 0 && i_cur >= 0).then_some((g_cur as usize, i_cur as usize));

        let target = if forward {
            find_next_gallery_target(&coords, cursor)
        } else {
            find_prev_gallery_target(&coords, cursor)
        };
        let Some((coord, pos_1based, _total)) = target else {
            reset_jump_state(win);
            return;
        };

        let scroll_y = gallery_scroll_y_for_group(groups_raw.len(), coord.group_idx, viewport_height);
        let scroll_x = gallery_scroll_x_for_item(coord.group_item_count, coord.item_idx, viewport_width);

        state.set_jump_selected_idx(coord.flat_idx as i32);
        state.set_jump_gallery_group_idx(coord.group_idx as i32);
        state.set_jump_gallery_item_idx(coord.item_idx as i32);
        state.set_jump_selected_pos(pos_1based as i32);
        state.set_jump_scroll_y(scroll_y);
        state.set_jump_scroll_x(scroll_x);
        state.set_jump_highlight_active(true);
        state.set_jump_selected_seq(state.get_jump_selected_seq().wrapping_add(1));
        return;
    }

    let model = get_model_for_tool(win, tool);
    let mut flags = Vec::with_capacity(model.row_count());
    let mut is_headers = Vec::with_capacity(model.row_count());
    for entry in model.iter() {
        flags.push((entry.checked, entry.is_header, entry.is_reference));
        is_headers.push(entry.is_header);
    }

    let checked_indices = list_row_checked_indices(&flags);
    let cur = state.get_jump_selected_idx();
    let cursor = (cur >= 0).then_some(cur as usize);

    let target = if forward {
        find_next_selected_index(&checked_indices, cursor)
    } else {
        find_prev_selected_index(&checked_indices, cursor)
    };
    let Some(target) = target else {
        reset_jump_state(win);
        return;
    };

    let scroll_y = list_scroll_y_for_target(&is_headers, target.index, viewport_height);

    state.set_jump_selected_idx(target.index as i32);
    state.set_jump_gallery_group_idx(-1);
    state.set_jump_gallery_item_idx(-1);
    state.set_jump_selected_pos(target.position_1based as i32);
    state.set_jump_scroll_y(scroll_y);
    state.set_jump_scroll_x(0.0);
    state.set_jump_highlight_active(true);
    state.set_jump_selected_seq(state.get_jump_selected_seq().wrapping_add(1));
}

pub(crate) fn wire_jump_selected(window: &MainWindow) {
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_reset_jump_selected(move || {
            let win = weak.upgrade().expect("MainWindow dropped in on_reset_jump_selected");
            reset_jump_state(&win);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_jump_to_next_selected(move |viewport_height, viewport_width| {
            let win = weak.upgrade().expect("MainWindow dropped in on_jump_to_next_selected");
            perform_jump(&win, viewport_height, viewport_width, true);
        });
    }
    {
        let weak = window.as_weak();
        window.global::<AppState>().on_jump_to_prev_selected(move |viewport_height, viewport_width| {
            let win = weak.upgrade().expect("MainWindow dropped in on_jump_to_prev_selected");
            perform_jump(&win, viewport_height, viewport_width, false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_next_selected_empty_returns_none() {
        assert_eq!(find_next_selected_index(&[], None), None);
        assert_eq!(find_next_selected_index(&[], Some(3)), None);
    }

    #[test]
    fn find_next_selected_single_item_wraps_to_self() {
        let checked = [5];
        assert_eq!(
            find_next_selected_index(&checked, None),
            Some(JumpTarget {
                index: 5,
                position_1based: 1,
                total: 1,
            })
        );
        assert_eq!(
            find_next_selected_index(&checked, Some(5)),
            Some(JumpTarget {
                index: 5,
                position_1based: 1,
                total: 1,
            })
        );
    }

    #[test]
    fn find_next_selected_cycles_and_wraps() {
        let checked = [2, 5, 9];
        let t1 = find_next_selected_index(&checked, None).unwrap();
        assert_eq!(t1, JumpTarget { index: 2, position_1based: 1, total: 3 });
        let t2 = find_next_selected_index(&checked, Some(t1.index)).unwrap();
        assert_eq!(t2, JumpTarget { index: 5, position_1based: 2, total: 3 });
        let t3 = find_next_selected_index(&checked, Some(t2.index)).unwrap();
        assert_eq!(t3, JumpTarget { index: 9, position_1based: 3, total: 3 });
        let t4 = find_next_selected_index(&checked, Some(t3.index)).unwrap();
        assert_eq!(t4, JumpTarget { index: 2, position_1based: 1, total: 3 });
    }

    #[test]
    fn find_next_selected_handles_stale_and_gap_cursors() {
        let checked = [2, 5, 9];
        assert_eq!(find_next_selected_index(&checked, Some(0)).unwrap().index, 2);
        assert_eq!(find_next_selected_index(&checked, Some(6)).unwrap(), JumpTarget { index: 9, position_1based: 3, total: 3 });
        assert_eq!(find_next_selected_index(&checked, Some(999)).unwrap(), JumpTarget { index: 2, position_1based: 1, total: 3 });
    }

    #[test]
    fn list_row_checked_indices_skips_headers_and_references() {
        let flags = vec![
            (true, true, false),  // header (skip)
            (false, false, false),
            (true, false, true),  // reference (skip)
            (true, false, false), // selectable checked (idx 3)
            (true, false, false), // selectable checked (idx 4)
        ];
        assert_eq!(list_row_checked_indices(&flags), vec![3, 4]);
    }

    #[test]
    fn list_item_top_and_total_uses_exact_row_heights() {
        // header(36), row(80), row(80), header(36), row(80)
        let is_headers = [true, false, false, true, false];
        assert_eq!(list_item_top_and_total(&is_headers, 0), (0.0, 312.0));
        assert_eq!(list_item_top_and_total(&is_headers, 1), (36.0, 312.0));
        assert_eq!(list_item_top_and_total(&is_headers, 2), (116.0, 312.0));
        assert_eq!(list_item_top_and_total(&is_headers, 4), (232.0, 312.0));
    }

    #[test]
    fn compute_scroll_offset_clamps_properly() {
        // Shorter than viewport
        assert_eq!(compute_scroll_offset(200.0, 400.0, 600.0, 0.25), 0.0);
        // Near top clamps to 0
        assert_eq!(compute_scroll_offset(50.0, 2000.0, 600.0, 0.25), 0.0);
        // Middle places at anchor (600 * 0.25 = 150)
        assert_eq!(compute_scroll_offset(1000.0, 2000.0, 600.0, 0.25), 850.0);
        // Near bottom clamps to max_scroll (2000 - 600 = 1400)
        assert_eq!(compute_scroll_offset(1900.0, 2000.0, 600.0, 0.25), 1400.0);
        // Degenerate viewport and NaN guards
        assert_eq!(compute_scroll_offset(300.0, 1000.0, 0.0, 0.25), 300.0);
        assert_eq!(compute_scroll_offset(300.0, 1000.0, -50.0, 0.25), 300.0);
        assert_eq!(compute_scroll_offset(300.0, 1000.0, f32::NAN, 0.25), 300.0);
        assert_eq!(compute_scroll_offset(300.0, 1000.0, 600.0, f32::NAN), 300.0);
        assert_eq!(compute_scroll_offset(100.0, 0.0, 600.0, 0.25), 0.0);
    }

    #[test]
    fn list_scroll_y_for_target_realistic_grouped_list() {
        let mut is_headers = Vec::new();
        for _ in 0..10 {
            is_headers.push(true);
            is_headers.push(false);
            is_headers.push(false);
        }
        // Each group = 36 + 80 + 80 = 196; total = 1960; viewport = 600; max_scroll = 1360; anchor = 150.
        assert_eq!(list_scroll_y_for_target(&is_headers, 1, 600.0), 0.0);
        // Group 5, first item (idx 16): top = 5 * 196 + 36 = 1016 -> 1016 - 150 = 866.
        assert_eq!(list_scroll_y_for_target(&is_headers, 16, 600.0), 866.0);
        // Last item (idx 29): top = 9 * 196 + 116 = 1880 -> clamped to 1360.
        assert_eq!(list_scroll_y_for_target(&is_headers, 29, 600.0), 1360.0);
        // Empty list
        assert_eq!(list_scroll_y_for_target(&[], 0, 600.0), 0.0);
    }

    #[test]
    fn gallery_checked_coords_filters_and_tracks_group_sizes() {
        let groups = vec![
            vec![(false, true, 1), (true, false, 2), (true, true, 3)],
            vec![(false, false, 5), (false, false, 6)],
            vec![(true, false, 8), (false, false, 9), (true, false, 10)],
        ];
        let coords = gallery_checked_coords(&groups);
        assert_eq!(
            coords,
            vec![
                GalleryJumpCoord { group_idx: 0, item_idx: 1, flat_idx: 2, group_item_count: 3 },
                GalleryJumpCoord { group_idx: 2, item_idx: 0, flat_idx: 8, group_item_count: 3 },
                GalleryJumpCoord { group_idx: 2, item_idx: 2, flat_idx: 10, group_item_count: 3 },
            ]
        );
    }

    #[test]
    fn find_next_gallery_target_cycles_across_groups() {
        let groups = vec![
            vec![(true, false, 1), (true, false, 2)],
            vec![(false, false, 4), (true, false, 5)],
        ];
        let coords = gallery_checked_coords(&groups);
        assert_eq!(find_next_gallery_target(&[], None), None);

        let (c1, p1, tot) = find_next_gallery_target(&coords, None).unwrap();
        assert_eq!((c1.group_idx, c1.item_idx, p1, tot), (0, 0, 1, 3));

        let (c2, p2, _) = find_next_gallery_target(&coords, Some((c1.group_idx, c1.item_idx))).unwrap();
        assert_eq!((c2.group_idx, c2.item_idx, p2), (0, 1, 2));

        let (c3, p3, _) = find_next_gallery_target(&coords, Some((c2.group_idx, c2.item_idx))).unwrap();
        assert_eq!((c3.group_idx, c3.item_idx, p3), (1, 1, 3));

        // Wraps back to first
        let (c4, p4, _) = find_next_gallery_target(&coords, Some((c3.group_idx, c3.item_idx))).unwrap();
        assert_eq!((c4.group_idx, c4.item_idx, p4), (0, 0, 1));

        // Stale cursor wraps safely
        let (c5, p5, _) = find_next_gallery_target(&coords, Some((99, 5))).unwrap();
        assert_eq!((c5.group_idx, c5.item_idx, p5), (0, 0, 1));
    }

    #[test]
    fn gallery_scroll_y_for_group_matches_card_height() {
        // 10 groups * 303 = 3030; viewport = 600; max_scroll = 2430; anchor = 90.
        assert_eq!(gallery_scroll_y_for_group(0, 0, 600.0), 0.0);
        assert_eq!(gallery_scroll_y_for_group(1, 0, 600.0), 0.0);
        assert_eq!(gallery_scroll_y_for_group(10, 0, 600.0), 0.0);
        // Group 4: top = 4 * 303 = 1212 -> 1212 - 90 = 1122.
        assert_eq!(gallery_scroll_y_for_group(10, 4, 600.0), 1122.0);
        // Last group (9): top = 2727 -> clamped to 2430.
        assert_eq!(gallery_scroll_y_for_group(10, 9, 600.0), 2430.0);
    }

    #[test]
    fn find_prev_selected_cycles_and_wraps() {
        let checked = [2, 5, 9];
        assert_eq!(find_prev_selected_index(&[], None), None);
        assert_eq!(find_prev_selected_index(&checked, None).unwrap(), JumpTarget { index: 9, position_1based: 3, total: 3 });
        assert_eq!(find_prev_selected_index(&checked, Some(9)).unwrap(), JumpTarget { index: 5, position_1based: 2, total: 3 });
        assert_eq!(find_prev_selected_index(&checked, Some(5)).unwrap(), JumpTarget { index: 2, position_1based: 1, total: 3 });
        assert_eq!(find_prev_selected_index(&checked, Some(2)).unwrap(), JumpTarget { index: 9, position_1based: 3, total: 3 });
        assert_eq!(find_prev_selected_index(&checked, Some(0)).unwrap(), JumpTarget { index: 9, position_1based: 3, total: 3 });
        assert_eq!(find_prev_selected_index(&[7], Some(7)).unwrap(), JumpTarget { index: 7, position_1based: 1, total: 1 });
    }

    #[test]
    fn find_prev_gallery_target_cycles_backward() {
        let groups = vec![
            vec![(true, false, 1), (true, false, 2)],
            vec![(false, false, 4), (true, false, 5)],
        ];
        let coords = gallery_checked_coords(&groups);
        assert_eq!(find_prev_gallery_target(&[], None), None);
        let (c1, p1, tot) = find_prev_gallery_target(&coords, None).unwrap();
        assert_eq!((c1.group_idx, c1.item_idx, p1, tot), (1, 1, 3, 3));
        let (c2, p2, _) = find_prev_gallery_target(&coords, Some((c1.group_idx, c1.item_idx))).unwrap();
        assert_eq!((c2.group_idx, c2.item_idx, p2), (0, 1, 2));
        let (c3, p3, _) = find_prev_gallery_target(&coords, Some((c2.group_idx, c2.item_idx))).unwrap();
        assert_eq!((c3.group_idx, c3.item_idx, p3), (0, 0, 1));
        let (c4, p4, _) = find_prev_gallery_target(&coords, Some((c3.group_idx, c3.item_idx))).unwrap();
        assert_eq!((c4.group_idx, c4.item_idx, p4), (1, 1, 3));
    }

    #[test]
    fn gallery_scroll_x_for_item_centers_and_clamps() {
        // 2 items = 170 * 2 + 6 = 346 <= 374 viewport -> no horizontal scroll
        assert_eq!(gallery_scroll_x_for_item(2, 1, 374.0), 0.0);
        // 5 items = 170 * 5 + 4 * 6 = 874; viewport = 374; max_scroll = 500.
        assert_eq!(gallery_scroll_x_for_item(5, 0, 374.0), 0.0);
        // Item 2: left = 2 * 176 = 352; center = 352 - (374 - 170) / 2 = 352 - 102 = 250.
        assert_eq!(gallery_scroll_x_for_item(5, 2, 374.0), 250.0);
        // Item 4: left = 704; center = 602 -> clamped to 500.
        assert_eq!(gallery_scroll_x_for_item(5, 4, 374.0), 500.0);
        // Degenerate inputs
        assert_eq!(gallery_scroll_x_for_item(0, 0, 374.0), 0.0);
        assert_eq!(gallery_scroll_x_for_item(5, 2, 0.0), 0.0);
    }
}
