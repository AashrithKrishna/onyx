//! State that belongs to this Mac only, ported from NookTabsCore's `DeviceState.swift`.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::model::{Date, Item, Parent};
use crate::swift_codable::{
    flat_map, flat_map_opt, uuid_set, uuid_set_opt, uuid_upper, uuid_upper_opt,
};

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
}
