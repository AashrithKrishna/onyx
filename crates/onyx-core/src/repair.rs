//! `TabTree::repair`, ported from NookTabsCore's `TabTree+Repair.swift`.

use std::collections::HashSet;

use uuid::Uuid;

use crate::model::{Date, Parent};
use crate::order_key::OrderKey;
use crate::tree::TabTree;

impl TabTree {
    /// 30 days, in seconds.
    pub const TOMBSTONE_LIFETIME: f64 = 30.0 * 24.0 * 60.0 * 60.0;

    /// Makes a loaded tree satisfy every rule without dropping live records.
    ///
    /// Duplicate ids keep their first record (Nook's dictionary init does the same). Tombstones
    /// older than `TOMBSTONE_LIFETIME` are purged. An item whose parent is gone, or that sits in
    /// a cycle, moves to the root of its original section when that still exists, else the
    /// first space's tabs section. Folders nested deeper than `MAX_FOLDER_DEPTH` are lifted to
    /// the deepest allowed level, and a folder in favourites moves to its space's pinned
    /// section. A child of a tab that cannot hold it is lifted. Returns true when anything
    /// changed.
    pub fn repair(&mut self, now: Date) -> bool {
        let (spaces, items) = (self.spaces.len(), self.items.len());
        let mut seen = HashSet::new();
        self.spaces.retain(|s| seen.insert(s.id));
        seen.clear();
        self.items.retain(|i| seen.insert(i.id));

        let cutoff = now - Self::TOMBSTONE_LIFETIME;
        self.spaces
            .retain(|s| s.deleted_at.is_none_or(|d| d >= cutoff));
        // Item tombstones are purged after the parent pass, which follows them to find the
        // section a live child started in.
        let purge = |tree: &mut TabTree| {
            tree.items
                .retain(|i| i.deleted_at.is_none_or(|d| d >= cutoff));
            spaces != tree.spaces.len() || items != tree.items.len()
        };

        let Some(first) = self.ordered_spaces().first().map(|s| s.id) else {
            return purge(self);
        };
        let fallback = Parent::Tabs { space_id: first };

        // Parents and cycles. Repeat until stable: lifting one item can expose a child's problem.
        let mut changed = false;
        let mut pass = true;
        while pass {
            pass = false;
            for id in self.live_ids() {
                let Some(target) = self.repaired_parent(id, &fallback) else {
                    continue;
                };
                if self.raw_item(id).is_some_and(|i| i.parent != target) {
                    self.lift(id, target, now);
                    pass = true;
                    changed = true;
                }
            }
        }

        changed |= purge(self);

        // Depth. Lift the item to the ancestor that keeps it within the limit.
        for id in self.live_ids() {
            let (Some((folders, section)), Some(item)) = (self.folder_chain(id), self.raw_item(id))
            else {
                continue;
            };
            let allowed = Self::MAX_FOLDER_DEPTH - usize::from(item.is_folder());
            if folders.len() > allowed {
                let parent = if allowed == 0 {
                    section
                } else {
                    Parent::Folder {
                        item_id: folders[folders.len() - allowed],
                    }
                };
                self.lift(id, parent, now);
                changed = true;
            }
        }
        changed
    }

    fn live_ids(&self) -> Vec<Uuid> {
        self.items
            .iter()
            .filter(|i| i.deleted_at.is_none())
            .map(|i| i.id)
            .collect()
    }

    /// Moves `id` to the end of `parent`.
    fn lift(&mut self, id: Uuid, parent: Parent, now: Date) {
        let last = self.children(&parent).last().map(|i| i.order.clone());
        let Some(item) = self.raw_item_mut(id) else {
            return;
        };
        if let Some(order) = OrderKey::between(last.as_ref(), None) {
            item.order = order;
        }
        item.parent = parent;
        item.modified_at = now;
    }

