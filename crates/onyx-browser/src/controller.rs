//! The controller: owns the tree and device state, runs intents, keeps undo and saves.

use std::collections::HashSet;
use std::mem;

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
}

pub type Listener = Box<dyn Fn(&Event)>;

/// One undoable edit: the change that reverts the tree, and the closed list from before it.
struct Step {
    change: Change,
    closed: Vec<ClosedEntry>,
    guarded: Option<HashSet<Uuid>>,
}

pub struct Controller {
    store: TabStore,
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
        let mut c = Controller {
            store,
            tree: loaded.tree,
            device: loaded.device,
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
        Ok(())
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
            let back = self.revert(step);
            self.redo.push(back);
            self.after_tree_change();
        }
        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), TreeError> {
        if let Some(step) = self.redo.pop() {
            let back = self.revert(step);
            self.push_undo(back);
            self.after_tree_change();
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
        }
    }

    /// Prunes device state, replaces a selection that went away, saves and tells listeners.
    fn after_tree_change(&mut self) {
        let space = self.current_space();
        let selected = self.selected();
        self.device.prune(&self.tree);
        if self.tree.space(space).is_none() {
            let first = self.tree.ordered_spaces().first().map(|s| s.id);
            self.window_mut().space_id = first;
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
        let stamps = self.device.last_active.as_ref()?;
        stamps
            .iter()
            .filter(|&(&id, _)| {
                self.tree.item(id).is_some_and(|i| !i.is_folder())
                    && self.tree.space_id_of(id) == Some(space)
            })
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(&id, _)| id)
    }

    fn save(&mut self) {
        self.store.save(&self.tree, &self.device);
        self.check_save();
    }

    /// The latest write's error, or `None` once a write succeeds.
    pub fn save_error(&self) -> Option<String> {
        self.store.last_error()
    }

    /// Writes any pending save now; the app calls this on quit.
    pub fn flush(&self) {
        self.store.flush();
    }

    /// Emits `SaveFailed` when the store's latest write failed. Saves are written 0.5 s after
    /// the last edit on the store's thread, so the app calls this on a timer as well.
    pub fn check_save(&mut self) {
        let error = self.store.last_error();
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
        c.store.flush();
        c.check_save();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        // Root ignores permissions, so only check when the write really failed.
        if c.store.last_error().is_some() {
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
}
