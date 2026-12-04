//! State that belongs to this Mac only, ported from NookTabsCore's `DeviceState.swift`.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::model::{Date, Item, Parent, Scope};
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
}

impl DeviceState {
    pub const CLOSED_LIMIT: usize = 50;

    pub fn push_closed(&mut self, entry: ClosedEntry) {
        self.closed.push(entry);
        if self.closed.len() > Self::CLOSED_LIMIT {
            self.closed.drain(..self.closed.len() - Self::CLOSED_LIMIT);
        }
    }

    /// Drops references to items and spaces that no longer exist.
    pub fn prune(&mut self, tree: &TabTree) {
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
}