    /// The parent an item should have, or `None` when it has no live position at all.
    fn repaired_parent(&self, id: Uuid, fallback: &Parent) -> Option<Parent> {
        let item = self.raw_item(id)?;
        match &item.parent {
            Parent::Favorites { space_id } => {
                if self.space(*space_id).is_none() {
                    return Some(fallback.clone());
                }
                // Favourites hold tabs only; a folder drops into the same space's pinned section.
                Some(if item.is_folder() {
                    Parent::Pinned {
                        space_id: *space_id,
                    }
                } else {
                    item.parent.clone()
                })
            }
            Parent::Pinned { space_id } | Parent::Tabs { space_id } => {
                Some(if self.space(*space_id).is_none() {
                    fallback.clone()
                } else {
                    item.parent.clone()
                })
            }
            Parent::Folder { item_id } => {
                let Some(host) = self.item(*item_id) else {
                    let section = self
                        .last_known_section(id)
                        .filter(|s| s.space_id().is_some_and(|sid| self.space(sid).is_some()));
                    return Some(section.unwrap_or_else(|| fallback.clone()));
                };
                if self.folder_chain(id).is_none() {
                    return Some(fallback.clone());
                }
                if host.is_folder() || self.accepts(item.is_folder(), *item_id) {
                    return Some(item.parent.clone());
                }
                // A folder under a tab stays beside it; a child of a pinned tab or favourite
                // goes to the root of its space's Tabs section, since trails exist only there.
                let section = self.section_of(*item_id);
                if let Some(Parent::Tabs { .. }) = section {
                    return Some(host.parent.clone());
                }
                Some(
                    section
                        .and_then(|s| s.space_id())
                        .filter(|&sid| self.space(sid).is_some())
                        .map_or_else(|| fallback.clone(), |space_id| Parent::Tabs { space_id }),
                )
            }
        }
    }

    /// Follows the chain through tombstoned records to the section it started in.
    fn last_known_section(&self, id: Uuid) -> Option<Parent> {
        let mut visited = HashSet::from([id]);
        let mut parent = self.raw_item(id)?.parent.clone();
        while let Parent::Folder { item_id } = parent {
            if !visited.insert(item_id) {
                return None;
            }
            parent = self.raw_item(item_id)?.parent.clone();
        }
        Some(parent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Item, ItemKind, StructureFile};
    use crate::test_support::*;

    fn raw(parent: Parent, kind: ItemKind) -> Item {
        Item {
            id: Uuid::new_v4(),
            parent,
            order: OrderKey("V".into()),
            kind,
            custom_title: None,
            custom_icon: None,
            modified_at: FIXED_NOW,
            deleted_at: None,
            live: None,
            origin_space: None,
        }
    }

    fn tab_kind(name: &str) -> ItemKind {
        ItemKind::Tab {
            url: url(name),
            page_title: name.into(),
        }
    }

    #[test]
    fn repairs_orphans_cycles_depth_and_favorite_folders() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let pinned = Parent::Pinned {
            space_id: f.space_a,
        };

        // Orphan in a missing folder whose chain is gone entirely.
        let orphan = raw(
            Parent::Folder {
                item_id: Uuid::new_v4(),
            },
            tab_kind("o"),
        );
        // Item in a tombstoned folder in the pinned section returns to the pinned root.
        let dead_folder = f.folder("dead", &pinned);
        let survivor = f.tab(
            "survivor",
            &Parent::Folder {
                item_id: dead_folder,
            },
        );
        f.tree.raw_item_mut(dead_folder).unwrap().deleted_at = Some(FIXED_NOW);
        // Two folders pointing at each other.
        let (c1, c2) = (Uuid::new_v4(), Uuid::new_v4());
        let mut cycle_a = raw(Parent::Folder { item_id: c2 }, ItemKind::Folder {});
        cycle_a.id = c1;
        let mut cycle_b = raw(Parent::Folder { item_id: c1 }, ItemKind::Folder {});
        cycle_b.id = c2;
        // Item in a deleted space.
        let lost = raw(
            Parent::Tabs {
                space_id: Uuid::new_v4(),
            },
            tab_kind("l"),
        );
        // Folder in favourites.
        let fav_folder = raw(
            Parent::Favorites {
                space_id: f.space_a,
            },
            ItemKind::Folder {},
        );
        // Seven nested folders.
        let mut parent = tabs.clone();
        let mut chain = Vec::new();
        for _ in 0..7 {
            let folder = raw(parent, ItemKind::Folder {});
            chain.push(folder.id);
            parent = Parent::Folder { item_id: folder.id };
            f.tree.items.push(folder);
        }
        let ids = (orphan.id, lost.id, fav_folder.id);
        f.tree
            .items
            .extend([orphan, cycle_a, cycle_b, lost, fav_folder]);

        assert!(f.tree.repair(FIXED_NOW));
        check_invariants(&f.tree);
        assert_eq!(f.tree.item(ids.0).unwrap().parent, tabs);
        assert_eq!(f.tree.item(survivor).unwrap().parent, pinned);
        assert_eq!(f.tree.item(ids.1).unwrap().parent, tabs);
        assert_eq!(f.tree.item(ids.2).unwrap().parent, pinned);
        assert!(f.tree.item(chain[6]).is_some() && f.tree.item(chain[5]).is_some());
        assert!(!f.tree.repair(FIXED_NOW));
    }

