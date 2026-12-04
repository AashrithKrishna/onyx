//! Closed and idle tabs kept for the Library's Archive, ported from NookTabsCore's
//! `Archive.swift`. Field names match Nook's on the wire, so a copy of Nook's entries decodes.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::device::{ClosedEntry, DeviceState};
use crate::model::{Date, Item, Parent};
use crate::swift_codable::{uuid_set_opt, uuid_upper};
use crate::tree::TabTree;

const DAY: f64 = 86_400.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveReason {
    Closed,
    Auto,
}

/// A tab (or folder) subtree taken out of a space's tabs section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    /// The root item's id.
    #[serde(with = "uuid_upper")]
    pub id: Uuid,
    /// The root first, with the values it had when archived.
    pub items: Vec<Item>,
    #[serde(rename = "spaceID", with = "uuid_upper")]
    pub space_id: Uuid,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<Url>,
    /// The host whose favicon the row shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub archived_at: Date,
    pub reason: ArchiveReason,
    /// Items that were guarded when archived; restoring marks them again.
    #[serde(
        default,
        with = "uuid_set_opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub guarded: Option<HashSet<Uuid>>,
}

impl ArchiveEntry {
    /// Only entries closed from a tabs section are archived (pinned and favourites aren't).
    pub fn from_closed(closed: &ClosedEntry, reason: ArchiveReason, now: Date) -> Option<Self> {
        let Parent::Tabs { space_id } = closed.section else {
            return None;
        };
        let root = closed.items.first()?;
        Some(ArchiveEntry {
            id: root.id,
            items: closed.items.clone(),
            space_id,
            title: root.display_title().to_owned(),
            url: root.url().cloned(),
            host: root.url().and_then(|u| u.host_str()).map(str::to_owned),
            archived_at: now,
            reason,
            guarded: closed.guarded.clone(),
        })
    }
}

/// Everything in `archive.json`, newest last.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Archive {
    pub entries: Vec<ArchiveEntry>,
}

impl Archive {
    pub const RETENTION_DAYS: f64 = 30.0;
    pub const MAX_ENTRIES: usize = 1000;

    pub fn add(&mut self, entry: ArchiveEntry) {
        self.entries.retain(|e| e.id != entry.id);
        let now = entry.archived_at;
        self.entries.push(entry);
        self.trim(now);
    }

    /// Adds entries from elsewhere, keeping the list oldest first, then trims.
    pub fn merge(&mut self, added: Vec<ArchiveEntry>, now: Date) {
        self.entries.extend(added);
        self.entries
            .sort_by(|a, b| a.archived_at.total_cmp(&b.archived_at));
        self.trim(now);
    }

    /// Drops entries past the retention window, then the oldest beyond the cap.
    pub fn trim(&mut self, now: Date) {
        let cutoff = now - Self::RETENTION_DAYS * DAY;
        self.entries.retain(|e| e.archived_at >= cutoff);
        let extra = self.entries.len().saturating_sub(Self::MAX_ENTRIES);
        self.entries.drain(..extra);
    }

    /// Removes entries holding any of `ids`. Returns whether anything went.
    pub fn remove_containing(&mut self, ids: &HashSet<Uuid>) -> bool {
        let count = self.entries.len();
        self.entries
            .retain(|e| !e.items.iter().any(|i| ids.contains(&i.id)));
        self.entries.len() != count
    }
}

impl DeviceState {
    pub fn stamp_active(&mut self, id: Uuid, now: Date) {
        self.last_active.get_or_insert_default().insert(id, now);
    }

    /// Top-level tabs in the tabs sections nobody has opened for `older_than` seconds, as trail
    /// roots. A tab with no stamp starts its clock now, so an upgrade never archives anything at
    /// once. A trail with any member in `keeping`, or opened within the interval, stays. Folders
    /// and their contents are left alone.
    pub fn idle_archive_roots(
        &mut self,
        tree: &TabTree,
        older_than: f64,
        keeping: &HashSet<Uuid>,
        now: Date,
    ) -> Vec<Uuid> {
        let mut stamps: HashMap<Uuid, Date> = self.last_active.clone().unwrap_or_default();
        let mut idle = Vec::new();
        for space in tree.ordered_spaces() {
            let section = Parent::Tabs { space_id: space.id };
            for root in tree.children(&section) {
                if root.is_folder() {
                    continue;
                }
                let mut ids = Vec::new();
                let mut stack = vec![root.id];
                while let Some(next) = stack.pop() {
                    ids.push(next);
                    stack.extend(
                        tree.children(&Parent::Folder { item_id: next })
                            .iter()
                            .map(|i| i.id),
                    );
                }
                for id in &ids {
                    stamps.entry(*id).or_insert(now);
                }
                let newest = ids
                    .iter()
                    .filter_map(|id| stamps.get(id).copied())
                    .fold(f64::MIN, f64::max);
                if newest <= now - older_than && !ids.iter().any(|id| keeping.contains(id)) {
                    idle.push(root.id);
                }
            }
        }
        if Some(&stamps) != self.last_active.as_ref() {
            self.last_active = Some(stamps);
        }
        idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FIXED_NOW, Fixture};

    const HOUR: f64 = 3600.0;

    fn tabs(space_id: Uuid) -> Parent {
        Parent::Tabs { space_id }
    }

    fn closed(f: &Fixture, id: Uuid) -> ClosedEntry {
        ClosedEntry {
            items: vec![f.tree.item(id).unwrap().clone()],
            section: tabs(f.space_a),
            closed_at: FIXED_NOW,
            ended_page: None,
            guarded: None,
        }
    }

