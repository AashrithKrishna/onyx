//! State that belongs to this Mac only, ported from NookTabsCore's `DeviceState.swift`.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::model::{Date, Item, Parent, Scope};
use crate::split::{SplitGroup, SplitNode};
use crate::swift_codable::{
    flat_map, flat_map_opt, uuid_set, uuid_set_opt, uuid_upper, uuid_upper_opt,
};
use crate::tree::TabTree;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeviceState {
    #[serde(with = "uuid_set")]
    pub open_folders: HashSet<Uuid>,
    /// Live pages of synced tabs (pinned and favourites), by item id.
    #[serde(with = "flat_map")]
    pub open_pages: HashMap<Uuid, OpenPage>,
    pub windows: Vec<WindowRecord>,
    /// Newest last.
    pub closed: Vec<ClosedEntry>,
    pub first_launch_completed: bool,
    /// Pages removed from a live folder, by folder id.
    #[serde(with = "flat_map_opt", skip_serializing_if = "Option::is_none")]
    pub live_dismissed: Option<HashMap<Uuid, HashSet<Url>>>,
    /// Spaces whose pinned section is folded into the space title.
    #[serde(with = "uuid_set_opt", skip_serializing_if = "Option::is_none")]
    pub collapsed_pinned: Option<HashSet<Uuid>>,
    /// When each tab was last selected or deselected.
    #[serde(with = "flat_map_opt", skip_serializing_if = "Option::is_none")]
    pub last_active: Option<HashMap<Uuid, Date>>,
    /// When each tab was created on this device (Ctrl+Tab "recently opened" order).
    #[serde(with = "flat_map_opt", skip_serializing_if = "Option::is_none")]
    pub opened_at: Option<HashMap<Uuid, Date>>,
    #[serde(with = "uuid_set_opt", skip_serializing_if = "Option::is_none")]
    pub guarded: Option<HashSet<Uuid>>,
    /// Split view groups (step 9), in Zen's session-store shape.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub splits: Option<Vec<SplitGroup>>,
}

impl DeviceState {
    pub const CLOSED_LIMIT: usize = 50;
    /// Most tabs kept for one unsynced window.
    pub const UNSYNCED_TAB_LIMIT: usize = 200;

    pub fn push_closed(&mut self, entry: ClosedEntry) {
        self.closed.push(entry);
        if self.closed.len() > Self::CLOSED_LIMIT {
            self.closed.drain(..self.closed.len() - Self::CLOSED_LIMIT);
        }
    }

    pub fn group_of(&self, tab: Uuid) -> Option<&SplitGroup> {
        self.splits.as_ref()?.iter().find(|g| g.contains(tab))
    }

    /// Turns each of Nook's two-pane `WindowRecord.split` into a vertical group, unless either
    /// tab is already in a group, and clears the record.
    pub fn adopt_nook_split(&mut self) {
        for i in 0..self.windows.len() {
            let Some(rec) = self.windows[i].split.take() else {
                continue;
            };
            let (l, r) = (rec.left_item_id, rec.right_item_id);
            if l == r || self.group_of(l).is_some() || self.group_of(r).is_some() {
                continue;
            }
            let f = if rec.fraction.is_finite() {
                rec.fraction.clamp(0.07, 0.93)
            } else {
                0.5
            };
            let Some(mut group) = SplitGroup::new(&[l, r], crate::split::GridType::Vertical) else {
                continue;
            };
            if let SplitNode::Split { children, .. } = &mut group.layout {
                children[0] = SplitNode::Leaf {
                    tab: l,
                    size: f * 100.0,
                };
                children[1] = SplitNode::Leaf {
                    tab: r,
                    size: (1.0 - f) * 100.0,
                };
            }
            self.splits.get_or_insert_with(Vec::new).push(group);
        }
    }