    #[test]
    fn purges_old_tombstones() {
        let mut f = Fixture::new();
        let pinned = Parent::Pinned {
            space_id: f.space_a,
        };
        let t = f.tab("t", &pinned);
        f.tree.raw_item_mut(t).unwrap().deleted_at =
            Some(FIXED_NOW - TabTree::TOMBSTONE_LIFETIME - 1.0);
        let recent = f.tab("r", &pinned);
        f.tree.raw_item_mut(recent).unwrap().deleted_at = Some(FIXED_NOW);
        f.tree.repair(FIXED_NOW);
        assert!(f.tree.raw_item(t).is_none());
        assert!(f.tree.raw_item(recent).is_some());
    }

    #[test]
    fn favorite_of_deleted_space_moves_to_first_space() {
        let mut f = Fixture::new();
        let stray = raw(
            Parent::Favorites {
                space_id: Uuid::new_v4(),
            },
            tab_kind("s"),
        );
        let id = stray.id;
        f.tree.items.push(stray);
        f.tree.repair(FIXED_NOW);
        assert_eq!(
            f.tree.item(id).unwrap().parent,
            Parent::Tabs {
                space_id: f.space_a
            }
        );
        check_invariants(&f.tree);
    }

    #[test]
    fn repair_lifts_children_that_cannot_stay() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let pinned = f.tab(
            "pinned",
            &Parent::Pinned {
                space_id: f.space_a,
            },
        );
        let host = f.tab("host", &tabs);
        // Shapes an older or newer build could write.
        let under_pinned = raw(Parent::Folder { item_id: pinned }, tab_kind("a"));
        let folder_under_tab = raw(Parent::Folder { item_id: host }, ItemKind::Folder {});
        let mut fine = raw(Parent::Folder { item_id: host }, tab_kind("b"));
        fine.order = OrderKey::sequence(2)[1].clone();
        let ids = (under_pinned.id, folder_under_tab.id, fine.id);
        f.tree.items.extend([under_pinned, folder_under_tab, fine]);

