//! Favourites, Zen's pinned-tab behaviours, folder actions and link-opened tabs. The controller
//! only decides: unloading and reloading the home page are done by the app from the returned
//! `CloseOutcome`s.

use onyx_core::device::ClosedEntry;
use onyx_core::model::{Item, ItemKind, Parent, Scope, SidebarSection, TreeError};
use onyx_core::swift_codable::now;
use onyx_core::tree::TabTree;
use url::Url;
use uuid::Uuid;

use super::{Controller, Event};
use crate::prefs::PinnedClose;

/// What the app does after a close shortcut or middle click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseOutcome {
    Closed,
    /// Unload the item's page (step 3's tab lifecycle).
    Unload(Uuid),
    /// Load the item's home URL again.
    Reset(Uuid),
    Nothing,
}

pub const FAVORITES_FULL: &str = "Favourites are full. Remove one or raise the limit in settings.";

impl PinnedClose {
    fn resets(self) -> bool {
        matches!(
            self,
            PinnedClose::Reset | PinnedClose::ResetSwitch | PinnedClose::ResetUnloadSwitch
        )
    }

    fn switches(self) -> bool {
        !matches!(self, PinnedClose::Close | PinnedClose::Reset)
    }

    fn unloads(self) -> bool {
        matches!(
            self,
            PinnedClose::UnloadSwitch | PinnedClose::ResetUnloadSwitch
        )
    }
}

impl Controller {
    /// A pinned tab or favourite (or a tab inside a pinned folder): a synced tab.
    fn is_pinned_tab(&self, item: Uuid) -> bool {
        self.tree
            .item(item)
            .is_some_and(|i| matches!(i.kind, ItemKind::Tab { .. }))
            && self.tree.scope(item) == Scope::Synced
    }

    /// Cmd-W. Regular tabs close; pinned tabs and favourites follow `prefs.pinned_close`
    /// (Zen's `onCloseTabShortcut`). `unloaded` says the item has no live page.
    pub fn close_with_shortcut(&mut self, item: Uuid, unloaded: bool) -> Vec<CloseOutcome> {
        if !self.is_pinned_tab(item) {
            return self.close_outcome(item);
        }
        let behaviour = self.prefs.pinned_close;
        // Zen's closeIfPending: nothing left to unload, so close it.
        if behaviour == PinnedClose::Close || (unloaded && behaviour.unloads()) {
            return self.close_outcome(item);
        }
        let mut out = Vec::new();
        if behaviour.resets() {
            self.end_page(item);
            out.push(CloseOutcome::Reset(item));
        }
        if behaviour.unloads() {
            out.push(CloseOutcome::Unload(item));
        }
        if out.is_empty() {
            out.push(CloseOutcome::Nothing);
        }
        if behaviour.switches() {
            self.select_other_than(item);
        }
        out
    }

    fn close_outcome(&mut self, item: Uuid) -> Vec<CloseOutcome> {
        match self.close(item) {
            Ok(()) => vec![CloseOutcome::Closed],
            Err(_) => vec![CloseOutcome::Nothing],
        }
    }

    /// Forgets a pinned item's live page (it goes back to the home URL) and files the page
    /// on the closed list so Cmd-Shift-T brings it back.
    fn end_page(&mut self, item: Uuid) {
        let (Some(page), Some(record), Some(section)) = (
            self.device.open_pages.remove(&item),
            self.tree.item(item).cloned(),
            self.tree.section_of(item),
        ) else {
            return;
        };
        self.device.push_closed(ClosedEntry {
            items: vec![record],
            section,
            closed_at: now(),
            ended_page: Some(page),
            guarded: None,
        });
        self.save();
        self.emit(&Event::TreeChanged);
    }

