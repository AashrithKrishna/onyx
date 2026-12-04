//! The controller: owns the tree and device state, runs intents, keeps undo and saves.

use std::collections::{HashMap, HashSet};
use std::mem;

use crate::prefs::Prefs;
use onyx_core::changes::Change;
use onyx_core::device::{ClosedEntry, DeviceState, OpenPage, WindowRecord};
use onyx_core::model::{ItemKind, Parent, Scope, SidebarSection, TreeError};
use onyx_core::swift_codable::{Date, now};
use onyx_core::tree::TabTree;
use onyx_store::tabs::TabStore;
use url::Url;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    TreeChanged,
    SelectionChanged(Option<Uuid>),
    SpaceChanged(Uuid),
    SaveFailed(String),
    /// A tab's data store changed (its space moved profile); the app rebuilds its view.
    StoreChanged {
        item: Uuid,
        from: Uuid,
        to: Uuid,
    },
    /// A user-facing message, such as "favourites are full".
    Notice(String),
    /// The space's last unpinned tab closed and `new_tab_when_last_closed` is on.
    LastTabClosed(Uuid),
}

pub mod sections;
pub mod spaces;

pub type Listener = Box<dyn Fn(&Event)>;

/// One undoable edit: the change that reverts the tree, and the closed list from before it.
struct Step {
    change: Change,
    closed: Vec<ClosedEntry>,
    guarded: Option<HashSet<Uuid>>,
    /// (tab, from store, to store) to report when this step is reverted.
    stores: Vec<(Uuid, Uuid, Uuid)>,
}

pub struct Controller {
    /// `None` for a private window: nothing is ever written.
    store: Option<TabStore>,
    prefs: Prefs,
    /// Who opened a link-opened tab; memory only.
    openers: HashMap<Uuid, Uuid>,
    /// The space shown before the current one, for landing back after an undo.
    last_space: Option<Uuid>,
    tree: TabTree,
    device: DeviceState,
    undo: Vec<Step>,
    redo: Vec<Step>,
    listeners: Vec<Listener>,
    reported_error: Option<String>,
}

impl Controller {
    pub const UNDO_LIMIT: usize = 100;

    pub fn new(store: TabStore, now: Date) -> Controller {
        let loaded = store.load(now);
        Self::build(Some(store), loaded.tree, loaded.device)
    }

    /// A private window's controller: one space "Private", no favourites, no store.
    pub fn new_private(now: Date) -> Controller {
        let mut tree = TabTree::default();
        tree.create_space(Uuid::new_v4(), "Private", "eye.slash", "#7C7C7C", None, now)
            .expect("an empty tree takes a space");
        Self::build(None, tree, DeviceState::default())
    }

    pub fn is_private(&self) -> bool {
        self.store.is_none()
    }

    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    pub fn set_prefs(&mut self, prefs: Prefs) {
        self.prefs = prefs;
    }

    fn build(store: Option<TabStore>, tree: TabTree, device: DeviceState) -> Controller {
        let mut c = Controller {
            store,
            prefs: Prefs::default(),
            openers: HashMap::new(),
            last_space: None,
            tree,
            device,
            undo: Vec::new(),
            redo: Vec::new(),
            listeners: Vec::new(),
            reported_error: None,
        };
        c.device.prune(&c.tree);
        if c.device.windows.is_empty() {
            c.device.windows.push(WindowRecord {
                id: Uuid::new_v4(),
                space_id: None,
                selected_item_by_space: Default::default(),
                split: None,
                frame: None,
            });
        }
        if c.window().space_id.is_none() {
            let first = c.tree.ordered_spaces().first().map(|s| s.id);
            c.window_mut().space_id = first;
        }
        c
    }

    pub fn tree(&self) -> &TabTree {
        &self.tree
    }

    pub fn device(&self) -> &DeviceState {
        &self.device
    }

    /// A loaded tree always holds a live space (the store falls back to a fresh one).
    pub fn current_space(&self) -> Uuid {
        self.window().space_id.unwrap_or_default()
    }

    pub fn selected(&self) -> Option<Uuid> {
        self.window()
            .selected_item_by_space
            .get(&self.current_space())
            .copied()
    }

    pub fn subscribe(&mut self, f: Listener) {
        self.listeners.push(f);
    }

    // MARK: - Intents

