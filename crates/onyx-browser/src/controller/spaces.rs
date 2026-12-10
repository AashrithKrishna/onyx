//! Space and profile intents. Each is one undo step.

use std::collections::HashSet;

use onyx_core::changes::Change;
use onyx_core::model::TreeError;
use onyx_core::swift_codable::{Date, now};
use onyx_core::tree::{TabTree, is_agent_icon};
use uuid::Uuid;

use super::Controller;

/// Identifiers in `existing` that no space record, live or tombstoned, names via `store_of`.
pub fn stores_to_remove(tree: &TabTree, existing: &[Uuid]) -> Vec<Uuid> {
    let used: HashSet<Uuid> = tree
        .spaces
        .iter()
        .filter_map(|s| tree.store_of(s.id))
        .collect();
    existing
        .iter()
        .copied()
        .filter(|id| !used.contains(id))
        .collect()
}

impl Controller {
    /// Every tab under `space` with the store its pages use.
    fn tabs_of_space(&self, space: Uuid) -> Vec<Uuid> {
        self.tree
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none() && !i.is_folder())
            .filter(|i| self.tree.space_id_of(i.id) == Some(space))
            .map(|i| i.id)
            .collect()
    }

    /// Runs an edit that may change the stores of `tabs`; reports and records the moves.
    pub(super) fn edit_moving_stores(
        &mut self,
        tabs: impl Fn(&Controller) -> Vec<Uuid>,
        store_of_tab: impl Fn(&Controller, Uuid) -> Option<Uuid>,
        f: impl FnOnce(&mut TabTree, Date) -> Result<Change, TreeError>,
    ) -> Result<(), TreeError> {
        let before_tabs = tabs(self);
        let from: Vec<Option<Uuid>> = before_tabs.iter().map(|&t| store_of_tab(self, t)).collect();
        let mut step = self.snapshot();
        step.change = f(&mut self.tree, now())?;
        let mut forward = Vec::new();
        for (&tab, from) in before_tabs.iter().zip(from) {
            if let (Some(from), Some(to)) = (from, store_of_tab(self, tab))
                && from != to
            {
                forward.push((tab, from, to));
            }
        }
        step.stores = forward.iter().map(|&(i, f, t)| (i, t, f)).collect();
        self.commit(step);
        self.emit_store_changes(&forward);
        Ok(())
    }

    pub(super) fn store_of_item(&self, item: Uuid) -> Option<Uuid> {
        self.tree
            .space_id_of(item)
            .and_then(|s| self.tree.store_of(s))
    }

    /// Adds a space after the current one and switches to it. It joins the current space's
    /// profile unless `separate_logins`.
    pub fn new_space(
        &mut self,
        name: &str,
        icon: &str,
        accent_hex: &str,
        separate_logins: bool,
    ) -> Result<Uuid, TreeError> {
        let id = Uuid::new_v4();
        let current = self.current_space();
        self.edit(|tree, now| {
            let mut change = tree.create_space(id, name, icon, accent_hex, Some(current), now)?;
            if !separate_logins && let Some(store) = tree.store_of(current) {
                change.merge(tree.set_profile(id, Some(store), None, now)?);
            }
            Ok(change)
        })?;
        self.switch_space(id)?;
        Ok(id)
    }

    pub fn update_space(
        &mut self,
        space: Uuid,
        name: Option<&str>,
        icon: Option<&str>,
        accent_hex: Option<&str>,
    ) -> Result<(), TreeError> {
        self.edit(|tree, now| tree.update_space(space, name, icon, accent_hex, now))
    }

    pub fn move_space(&mut self, space: Uuid, after: Option<Uuid>) -> Result<(), TreeError> {
        self.edit(|tree, now| tree.move_space(space, after, now))
    }

    /// Deletes a space. With shared favourites, the favourites move to the next home first when
    /// this space is the home. Switches to the next space.
    pub fn delete_space(&mut self, space: Uuid) -> Result<(), TreeError> {
        let order: Vec<Uuid> = self.tree.ordered_spaces().iter().map(|s| s.id).collect();
        let index = order
            .iter()
            .position(|&s| s == space)
            .ok_or(TreeError::MissingSpace)?;
        let next = order
            .get(index + 1)
            .or_else(|| index.checked_sub(1).and_then(|i| order.get(i)))
            .copied();
        let shared = self.prefs.favorites_shared;
        self.edit(|tree, now| {
            let mut change = Change::default();
            if shared && tree.favorites_home(space, true) == Some(space) {
                let new_home = tree
                    .ordered_spaces()
                    .into_iter()
                    .find(|s| s.id != space && !is_agent_icon(&s.icon))
                    .map(|s| s.id)
                    .ok_or(TreeError::LastSpace)?;
                change.merge(tree.rehome_favorites(space, new_home, now));
            }
            match tree.delete_space(space, now) {
                Ok((c, _)) => change.merge(c),
                Err(e) => {
                    tree.apply(change);
                    return Err(e);
                }
            }
            Ok(change)
        })?;
        if let Some(next) = next.filter(|&n| n != space) {
            self.switch_space(next)?;
        }
        Ok(())
    }

    /// Moves a space into the profile whose store is `store`, or a new profile named `name`.
    pub fn set_profile(
        &mut self,
        space: Uuid,
        store: Option<Uuid>,
        name: Option<&str>,
    ) -> Result<(), TreeError> {
        self.edit_moving_stores(
            |c| c.tabs_of_space(space),
            |c, _| c.tree.store_of(space),
            |tree, now| tree.set_profile(space, store, name, now),
        )
    }

    /// "Keep this space awake" on or off.
    pub fn set_space_keep_awake(&mut self, space: Uuid, keep: bool) -> Result<(), TreeError> {
        self.edit(|tree, now| tree.set_space_keep_awake(space, keep, now))
    }

    pub fn update_profile(
        &mut self,
        store: Uuid,
        name: Option<&str>,
        icon: Option<&str>,
    ) -> Result<(), TreeError> {
        self.edit(|tree, now| tree.update_profile(store, name, icon, now))
    }

    /// Deletes the profile whose store is `store`: each of its spaces joins the profile whose
    /// store is `into`, and their tabs move to that store (`StoreChanged`). One undo step. The
    /// deleted profile's website data store is left alone; removing it is a separate, explicit
    /// user action in the app.
    pub fn delete_profile(&mut self, store: Uuid, into: Uuid) -> Result<(), TreeError> {
        let profiles = self.tree.profiles();
        let spaces = profiles
            .iter()
            .find(|p| p.id == store)
            .map(|p| p.space_ids.clone())
            .ok_or(TreeError::MissingSpace)?;
        if store == into || !profiles.iter().any(|p| p.id == into) {
            return Err(TreeError::MissingSpace);
        }
        self.edit_moving_stores(
            |c| spaces.iter().flat_map(|&s| c.tabs_of_space(s)).collect(),
            |c, tab| c.store_of_item(tab),
            |tree, now| {
                let mut change = Change::default();
                for &space in &spaces {
                    change.merge(tree.set_profile(space, Some(into), None, now)?);
                }
                Ok(change)
            },
        )
    }

    /// Moves an item and its subtree to another space. Tabs whose profile changes are reported
    /// with `StoreChanged`, so the app rebuilds their pages in the new store.
    pub fn move_to_space(&mut self, item: Uuid, space: Uuid) -> Result<(), TreeError> {
        let (shared, max) = (self.prefs.favorites_shared, self.prefs.favorites_max);
        let current = self.device.open_pages.get(&item).map(|p| p.url.clone());
        self.edit_moving_stores(
            |c| {
                c.tree
                    .subtree(item)
                    .into_iter()
                    .filter(|&i| c.tree.item(i).is_some_and(|i| !i.is_folder()))
                    .collect()
            },
            |c, tab| c.store_of_item(tab),
            |tree, now| tree.move_to_space(item, space, shared, max, current, now),
        )
    }

    pub fn next_space(&mut self, forward: bool) -> Result<(), TreeError> {
        let order: Vec<Uuid> = self.tree.ordered_spaces().iter().map(|s| s.id).collect();
        let Some(i) = order.iter().position(|&s| s == self.current_space()) else {
            return Ok(());
        };
        let n = order.len();
        let to = if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        };
        self.switch_space(order[to])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::Event;
    use onyx_core::model::SidebarSection;
    use std::cell::RefCell;
    use std::rc::Rc;
    use url::Url;

    fn controller() -> (tempfile::TempDir, Controller) {
        let dir = tempfile::tempdir().unwrap();
        let store = onyx_store::tabs::TabStore::open(dir.path().to_path_buf());
        (dir, Controller::new(store, now()))
    }

    fn url(n: usize) -> Url {
        Url::parse(&format!("https://example.com/{n}")).unwrap()
    }

    fn events(c: &mut Controller) -> Rc<RefCell<Vec<Event>>> {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&seen);
        c.subscribe(Box::new(move |e| sink.borrow_mut().push(e.clone())));
        seen
    }

    #[test]
    fn new_space_joins_current_profile() {
        let (_d, mut c) = controller();
        let first = c.current_space();
        let id = c.new_space("Work", "briefcase", "#112233", false).unwrap();
        assert_eq!(c.current_space(), id);
        assert_eq!(c.tree().store_of(id), c.tree().store_of(first));
        assert_eq!(c.tree().profiles().len(), 1);
    }

    #[test]
    fn new_space_with_separate_logins_gets_own_store() {
        let (_d, mut c) = controller();
        let first = c.current_space();
        let id = c.new_space("Work", "briefcase", "#112233", true).unwrap();
        assert_ne!(c.tree().store_of(id), c.tree().store_of(first));
        assert_eq!(c.tree().profiles().len(), 2);
    }

    #[test]
    fn new_space_is_one_undo_step() {
        let (_d, mut c) = controller();
        let first = c.current_space();
        let id = c.new_space("Work", "briefcase", "#112233", false).unwrap();
        c.undo().unwrap();
        assert!(c.tree().space(id).is_none());
        assert_eq!(c.current_space(), first);
        c.redo().unwrap();
        assert!(c.tree().space(id).is_some());
    }

    fn two_profiles(c: &mut Controller) -> (Uuid, Uuid) {
        let a = c.current_space();
        let b = c.new_space("B", "bolt", "#112233", true).unwrap();
        c.switch_space(a).unwrap();
        (a, b)
    }

    #[test]
    fn move_across_profiles_reports_store_change() {
        let (_d, mut c) = controller();
        let (a, b) = two_profiles(&mut c);
        let (store_a, store_b) = (c.tree().store_of(a).unwrap(), c.tree().store_of(b).unwrap());
        c.new_tab(url(1), "Parent", SidebarSection::Tabs).unwrap();
        let parent = c.selected().unwrap();
        let child = Uuid::new_v4();
        c.edit(|t, now| {
            t.create_tab(
                child,
                url(2),
                "Child",
                Parent::Folder { item_id: parent },
                None,
                now,
            )
        })
        .unwrap();
        let seen = events(&mut c);
        c.move_to_space(parent, b).unwrap();
        let changes = |seen: &Rc<RefCell<Vec<Event>>>| -> Vec<(Uuid, Uuid)> {
            seen.borrow_mut()
                .drain(..)
                .filter_map(|e| match e {
                    Event::StoreChanged { from, to, .. } => Some((from, to)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(changes(&seen), vec![(store_a, store_b); 2]);
        c.undo().unwrap();
        assert_eq!(changes(&seen), vec![(store_b, store_a); 2]);
        c.redo().unwrap();
        assert_eq!(changes(&seen), vec![(store_a, store_b); 2]);
    }

    #[test]
    fn drag_into_another_profiles_space_reports_store_change() {
        // A sidebar drop (move_item) after a drag switched spaces must rebuild the page in the
        // new profile's store, like move_to_space.
        let (_d, mut c) = controller();
        let (a, b) = two_profiles(&mut c);
        let (store_a, store_b) = (c.tree().store_of(a).unwrap(), c.tree().store_of(b).unwrap());
        c.new_tab(url(1), "Tab", SidebarSection::Tabs).unwrap();
        let tab = c.selected().unwrap();
        let seen = events(&mut c);
        c.move_item(tab, Parent::Tabs { space_id: b }, None)
            .unwrap();
        let changes: Vec<(Uuid, Uuid)> = seen
            .borrow()
            .iter()
            .filter_map(|e| match e {
                Event::StoreChanged { from, to, .. } => Some((*from, *to)),
                _ => None,
            })
            .collect();
        assert_eq!(changes, vec![(store_a, store_b)]);
    }

    #[test]
    fn delete_profile_moves_its_spaces_and_is_one_undo_step() {
        let (_d, mut c) = controller();
        let (a, b) = two_profiles(&mut c);
        let (store_a, store_b) = (c.tree().store_of(a).unwrap(), c.tree().store_of(b).unwrap());
        c.switch_space(b).unwrap();
        c.new_tab(url(1), "Tab", SidebarSection::Tabs).unwrap();
        let seen = events(&mut c);
        assert!(c.delete_profile(store_b, store_b).is_err());
        assert!(c.delete_profile(store_b, Uuid::new_v4()).is_err());
        c.delete_profile(store_b, store_a).unwrap();
        assert_eq!(c.tree().store_of(b), Some(store_a));
        assert_eq!(c.tree().profiles().len(), 1);
        let moved = seen
            .borrow()
            .iter()
            .filter(|e| matches!(e, Event::StoreChanged { from, to, .. } if (*from, *to) == (store_b, store_a)))
            .count();
        assert_eq!(moved, 1);
        c.undo().unwrap();
        assert_eq!(c.tree().store_of(b), Some(store_b));
        assert_eq!(c.tree().profiles().len(), 2);
    }

    #[test]
    fn same_profile_move_emits_nothing() {
        let (_d, mut c) = controller();
        let a = c.current_space();
        let b = c.new_space("B", "bolt", "#112233", false).unwrap();
        c.switch_space(a).unwrap();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let tab = c.selected().unwrap();
        let seen = events(&mut c);
        c.move_to_space(tab, b).unwrap();
        assert!(
            !seen
                .borrow()
                .iter()
                .any(|e| matches!(e, Event::StoreChanged { .. }))
        );
    }

    #[test]
    fn delete_home_space_keeps_shared_favorites() {
        let (_d, mut c) = controller();
        let home = c.current_space();
        let other = c.new_space("B", "bolt", "#112233", false).unwrap();
        let mut prefs = c.prefs().clone();
        prefs.favorites_shared = true;
        c.set_prefs(prefs);
        c.switch_space(home).unwrap();
        let fav = Uuid::new_v4();
        c.edit(|t, now| t.add_favorite(fav, url(9), "Fav", home, None, 12, now))
            .unwrap();
        c.delete_space(home).unwrap();
        assert_eq!(c.current_space(), other);
        let item = c.tree().item(fav).expect("favourite survives");
        assert_eq!(item.parent, Parent::Favorites { space_id: other });
        c.undo().unwrap();
        assert!(c.tree().space(home).is_some());
    }

    #[test]
    fn stores_to_remove_keeps_tombstoned_and_shared() {
        let (_d, mut c) = controller();
        let a = c.current_space();
        let b = c.new_space("B", "bolt", "#112233", true).unwrap();
        let cc = c.new_space("C", "bolt", "#112233", true).unwrap();
        let (sa, sb, sc) = {
            let t = c.tree();
            (
                t.store_of(a).unwrap(),
                t.store_of(b).unwrap(),
                t.store_of(cc).unwrap(),
            )
        };
        c.delete_space(cc).unwrap();
        assert!(c.tree().space(cc).is_none());
        let d = Uuid::new_v4();
        assert_eq!(stores_to_remove(c.tree(), &[sa, sb, sc, d]), vec![d]);
    }

    #[test]
    fn next_space_wraps() {
        let (_d, mut c) = controller();
        let a = c.current_space();
        let b = c.new_space("B", "bolt", "#112233", false).unwrap();
        c.next_space(true).unwrap();
        assert_eq!(c.current_space(), a);
        c.next_space(false).unwrap();
        assert_eq!(c.current_space(), b);
    }

    use onyx_core::model::Parent;
}