    /// Selects the most recent other tab, or the tab below `item` when
    /// `select_recent_on_close` is off.
    pub fn select_other_than(&mut self, item: Uuid) {
        let space = self.current_space();
        let target = if self.prefs.select_recent_on_close {
            self.last_active_tab_except(space, Some(item))
        } else {
            None
        }
        .or_else(|| self.neighbour_tab(space, item));
        if let Some(target) = target {
            let _ = self.select(target);
        }
    }

    /// The tab row below `item`, else the one above; a favourite (no row) has the first row below.
    fn neighbour_tab(&self, space: Uuid, item: Uuid) -> Option<Uuid> {
        let rows: Vec<Uuid> = self
            .tree
            .visible_rows(space, &self.device.open_folders)
            .into_iter()
            .filter(|r| !r.item.is_folder() && r.item.id != item)
            .map(|r| r.item.id)
            .collect();
        let all = self.tree.visible_rows(space, &self.device.open_folders);
        let pos = all.iter().position(|r| r.item.id == item);
        match pos {
            None => rows.first().copied(),
            Some(p) => {
                let below = all[p + 1..].iter().find(|r| !r.item.is_folder());
                let above = all[..p].iter().rev().find(|r| !r.item.is_folder());
                below.or(above).map(|r| r.item.id)
            }
        }
    }

    /// Middle-click: an unloaded pinned tab closes when `pinned_middle_click_closes_unloaded`,
    /// a loaded one unloads, a regular tab closes.
    pub fn middle_click(&mut self, item: Uuid, unloaded: bool) -> Vec<CloseOutcome> {
        if !self.is_pinned_tab(item) {
            return self.close_outcome(item);
        }
        if unloaded && self.prefs.pinned_middle_click_closes_unloaded {
            return self.close_outcome(item);
        }
        vec![CloseOutcome::Unload(item)]
    }

    pub fn reset_pinned(&mut self, item: Uuid) -> Vec<CloseOutcome> {
        if !self.is_pinned_tab(item) {
            return vec![CloseOutcome::Nothing];
        }
        self.end_page(item);
        vec![CloseOutcome::Reset(item)]
    }

    pub fn set_home_url(&mut self, item: Uuid, url: Url) -> Result<(), TreeError> {
        if !self.is_pinned_tab(item) {
            return Err(TreeError::NotATab);
        }
        self.edit(|tree, now| tree.set_url(item, url, now))
    }

    pub fn replace_home_with_current(&mut self, item: Uuid) -> Result<(), TreeError> {
        let Some(page) = self.device.open_pages.get(&item) else {
            return Ok(());
        };
        self.set_home_url(item, page.url.clone())
    }

    /// A regular tab at the pinned tab's current page; the pinned tab stays as it was.
    pub fn open_pinned_in_new_tab(&mut self, item: Uuid) -> Result<Uuid, TreeError> {
        let target = self.tree.item(item).ok_or(TreeError::MissingItem)?;
        let (url, title) = match self.device.open_pages.get(&item) {
            Some(page) => (page.url.clone(), page.title.clone()),
            None => (
                target.url().ok_or(TreeError::NotATab)?.clone(),
                target.display_title().to_owned(),
            ),
        };
        let id = Uuid::new_v4();
        let parent = SidebarSection::Tabs.parent(self.current_space());
        self.edit(|tree, now| tree.create_tab(id, url, &title, parent, None, now))?;
        self.select(id)?;
        Ok(id)
    }

    /// With `pinned_restore_home_on_launch`, every pinned tab and favourite goes back to its
    /// home URL.
    pub fn restore_pinned_on_launch(&mut self) {
        if self.prefs.pinned_restore_home_on_launch && !self.device.open_pages.is_empty() {
            self.device.open_pages.clear();
            self.save();
            self.emit(&Event::TreeChanged);
        }
    }

    // MARK: - Favourites

    fn favorites_home(&self) -> Result<Uuid, TreeError> {
        self.tree
            .favorites_home(self.current_space(), self.prefs.favorites_shared)
            .ok_or(TreeError::MissingSpace)
    }