    pub fn new_tab(
        &mut self,
        url: Url,
        title: &str,
        in_section: SidebarSection,
    ) -> Result<(), TreeError> {
        let id = Uuid::new_v4();
        let parent = in_section.parent(self.current_space());
        self.edit(|tree, now| tree.create_tab(id, url, title, parent, None, now))?;
        self.select(id)
    }

    pub fn select(&mut self, item: Uuid) -> Result<(), TreeError> {
        let space = self.tree.space_id_of(item).ok_or(TreeError::MissingItem)?;
        if self.tree.item(item).is_none_or(|i| i.is_folder()) {
            return Err(TreeError::NotATab);
        }
        if space != self.current_space() {
            self.switch_space(space)?;
        }
        let t = now();
        let previous = self.selected();
        let stamps = self.device.last_active.get_or_insert_default();
        stamps.extend(previous.into_iter().chain([item]).map(|id| (id, t)));
        self.window_mut().selected_item_by_space.insert(space, item);
        self.save();
        if previous != Some(item) {
            self.emit(&Event::SelectionChanged(Some(item)));
        }
        Ok(())
    }

    /// Closes an item with everything under it.
    pub fn close(&mut self, item: Uuid) -> Result<(), TreeError> {
        let before = self.snapshot();
        let tabs_space = match self.tree.section_of(item) {
            Some(Parent::Tabs { space_id }) => Some(space_id),
            _ => None,
        };
        let (change, mut entry) = self.tree.close(item, false, now())?;
        let guarded = self.device.guarded.as_ref().map(|set| {
            entry
                .items
                .iter()
                .map(|i| i.id)
                .filter(|id| set.contains(id))
                .collect::<HashSet<_>>()
        });
        entry.guarded = guarded.filter(|s| !s.is_empty());
        self.device.push_closed(entry);
        self.commit(Step { change, ..before });
        self.check_last_tab(tabs_space);
        Ok(())
    }

    /// Emits `LastTabClosed` when a Tabs-section close emptied the space of unpinned tabs.
    fn check_last_tab(&mut self, closed_in: Option<Uuid>) {
        let Some(space) = closed_in.filter(|_| self.prefs.new_tab_when_last_closed) else {
            return;
        };
        let any_tab = self.tree.items.iter().any(|i| {
            i.deleted_at.is_none()
                && !i.is_folder()
                && self.tree.section_of(i.id) == Some(Parent::Tabs { space_id: space })
        });
        if !any_tab {
            self.emit(&Event::LastTabClosed(space));
        }
    }

    /// Closes the selected tab and returns its id.
    pub fn close_selected(&mut self) -> Option<Uuid> {
        let id = self.selected()?;
        self.close(id).ok().map(|()| id)
    }

    pub fn reopen_last(&mut self) -> Result<(), TreeError> {
        let before = self.snapshot();
        let Some(entry) = self.device.closed.pop() else {
            return Ok(());
        };
        if let (Some(page), Some(root)) = (&entry.ended_page, entry.items.first())
            && self.tree.item(root.id).is_some()
        {
            // Only the page of a pinned tab ended; the item stayed. Bring the page back.
            self.device.open_pages.insert(root.id, page.clone());
            self.save();
            self.emit(&Event::TreeChanged);
            return self.select(root.id);
        }
        let fallback = Parent::Tabs {
            space_id: self.current_space(),
        };
        let change = match self.tree.reopen(&entry, fallback, now()) {
            Ok(change) => change,
            Err(e) => {
                self.device.closed.push(entry);
                return Err(e);
            }
        };
        if let Some(marks) = &entry.guarded {
            self.device
                .guarded
                .get_or_insert_default()
                .extend(marks.iter().copied());
        }
        self.commit(Step { change, ..before });
        match entry.items.first() {
            Some(root) if !root.is_folder() => self.select(root.id),
            _ => Ok(()),
        }
    }

    pub fn undo(&mut self) -> Result<(), TreeError> {
        if let Some(step) = self.undo.pop() {
            let moved = step.stores.clone();
            let back = self.revert(step);
            self.redo.push(back);
            self.after_tree_change();
            self.emit_store_changes(&moved);
        }
        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), TreeError> {
        if let Some(step) = self.redo.pop() {
            let moved = step.stores.clone();
            let back = self.revert(step);
            self.push_undo(back);
            self.after_tree_change();
            self.emit_store_changes(&moved);
        }
        Ok(())
    }