        assert!(f.tree.repair(FIXED_NOW));
        assert_eq!(f.tree.item(ids.0).unwrap().parent, tabs);
        assert_eq!(f.tree.item(ids.1).unwrap().parent, tabs);
        assert_eq!(
            f.tree.item(ids.2).unwrap().parent,
            Parent::Folder { item_id: host }
        );
        check_invariants(&f.tree);
    }

    /// Review focus 1: orphans move to their space's tabs section, a 7-deep chain ends within
    /// the limit, and old tombstones go.
    #[test]
    fn repair_fixes_orphans_and_depth() {
        let mut f = Fixture::new();
        let tabs_b = Parent::Tabs {
            space_id: f.space_b,
        };
        let gone = f.folder("gone", &tabs_b);
        let orphan = f.tab("orphan", &Parent::Folder { item_id: gone });
        f.tree.raw_item_mut(gone).unwrap().deleted_at = Some(FIXED_NOW);
        // A folder record that vanished entirely leaves no space to go by: the first space.
        let vanished = f.folder("vanished", &tabs_b);
        let stray = f.tab("stray", &Parent::Folder { item_id: vanished });
        f.tree.set_item(vanished, None);

        let mut parent = tabs_b.clone();
        let mut chain = Vec::new();
        for _ in 0..7 {
            let folder = raw(parent, ItemKind::Folder {});
            chain.push(folder.id);
            parent = Parent::Folder { item_id: folder.id };
            f.tree.items.push(folder);
        }
        let leaf = raw(parent, tab_kind("leaf"));
        let leaf_id = leaf.id;
        f.tree.items.push(leaf);

        let old = f.tab(
            "old",
            &Parent::Pinned {
                space_id: f.space_b,
            },
        );
        f.tree.raw_item_mut(old).unwrap().deleted_at =
            Some(FIXED_NOW - TabTree::TOMBSTONE_LIFETIME - 60.0);

        assert!(f.tree.repair(FIXED_NOW));
        check_invariants(&f.tree);
        assert_eq!(f.tree.item(orphan).unwrap().parent, tabs_b);
        let tabs_a = Parent::Tabs {
            space_id: f.space_a,
        };
        assert_eq!(f.tree.item(stray).unwrap().parent, tabs_a);
        for id in chain.iter().copied().chain([leaf_id]) {
            assert!(f.tree.item(id).is_some(), "repair dropped a live record");
            assert!(f.tree.depth_of(id) <= TabTree::MAX_FOLDER_DEPTH);
        }
        assert!(f.tree.raw_item(old).is_none());
        assert!(!f.tree.repair(FIXED_NOW));
    }

    /// The synthetic Nook fixture (with its deleted space) loads and repairs without a panic.
    #[test]
    fn nook_fixture_repairs_cleanly() {
        let json = include_str!("../tests/fixtures/nook-v2-structure.json");
        let file: StructureFile = serde_json::from_str(json).unwrap();
        let mut tree = TabTree {
            spaces: file.spaces,
            items: file.items,
        };
        tree.repair(FIXED_NOW);
        check_invariants(&tree);
        assert!(!tree.repair(FIXED_NOW));
    }

    #[test]
    fn child_of_an_expired_folder_keeps_its_section() {
        let mut f = Fixture::new();
        let pinned_b = Parent::Pinned {
            space_id: f.space_b,
        };
        let fo = f.folder("old", &pinned_b);
        let child = f.tab("child", &Parent::Folder { item_id: fo });
        f.tree.raw_item_mut(fo).unwrap().deleted_at =
            Some(FIXED_NOW - TabTree::TOMBSTONE_LIFETIME - 1.0);
        assert!(f.tree.repair(FIXED_NOW));
        assert!(f.tree.raw_item(fo).is_none());
        assert_eq!(f.tree.item(child).unwrap().parent, pinned_b);
    }

    #[test]
    fn duplicate_ids_keep_the_first_record() {
        let mut f = Fixture::new();
        let t = f.tab(
            "t",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        let mut copy = f.tree.item(t).unwrap().clone();
        copy.custom_title = Some("copy".into());
        f.tree.items.push(copy);
        assert!(f.tree.repair(FIXED_NOW));
        assert_eq!(f.tree.items.iter().filter(|i| i.id == t).count(), 1);
        assert_eq!(f.tree.item(t).unwrap().custom_title, None);
    }
}