    fn notice_if_full(&self, result: Result<(), TreeError>) -> Result<(), TreeError> {
        if result == Err(TreeError::FavoritesFull) {
            self.emit(&Event::Notice(FAVORITES_FULL.to_owned()));
        }
        result
    }

    pub fn add_favorite(&mut self, url: Url, title: &str) -> Result<(), TreeError> {
        let (home, max, id) = (
            self.favorites_home()?,
            self.prefs.favorites_max,
            Uuid::new_v4(),
        );
        let after = self.tree.favorites(home).last().map(|i| i.id);
        let result =
            self.edit(|tree, now| tree.add_favorite(id, url, title, home, after, max, now));
        self.notice_if_full(result)
    }

    pub fn make_favorite(&mut self, item: Uuid) -> Result<(), TreeError> {
        let (home, max) = (self.favorites_home()?, self.prefs.favorites_max);
        let current = self.device.open_pages.get(&item).map(|p| p.url.clone());
        let result = self.edit(|tree, now| tree.make_favorite(item, home, max, current, now));
        self.notice_if_full(result)
    }

    /// Takes an item out of the grid into the Tabs section of the current space.
    pub fn remove_favorite(&mut self, item: Uuid) -> Result<(), TreeError> {
        let parent = SidebarSection::Tabs.parent(self.current_space());
        let current = self.device.open_pages.get(&item).map(|p| p.url.clone());
        self.edit(|tree, now| tree.move_item(item, parent, None, current, now))
    }

    /// One undo step. Turning sharing off sends each favourite back to its origin space.
    pub fn set_favorites_shared(&mut self, shared: bool) -> Result<(), TreeError> {
        if self.prefs.favorites_shared == shared {
            return Ok(());
        }
        self.prefs.favorites_shared = shared;
        self.edit(|tree, now| {
            Ok(if shared {
                tree.share_favorites(now)
            } else {
                tree.unshare_favorites(now)
            })
        })
    }

    /// The first `favorites_max` favourites of the grid in view, and how many more there are.
    pub fn visible_favorites(&self) -> (Vec<&Item>, usize) {
        let Ok(home) = self.favorites_home() else {
            return (Vec::new(), 0);
        };
        let mut all = self.tree.favorites(home);
        let rest = all.len().saturating_sub(self.prefs.favorites_max);
        all.truncate(self.prefs.favorites_max);
        (all, rest)
    }

    // MARK: - Folders

    pub fn create_folder(&mut self, title: &str, parent: Parent) -> Result<Uuid, TreeError> {
        let limit = self.prefs.folder_max_depth.min(TabTree::MAX_FOLDER_DEPTH);
        if self.tree.folder_depth(&parent) + 1 > limit {
            return Err(TreeError::TooDeep);
        }
        let id = Uuid::new_v4();
        self.edit(|tree, now| tree.create_folder(id, title, parent, None, None, now))?;
        Ok(id)
    }

    pub fn unpack_folder(&mut self, folder: Uuid) -> Result<(), TreeError> {
        self.edit(|tree, now| tree.unpack_folder(folder, now).map(|(change, _)| change))
    }

    /// Turns a folder into a space and switches to it.
    pub fn folder_to_space(&mut self, folder: Uuid) -> Result<Uuid, TreeError> {
        let space = Uuid::new_v4();
        self.edit(|tree, now| tree.folder_to_space(folder, space, now))?;
        self.switch_space(space)?;
        Ok(space)
    }

    pub fn search_folder(&self, folder: Uuid, query: &str) -> Vec<Uuid> {
        self.tree.search_folder(folder, query)
    }

    // MARK: - Link-opened tabs