    /// An empty title clears the custom title.
    pub fn rename(&mut self, item: Uuid, title: &str) -> Result<(), TreeError> {
        self.edit(|tree, now| tree.rename(item, Some(title), now))
    }

    pub fn move_item(
        &mut self,
        item: Uuid,
        parent: Parent,
        after: Option<Uuid>,
    ) -> Result<(), TreeError> {
        let current = self.device.open_pages.get(&item).map(|p| p.url.clone());
        self.edit(|tree, now| tree.move_item(item, parent, after, current, now))
    }

    /// Opens or closes a folder (or a tab with children) in the sidebar.
    pub fn toggle_folder(&mut self, item: Uuid) -> Result<(), TreeError> {
        let opens = self
            .tree
            .item(item)
            .is_some_and(|i| i.is_folder() || self.tree.has_children(item));
        if !opens {
            return Err(TreeError::MissingItem);
        }
        if !self.device.open_folders.remove(&item) {
            self.device.open_folders.insert(item);
        }
        self.save();
        self.emit(&Event::TreeChanged);
        Ok(())
    }

    /// Records the page a tab committed. A pinned tab or favourite keeps its home URL and
    /// remembers the live page on this device instead. Navigation is not undoable.
    pub fn set_page(&mut self, item: Uuid, url: Url, title: &str) -> Result<(), TreeError> {
        let target = self.tree.item(item).ok_or(TreeError::MissingItem)?;
        if !matches!(target.kind, ItemKind::Tab { .. }) {
            return Err(TreeError::NotATab);
        }
        if self.tree.scope(item) == Scope::Synced {
            let page = OpenPage {
                url,
                title: title.to_owned(),
            };
            self.device.open_pages.insert(item, page);
        } else {
            let t = now();
            self.tree.set_url(item, url, t)?;
            self.tree.set_page_title(item, title, t)?;
        }
        self.save();
        self.emit(&Event::TreeChanged);
        Ok(())
    }

    pub fn switch_space(&mut self, id: Uuid) -> Result<(), TreeError> {
        self.tree.space(id).ok_or(TreeError::MissingSpace)?;
        if self.window().space_id == Some(id) {
            return Ok(());
        }
        self.last_space = self.window().space_id;
        self.window_mut().space_id = Some(id);
        self.save();
        self.emit(&Event::SpaceChanged(id));
        self.emit(&Event::SelectionChanged(self.selected()));
        Ok(())
    }

    // MARK: - Plumbing

    fn window(&self) -> &WindowRecord {
        &self.device.windows[0]
    }

    fn window_mut(&mut self) -> &mut WindowRecord {
        &mut self.device.windows[0]
    }

    fn snapshot(&self) -> Step {
        Step {
            change: Change::default(),
            closed: self.device.closed.clone(),
            guarded: self.device.guarded.clone(),
            stores: Vec::new(),
        }
    }

    fn emit_store_changes(&self, moved: &[(Uuid, Uuid, Uuid)]) {
        for &(item, from, to) in moved {
            self.emit(&Event::StoreChanged { item, from, to });
        }
    }

    /// Runs a tree edit and records it for undo.
    fn edit(
        &mut self,
        f: impl FnOnce(&mut TabTree, Date) -> Result<Change, TreeError>,
    ) -> Result<(), TreeError> {
        let before = self.snapshot();
        let change = f(&mut self.tree, now())?;
        self.commit(Step { change, ..before });
        Ok(())
    }

    fn commit(&mut self, step: Step) {
        if !step.change.is_empty() {
            self.push_undo(step);
            self.redo.clear();
        }
        self.after_tree_change();
    }

    fn push_undo(&mut self, step: Step) {
        self.undo.push(step);
        if self.undo.len() > Self::UNDO_LIMIT {
            self.undo.remove(0);
        }
    }

    /// Applies a step and returns the one that undoes it.
    fn revert(&mut self, step: Step) -> Step {
        Step {
            change: self.tree.apply(step.change),
            closed: mem::replace(&mut self.device.closed, step.closed),
            guarded: mem::replace(&mut self.device.guarded, step.guarded),
            stores: step.stores.iter().map(|&(i, f, t)| (i, t, f)).collect(),
        }
    }