    /// Drops references to items and spaces that no longer exist.
    pub fn prune(&mut self, tree: &TabTree) {
        self.adopt_nook_split();
        if let Some(groups) = &mut self.splits {
            groups.retain_mut(|g| g.repair(&|id| tree.item(id).is_some()));
            if groups.is_empty() {
                self.splits = None;
            }
        }
        self.open_folders
            .retain(|&id| tree.item(id).is_some_and(Item::is_folder) || tree.has_children(id));
        self.open_pages
            .retain(|&id, _| tree.item(id).is_some() && tree.scope(id) == Scope::Synced);
        if let Some(map) = &mut self.live_dismissed {
            map.retain(|&id, _| tree.item(id).is_some_and(|i| i.live.is_some()));
        }
        if let Some(set) = &mut self.collapsed_pinned {
            set.retain(|&id| tree.space(id).is_some());
        }
        if let Some(map) = &mut self.last_active {
            map.retain(|&id, _| tree.item(id).is_some());
        }
        if let Some(map) = &mut self.opened_at {
            map.retain(|&id, _| tree.item(id).is_some());
        }
        // A closed tab's mark travels with its closed entry (`ClosedEntry::guarded`).
        if let Some(set) = &mut self.guarded {
            set.retain(|&id| tree.item(id).is_some());
            if set.is_empty() {
                self.guarded = None;
            }
        }
        for window in &mut self.windows {
            if window.synced != Some(false) {
                window.unsynced_tabs = None;
            }
            if let Some(tabs) = &mut window.unsynced_tabs {
                tabs.truncate(Self::UNSYNCED_TAB_LIMIT);
            }
            if window.space_id.is_some_and(|s| tree.space(s).is_none()) {
                window.space_id = None;
            }
            window.selected_item_by_space.retain(|&space, &mut item| {
                tree.space(space).is_some() && tree.item(item).is_some()
            });
            if let Some(split) = &window.split
                && (tree.item(split.left_item_id).is_none()
                    || tree.item(split.right_item_id).is_none())
            {
                window.split = None;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OpenPage {
    pub url: Url,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRecord {
    #[serde(with = "uuid_upper")]
    pub id: Uuid,
    #[serde(
        rename = "spaceID",
        default,
        with = "uuid_upper_opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub space_id: Option<Uuid>,
    #[serde(with = "flat_map")]
    pub selected_item_by_space: HashMap<Uuid, Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<SplitRecord>,
    /// `NSStringFromRect` of the window frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    /// `Some(false)` for an unsynced window; `None` (absent in old files) means synced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced: Option<bool>,
    /// An unsynced window's own tabs, saved as address and title only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsynced_tabs: Option<Vec<UnsyncedTab>>,
}

/// A tab of an unsynced window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnsyncedTab {
    pub url: Url,
    pub title: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplitRecord {
    #[serde(rename = "leftItemID", with = "uuid_upper")]
    pub left_item_id: Uuid,
    #[serde(rename = "rightItemID", with = "uuid_upper")]
    pub right_item_id: Uuid,
    pub fraction: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedEntry {
    pub items: Vec<Item>,
    /// The section the root was in when closed.
    pub section: Parent,
    pub closed_at: Date,
    /// Set when only the page of a pinned tab or favourite closed and the item stayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_page: Option<OpenPage>,
    /// Items that were guarded when closed.
    #[serde(
        default,
        with = "uuid_set_opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub guarded: Option<HashSet<Uuid>>,
}

/// `device.json`: the device scope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFile {
    pub format_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    pub items: Vec<Item>,
    pub state: DeviceState,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemKind, Parent};
    use crate::order_key::OrderKey;

    #[test]
    fn push_closed_keeps_the_newest_fifty() {
        let mut state = DeviceState::default();
        let space_id = Uuid::new_v4();
        for i in 0..60 {
            state.push_closed(ClosedEntry {
                items: vec![Item {
                    id: Uuid::new_v4(),
                    parent: Parent::Tabs { space_id },
                    order: OrderKey("V".into()),
                    kind: ItemKind::Folder {},
                    custom_title: None,
                    custom_icon: None,
                    modified_at: 0.0,
                    deleted_at: None,
                    live: None,
                    origin_space: None,
                }],
                section: Parent::Tabs { space_id },
                closed_at: f64::from(i),
                ended_page: None,
                guarded: None,
            });
        }
        assert_eq!(state.closed.len(), DeviceState::CLOSED_LIMIT);
        assert_eq!(state.closed[0].closed_at, 10.0);
    }

    #[test]
    fn prune_keeps_open_trails() {
        use crate::test_support::{FIXED_NOW, Fixture};
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let parent = f.tab("parent", &tabs);
        let leaf = f.tab("leaf", &tabs);
        f.tab("child", &Parent::Folder { item_id: parent });
        let mut device = DeviceState {
            open_folders: HashSet::from([parent, leaf]),
            ..DeviceState::default()
        };
        device.prune(&f.tree);
        assert_eq!(device.open_folders, HashSet::from([parent]));

        // References to a deleted space and closed items go.
        let pinned = f.tab(
            "pinned",
            &Parent::Pinned {
                space_id: f.space_b,
            },
        );
        device.open_pages.insert(
            pinned,
            OpenPage {
                url: crate::test_support::url("p"),
                title: "p".into(),
            },
        );
        device.open_pages.insert(
            leaf,
            OpenPage {
                url: crate::test_support::url("l"),
                title: "l".into(),
            },
        );
        device.collapsed_pinned = Some(HashSet::from([f.space_a, f.space_b]));
        device.guarded = Some(HashSet::from([pinned]));
        device.windows.push(WindowRecord {
            id: Uuid::new_v4(),
            space_id: Some(f.space_b),
            selected_item_by_space: HashMap::from([(f.space_a, leaf), (f.space_b, pinned)]),
            split: Some(SplitRecord {
                left_item_id: leaf,
                right_item_id: pinned,
                fraction: 0.5,
            }),
            frame: None,
            synced: None,
            unsynced_tabs: None,
        });
        f.tree.delete_space(f.space_b, FIXED_NOW).unwrap();
        device.prune(&f.tree);
        assert!(
            device.open_pages.is_empty(),
            "device tabs and closed pins have no open page"
        );
        assert_eq!(device.collapsed_pinned, Some(HashSet::from([f.space_a])));
        assert_eq!(device.guarded, None);
        let w = &device.windows[0];
        assert_eq!(w.space_id, None);
        assert_eq!(w.selected_item_by_space, HashMap::from([(f.space_a, leaf)]));
        assert_eq!(w.split, None);
    }

    #[test]
    fn opened_at_round_trips_and_is_optional() {
        let mut state = DeviceState::default();
        let json = serde_json::to_string(&state).unwrap();
        assert!(!json.contains("openedAt"), "absent when unset");
        let id = Uuid::new_v4();
        state.opened_at = Some(HashMap::from([(id, 5.0)]));
        let back: DeviceState =
            serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back.opened_at, state.opened_at);
        // A file from before this field still loads.
        let old: DeviceState = serde_json::from_str("{}").unwrap();
        assert_eq!(old.opened_at, None);
    }

    fn window_with_split(left: Uuid, right: Uuid, fraction: f64) -> WindowRecord {
        WindowRecord {
            id: Uuid::new_v4(),
            space_id: None,
            selected_item_by_space: HashMap::new(),
            split: Some(SplitRecord {
                left_item_id: left,
                right_item_id: right,
                fraction,
            }),
            frame: None,
            synced: None,
            unsynced_tabs: None,
        }
    }

    fn record() -> WindowRecord {
        let mut w = window_with_split(Uuid::nil(), Uuid::nil(), 0.5);
        w.split = None;
        w
    }

    fn tab(n: usize) -> UnsyncedTab {
        UnsyncedTab {
            url: crate::test_support::url(&format!("t{n}")),
            title: format!("t{n}"),
            selected: n == 0,
        }
    }

    #[test]
    fn nook_split_becomes_vertical_group() {
        use crate::split::{GridType, SplitNode};
        use crate::test_support::Fixture;
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let (a, b) = (f.tab("a", &tabs), f.tab("b", &tabs));
        let mut device = DeviceState::default();
        device.windows.push(window_with_split(a, b, 0.3));
        device.prune(&f.tree);
        assert_eq!(device.windows[0].split, None);
        let g = device.group_of(b).expect("group");
        assert_eq!(g.grid, GridType::Vertical);
        let SplitNode::Split { children, .. } = &g.layout else {
            panic!()
        };
        assert!((children[0].size() - 30.0).abs() < 1e-9);
        assert!((children[1].size() - 70.0).abs() < 1e-9);
        assert_eq!(g.tabs(), vec![a, b]);
    }

    #[test]
    fn nook_split_to_deleted_tab_is_dropped() {
        use crate::test_support::Fixture;
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let a = f.tab("a", &tabs);
        let mut device = DeviceState::default();
        device
            .windows
            .push(window_with_split(a, Uuid::new_v4(), 0.5));
        device.prune(&f.tree);
        assert_eq!(device.windows[0].split, None);
        assert_eq!(device.splits, None);
    }

    #[test]
    fn splits_round_trip_in_zen_shape() {
        use crate::split::{GridType, SplitGroup};
        let ids: Vec<Uuid> = (1..=3).map(Uuid::from_u128).collect();
        let state = DeviceState {
            splits: Some(vec![SplitGroup::new(&ids, GridType::Grid).unwrap()]),
            ..DeviceState::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        for k in [
            "\"splits\"",
            "\"type\":\"splitter\"",
            "\"sizeInParent\"",
            "\"tabId\"",
        ] {
            assert!(json.contains(k), "{k} in {json}");
        }
        let back: DeviceState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
        assert!(
            !serde_json::to_string(&DeviceState::default())
                .unwrap()
                .contains("splits")
        );
    }

    #[test]
    fn prune_removes_dead_panes() {
        use crate::split::{GridType, SplitGroup};
        use crate::test_support::Fixture;
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let (a, b, c) = (f.tab("a", &tabs), f.tab("b", &tabs), f.tab("c", &tabs));
        let gone = Uuid::new_v4();
        let mut device = DeviceState {
            splits: Some(vec![
                SplitGroup::new(&[a, b, gone], GridType::Grid).unwrap(),
                SplitGroup::new(&[c, gone], GridType::Vertical).unwrap(),
            ]),
            ..DeviceState::default()
        };
        device.prune(&f.tree);
        let groups = device.splits.as_ref().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].tabs(), vec![a, b]);
    }

    #[test]
    fn window_record_without_new_fields_loads_as_synced() {
        let json = r#"{"id":"0F0F0F0F-0F0F-0F0F-0F0F-0F0F0F0F0F0F","selectedItemBySpace":[]}"#;
        let w: WindowRecord = serde_json::from_str(json).unwrap();
        assert_eq!((w.synced, w.unsynced_tabs.clone()), (None, None));
        let out = serde_json::to_string(&w).unwrap();
        assert!(!out.contains("synced") && !out.contains("unsyncedTabs"));
    }

    #[test]
    fn unsynced_tabs_round_trip() {
        let mut w = record();
        w.synced = Some(false);
        w.unsynced_tabs = Some(vec![tab(0), tab(1)]);
        let back: WindowRecord = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(back, w);
    }

    #[test]
    fn prune_drops_unsynced_tabs_of_synced_window() {
        let f = crate::test_support::Fixture::new();
        let mut synced = record();
        synced.unsynced_tabs = Some(vec![tab(0)]);
        let mut unsynced = record();
        unsynced.synced = Some(false);
        unsynced.unsynced_tabs = Some(vec![tab(0)]);
        let mut d = DeviceState {
            windows: vec![synced, unsynced],
            ..DeviceState::default()
        };
        d.prune(&f.tree);
        assert_eq!(d.windows[0].unsynced_tabs, None);
        assert_eq!(d.windows[1].unsynced_tabs.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn prune_clamps_unsynced_tabs() {
        let f = crate::test_support::Fixture::new();
        let mut w = record();
        w.synced = Some(false);
        w.unsynced_tabs = Some((0..250).map(tab).collect());
        let mut d = DeviceState {
            windows: vec![w],
            ..DeviceState::default()
        };
        d.prune(&f.tree);
        assert_eq!(
            d.windows[0].unsynced_tabs.as_ref().map(Vec::len),
            Some(DeviceState::UNSYNCED_TAB_LIMIT)
        );
    }
}