    /// Opens `url` from a page of `opener`: under the opener (a trail) when it sits in Tabs and
    /// `nest_tabs_from_links` is on, inside the opener's folder when `owned_tabs_in_folders` is
    /// on, else at the top of the current space's Tabs. The app selects the new tab.
    pub fn open_from_link(&mut self, opener: Uuid, url: Url) -> Result<Uuid, TreeError> {
        let opener_item = self
            .tree
            .item(opener)
            .ok_or(TreeError::MissingItem)?
            .clone();
        let space = self.current_space();
        let tabs = SidebarSection::Tabs.parent(space);
        let in_folder = match &opener_item.parent {
            Parent::Folder { item_id } if self.tree.item(*item_id).is_some_and(Item::is_folder) => {
                Some(opener_item.parent.clone())
            }
            _ => None,
        };
        let in_tabs = matches!(self.tree.section_of(opener), Some(Parent::Tabs { .. }));
        // (parent, after) in order of preference; the first the tree accepts wins.
        let mut options = Vec::new();
        if let (true, Some(folder)) = (self.prefs.owned_tabs_in_folders, in_folder) {
            options.push((folder, Some(opener)));
        }
        if self.prefs.nest_tabs_from_links && in_tabs {
            let trail = Parent::Folder { item_id: opener };
            let last = self.tree.children(&trail).last().map(|i| i.id);
            options.push((trail, last));
        }
        if in_tabs {
            // Chrome-style: right after the opener and the tabs it already opened.
            let siblings: Vec<Uuid> = self
                .tree
                .children(&opener_item.parent)
                .iter()
                .map(|i| i.id)
                .collect();
            let mut after = opener;
            for id in siblings.iter().skip_while(|&&i| i != opener).skip(1) {
                if self.openers.get(id) != Some(&opener) {
                    break;
                }
                after = *id;
            }
            options.push((opener_item.parent.clone(), Some(after)));
        }
        options.push((tabs, None));
        let title = url.host_str().unwrap_or("New Tab").to_owned();
        let id = Uuid::new_v4();
        let mut last_error = TreeError::MissingParent;
        for (parent, after) in options {
            let url = url.clone();
            match self.edit(|tree, now| tree.create_tab(id, url, &title, parent, after, now)) {
                Ok(()) => {
                    self.openers.insert(id, opener);
                    self.unread.insert(id);
                    return Ok(id);
                }
                Err(e) => last_error = e,
            }
        }
        Err(last_error)
    }

    /// The tab a Back with no history would return to: the one that opened `item`, when the
    /// "close on back" preference is on and that tab is still there.
    pub fn opener_of(&self, item: Uuid) -> Option<Uuid> {
        if !self.prefs.close_on_back_without_history {
            return None;
        }
        self.tree
            .trail_parent(item)
            .or_else(|| self.openers.get(&item).copied())
            .filter(|&o| self.tree.item(o).is_some_and(|i| !i.is_folder()))
    }

