//! The tab model, ported from NookTabsCore's `Model.swift`. The wire format matches Nook's
//! format v2 so one decoder reads both Onyx's files and a copy of Nook's.

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::order_key::OrderKey;
pub use crate::swift_codable::Date;
use crate::swift_codable::{uuid_upper, uuid_upper_opt};

/// Nook's file format (`TabStore.formatVersion`).
pub const FORMAT_VERSION: u32 = 2;
/// Onyx's own schema on top of format 2. A missing `schemaVersion` means Nook v2.
/// 2 added `SpaceRecord.profileIcon`; 3 stores `SpaceRecord.theme` in Zen's model (Nook's shape is
/// converted on load).
pub const SCHEMA_VERSION: u32 = 3;

/// A space: one login context, one favourites grid, one pinned section and one tabs section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceRecord {
    #[serde(with = "uuid_upper")]
    pub id: Uuid,
    pub name: String,
    pub icon: String,
    pub accent_hex: String,
    pub order: OrderKey,
    pub modified_at: Date,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<Date>,
    /// The website data store this space uses when it shares another space's logins.
    #[serde(
        rename = "dataStoreID",
        default,
        with = "uuid_upper_opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub data_store_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
    /// The profile's icon string (same shape as `icon`); the first set one among a profile's
    /// spaces wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_icon: Option<String>,
    /// Zen-model theme. Nook's shape is converted on load; anything unreadable is `None`.
    #[serde(
        default,
        deserialize_with = "crate::theme::nook::deserialize_theme",
        skip_serializing_if = "Option::is_none"
    )]
    pub theme: Option<crate::theme::SpaceTheme>,
    /// "Keep this space awake": the memory coordinator never sleeps or freezes its tabs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_awake: bool,
}

/// Where an item sits. Sections (favourites, pinned, tabs) are parent values with no record.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Parent {
    Favorites {
        #[serde(rename = "spaceID", with = "uuid_upper")]
        space_id: Uuid,
    },
    Pinned {
        #[serde(rename = "spaceID", with = "uuid_upper")]
        space_id: Uuid,
    },
    Tabs {
        #[serde(rename = "spaceID", with = "uuid_upper")]
        space_id: Uuid,
    },
    Folder {
        #[serde(rename = "itemID", with = "uuid_upper")]
        item_id: Uuid,
    },
}

impl Parent {
    pub fn is_section(&self) -> bool {
        !matches!(self, Parent::Folder { .. })
    }

    /// The space a section belongs to; `None` for a folder.
    pub fn space_id(&self) -> Option<Uuid> {
        match self {
            Parent::Favorites { space_id }
            | Parent::Pinned { space_id }
            | Parent::Tabs { space_id } => Some(*space_id),
            Parent::Folder { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemKind {
    /// `url` is the home URL in the synced scope and the last committed URL in the device scope.
    #[serde(rename_all = "camelCase")]
    Tab {
        url: Url,
        page_title: String,
    },
    Folder {},
}

/// What fills a live folder (Nook's raw-string `LiveSource`), kept as its raw value.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LiveSource(pub String);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    #[serde(with = "uuid_upper")]
    pub id: Uuid,
    pub parent: Parent,
    pub order: OrderKey,
    pub kind: ItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
    /// An icon the user picked for a tab, pinned tab, favourite or folder: a space icon's wire
    /// value (`""` the dot, a symbol name, an emoji, or `image:<UUID>`). `None` shows the page's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_icon: Option<String>,
    pub modified_at: Date,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<Date>,
    /// Set on a folder whose tabs follow a source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<LiveSource>,
    /// The space a favourite came from while favourites are shared; turning sharing off sends
    /// it back there.
    #[serde(
        rename = "originSpaceID",
        default,
        with = "uuid_upper_opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub origin_space: Option<Uuid>,
}

impl Item {
    pub fn is_folder(&self) -> bool {
        matches!(self.kind, ItemKind::Folder {})
    }

    pub fn url(&self) -> Option<&Url> {
        match &self.kind {
            ItemKind::Tab { url, .. } => Some(url),
            ItemKind::Folder {} => None,
        }
    }

    pub fn page_title(&self) -> Option<&str> {
        match &self.kind {
            ItemKind::Tab { page_title, .. } => Some(page_title),
            ItemKind::Folder {} => None,
        }
    }

    /// Custom title when set, else the page title (tabs) or empty (folders).
    pub fn display_title(&self) -> &str {
        match &self.custom_title {
            Some(t) if !t.is_empty() => t,
            _ => self.page_title().unwrap_or(""),
        }
    }
}

/// Synced items travel with the space's data; device items stay on this Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Synced,
    Device,
}

/// The two sidebar sections of a space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SidebarSection {
    Pinned,
    Tabs,
}

impl SidebarSection {
    pub fn parent(self, space_id: Uuid) -> Parent {
        match self {
            SidebarSection::Pinned => Parent::Pinned { space_id },
            SidebarSection::Tabs => Parent::Tabs { space_id },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub item: Item,
    /// Number of folders and parent tabs the item sits inside.
    pub depth: usize,
    pub section: SidebarSection,
    /// A tab with children, which the sidebar draws with a disclosure chevron.
    pub has_children: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    MissingItem,
    MissingParent,
    MissingSpace,
    Cycle,
    TooDeep,
    FolderInFavorites,
    /// A tab's children are tabs.
    FolderInTab,
    /// Only a tab in the Tabs section holds children.
    ChildOutsideTabs,
    NotATab,
    LastSpace,
    /// The favourites grid already holds its maximum.
    FavoritesFull,
    NotAFolder,
}

impl std::fmt::Display for TreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for TreeError {}

/// `structure.json`: the synced scope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureFile {
    pub format_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    pub spaces: Vec<SpaceRecord>,
    pub items: Vec<Item>,
}