    #[test]
    fn unstamped_tabs_start_their_clock_now() {
        let mut f = Fixture::new();
        let a = f.tab("a", &tabs(f.space_a));
        let mut device = DeviceState::default();
        let none = HashSet::new();
        assert!(
            device
                .idle_archive_roots(&f.tree, HOUR, &none, FIXED_NOW)
                .is_empty()
        );
        assert_eq!(device.last_active.as_ref().unwrap()[&a], FIXED_NOW);
        assert_eq!(
            device.idle_archive_roots(&f.tree, HOUR, &none, FIXED_NOW + HOUR),
            [a]
        );
    }

    #[test]
    fn protected_folders_pinned_and_fresh_tabs_stay() {
        let mut f = Fixture::new();
        let t = tabs(f.space_a);
        let idle = f.tab("idle", &t);
        let selected = f.tab("selected", &t);
        let fresh = f.tab("fresh", &t);
        let pinned = f.tab(
            "pinned",
            &Parent::Pinned {
                space_id: f.space_a,
            },
        );
        f.folder("f", &t);
        let mut device = DeviceState::default();
        let old = FIXED_NOW - 3.0 * HOUR;
        for id in [idle, selected, pinned] {
            device.stamp_active(id, old);
        }
        device.stamp_active(fresh, FIXED_NOW);
        let keeping = HashSet::from([selected]);
        assert_eq!(
            device.idle_archive_roots(&f.tree, HOUR, &keeping, FIXED_NOW),
            [idle]
        );
    }

    #[test]
    fn a_trail_goes_whole_and_any_active_member_keeps_it() {
        let mut f = Fixture::new();
        let parent = f.tab("p", &tabs(f.space_a));
        let child = f.tab("c", &Parent::Folder { item_id: parent });
        let mut device = DeviceState::default();
        let old = FIXED_NOW - 3.0 * HOUR;
        let none = HashSet::new();
        device.stamp_active(parent, old);
        device.stamp_active(child, FIXED_NOW);
        assert!(
            device
                .idle_archive_roots(&f.tree, HOUR, &none, FIXED_NOW)
                .is_empty()
        );
        device.stamp_active(child, old);
        assert_eq!(
            device.idle_archive_roots(&f.tree, HOUR, &none, FIXED_NOW),
            [parent]
        );
        assert!(
            device
                .idle_archive_roots(&f.tree, HOUR, &HashSet::from([child]), FIXED_NOW)
                .is_empty()
        );
    }

    #[test]
    fn retention_drops_old_and_caps_count() {
        let mut f = Fixture::new();
        let id = f.tab("a", &tabs(f.space_a));
        let c = closed(&f, id);
        let mut archive = Archive::default();
        let mut old =
            ArchiveEntry::from_closed(&c, ArchiveReason::Closed, FIXED_NOW - 31.0 * DAY).unwrap();
        old.id = Uuid::new_v4();
        archive.entries = vec![old];
        archive.add(ArchiveEntry::from_closed(&c, ArchiveReason::Auto, FIXED_NOW).unwrap());
        assert_eq!(
            archive.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [id]
        );
        for _ in 0..Archive::MAX_ENTRIES + 5 {
            let mut e = ArchiveEntry::from_closed(&c, ArchiveReason::Closed, FIXED_NOW).unwrap();
            e.id = Uuid::new_v4();
            archive.add(e);
        }
        assert_eq!(archive.entries.len(), Archive::MAX_ENTRIES);
        assert_ne!(archive.entries[0].id, id);
    }

    #[test]
    fn pinned_close_is_not_archived() {
        let mut f = Fixture::new();
        let pinned = Parent::Pinned {
            space_id: f.space_a,
        };
        let id = f.tab("p", &pinned);
        let mut c = closed(&f, id);
        c.section = pinned;
        assert!(ArchiveEntry::from_closed(&c, ArchiveReason::Closed, FIXED_NOW).is_none());
    }

    #[test]
    fn merge_keeps_oldest_first_and_remove_containing_drops_trails() {
        let mut f = Fixture::new();
        let a = f.tab("a", &tabs(f.space_a));
        let b = f.tab("b", &tabs(f.space_a));
        let mut archive = Archive::default();
        archive.add(
            ArchiveEntry::from_closed(&closed(&f, b), ArchiveReason::Closed, FIXED_NOW).unwrap(),
        );
        let older =
            ArchiveEntry::from_closed(&closed(&f, a), ArchiveReason::Auto, FIXED_NOW - HOUR)
                .unwrap();
        archive.merge(vec![older], FIXED_NOW);
        assert_eq!(
            archive.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [a, b]
        );
        assert!(archive.remove_containing(&HashSet::from([a])));
        assert!(!archive.remove_containing(&HashSet::from([a])));
        assert_eq!(archive.entries.len(), 1);
    }

    #[test]
    fn archive_round_trips_nook_shape() {
        let space = "A0000000-0000-0000-0000-000000000001";
        let item = "B0000000-0000-0000-0000-000000000002";
        let json = format!(
            r#"{{"entries":[{{"id":"{item}","items":[{{"id":"{item}","parent":{{"tabs":{{"spaceID":"{space}"}}}},"order":"a","kind":{{"tab":{{"url":"https://example.test/","pageTitle":"Example"}}}},"modifiedAt":10}}],"spaceID":"{space}","title":"Example","url":"https://example.test/","host":"example.test","archivedAt":20,"reason":"closed"}}]}}"#
        );
        let archive: Archive = serde_json::from_str(&json).unwrap();
        assert_eq!(archive.entries[0].reason, ArchiveReason::Closed);
        assert_eq!(archive.entries[0].host.as_deref(), Some("example.test"));
        let again: Archive =
            serde_json::from_str(&serde_json::to_string(&archive).unwrap()).unwrap();
        assert_eq!(again, archive);
        assert!(serde_json::to_string(&archive).unwrap().contains(space));
    }
}