    /// Back with nothing to go back to: closes a link-opened tab and selects its opener.
    /// Returns whether it did.
    pub fn back_without_history(&mut self, item: Uuid) -> bool {
        let Some(opener) = self.opener_of(item) else {
            return false;
        };
        if self.close(item).is_err() {
            return false;
        }
        self.openers.remove(&item);
        let _ = self.select(opener);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::Prefs;
    use onyx_store::tabs::TabStore;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn controller() -> (tempfile::TempDir, Controller) {
        let dir = tempfile::tempdir().unwrap();
        let store = TabStore::open(dir.path().to_path_buf());
        (dir, Controller::new(store, now()))
    }

    fn url(n: usize) -> Url {
        Url::parse(&format!("https://example.com/{n}")).unwrap()
    }

    fn with_prefs(c: &mut Controller, f: impl FnOnce(&mut Prefs)) {
        let mut p = c.prefs().clone();
        f(&mut p);
        c.set_prefs(p);
    }

    /// Two regular tabs (the first selected before the pinned one) and a selected, loaded pinned
    /// tab showing a page other than its home. Returns (controller, pinned, recent, below).
    fn pinned_setup(behaviour: PinnedClose) -> (tempfile::TempDir, Controller, Uuid, Uuid, Uuid) {
        let (d, mut c) = controller();
        with_prefs(&mut c, |p| p.pinned_close = behaviour);
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let one = c.selected().unwrap();
        c.new_tab(url(2), "Two", SidebarSection::Tabs).unwrap();
        let two = c.selected().unwrap();
        c.select(one).unwrap();
        c.new_tab(url(3), "Pinned", SidebarSection::Pinned).unwrap();
        let pinned = c.selected().unwrap();
        c.set_page(pinned, url(33), "Elsewhere").unwrap();
        (d, c, pinned, one, two)
    }

    fn check(
        behaviour: PinnedClose,
        outcomes: impl Fn(Uuid) -> Vec<CloseOutcome>,
        selected_recent: bool,
        keeps_page: bool,
    ) {
        let (_d, mut c, pinned, one, _two) = pinned_setup(behaviour);
        let got = c.close_with_shortcut(pinned, false);
        assert_eq!(got, outcomes(pinned), "{behaviour:?}");
        assert!(c.tree().item(pinned).is_some());
        assert_eq!(c.device().open_pages.contains_key(&pinned), keeps_page);
        assert_eq!(c.selected() == Some(one), selected_recent);
        if !selected_recent {
            assert_eq!(c.selected(), Some(pinned));
        }
    }

    #[test]
    fn close_shortcut_close() {
        let (_d, mut c, pinned, one, _) = pinned_setup(PinnedClose::Close);
        assert_eq!(
            c.close_with_shortcut(pinned, false),
            vec![CloseOutcome::Closed]
        );
        assert!(c.tree().item(pinned).is_none());
        assert_eq!(c.selected(), Some(one));
    }

    #[test]
    fn close_shortcut_reset() {
        check(
            PinnedClose::Reset,
            |p| vec![CloseOutcome::Reset(p)],
            false,
            false,
        );
    }

    #[test]
    fn close_shortcut_switch() {
        check(
            PinnedClose::Switch,
            |_| vec![CloseOutcome::Nothing],
            true,
            true,
        );
    }

    #[test]
    fn close_shortcut_reset_switch() {
        check(
            PinnedClose::ResetSwitch,
            |p| vec![CloseOutcome::Reset(p)],
            true,
            false,
        );
    }

    #[test]
    fn close_shortcut_unload_switch() {
        check(
            PinnedClose::UnloadSwitch,
            |p| vec![CloseOutcome::Unload(p)],
            true,
            true,
        );
    }

    #[test]
    fn close_shortcut_reset_unload_switch() {
        check(
            PinnedClose::ResetUnloadSwitch,
            |p| vec![CloseOutcome::Reset(p), CloseOutcome::Unload(p)],
            true,
            false,
        );
    }

    #[test]
    fn switch_takes_the_tab_below_when_recent_is_off() {
        let (_d, mut c, pinned, _one, two) = pinned_setup(PinnedClose::Switch);
        with_prefs(&mut c, |p| p.select_recent_on_close = false);
        c.close_with_shortcut(pinned, false);
        assert_eq!(c.selected(), Some(two));
    }

    #[test]
    fn unload_behaviour_on_unloaded_pinned_closes_it() {
        for b in [PinnedClose::UnloadSwitch, PinnedClose::ResetUnloadSwitch] {
            let (_d, mut c, pinned, ..) = pinned_setup(b);
            assert_eq!(
                c.close_with_shortcut(pinned, true),
                vec![CloseOutcome::Closed]
            );
            assert!(c.tree().item(pinned).is_none());
        }
        // A behaviour without unload keeps the item.
        let (_d, mut c, pinned, ..) = pinned_setup(PinnedClose::ResetSwitch);
        c.close_with_shortcut(pinned, true);
        assert!(c.tree().item(pinned).is_some());
    }

    #[test]
    fn reopen_restores_ended_pinned_page() {
        let (_d, mut c, pinned, one, _) = pinned_setup(PinnedClose::ResetUnloadSwitch);
        c.close_with_shortcut(pinned, false);
        assert_eq!(c.selected(), Some(one));
        c.reopen_last().unwrap();
        assert_eq!(c.device().open_pages[&pinned].url, url(33));
        assert_eq!(c.selected(), Some(pinned));
        assert!(c.device().closed.is_empty());
    }

    #[test]
    fn middle_click_closes_unloaded_pinned_else_unloads() {
        let (_d, mut c, pinned, ..) = pinned_setup(PinnedClose::Close);
        assert_eq!(
            c.middle_click(pinned, false),
            vec![CloseOutcome::Unload(pinned)]
        );
        assert_eq!(c.middle_click(pinned, true), vec![CloseOutcome::Closed]);
        assert!(c.tree().item(pinned).is_none());
    }

    #[test]
    fn replace_home_with_current_updates_synced_url() {
        let (_d, mut c, pinned, ..) = pinned_setup(PinnedClose::Close);
        c.replace_home_with_current(pinned).unwrap();
        assert_eq!(c.tree().item(pinned).unwrap().url(), Some(&url(33)));
        c.undo().unwrap();
        assert_eq!(c.tree().item(pinned).unwrap().url(), Some(&url(3)));
        let id = c.open_pinned_in_new_tab(pinned).unwrap();
        assert_eq!(c.tree().item(id).unwrap().url(), Some(&url(33)));
        assert!(c.tree().item(pinned).is_some());
    }

    #[test]
    fn restore_pinned_on_launch_clears_open_pages() {
        let (_d, mut c, pinned, ..) = pinned_setup(PinnedClose::Close);
        c.restore_pinned_on_launch();
        assert!(c.device().open_pages.contains_key(&pinned), "pref off");
        with_prefs(&mut c, |p| p.pinned_restore_home_on_launch = true);
        c.restore_pinned_on_launch();
        assert!(c.device().open_pages.is_empty());
    }

    #[test]
    fn favourites_full_emits_notice_and_changes_nothing() {
        let (_d, mut c) = controller();
        with_prefs(&mut c, |p| p.favorites_max = 2);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&seen);
        c.subscribe(Box::new(move |e| sink.borrow_mut().push(e.clone())));
        c.add_favorite(url(1), "One").unwrap();
        c.add_favorite(url(2), "Two").unwrap();
        let before = c.tree().clone();
        assert_eq!(
            c.add_favorite(url(3), "Three"),
            Err(TreeError::FavoritesFull)
        );
        assert_eq!(c.tree(), &before);
        assert!(
            seen.borrow()
                .contains(&Event::Notice(FAVORITES_FULL.to_owned()))
        );
        c.new_tab(url(4), "Tab", SidebarSection::Tabs).unwrap();
        let tab = c.selected().unwrap();
        assert_eq!(c.make_favorite(tab), Err(TreeError::FavoritesFull));
    }