    /// Prunes device state, replaces a selection that went away, saves and tells listeners.
    fn after_tree_change(&mut self) {
        let space = self.current_space();
        let selected = self.selected();
        self.device.prune(&self.tree);
        if self.tree.space(space).is_none() {
            let back = self.last_space.filter(|&s| self.tree.space(s).is_some());
            let first = self.tree.ordered_spaces().first().map(|s| s.id);
            self.window_mut().space_id = back.or(first);
        }
        let mut selection_changed = false;
        if self.selected().is_none() && selected.is_some() {
            let space = self.current_space();
            if let Some(next) = self.last_active_tab(space) {
                self.window_mut().selected_item_by_space.insert(space, next);
            }
            selection_changed = true;
        }
        self.save();
        self.emit(&Event::TreeChanged);
        if selection_changed {
            self.emit(&Event::SelectionChanged(self.selected()));
        }
    }

    /// The most recently selected live tab in a space.
    fn last_active_tab(&self, space: Uuid) -> Option<Uuid> {
        self.last_active_tab_except(space, None)
    }

    fn last_active_tab_except(&self, space: Uuid, except: Option<Uuid>) -> Option<Uuid> {
        let stamps = self.device.last_active.as_ref()?;
        stamps
            .iter()
            .filter(|&(&id, _)| {
                Some(id) != except
                    && self.tree.item(id).is_some_and(|i| !i.is_folder())
                    && self.tree.space_id_of(id) == Some(space)
            })
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(&id, _)| id)
    }

    fn save(&mut self) {
        if let Some(store) = &self.store {
            store.save(&self.tree, &self.device);
            self.check_save();
        }
    }

    /// The latest write's error, or `None` once a write succeeds.
    pub fn save_error(&self) -> Option<String> {
        self.store.as_ref().and_then(TabStore::last_error)
    }

    /// Writes any pending save now; the app calls this on quit.
    pub fn flush(&self) {
        if let Some(store) = &self.store {
            store.flush();
        }
    }

    /// Emits `SaveFailed` when the store's latest write failed. Saves are written 0.5 s after
    /// the last edit on the store's thread, so the app calls this on a timer as well.
    pub fn check_save(&mut self) {
        let error = self.save_error();
        if error != self.reported_error {
            self.reported_error = error.clone();
            if let Some(e) = error {
                self.emit(&Event::SaveFailed(e));
            }
        }
    }

    fn emit(&self, event: &Event) {
        for f in &self.listeners {
            f(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller() -> (tempfile::TempDir, Controller) {
        let dir = tempfile::tempdir().unwrap();
        let c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        (dir, c)
    }

    fn url(n: usize) -> Url {
        Url::parse(&format!("https://example.com/{n}")).unwrap()
    }

    fn live_items(c: &Controller) -> usize {
        c.tree()
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none())
            .count()
    }

    #[test]
    fn new_tab_then_undo_removes_it() {
        let (_dir, mut c) = controller();
        let before = live_items(&c);
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().expect("new tab is selected");
        assert_eq!(live_items(&c), before + 1);
        c.undo().unwrap();
        assert_eq!(live_items(&c), before);
        assert!(c.tree().item(id).is_none());
        assert_ne!(c.selected(), Some(id));
        c.redo().unwrap();
        assert!(c.tree().item(id).is_some());
    }

    #[test]
    fn close_selected_selects_last_active() {
        let (_dir, mut c) = controller();
        let mut ids = Vec::new();
        for n in 0..3 {
            c.new_tab(url(n), "Tab", SidebarSection::Tabs).unwrap();
            ids.push(c.selected().unwrap());
        }
        let [a, b, tab_c] = ids[..] else {
            unreachable!()
        };
        c.select(a).unwrap();
        c.select(b).unwrap();
        c.select(a).unwrap();
        c.select(tab_c).unwrap();
        assert_eq!(c.close_selected(), Some(tab_c));
        assert_eq!(c.selected(), Some(a));
        assert!(c.tree().item(tab_c).is_none());
    }

    #[test]
    fn closing_the_only_tab_selects_nothing() {
        let (_dir, mut c) = controller();
        let space = c.current_space();
        for id in c.tree().items.iter().map(|i| i.id).collect::<Vec<_>>() {
            c.close(id).unwrap();
        }
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        assert!(c.close_selected().is_some());
        assert_eq!(c.selected(), None);
        assert!(
            c.tree()
                .children(&Parent::Tabs { space_id: space })
                .is_empty()
        );
    }

    #[test]
    fn reopen_last_restores_closed_tab() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        let parent = c.tree().item(id).unwrap().parent.clone();
        c.close(id).unwrap();
        assert!(c.tree().item(id).is_none());
        c.reopen_last().unwrap();
        assert_eq!(c.tree().item(id).unwrap().parent, parent);
        assert_eq!(c.selected(), Some(id));
        assert!(c.device().closed.is_empty());
    }

    #[test]
    fn undo_close_takes_the_entry_off_the_closed_list() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        c.close(id).unwrap();
        c.undo().unwrap();
        assert!(c.tree().item(id).is_some());
        assert!(c.device().closed.is_empty());
        c.redo().unwrap();
        assert_eq!(c.device().closed.len(), 1);
    }

    #[test]
    fn undo_limit_is_100() {
        let (_dir, mut c) = controller();
        let before = live_items(&c);
        for n in 0..105 {
            c.new_tab(url(n), "Tab", SidebarSection::Tabs).unwrap();
        }
        for _ in 0..110 {
            c.undo().unwrap();
        }
        assert_eq!(live_items(&c), before + 5);
    }

    #[test]
    fn events_reach_subscribers() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let (_dir, mut c) = controller();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&seen);
        c.subscribe(Box::new(move |e| sink.borrow_mut().push(e.clone())));
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected();
        let seen = seen.borrow();
        assert!(seen.contains(&Event::TreeChanged));
        assert!(seen.contains(&Event::SelectionChanged(id)));
    }

    #[cfg(unix)]
    #[test]
    fn deferred_save_failure_is_reported() {
        use std::cell::RefCell;
        use std::os::unix::fs::PermissionsExt;
        use std::rc::Rc;
        let (dir, mut c) = controller();
        let failed = Rc::new(RefCell::new(false));
        let sink = Rc::clone(&failed);
        c.subscribe(Box::new(move |e| {
            if matches!(e, Event::SaveFailed(_)) {
                *sink.borrow_mut() = true;
            }
        }));
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        c.flush();
        c.check_save();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        // Root ignores permissions, so only check when the write really failed.
        if c.save_error().is_some() {
            assert!(*failed.borrow());
        }
    }

    #[test]
    fn state_survives_a_relaunch() {
        let dir = tempfile::tempdir().unwrap();
        let id = {
            let mut c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
            c.new_tab(url(7), "Seven", SidebarSection::Pinned).unwrap();
            c.selected().unwrap()
        };
        let c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        assert!(c.tree().item(id).is_some());
        assert_eq!(c.selected(), Some(id));
    }

    fn files_under(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    todo.push(p);
                } else {
                    out.push((p.clone(), std::fs::read(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn private_tabs_never_reach_disk() {
        let (dir, mut normal) = controller();
        let mut private = Controller::new_private(now());
        assert!(private.is_private() && !normal.is_private());
        let secret = Url::parse("https://private-marker.invalid/secret").unwrap();
        private
            .new_tab(secret, "Secret", SidebarSection::Tabs)
            .unwrap();
        let id = private.selected().unwrap();
        let page = Url::parse("https://private-marker.invalid/secret2").unwrap();
        private.set_page(id, page, "private-marker-title").unwrap();
        private.rename(id, "private-marker-name").unwrap();
        private.select(id).unwrap();
        private.close(id).unwrap();
        private.reopen_last().unwrap();
        let id = private.selected().unwrap();
        let space = private.current_space();
        private
            .move_item(id, Parent::Pinned { space_id: space }, None)
            .unwrap();
        private.flush();
        private.check_save();
        assert!(private.save_error().is_none());
        normal
            .new_tab(url(1), "Normal", SidebarSection::Tabs)
            .unwrap();
        normal.flush();
        let listing = files_under(dir.path());
        assert!(!listing.is_empty());
        for (path, bytes) in &listing {
            let text = String::from_utf8_lossy(bytes);
            assert!(
                !text.contains("private-marker"),
                "{path:?} holds private data"
            );
        }
        // A private controller never touches the directory again.
        private
            .new_tab(url(2), "More", SidebarSection::Tabs)
            .unwrap();
        private.flush();
        assert_eq!(files_under(dir.path()), listing);
    }
}
