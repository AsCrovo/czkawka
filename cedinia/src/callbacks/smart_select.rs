use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};

use slint::Model;

use crate::FileEntry;
use crate::common::{INT_IDX_MOD_HI, INT_IDX_MOD_LO, INT_IDX_SIZE_HI, INT_IDX_SIZE_LO, IntDataSimilarImages, STR_IDX_NAME, STR_IDX_PATH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FolderMode {
    PreferKeep = 0,
    #[default]
    Neutral = 1,
    PreferSelect = 2,
}

impl FolderMode {
    pub fn rank(self) -> u8 {
        match self {
            FolderMode::PreferKeep => 0,
            FolderMode::Neutral => 1,
            FolderMode::PreferSelect => 2,
        }
    }

    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => FolderMode::PreferKeep,
            2 => FolderMode::PreferSelect,
            _ => FolderMode::Neutral,
        }
    }

    pub fn to_i32(self) -> i32 {
        self as i32
    }

    pub fn next(self) -> Self {
        match self {
            FolderMode::Neutral => FolderMode::PreferKeep,
            FolderMode::PreferKeep => FolderMode::PreferSelect,
            FolderMode::PreferSelect => FolderMode::Neutral,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tiebreaker {
    ResolutionHighestKeep,
    ResolutionLowestKeep,
    SizeLargestKeep,
    SizeSmallestKeep,
    DateNewestKeep,
    DateOldestKeep,
    NameShortestKeep,
    NameLongestKeep,
    ExtensionPreference,
}

impl Tiebreaker {
    pub fn config_name(self) -> &'static str {
        match self {
            Tiebreaker::ResolutionHighestKeep => "resolution_highest",
            Tiebreaker::ResolutionLowestKeep => "resolution_lowest",
            Tiebreaker::SizeLargestKeep => "size_largest",
            Tiebreaker::SizeSmallestKeep => "size_smallest",
            Tiebreaker::DateNewestKeep => "date_newest",
            Tiebreaker::DateOldestKeep => "date_oldest",
            Tiebreaker::NameShortestKeep => "name_shortest",
            Tiebreaker::NameLongestKeep => "name_longest",
            Tiebreaker::ExtensionPreference => "extension_preference",
        }
    }

    pub fn from_config_name(name: &str) -> Option<Self> {
        match name {
            "resolution_highest" => Some(Tiebreaker::ResolutionHighestKeep),
            "resolution_lowest" => Some(Tiebreaker::ResolutionLowestKeep),
            "size_largest" => Some(Tiebreaker::SizeLargestKeep),
            "size_smallest" => Some(Tiebreaker::SizeSmallestKeep),
            "date_newest" => Some(Tiebreaker::DateNewestKeep),
            "date_oldest" => Some(Tiebreaker::DateOldestKeep),
            "name_shortest" => Some(Tiebreaker::NameShortestKeep),
            "name_longest" => Some(Tiebreaker::NameLongestKeep),
            "extension_preference" => Some(Tiebreaker::ExtensionPreference),
            _ => None,
        }
    }

    pub fn options_for(has_resolution: bool) -> &'static [Tiebreaker] {
        if has_resolution {
            &[
                Tiebreaker::ResolutionHighestKeep,
                Tiebreaker::ResolutionLowestKeep,
                Tiebreaker::SizeLargestKeep,
                Tiebreaker::SizeSmallestKeep,
                Tiebreaker::DateNewestKeep,
                Tiebreaker::DateOldestKeep,
                Tiebreaker::NameShortestKeep,
                Tiebreaker::NameLongestKeep,
                Tiebreaker::ExtensionPreference,
            ]
        } else {
            &[
                Tiebreaker::SizeLargestKeep,
                Tiebreaker::SizeSmallestKeep,
                Tiebreaker::DateNewestKeep,
                Tiebreaker::DateOldestKeep,
                Tiebreaker::NameShortestKeep,
                Tiebreaker::NameLongestKeep,
                Tiebreaker::ExtensionPreference,
            ]
        }
    }

    pub fn is_resolution(self) -> bool {
        matches!(self, Tiebreaker::ResolutionHighestKeep | Tiebreaker::ResolutionLowestKeep)
    }

    pub fn default_primary(has_resolution: bool) -> Self {
        if has_resolution {
            Tiebreaker::ResolutionHighestKeep
        } else {
            Tiebreaker::SizeLargestKeep
        }
    }

    pub fn resolve_indices(has_resolution: bool, primary_idx: i32, secondary_idx: i32) -> (Self, Option<Self>) {
        let opts = Self::options_for(has_resolution);
        let p_idx = primary_idx.max(0) as usize;
        let primary = opts.get(p_idx).copied().unwrap_or_else(|| Self::default_primary(has_resolution));
        let s_idx = secondary_idx.max(0) as usize;
        let secondary = if s_idx > 0 { opts.get(s_idx - 1).copied() } else { None };
        (primary, secondary)
    }

    pub fn indices_from_config(has_resolution: bool, primary_cfg: &str, secondary_cfg: &str) -> (i32, i32) {
        let opts = Self::options_for(has_resolution);
        let primary_idx = Self::from_config_name(primary_cfg)
            .and_then(|tb| opts.iter().position(|&o| o == tb))
            .unwrap_or(0) as i32;
        let secondary_idx = if secondary_cfg == "none" {
            0
        } else {
            Self::from_config_name(secondary_cfg)
                .and_then(|tb| opts.iter().position(|&o| o == tb))
                .map_or(0, |idx| (idx + 1) as i32)
        };
        (primary_idx, secondary_idx)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartItem {
    pub is_header: bool,
    pub is_reference: bool,
    pub name: String,
    pub path: String,
    pub mod_secs: u64,
    pub size_bytes: u64,
    pub width: u64,
    pub height: u64,
}

fn u64_from_hi_lo(hi: i32, lo: i32) -> u64 {
    ((hi as u32 as u64) << 32) | (lo as u32 as u64)
}

impl SmartItem {
    pub fn from_file_entry(e: &FileEntry, has_resolution: bool) -> Self {
        if e.is_header {
            return Self {
                is_header: true,
                is_reference: false,
                name: String::new(),
                path: String::new(),
                mod_secs: 0,
                size_bytes: 0,
                width: 0,
                height: 0,
            };
        }

        let name = e.val_str.row_data(STR_IDX_NAME).unwrap_or_default().to_string();
        let path = e.val_str.row_data(STR_IDX_PATH).unwrap_or_default().to_string();
        let mod_hi = e.val_int.row_data(INT_IDX_MOD_HI).unwrap_or(0);
        let mod_lo = e.val_int.row_data(INT_IDX_MOD_LO).unwrap_or(0);
        let size_hi = e.val_int.row_data(INT_IDX_SIZE_HI).unwrap_or(0);
        let size_lo = e.val_int.row_data(INT_IDX_SIZE_LO).unwrap_or(0);

        let (width, height) = if has_resolution {
            let w = e.val_int.row_data(IntDataSimilarImages::Width as usize).unwrap_or(0).max(0) as u64;
            let h = e.val_int.row_data(IntDataSimilarImages::Height as usize).unwrap_or(0).max(0) as u64;
            (w, h)
        } else {
            (0, 0)
        };

        Self {
            is_header: false,
            is_reference: e.is_reference,
            name,
            path,
            mod_secs: u64_from_hi_lo(mod_hi, mod_lo),
            size_bytes: u64_from_hi_lo(size_hi, size_lo),
            width,
            height,
        }
    }

    pub fn full_path(&self) -> String {
        if self.path.is_empty() {
            self.name.clone()
        } else {
            format!("{}/{}", self.path, self.name)
        }
    }
}

#[derive(Debug, Clone)]
pub struct SmartSelectRule {
    pub folder_modes: HashMap<String, FolderMode>,
    pub extension_modes: HashMap<String, FolderMode>,
    pub tiebreakers: Vec<Tiebreaker>,
    pub keep_at_least_one: bool,
    pub keep_folder_no_dedup: bool,
}

impl Default for SmartSelectRule {
    fn default() -> Self {
        Self {
            folder_modes: HashMap::new(),
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::ResolutionHighestKeep, Tiebreaker::NameShortestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartSelectPlan {
    pub checked: Vec<bool>,
    pub selected_count: usize,
    pub affected_groups: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderStat {
    pub path: String,
    pub display_name: String,
    pub short_parent: String,
    pub group_count: usize,
    pub item_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionStat {
    pub ext: String,
    pub group_count: usize,
    pub item_count: usize,
}

pub fn file_stem_len(name: &str) -> usize {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| if s.is_empty() { name } else { s });
    stem.chars().count()
}

pub fn file_ext_normalized(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn compare_tiebreaker(tb: Tiebreaker, a: &SmartItem, b: &SmartItem, ext_modes: &HashMap<String, FolderMode>) -> Ordering {
    match tb {
        Tiebreaker::ResolutionHighestKeep => (b.width * b.height).cmp(&(a.width * a.height)),
        Tiebreaker::ResolutionLowestKeep => (a.width * a.height).cmp(&(b.width * b.height)),
        Tiebreaker::SizeLargestKeep => b.size_bytes.cmp(&a.size_bytes),
        Tiebreaker::SizeSmallestKeep => a.size_bytes.cmp(&b.size_bytes),
        Tiebreaker::DateNewestKeep => b.mod_secs.cmp(&a.mod_secs),
        Tiebreaker::DateOldestKeep => a.mod_secs.cmp(&b.mod_secs),
        Tiebreaker::NameShortestKeep => file_stem_len(&a.name).cmp(&file_stem_len(&b.name)),
        Tiebreaker::NameLongestKeep => file_stem_len(&b.name).cmp(&file_stem_len(&a.name)),
        Tiebreaker::ExtensionPreference => {
            let ext_a = file_ext_normalized(&a.name);
            let ext_b = file_ext_normalized(&b.name);
            let rank_a = ext_modes.get(&ext_a).copied().unwrap_or(FolderMode::Neutral).rank();
            let rank_b = ext_modes.get(&ext_b).copied().unwrap_or(FolderMode::Neutral).rank();
            rank_a.cmp(&rank_b)
        }
    }
}

fn split_folder_display(path: &str) -> (String, String) {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return ("/".to_string(), String::new());
    }
    let parts: Vec<&str> = trimmed.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return ("/".to_string(), String::new());
    }
    let display_name = parts[parts.len() - 1].to_string();
    let parent_parts = &parts[..parts.len() - 1];
    let short_parent = if parent_parts.len() > 2 {
        parent_parts[parent_parts.len() - 2..].join("/")
    } else {
        parent_parts.join("/")
    };
    (display_name, short_parent)
}

pub fn extract_folders(items: &[SmartItem]) -> Vec<FolderStat> {
    let mut stats: HashMap<String, (usize, usize)> = HashMap::new();
    let mut i = 0;

    while i < items.len() {
        if items[i].is_header {
            let group_end = items[i + 1..].iter().position(|e| e.is_header).map_or(items.len(), |p| i + 1 + p);
            let mut seen_in_group: HashSet<&str> = HashSet::new();
            for item in &items[i + 1..group_end] {
                if item.is_reference || item.is_header {
                    continue;
                }
                let entry = stats.entry(item.path.clone()).or_insert((0, 0));
                entry.1 += 1;
                if seen_in_group.insert(item.path.as_str()) {
                    entry.0 += 1;
                }
            }
            i = group_end;
            continue;
        }
        i += 1;
    }

    let mut out: Vec<FolderStat> = stats
        .into_iter()
        .map(|(path, (group_count, item_count))| {
            let (display_name, short_parent) = split_folder_display(&path);
            FolderStat {
                path,
                display_name,
                short_parent,
                group_count,
                item_count,
            }
        })
        .collect();

    out.sort_by(|a, b| Reverse(a.group_count).cmp(&Reverse(b.group_count)).then_with(|| Reverse(a.item_count).cmp(&Reverse(b.item_count))).then_with(|| a.path.cmp(&b.path)));
    out
}

pub fn extract_extensions(items: &[SmartItem]) -> Vec<ExtensionStat> {
    let mut stats: HashMap<String, (usize, usize)> = HashMap::new();
    let mut i = 0;

    while i < items.len() {
        if items[i].is_header {
            let group_end = items[i + 1..].iter().position(|e| e.is_header).map_or(items.len(), |p| i + 1 + p);
            let mut seen_in_group: HashSet<String> = HashSet::new();
            for item in &items[i + 1..group_end] {
                if item.is_reference || item.is_header {
                    continue;
                }
                let ext = file_ext_normalized(&item.name);
                let entry = stats.entry(ext.clone()).or_insert((0, 0));
                entry.1 += 1;
                if seen_in_group.insert(ext) {
                    entry.0 += 1;
                }
            }
            i = group_end;
            continue;
        }
        i += 1;
    }

    let mut out: Vec<ExtensionStat> = stats
        .into_iter()
        .map(|(ext, (group_count, item_count))| ExtensionStat { ext, group_count, item_count })
        .collect();

    out.sort_by(|a, b| Reverse(a.group_count).cmp(&Reverse(b.group_count)).then_with(|| Reverse(a.item_count).cmp(&Reverse(b.item_count))).then_with(|| a.ext.cmp(&b.ext)));
    out
}

pub fn evaluate_smart_select(items: &[SmartItem], rule: &SmartSelectRule) -> SmartSelectPlan {
    let mut checked = vec![false; items.len()];
    let mut selected_count = 0usize;
    let mut affected_groups = 0usize;

    let rank_of = |path: &str| rule.folder_modes.get(path).copied().unwrap_or(FolderMode::Neutral).rank();
    let keep_rank = FolderMode::PreferKeep.rank();
    let select_rank = FolderMode::PreferSelect.rank();

    let mut i = 0;
    while i < items.len() {
        if items[i].is_header {
            let group_end = items[i + 1..].iter().position(|e| e.is_header).map_or(items.len(), |p| i + 1 + p);
            let group_slice = &items[i + 1..group_end];

            let has_ref = group_slice.iter().any(|e| e.is_reference);
            let mut non_ref: Vec<usize> = (i + 1..group_end).filter(|&idx| !items[idx].is_header && !items[idx].is_reference).collect();

            if non_ref.is_empty() {
                i = group_end;
                continue;
            }

            non_ref.sort_by(|&a, &b| {
                let mut ord = rank_of(&items[a].path).cmp(&rank_of(&items[b].path));
                if ord != Ordering::Equal {
                    return ord;
                }
                for &tb in &rule.tiebreakers {
                    ord = compare_tiebreaker(tb, &items[a], &items[b], &rule.extension_modes);
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
                items[a].full_path().cmp(&items[b].full_path())
            });

            let mut group_checked = 0usize;
            if !rule.keep_folder_no_dedup {
                let all_prefer_select = non_ref.iter().all(|&idx| rank_of(&items[idx].path) == select_rank);
                let skip_first = !has_ref && (rule.keep_at_least_one || !all_prefer_select);
                let start = usize::from(skip_first);
                for &idx in &non_ref[start..] {
                    checked[idx] = true;
                    group_checked += 1;
                }
            } else {
                let has_keep = non_ref.iter().any(|&idx| rank_of(&items[idx].path) == keep_rank);
                if has_keep {
                    for &idx in &non_ref {
                        if rank_of(&items[idx].path) > keep_rank {
                            checked[idx] = true;
                            group_checked += 1;
                        }
                    }
                } else if has_ref {
                    for &idx in &non_ref {
                        checked[idx] = true;
                        group_checked += 1;
                    }
                } else {
                    let all_prefer_select = non_ref.iter().all(|&idx| rank_of(&items[idx].path) == select_rank);
                    let skip_first = rule.keep_at_least_one || !all_prefer_select;
                    let start = usize::from(skip_first);
                    for &idx in &non_ref[start..] {
                        checked[idx] = true;
                        group_checked += 1;
                    }
                }
            }

            if group_checked > 0 {
                selected_count += group_checked;
                affected_groups += 1;
            }

            i = group_end;
            continue;
        }
        i += 1;
    }

    SmartSelectPlan {
        checked,
        selected_count,
        affected_groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> SmartItem {
        SmartItem {
            is_header: true,
            is_reference: false,
            name: "Group".to_string(),
            path: String::new(),
            mod_secs: 0,
            size_bytes: 0,
            width: 0,
            height: 0,
        }
    }

    fn item(path: &str, name: &str, size: u64, mod_secs: u64, w: u64, h: u64) -> SmartItem {
        SmartItem {
            is_header: false,
            is_reference: false,
            name: name.to_string(),
            path: path.to_string(),
            mod_secs,
            size_bytes: size,
            width: w,
            height: h,
        }
    }

    fn ref_item(path: &str, name: &str, size: u64, mod_secs: u64, w: u64, h: u64) -> SmartItem {
        SmartItem {
            is_reference: true,
            ..item(path, name, size, mod_secs, w, h)
        }
    }

    fn modes(pairs: &[(&str, FolderMode)]) -> HashMap<String, FolderMode> {
        pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
    }

    #[test]
    fn stem_length_handles_utf8_extensions_and_dotfiles() {
        assert_eq!(file_stem_len("photo.jpg"), 5);
        assert_eq!(file_stem_len("a.jpeg"), 1);
        assert_eq!(file_stem_len("ab.jpg"), 2);
        assert_eq!(file_stem_len("照片.jpg"), 2);
        assert_eq!(file_stem_len("a.b.c.png"), 5);
        assert_eq!(file_stem_len("noext"), 5);
        assert_eq!(file_stem_len(".hidden"), 7);
    }

    #[test]
    fn extract_folders_counts_distinct_groups_and_sorts_desc() {
        let items = vec![
            header(),
            item("/s/DCIM/Camera", "1.jpg", 10, 10, 100, 100),
            item("/s/DCIM/Camera", "2.jpg", 10, 10, 100, 100),
            item("/s/WeiXin", "3.jpg", 10, 10, 100, 100),
            header(),
            item("/s/WeiXin", "4.jpg", 10, 10, 100, 100),
            item("/s/QQ", "5.jpg", 10, 10, 100, 100),
            header(),
            ref_item("/s/Ref", "r.jpg", 10, 10, 100, 100),
            item("/s/WeiXin", "6.jpg", 10, 10, 100, 100),
        ];

        let stats = extract_folders(&items);
        assert_eq!(stats.len(), 3);
        assert_eq!(stats[0].path, "/s/WeiXin");
        assert_eq!(stats[0].display_name, "WeiXin");
        assert_eq!(stats[0].short_parent, "s");
        assert_eq!(stats[0].group_count, 3);
        assert_eq!(stats[0].item_count, 3);
        assert_eq!(stats[1].path, "/s/DCIM/Camera");
        assert_eq!(stats[1].display_name, "Camera");
        assert_eq!(stats[1].short_parent, "s/DCIM");
        assert_eq!(stats[1].group_count, 1);
        assert_eq!(stats[1].item_count, 2);
        assert_eq!(stats[2].path, "/s/QQ");
    }

    #[test]
    fn all_same_folder_falls_through_to_tiebreakers() {
        let items = vec![
            header(),
            item("/A", "copy_long.jpg", 200, 100, 1000, 1000),
            item("/A", "best.jpg", 200, 100, 2000, 2000),
            item("/A", "short.jpg", 200, 100, 2000, 2000),
        ];
        let rule = SmartSelectRule {
            folder_modes: modes(&[("/A", FolderMode::Neutral)]),
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::ResolutionHighestKeep, Tiebreaker::NameShortestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        let plan = evaluate_smart_select(&items, &rule);
        // idx 1 (1000x1000) checked; idx 2 ("best", len 4) kept; idx 3 ("short", len 5) checked
        assert_eq!(plan.checked, vec![false, true, false, true]);
        assert_eq!(plan.selected_count, 2);
        assert_eq!(plan.affected_groups, 1);
    }

    #[test]
    fn all_same_folder_prefer_keep_respects_no_dedup_switch() {
        let items = vec![
            header(),
            item("/A", "1.jpg", 100, 10, 1000, 1000),
            item("/A", "2.jpg", 200, 20, 2000, 2000),
            item("/A", "3.jpg", 300, 30, 3000, 3000),
        ];
        let strict = SmartSelectRule {
            folder_modes: modes(&[("/A", FolderMode::PreferKeep)]),
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::SizeLargestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        assert_eq!(evaluate_smart_select(&items, &strict).checked, vec![false, true, true, false]);

        let no_dedup = SmartSelectRule {
            keep_folder_no_dedup: true,
            ..strict.clone()
        };
        let plan = evaluate_smart_select(&items, &no_dedup);
        assert_eq!(plan.checked, vec![false, false, false, false]);
        assert_eq!(plan.selected_count, 0);
        assert_eq!(plan.affected_groups, 0);
    }

    #[test]
    fn all_prefer_select_keeps_one_when_guard_enabled() {
        let items = vec![
            header(),
            item("/A", "1.jpg", 100, 10, 100, 100),
            item("/B", "2.jpg", 500, 20, 100, 100),
            item("/A", "3.jpg", 300, 30, 100, 100),
        ];
        let guarded = SmartSelectRule {
            folder_modes: modes(&[("/A", FolderMode::PreferSelect), ("/B", FolderMode::PreferSelect)]),
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::SizeLargestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        // idx 2 (size 500) is kept despite all folders marked PreferSelect
        assert_eq!(evaluate_smart_select(&items, &guarded).checked, vec![false, true, false, true]);

        let unguarded = SmartSelectRule {
            keep_at_least_one: false,
            ..guarded
        };
        assert_eq!(evaluate_smart_select(&items, &unguarded).checked, vec![false, true, true, true]);
    }

    #[test]
    fn mixed_a2_b1_a_select_b_keep_or_neutral() {
        let items = vec![
            header(),
            item("/A", "a1.jpg", 9999, 999, 4000, 4000),
            item("/A", "a2.jpg", 8888, 888, 3000, 3000),
            item("/B", "b1.jpg", 100, 10, 500, 500),
        ];
        for b_mode in [FolderMode::PreferKeep, FolderMode::Neutral] {
            for no_dedup in [false, true] {
                let rule = SmartSelectRule {
                    folder_modes: modes(&[("/A", FolderMode::PreferSelect), ("/B", b_mode)]),
                    extension_modes: HashMap::new(),
                    tiebreakers: vec![Tiebreaker::ResolutionHighestKeep, Tiebreaker::SizeLargestKeep],
                    keep_at_least_one: true,
                    keep_folder_no_dedup: no_dedup,
                };
                assert_eq!(evaluate_smart_select(&items, &rule).checked, vec![false, true, true, false]);
            }
        }
    }

    #[test]
    fn mixed_a2_b1_a_keep_b_select_strict_vs_no_dedup() {
        let items = vec![
            header(),
            item("/A", "older.jpg", 100, 100, 1000, 1000),
            item("/A", "newer.jpg", 100, 500, 1000, 1000),
            item("/B", "b1.jpg", 9999, 9999, 5000, 5000),
        ];
        let strict = SmartSelectRule {
            folder_modes: modes(&[("/A", FolderMode::PreferKeep), ("/B", FolderMode::PreferSelect)]),
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::DateNewestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        // B1 checked; between A1 (100) and A2 (500), A2 kept, A1 checked
        assert_eq!(evaluate_smart_select(&items, &strict).checked, vec![false, true, false, true]);

        let no_dedup = SmartSelectRule {
            keep_folder_no_dedup: true,
            ..strict.clone()
        };
        // B1 checked; both A1 and A2 kept
        assert_eq!(evaluate_smart_select(&items, &no_dedup).checked, vec![false, false, false, true]);
    }

    #[test]
    fn mixed_many_to_many_a2_b2() {
        let items = vec![
            header(),
            item("/A", "a1.jpg", 500, 1, 1000, 1000),
            item("/A", "a2.jpg", 600, 2, 2000, 2000),
            item("/B", "b1.jpg", 300, 3, 1000, 1000),
            item("/B", "b2.jpg", 100, 4, 1000, 1000),
        ];
        let strict = SmartSelectRule {
            folder_modes: modes(&[("/A", FolderMode::PreferSelect), ("/B", FolderMode::PreferKeep)]),
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::SizeLargestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        assert_eq!(evaluate_smart_select(&items, &strict).checked, vec![false, true, true, false, true]);

        let no_dedup = SmartSelectRule {
            keep_folder_no_dedup: true,
            ..strict.clone()
        };
        assert_eq!(evaluate_smart_select(&items, &no_dedup).checked, vec![false, true, true, false, false]);
    }

    #[test]
    fn reference_item_never_checked_and_satisfies_keep_guard() {
        let items = vec![
            header(),
            ref_item("/Ref", "r.jpg", 10, 1, 100, 100),
            item("/A", "a1.jpg", 999, 999, 999, 999),
            item("/A", "a2.jpg", 888, 888, 888, 888),
        ];
        let strict = SmartSelectRule {
            folder_modes: modes(&[("/A", FolderMode::PreferKeep)]),
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::SizeLargestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        // Ref already satisfies keep-1 guard so both A items are checked in strict mode
        assert_eq!(evaluate_smart_select(&items, &strict).checked, vec![false, false, true, true]);

        let no_dedup = SmartSelectRule {
            keep_folder_no_dedup: true,
            ..strict.clone()
        };
        // In no_dedup mode, PreferKeep items stay unchecked even when a reference item exists
        assert_eq!(evaluate_smart_select(&items, &no_dedup).checked, vec![false, false, false, false]);

        let neutral_no_dedup = SmartSelectRule {
            folder_modes: modes(&[("/A", FolderMode::Neutral)]),
            keep_folder_no_dedup: true,
            ..strict
        };
        assert_eq!(evaluate_smart_select(&items, &neutral_no_dedup).checked, vec![false, false, true, true]);
    }

    #[test]
    fn tiebreaker_date_size_name_and_path_fallback() {
        let items = vec![
            header(),
            item("/z", "same.jpg", 500, 100, 1000, 1000),
            item("/a", "same.jpg", 500, 100, 1000, 1000),
        ];
        let rule = SmartSelectRule {
            folder_modes: HashMap::new(),
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::SizeLargestKeep, Tiebreaker::DateOldestKeep, Tiebreaker::NameShortestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        // Equal on all tiebreakers -> /a/same.jpg < /z/same.jpg -> keep /a, check /z
        assert_eq!(evaluate_smart_select(&items, &rule).checked, vec![false, true, false]);

        let oldest = SmartSelectRule {
            tiebreakers: vec![Tiebreaker::DateOldestKeep],
            ..rule.clone()
        };
        let items2 = vec![
            header(),
            item("/a", "new.jpg", 500, 200, 1000, 1000),
            item("/a", "old.jpg", 500, 100, 1000, 1000),
        ];
        assert_eq!(evaluate_smart_select(&items2, &oldest).checked, vec![false, true, false]);

        let longest = SmartSelectRule {
            tiebreakers: vec![Tiebreaker::NameLongestKeep],
            ..rule.clone()
        };
        let items3 = vec![
            header(),
            item("/a", "ab.jpg", 500, 100, 1000, 1000),
            item("/a", "abcdef.jpg", 500, 100, 1000, 1000),
        ];
        assert_eq!(evaluate_smart_select(&items3, &longest).checked, vec![false, true, false]);

        let smallest = SmartSelectRule {
            tiebreakers: vec![Tiebreaker::SizeSmallestKeep],
            ..rule.clone()
        };
        let items4 = vec![
            header(),
            item("/a", "big.jpg", 900, 100, 1000, 1000),
            item("/a", "sml.jpg", 100, 100, 1000, 1000),
        ];
        assert_eq!(evaluate_smart_select(&items4, &smallest).checked, vec![false, true, false]);

        let lowest_res = SmartSelectRule {
            tiebreakers: vec![Tiebreaker::ResolutionLowestKeep],
            ..rule
        };
        let items5 = vec![
            header(),
            item("/a", "hi.jpg", 500, 100, 2000, 2000),
            item("/a", "lo.jpg", 500, 100, 500, 500),
        ];
        assert_eq!(evaluate_smart_select(&items5, &lowest_res).checked, vec![false, true, false]);
    }

    #[test]
    fn ext_normalization_handles_case_dotfiles_and_no_ext() {
        assert_eq!(file_ext_normalized("photo.JPG"), "jpg");
        assert_eq!(file_ext_normalized("photo.jpg"), "jpg");
        assert_eq!(file_ext_normalized("a.b.Png"), "png");
        assert_eq!(file_ext_normalized("clip.WeBp"), "webp");
        assert_eq!(file_ext_normalized("noext"), "");
        assert_eq!(file_ext_normalized(".hidden"), "");
        assert_eq!(file_ext_normalized("trailing."), "");
    }

    #[test]
    fn extract_extensions_merges_case_skips_refs_and_sorts_desc() {
        let items = vec![
            header(),
            item("/A", "1.JPG", 10, 10, 100, 100),
            item("/A", "2.jpg", 10, 10, 100, 100),
            item("/A", "3.png", 10, 10, 100, 100),
            header(),
            item("/B", "4.jpg", 10, 10, 100, 100),
            item("/B", "5.WEBP", 10, 10, 100, 100),
            item("/B", "6_noext", 10, 10, 100, 100),
            header(),
            ref_item("/Ref", "r.gif", 10, 10, 100, 100),
            item("/A", "7.PNG", 10, 10, 100, 100),
            item("/A", "8.jpg", 10, 10, 100, 100),
        ];

        let stats = extract_extensions(&items);
        assert_eq!(stats.len(), 4);
        assert_eq!(stats[0], ExtensionStat { ext: "jpg".to_string(), group_count: 3, item_count: 4 });
        assert_eq!(stats[1], ExtensionStat { ext: "png".to_string(), group_count: 2, item_count: 2 });
        assert_eq!(stats[2], ExtensionStat { ext: "".to_string(), group_count: 1, item_count: 1 });
        assert_eq!(stats[3], ExtensionStat { ext: "webp".to_string(), group_count: 1, item_count: 1 });
    }

    #[test]
    fn extension_preference_as_primary_keeps_png_picks_jpg_case_insensitive() {
        let items = vec![
            header(),
            item("/A", "small_a.JPG", 100, 10, 1000, 1000),
            item("/A", "keep_b.png", 50, 5, 500, 500),
            item("/A", "mid_c.webp", 200, 20, 2000, 2000),
        ];
        let rule = SmartSelectRule {
            folder_modes: HashMap::new(),
            extension_modes: modes(&[("png", FolderMode::PreferKeep), ("jpg", FolderMode::PreferSelect)]),
            tiebreakers: vec![Tiebreaker::ExtensionPreference, Tiebreaker::ResolutionHighestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        // Rank order: png (0) < webp (1, Neutral) < jpg (2)
        assert_eq!(evaluate_smart_select(&items, &rule).checked, vec![false, true, false, true]);
    }

    #[test]
    fn extension_preference_as_secondary_breaks_resolution_ties() {
        let items = vec![
            header(),
            item("/A", "hi_res.jpg", 500, 10, 4000, 4000),
            item("/A", "same_a.jpg", 500, 10, 2000, 2000),
            item("/A", "same_b.PNG", 500, 10, 2000, 2000),
            header(),
            item("/A", "tie_a.jpg", 500, 10, 2000, 2000),
            item("/A", "tie_b.png", 500, 10, 2000, 2000),
        ];
        let rule = SmartSelectRule {
            folder_modes: HashMap::new(),
            extension_modes: modes(&[("png", FolderMode::PreferKeep), ("jpg", FolderMode::PreferSelect)]),
            tiebreakers: vec![Tiebreaker::ResolutionHighestKeep, Tiebreaker::ExtensionPreference],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        // Group 1: highest res is hi_res.jpg (kept despite jpg PreferSelect).
        // Group 2: same res -> png kept, jpg checked.
        assert_eq!(evaluate_smart_select(&items, &rule).checked, vec![false, false, true, true, false, true, false]);
    }

    #[test]
    fn extension_preference_handles_no_ext_and_same_ext_fallthrough() {
        let items = vec![
            header(),
            item("/A", "rawfile", 100, 10, 100, 100),
            item("/A", "photo.jpg", 999, 99, 999, 999),
            header(),
            item("/A", "small.png", 100, 10, 100, 100),
            item("/A", "large.PNG", 500, 10, 100, 100),
            item("/A", "other.jpg", 999, 10, 100, 100),
        ];
        let rule = SmartSelectRule {
            folder_modes: HashMap::new(),
            extension_modes: modes(&[("", FolderMode::PreferKeep), ("png", FolderMode::PreferKeep), ("jpg", FolderMode::PreferSelect)]),
            tiebreakers: vec![Tiebreaker::ExtensionPreference, Tiebreaker::SizeLargestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        // Group 1: "" (PreferKeep) beats .jpg (PreferSelect)
        // Group 2: small.png & large.PNG tie on extension -> SizeLargestKeep keeps large.PNG
        assert_eq!(evaluate_smart_select(&items, &rule).checked, vec![false, false, true, false, true, false, true]);
    }

    #[test]
    fn extension_preference_respects_folder_priority_guard_and_reference() {
        let items = vec![
            header(),
            item("/KeepDir", "pick.jpg", 100, 10, 100, 100),
            item("/KeepDir", "keep.png", 100, 10, 100, 100),
            item("/PickDir", "keep2.png", 999, 99, 999, 999),
            header(),
            item("/PickDir", "a.jpg", 100, 10, 100, 100),
            item("/PickDir", "b.jpg", 500, 10, 100, 100),
            header(),
            ref_item("/Ref", "r.png", 10, 1, 100, 100),
            item("/KeepDir", "k1.jpg", 100, 10, 100, 100),
            item("/KeepDir", "k2.png", 100, 10, 100, 100),
        ];
        let strict = SmartSelectRule {
            folder_modes: modes(&[("/KeepDir", FolderMode::PreferKeep), ("/PickDir", FolderMode::PreferSelect)]),
            extension_modes: modes(&[("png", FolderMode::PreferKeep), ("jpg", FolderMode::PreferSelect)]),
            tiebreakers: vec![Tiebreaker::ExtensionPreference, Tiebreaker::SizeLargestKeep],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        // Group 1: /KeepDir wins over /PickDir; within /KeepDir, keep.png beats pick.jpg
        // Group 2: all PreferSelect + keep_at_least_one=true -> keeps b.jpg (larger)
        // Group 3: ref item satisfies keep-1 guard -> both non-ref items in strict mode checked
        assert_eq!(evaluate_smart_select(&items, &strict).checked, vec![false, true, false, true, false, true, false, false, false, true, true]);

        let no_dedup = SmartSelectRule {
            keep_folder_no_dedup: true,
            ..strict
        };
        // Group 1: both /KeepDir items kept, /PickDir checked
        // Group 2: all PreferSelect + keep_at_least_one=true -> keeps b.jpg
        // Group 3: PreferKeep items stay unchecked in no_dedup mode
        assert_eq!(evaluate_smart_select(&items, &no_dedup).checked, vec![false, false, false, true, false, true, false, false, false, false, false]);
    }

    #[test]
    fn extension_preference_config_roundtrip_and_options() {
        assert_eq!(Tiebreaker::ExtensionPreference.config_name(), "extension_preference");
        assert_eq!(Tiebreaker::from_config_name("extension_preference"), Some(Tiebreaker::ExtensionPreference));
        assert_eq!(Tiebreaker::from_config_name("legacy_unknown_option"), None);
        assert!(!Tiebreaker::ExtensionPreference.is_resolution());
        assert!(Tiebreaker::options_for(true).contains(&Tiebreaker::ExtensionPreference));
        assert!(Tiebreaker::options_for(false).contains(&Tiebreaker::ExtensionPreference));
    }

    #[test]
    fn name_shortest_keeps_shorter_checks_longer_and_longest_reverses() {
        let cases = [
            ("a.jpg", "very_long_name.jpg"),
            ("very_long_name.jpg", "a.jpg"),
            ("图.png", "这是一张很长的文件名.png"),
        ];
        for (first, second) in cases {
            let items = vec![
                header(),
                item("/same", first, 500, 100, 1000, 1000),
                item("/same", second, 500, 100, 1000, 1000),
            ];
            let first_is_shorter = file_stem_len(first) < file_stem_len(second);

            let shortest_rule = SmartSelectRule {
                folder_modes: HashMap::new(),
                extension_modes: HashMap::new(),
                tiebreakers: vec![Tiebreaker::NameShortestKeep],
                keep_at_least_one: true,
                keep_folder_no_dedup: false,
            };
            // Keep shorter (checked=false), select longer (checked=true)
            let expected_shortest = vec![false, !first_is_shorter, first_is_shorter];
            assert_eq!(
                evaluate_smart_select(&items, &shortest_rule).checked,
                expected_shortest,
                "NameShortestKeep failed for ({first}, {second})"
            );

            let longest_rule = SmartSelectRule {
                tiebreakers: vec![Tiebreaker::NameLongestKeep],
                ..shortest_rule
            };
            // Keep longer (checked=false), select shorter (checked=true)
            let expected_longest = vec![false, first_is_shorter, !first_is_shorter];
            assert_eq!(
                evaluate_smart_select(&items, &longest_rule).checked,
                expected_longest,
                "NameLongestKeep failed for ({first}, {second})"
            );
        }
    }

    #[test]
    fn all_tiebreakers_keep_expected_item_and_check_other_in_both_orders() {
        let ext_modes = modes(&[("png", FolderMode::PreferKeep), ("jpg", FolderMode::PreferSelect)]);
        let scenarios: Vec<(Tiebreaker, SmartItem, SmartItem)> = vec![
            (
                Tiebreaker::ResolutionHighestKeep,
                item("/same", "m.jpg", 500, 100, 4000, 3000),
                item("/same", "n.jpg", 500, 100, 1000, 1000),
            ),
            (
                Tiebreaker::ResolutionLowestKeep,
                item("/same", "m.jpg", 500, 100, 800, 600),
                item("/same", "n.jpg", 500, 100, 4000, 3000),
            ),
            (
                Tiebreaker::SizeLargestKeep,
                item("/same", "m.jpg", 9999, 100, 1000, 1000),
                item("/same", "n.jpg", 100, 100, 1000, 1000),
            ),
            (
                Tiebreaker::SizeSmallestKeep,
                item("/same", "m.jpg", 100, 100, 1000, 1000),
                item("/same", "n.jpg", 9999, 100, 1000, 1000),
            ),
            (
                Tiebreaker::DateNewestKeep,
                item("/same", "m.jpg", 500, 2000, 1000, 1000),
                item("/same", "n.jpg", 500, 100, 1000, 1000),
            ),
            (
                Tiebreaker::DateOldestKeep,
                item("/same", "m.jpg", 500, 100, 1000, 1000),
                item("/same", "n.jpg", 500, 2000, 1000, 1000),
            ),
            (
                Tiebreaker::NameShortestKeep,
                item("/same", "a.jpg", 500, 100, 1000, 1000),
                item("/same", "very_long_name.jpg", 500, 100, 1000, 1000),
            ),
            (
                Tiebreaker::NameLongestKeep,
                item("/same", "very_long_name.jpg", 500, 100, 1000, 1000),
                item("/same", "a.jpg", 500, 100, 1000, 1000),
            ),
            (
                Tiebreaker::ExtensionPreference,
                item("/same", "keep.png", 500, 100, 1000, 1000),
                item("/same", "pick.jpg", 500, 100, 1000, 1000),
            ),
        ];

        for (tb, expected_keep, expected_check) in scenarios {
            let rule = SmartSelectRule {
                folder_modes: HashMap::new(),
                extension_modes: ext_modes.clone(),
                tiebreakers: vec![tb],
                keep_at_least_one: true,
                keep_folder_no_dedup: false,
            };
            let forward = vec![header(), expected_keep.clone(), expected_check.clone()];
            assert_eq!(evaluate_smart_select(&forward, &rule).checked, vec![false, false, true], "forward failed for {tb:?}");

            let reversed = vec![header(), expected_check, expected_keep];
            assert_eq!(evaluate_smart_select(&reversed, &rule).checked, vec![false, true, false], "reversed failed for {tb:?}");
        }
    }

    #[test]
    fn tiebreaker_index_mapping_roundtrips_for_both_resolution_modes() {
        for has_resolution in [true, false] {
            let opts = Tiebreaker::options_for(has_resolution);
            let expected_len = if has_resolution { 9 } else { 7 };
            assert_eq!(opts.len(), expected_len);

            // Secondary index 0 always means None.
            let (p0, s0) = Tiebreaker::resolve_indices(has_resolution, 0, 0);
            assert_eq!(p0, opts[0]);
            assert_eq!(s0, None);

            // Every valid primary (0-based) and secondary (1-based) maps 1:1.
            for (idx, &tb) in opts.iter().enumerate() {
                let (p_idx, s_idx) = Tiebreaker::indices_from_config(has_resolution, tb.config_name(), tb.config_name());
                assert_eq!(p_idx, idx as i32, "primary idx mismatch for {tb:?} (has_res={has_resolution})");
                assert_eq!(s_idx, (idx + 1) as i32, "secondary idx mismatch for {tb:?} (has_res={has_resolution})");

                let (resolved_p, resolved_s) = Tiebreaker::resolve_indices(has_resolution, p_idx, s_idx);
                assert_eq!(resolved_p, tb, "resolved primary mismatch for {tb:?} (has_res={has_resolution})");
                assert_eq!(resolved_s, Some(tb), "resolved secondary mismatch for {tb:?} (has_res={has_resolution})");
                assert_eq!(Tiebreaker::from_config_name(tb.config_name()), Some(tb));
            }

            // Explicit None config and out-of-range / negative indices.
            assert_eq!(Tiebreaker::indices_from_config(has_resolution, "unknown", "none"), (0, 0));
            assert_eq!(Tiebreaker::resolve_indices(has_resolution, -1, -5), (Tiebreaker::default_primary(has_resolution), None));
            assert_eq!(Tiebreaker::resolve_indices(has_resolution, 99, 99), (Tiebreaker::default_primary(has_resolution), None));
        }

        // Switching from resolution primary/secondary to non-resolution tool must not shift non-resolution options.
        assert_eq!(Tiebreaker::indices_from_config(false, "resolution_highest", "name_shortest"), (0, 5));
        assert_eq!(Tiebreaker::resolve_indices(false, 0, 5), (Tiebreaker::SizeLargestKeep, Some(Tiebreaker::NameShortestKeep)));
        assert_eq!(Tiebreaker::indices_from_config(false, "resolution_lowest", "name_longest"), (0, 6));
        assert_eq!(Tiebreaker::resolve_indices(false, 0, 6), (Tiebreaker::SizeLargestKeep, Some(Tiebreaker::NameLongestKeep)));
        assert_eq!(Tiebreaker::indices_from_config(true, "name_shortest", "name_longest"), (6, 8));
        assert_eq!(Tiebreaker::resolve_indices(true, 6, 8), (Tiebreaker::NameShortestKeep, Some(Tiebreaker::NameLongestKeep)));
        assert_eq!(Tiebreaker::indices_from_config(false, "extension_preference", "resolution_highest"), (6, 0));
        assert_eq!(Tiebreaker::resolve_indices(false, 6, 0), (Tiebreaker::ExtensionPreference, None));
    }

    #[test]
    fn equal_stem_lengths_fall_through_to_secondary_and_path() {
        let items = vec![
            header(),
            item("/same", "photo.jpg", 500, 100, 1000, 1000),
            item("/same", "photo.jpeg", 500, 100, 1000, 1000),
        ];
        // Both stems are "photo" (len 5), so NameShortestKeep ties and falls through to ExtensionPreference.
        let with_ext = SmartSelectRule {
            folder_modes: HashMap::new(),
            extension_modes: modes(&[("jpg", FolderMode::PreferKeep), ("jpeg", FolderMode::PreferSelect)]),
            tiebreakers: vec![Tiebreaker::NameShortestKeep, Tiebreaker::ExtensionPreference],
            keep_at_least_one: true,
            keep_folder_no_dedup: false,
        };
        assert_eq!(evaluate_smart_select(&items, &with_ext).checked, vec![false, false, true]);

        // Without secondary tiebreaker, path order decides ("/same/photo.jpeg" < "/same/photo.jpg").
        let path_fallback = SmartSelectRule {
            extension_modes: HashMap::new(),
            tiebreakers: vec![Tiebreaker::NameShortestKeep],
            ..with_ext
        };
        assert_eq!(evaluate_smart_select(&items, &path_fallback).checked, vec![false, true, false]);
    }
}