    #[test]
    fn visible_favorites_caps_at_max_and_counts_rest() {
        let (_d, mut c) = controller();
        for n in 0..5 {
            c.add_favorite(url(n), "F").unwrap();
        }
        with_prefs(&mut c, |p| p.favorites_max = 3);
        let (shown, rest) = c.visible_favorites();
        assert_eq!((shown.len(), rest), (3, 2));
    }

    #[test]
    fn sharing_toggle_is_one_undo_step() {
        let (_d, mut c) = controller();
        let a = c.current_space();
        c.add_favorite(url(1), "A").unwrap();
        let b = c.new_space("B", "bolt", "#112233", false).unwrap();
        c.add_favorite(url(2), "B").unwrap();
        c.set_favorites_shared(true).unwrap();
        assert_eq!(c.tree().favorites(a).len(), 2);
        assert!(c.tree().favorites(b).is_empty());
        c.undo().unwrap();
        assert_eq!(c.tree().favorites(a).len(), 1);
        assert_eq!(c.tree().favorites(b).len(), 1);
        c.redo().unwrap();
        c.set_favorites_shared(false).unwrap();
        assert_eq!(c.tree().favorites(a).len(), 1);
        assert_eq!(c.tree().favorites(b).len(), 1);
    }

    #[test]
    fn folder_depth_pref_is_enforced() {
        let (_d, mut c) = controller();
        with_prefs(&mut c, |p| p.folder_max_depth = 2);
        let space = c.current_space();
        let f1 = c
            .create_folder("1", Parent::Tabs { space_id: space })
            .unwrap();
        let f2 = c
            .create_folder("2", Parent::Folder { item_id: f1 })
            .unwrap();
        assert_eq!(
            c.create_folder("3", Parent::Folder { item_id: f2 }),
            Err(TreeError::TooDeep)
        );
    }

    #[test]
    fn folder_actions_unpack_and_convert() {
        let (_d, mut c) = controller();
        let space = c.current_space();
        let f = c
            .create_folder("Work", Parent::Tabs { space_id: space })
            .unwrap();
        c.new_tab(url(1), "Docs", SidebarSection::Tabs).unwrap();
        let tab = c.selected().unwrap();
        c.move_item(tab, Parent::Folder { item_id: f }, None)
            .unwrap();
        assert_eq!(c.search_folder(f, "docs"), vec![tab]);
        c.unpack_folder(f).unwrap();
        assert!(c.tree().item(f).is_none());
        assert_eq!(
            c.tree().item(tab).unwrap().parent,
            Parent::Tabs { space_id: space }
        );
        let f2 = c
            .create_folder("Again", Parent::Tabs { space_id: space })
            .unwrap();
        let new = c.folder_to_space(f2).unwrap();
        assert_eq!(c.current_space(), new);
    }

    fn opened(opener: Uuid, c: &mut Controller, n: usize) -> Uuid {
        c.open_from_link(opener, url(n)).unwrap()
    }

    #[test]
    fn background_tab_is_unread_until_selected() {
        let (_d, mut c) = controller();
        c.new_tab(url(1), "Opener", SidebarSection::Tabs).unwrap();
        let opener = c.selected().unwrap();
        let id = opened(opener, &mut c, 2);
        assert!(c.is_unread(id) && !c.is_unread(opener));
        c.select(id).unwrap();
        assert!(!c.is_unread(id));
    }

    #[test]
    fn open_from_link_nests_under_opener() {
        let (_d, mut c) = controller();
        // Nesting is off by default (a proper new tab, as in Chrome); this checks the setting on.
        let mut p = c.prefs().clone();
        p.nest_tabs_from_links = true;
        c.set_prefs(p);
        c.new_tab(url(1), "Opener", SidebarSection::Tabs).unwrap();
        let opener = c.selected().unwrap();
        let id = opened(opener, &mut c, 2);
        assert_eq!(
            c.tree().item(id).unwrap().parent,
            Parent::Folder { item_id: opener }
        );
    }

    #[test]
    fn open_from_link_is_a_tab_beside_the_opener_by_default() {
        let (_d, mut c) = controller();
        c.new_tab(url(1), "Opener", SidebarSection::Tabs).unwrap();
        let opener = c.selected().unwrap();
        let id = opened(opener, &mut c, 2);
        let parent = c.tree().item(id).unwrap().parent.clone();
        assert_eq!(parent, c.tree().item(opener).unwrap().parent);
    }

    #[test]
    fn open_from_link_into_owning_folder() {
        let (_d, mut c) = controller();
        with_prefs(&mut c, |p| p.owned_tabs_in_folders = true);
        let space = c.current_space();
        let f = c
            .create_folder("F", Parent::Tabs { space_id: space })
            .unwrap();
        c.new_tab(url(1), "Opener", SidebarSection::Tabs).unwrap();
        let opener = c.selected().unwrap();
        c.move_item(opener, Parent::Folder { item_id: f }, None)
            .unwrap();
        let id = opened(opener, &mut c, 2);
        assert_eq!(
            c.tree().item(id).unwrap().parent,
            Parent::Folder { item_id: f }
        );
        let kids: Vec<_> = c
            .tree()
            .children(&Parent::Folder { item_id: f })
            .iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(kids, vec![opener, id]);
    }

    #[test]
    fn open_from_link_flat_when_pref_off() {
        let (_d, mut c) = controller();
        with_prefs(&mut c, |p| p.nest_tabs_from_links = false);
        c.new_tab(url(1), "Opener", SidebarSection::Tabs).unwrap();
        let opener = c.selected().unwrap();
        let id = opened(opener, &mut c, 2);
        let space = c.current_space();
        assert_eq!(
            c.tree().item(id).unwrap().parent,
            Parent::Tabs { space_id: space }
        );
    }

    #[test]
    fn open_from_link_goes_after_opener_and_its_earlier_tabs() {
        let (_d, mut c) = controller();
        with_prefs(&mut c, |p| p.nest_tabs_from_links = false);
        c.new_tab(url(1), "Opener", SidebarSection::Tabs).unwrap();
        let opener = c.selected().unwrap();
        c.new_tab(url(9), "Other", SidebarSection::Tabs).unwrap();
        let other = c.selected().unwrap();
        let a = opened(opener, &mut c, 2);
        let b = opened(opener, &mut c, 3);
        let space = c.current_space();
        let order: Vec<_> = c
            .tree()
            .children(&Parent::Tabs { space_id: space })
            .iter()
            .map(|i| i.id)
            .collect();
        let at = |id| order.iter().position(|&i| i == id).unwrap();
        assert_eq!(at(a), at(opener) + 1);
        assert_eq!(at(b), at(a) + 1);
        assert!(at(other) > at(b) || at(other) < at(opener));
    }

    #[test]
    fn closing_last_unpinned_tab_emits_last_tab_closed_when_pref_on() {
        for on in [true, false] {
            let (_d, mut c) = controller();
            with_prefs(&mut c, |p| p.new_tab_when_last_closed = on);
            for id in c.tree().items.iter().map(|i| i.id).collect::<Vec<_>>() {
                c.close(id).unwrap();
            }
            c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
            let seen = Rc::new(RefCell::new(Vec::new()));
            let sink = Rc::clone(&seen);
            c.subscribe(Box::new(move |e| sink.borrow_mut().push(e.clone())));
            let space = c.current_space();
            c.close_selected().unwrap();
            assert_eq!(seen.borrow().contains(&Event::LastTabClosed(space)), on);
        }
    }

    #[test]
    fn back_without_history_closes_link_tab_and_selects_opener() {
        for nest in [true, false] {
            let (_d, mut c) = controller();
            with_prefs(&mut c, |p| p.nest_tabs_from_links = nest);
            c.new_tab(url(1), "Opener", SidebarSection::Tabs).unwrap();
            let opener = c.selected().unwrap();
            let id = opened(opener, &mut c, 2);
            c.select(id).unwrap();
            assert_eq!(c.opener_of(id), Some(opener));
            assert!(c.back_without_history(id));
            assert!(c.tree().item(id).is_none());
            assert_eq!(c.selected(), Some(opener));
        }
    }

    #[test]
    fn back_without_history_ignores_typed_tabs() {
        let (_d, mut c) = controller();
        c.new_tab(url(1), "Typed", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        assert!(!c.back_without_history(id));
        assert!(c.tree().item(id).is_some());
        // And does nothing when the pref is off.
        c.new_tab(url(2), "Opener", SidebarSection::Tabs).unwrap();
        let opener = c.selected().unwrap();
        let child = opened(opener, &mut c, 3);
        with_prefs(&mut c, |p| p.close_on_back_without_history = false);
        assert!(!c.back_without_history(child));
    }
}
