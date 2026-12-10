//! The controller: owns the tree and device state, runs intents, keeps undo and saves.

use std::collections::{HashMap, HashSet};
use std::mem;

use crate::prefs::{NewTabPosition, Prefs};
use onyx_core::archive::{Archive, ArchiveEntry, ArchiveReason};
use onyx_core::changes::Change;
use onyx_core::device::{ClosedEntry, DeviceState, OpenPage, WindowRecord};
use onyx_core::model::{ItemKind, Parent, Scope, SidebarSection, TreeError};
use onyx_core::swift_codable::{Date, now};
use onyx_core::tree::TabTree;
use onyx_store::tabs::TabStore;

use crate::runtime::NoRuntime;
use crate::switcher::{SwitcherOptions, SwitcherOrder, switcher_items};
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
    /// The space's last unpinned tab closed and `new_tab_when_last_closed` or
    /// `close_window_when_empty` is on.
    LastTabClosed(Uuid),
}

pub mod bulk;
mod import;
pub mod live;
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
    /// Tabs opened in the background and not selected yet (this session only).
    unread: std::collections::HashSet<Uuid>,
    /// The tabs run along the top (the strip), so a new tab goes at the right end, not the first.
    tabs_on_strip: bool,
    /// The space shown before the current one, for landing back after an undo.
    last_space: Option<Uuid>,
    tree: TabTree,
    device: DeviceState,
    undo: Vec<Step>,
    redo: Vec<Step>,
    listeners: Vec<Listener>,
    reported_error: Option<String>,
    archive: Archive,
}

impl Controller {
    pub const UNDO_LIMIT: usize = 100;

    pub fn new(store: TabStore, now: Date) -> Controller {
        let loaded = store.load(now);
        let archive = store.load_archive(now);
        Self::build(Some(store), loaded.tree, loaded.device, archive)
    }

    /// Applies `session.max_backups` and `session.backup_hours` (a store-less controller has none).
    pub fn set_backup_policy(&self, keep: usize, hours: u32) {
        if let Some(store) = &self.store {
            store.set_backup_policy(keep, hours);
        }
    }

    /// A private window's controller: one space "Private", no favourites, no store.
    pub fn new_private(now: Date) -> Controller {
        let mut tree = TabTree::default();
        tree.create_space(Uuid::new_v4(), "Private", "eye.slash", "#7C7C7C", None, now)
            .expect("an empty tree takes a space");
        // A private window has no archive: the Library never sees its tabs.
        Self::build(None, tree, DeviceState::default(), Archive::default())
    }

    /// An unsynced window's controller: one space in the profile whose store is `store` (its
    /// sites share that profile's logins), kept only in memory. Its tabs are saved, if at all,
    /// through the main controller's `set_unsynced_records`.
    pub fn new_unsynced(now: Date, store: Uuid, accent_hex: &str) -> Controller {
        let mut tree = TabTree::default();
        let space = Uuid::new_v4();
        tree.create_space(
            space,
            "Window",
            "rectangle.on.rectangle.slash",
            accent_hex,
            None,
            now,
        )
        .expect("an empty tree takes a space");
        tree.set_profile(space, Some(store), None, now)
            .expect("the space exists");
        Self::build(None, tree, DeviceState::default(), Archive::default())
    }

    /// The saved unsynced windows (never the main window's own record).
    pub fn unsynced_records(&self) -> Vec<WindowRecord> {
        self.device
            .windows
            .iter()
            .skip(1)
            .filter(|w| w.synced == Some(false))
            .cloned()
            .collect()
    }

    /// Replaces the saved unsynced windows; the main window's record stays.
    pub fn set_unsynced_records(&mut self, records: Vec<WindowRecord>) {
        self.device.windows.truncate(1);
        self.device
            .windows
            .extend(records.into_iter().filter(|w| w.synced == Some(false)));
        self.save();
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

    fn build(
        store: Option<TabStore>,
        tree: TabTree,
        device: DeviceState,
        archive: Archive,
    ) -> Controller {
        let mut c = Controller {
            store,
            prefs: Prefs::default(),
            openers: HashMap::new(),
            unread: Default::default(),
            tabs_on_strip: false,
            last_space: None,
            tree,
            device,
            undo: Vec::new(),
            redo: Vec::new(),
            listeners: Vec::new(),
            reported_error: None,
            archive,
        };
        c.device.prune(&c.tree);
        if c.device.windows.is_empty() {
            c.device.windows.push(WindowRecord {
                id: Uuid::new_v4(),
                space_id: None,
                selected_item_by_space: Default::default(),
                split: None,
                frame: None,
                synced: None,
                unsynced_tabs: None,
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

    /// Closed tabs kept for the Library, newest last.
    /// Edits this Mac's device state, then saves (a store-less controller writes nothing) and,
    /// when `notify`, emits `TreeChanged`. Split view keeps its groups here.
    pub fn edit_device<R>(&mut self, notify: bool, f: impl FnOnce(&mut DeviceState) -> R) -> R {
        let out = f(&mut self.device);
        self.save();
        if notify {
            self.emit(&Event::TreeChanged);
        }
        out
    }

    pub fn archive(&self) -> &Archive {
        &self.archive
    }

    /// A loaded tree always holds a live space (the store falls back to a fresh one).
    pub fn current_space(&self) -> Uuid {
        self.window().space_id.unwrap_or_default()
    }

    pub fn set_tabs_on_strip(&mut self, on: bool) {
        self.tabs_on_strip = on;
    }

    /// Whether a tab opened in the background has not been selected yet.
    pub fn is_unread(&self, item: Uuid) -> bool {
        self.unread.contains(&item)
    }

    pub fn selected(&self) -> Option<Uuid> {
        self.window()
            .selected_item_by_space
            .get(&self.current_space())
            .copied()
    }

    /// The selected (front) tab of `space`.
    pub fn selected_in(&self, space: Uuid) -> Option<Uuid> {
        self.window().selected_item_by_space.get(&space).copied()
    }

    /// The address a tab shows now (the live page's, else its saved one).
    pub fn tab_url(&self, item: Uuid) -> Option<Url> {
        if let Some(p) = self.device.open_pages.get(&item) {
            return Some(p.url.clone());
        }
        match &self.tree.item(item)?.kind {
            ItemKind::Tab { url, .. } => Some(url.clone()),
            ItemKind::Folder {} => None,
        }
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
        let parent = in_section.parent(self.current_space());
        let (parent, after) = self.place_new_tab(parent, in_section == SidebarSection::Tabs);
        self.add_tab(url, title, parent, after).map(|_| ())
    }

    /// Where a new tab goes under `parent`: first, last or after the selected tab, by
    /// `new_tab_position`. Only the Tabs section follows it; pinned tabs and favourites stay first.
    fn place_new_tab(&self, parent: Parent, in_tabs: bool) -> (Parent, Option<Uuid>) {
        if !in_tabs {
            return (parent, None);
        }
        match self.prefs.new_tab_position {
            NewTabPosition::Top if !self.tabs_on_strip => (parent, None),
            NewTabPosition::Top => {
                let last = self.tree.children(&parent).last().map(|i| i.id);
                (parent, last)
            }
            NewTabPosition::Bottom => {
                let last = self.tree.children(&parent).last().map(|i| i.id);
                (parent, last)
            }
            NewTabPosition::AfterCurrent => {
                let current = self.selected().and_then(|id| self.tree.item(id));
                match current {
                    Some(i)
                        if !i.is_folder()
                            && matches!(i.parent, Parent::Tabs { .. } | Parent::Folder { .. })
                            && self.tree.space_id_of(i.id) == Some(self.current_space()) =>
                    {
                        (i.parent.clone(), Some(i.id))
                    }
                    _ => (parent, None),
                }
            }
        }
    }

    /// Opens `url` in `parent` after `after` (a link dropped on the tab list or strip), selected.
    pub fn open_url_at(
        &mut self,
        url: Url,
        parent: Parent,
        after: Option<Uuid>,
    ) -> Result<Uuid, TreeError> {
        let title = url.host_str().unwrap_or("New Tab").to_owned();
        self.add_tab(url, &title, parent, after)
    }

    /// Creates a tab, stamps when it opened and selects it.
    fn add_tab(
        &mut self,
        url: Url,
        title: &str,
        parent: Parent,
        after: Option<Uuid>,
    ) -> Result<Uuid, TreeError> {
        let id = Uuid::new_v4();
        self.edit(|tree, now| tree.create_tab(id, url, title, parent, after, now))?;
        self.device
            .opened_at
            .get_or_insert_default()
            .insert(id, now());
        self.select(id)?;
        Ok(id)
    }

    pub fn new_folder(&mut self, title: &str, in_section: SidebarSection) -> Result<(), TreeError> {
        let parent = in_section.parent(self.current_space());
        let last = self.tree.children(&parent).last().map(|i| i.id);
        let id = Uuid::new_v4();
        self.edit(|tree, now| tree.create_folder(id, title, parent, last, None, now))
    }

    /// Sets or clears a space's theme. Undoable.
    pub fn set_space_theme(
        &mut self,
        space: Uuid,
        theme: Option<onyx_core::theme::SpaceTheme>,
    ) -> Result<(), TreeError> {
        self.edit(|tree, now| tree.set_space_theme(space, theme, now))
    }

    /// Sets a space's theme without an undo step (for the theme schedule, which isn't the user's
    /// edit). Undo records that still hold the replaced theme are updated, so an Undo of
    /// something else doesn't bring the old theme back.
    pub fn set_space_theme_quietly(
        &mut self,
        space: Uuid,
        theme: Option<onyx_core::theme::SpaceTheme>,
    ) -> Result<(), TreeError> {
        let old = self
            .tree
            .space(space)
            .ok_or(TreeError::MissingSpace)?
            .theme
            .clone();
        self.tree.set_space_theme(space, theme.clone(), now())?;
        for step in self.undo.iter_mut().chain(&mut self.redo) {
            if let Some(Some(record)) = step.change.spaces.get_mut(&space)
                && record.theme == old
            {
                record.theme.clone_from(&theme);
            }
        }
        self.after_tree_change();
        Ok(())
    }

    /// Moves an item to the end of `parent` (pin, unpin, add to or remove from favourites).
    pub fn set_parent(&mut self, item: Uuid, parent: Parent) -> Result<(), TreeError> {
        let after = self
            .tree
            .children(&parent)
            .iter()
            .map(|i| i.id)
            .rfind(|&i| i != item);
        self.move_item(item, parent, after)
    }

    /// A copy of a tab right after it, showing the same page, selected.
    pub fn duplicate(&mut self, item: Uuid) -> Result<Uuid, TreeError> {
        let original = self.tree.item(item).ok_or(TreeError::MissingItem)?;
        let ItemKind::Tab { url, page_title } = &original.kind else {
            return Err(TreeError::NotATab);
        };
        let (mut url, mut title) = (url.clone(), page_title.clone());
        if let Some(page) = self.device.open_pages.get(&item) {
            (url, title) = (page.url.clone(), page.title.clone());
        }
        // A copy of a pinned tab or favourite is an ordinary tab: pinning it twice isn't wanted
        // and a favourite may be over the limit.
        let (parent, after) = match self.tree.section_of(item) {
            Some(Parent::Pinned { .. } | Parent::Favorites { .. }) => {
                let space_id = self.tree.space_id_of(item).unwrap_or(self.current_space());
                (Parent::Tabs { space_id }, None)
            }
            _ => (original.parent.clone(), Some(item)),
        };
        self.add_tab(url, &title, parent, after)
    }

    /// The tabs of the Tabs section (folders' tabs included, pinned tabs and favourites
    /// excluded) of `id`'s space, in sidebar order.
    fn section_tabs(&self, id: Uuid) -> Vec<Uuid> {
        fn walk(tree: &TabTree, parent: &Parent, out: &mut Vec<Uuid>) {
            for item in tree.children(parent) {
                if item.is_folder() {
                    walk(tree, &Parent::Folder { item_id: item.id }, out);
                } else {
                    out.push(item.id);
                }
            }
        }
        let mut out = Vec::new();
        if let Some(space_id) = self.tree.space_id_of(id) {
            walk(&self.tree, &Parent::Tabs { space_id }, &mut out);
        }
        out
    }

    /// "Close other tabs": every tab in `keep`'s space's Tabs section but `keep`. Pinned tabs
    /// and favourites stay.
    pub fn other_tabs(&self, keep: Uuid) -> Vec<Uuid> {
        self.section_tabs(keep)
            .into_iter()
            .filter(|t| *t != keep)
            .collect()
    }

    /// "Close tabs below": the tabs after `id` in the sidebar, empty for a pinned tab or
    /// favourite (they sit above the list).
    pub fn tabs_below(&self, id: Uuid) -> Vec<Uuid> {
        let tabs = self.section_tabs(id);
        match tabs.iter().position(|t| *t == id) {
            Some(i) => tabs[i + 1..].to_vec(),
            None => Vec::new(),
        }
    }

    /// Tabs to bring up at startup besides the selected one: every tab with a page when `all`,
    /// else the pinned tabs and favourites when `pinned`.
    pub fn startup_tabs(&self, all: bool, pinned: bool) -> Vec<Uuid> {
        let selected = self.selected();
        self.tree
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none() && !i.is_folder() && i.url().is_some())
            .filter(|i| {
                all || (pinned
                    && matches!(
                        self.tree.section_of(i.id),
                        Some(Parent::Pinned { .. } | Parent::Favorites { .. })
                    ))
            })
            .map(|i| i.id)
            .filter(|id| Some(*id) != selected)
            .collect()
    }

    /// Selects the next (or previous) tab of this space in sidebar order, wrapping.
    pub fn step_tab(&mut self, offset: i32) -> Result<(), TreeError> {
        let opts = SwitcherOptions {
            order: SwitcherOrder::Sidebar,
            max: usize::MAX,
            ..SwitcherOptions::default()
        };
        let tabs = switcher_items(
            &self.tree,
            &self.device,
            self.current_space(),
            None,
            &opts,
            &NoRuntime,
        );
        let at = self
            .selected()
            .and_then(|s| tabs.iter().position(|&t| t == s));
        let next = match at {
            Some(i) => (i as i64 + i64::from(offset)).rem_euclid(tabs.len() as i64) as usize,
            None if offset >= 0 => 0,
            None => tabs.len().wrapping_sub(1),
        };
        match tabs.get(next) {
            Some(&id) => self.select(id),
            None => Ok(()),
        }
    }

    pub fn step_space(&mut self, offset: i32) -> Result<(), TreeError> {
        let spaces: Vec<Uuid> = self.tree.ordered_spaces().iter().map(|s| s.id).collect();
        let at = spaces
            .iter()
            .position(|&s| s == self.current_space())
            .unwrap_or(0);
        let next = (at as i64 + i64::from(offset)).rem_euclid(spaces.len().max(1) as i64);
        match spaces.get(next as usize) {
            Some(&id) => self.switch_space(id),
            None => Ok(()),
        }
    }

    /// Opens or closes every folder (tabs with children keep their state).
    pub fn set_all_folders_open(&mut self, open: bool) {
        let folders: Vec<Uuid> = self
            .tree
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none() && i.is_folder())
            .map(|i| i.id)
            .collect();
        if open {
            self.device.open_folders.extend(folders);
        } else {
            self.device.open_folders.retain(|id| !folders.contains(id));
        }
        self.save();
        self.emit(&Event::TreeChanged);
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
        self.unread.remove(&item);
        self.save();
        if previous != Some(item) {
            self.emit(&Event::SelectionChanged(Some(item)));
        }
        Ok(())
    }

    /// Closes an item with everything under it.
    pub fn close(&mut self, item: Uuid) -> Result<(), TreeError> {
        self.note_live_dismissal(item);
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
        // Pinned tabs and favourites aren't archived (Nook's rule): `from_closed` refuses them.
        // Private windows never archive, so the Library can't list their tabs.
        let archived = ArchiveEntry::from_closed(&entry, ArchiveReason::Closed, now());
        if let Some(archived) = archived.filter(|_| !self.is_private()) {
            self.archive.add(archived);
            self.save_archive();
        }
        self.device.push_closed(entry);
        self.commit(Step { change, ..before });
        self.check_last_tab(tabs_space);
        Ok(())
    }

    /// Emits `LastTabClosed` when a Tabs-section close emptied the space of unpinned tabs.
    fn check_last_tab(&mut self, closed_in: Option<Uuid>) {
        let Some(space) = closed_in
            .filter(|_| self.prefs.new_tab_when_last_closed || self.prefs.close_window_when_empty)
        else {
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

    fn save_archive(&self) {
        if let Some(store) = &self.store {
            store.save_archive(&self.archive);
        }
    }

    /// Puts an archived tab or folder back in its space (the current one if its space is gone)
    /// and selects its first tab. One undo step.
    // shortcut: lands at the end of the Tabs section (`reopen`'s placement), not Nook's top;
    // port `restore(_:toTopOf:)` if users miss it. Undo doesn't put the archive entry back.
    pub fn restore_archived(&mut self, id: Uuid) -> Result<(), TreeError> {
        let entry = self
            .archive
            .entries
            .iter()
            .find(|e| e.id == id)
            .cloned()
            .ok_or(TreeError::MissingItem)?;
        let space = if self.tree.space(entry.space_id).is_some() {
            entry.space_id
        } else {
            self.current_space()
        };
        let closed = ClosedEntry {
            items: entry.items.clone(),
            section: Parent::Tabs { space_id: space },
            closed_at: entry.archived_at,
            ended_page: None,
            guarded: entry.guarded.clone(),
        };
        let before = self.snapshot();
        let fallback = Parent::Tabs { space_id: space };
        let change = self.tree.reopen(&closed, fallback, now())?;
        let ids: HashSet<Uuid> = entry.items.iter().map(|i| i.id).collect();
        self.archive.remove_containing(&ids);
        self.save_archive();
        self.device
            .closed
            .retain(|c| !c.items.iter().any(|i| ids.contains(&i.id)));
        self.device
            .open_folders
            .extend(entry.items.iter().filter(|i| i.is_folder()).map(|i| i.id));
        self.commit(Step { change, ..before });
        match entry.items.iter().find(|i| !i.is_folder()) {
            Some(tab) => self.select(tab.id),
            None => Ok(()),
        }
    }

    pub fn remove_archived(&mut self, id: Uuid) {
        self.archive.entries.retain(|e| e.id != id);
        self.save_archive();
        self.emit(&Event::TreeChanged);
    }

    /// Closes the selected tab and returns its id.
    pub fn close_selected(&mut self) -> Option<Uuid> {
        let id = self.selected()?;
        self.close(id).ok().map(|()| id)
    }

    pub fn reopen_last(&mut self) -> Result<(), TreeError> {
        self.reopen_closed_at(self.device.closed.len().wrapping_sub(1))
    }

    /// Reopens the closed entry at `index` of `device().closed` (oldest first); no-op past the end.
    pub fn reopen_closed_at(&mut self, index: usize) -> Result<(), TreeError> {
        if index >= self.device.closed.len() {
            return Ok(());
        }
        let before = self.snapshot();
        let entry = self.device.closed.remove(index);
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
                self.device.closed.insert(index, entry);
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

    /// Every theme a space has in the undo and redo stacks, so an Undo can still find the
    /// images they name.
    pub fn stack_themes(&self) -> Vec<onyx_core::theme::SpaceTheme> {
        self.undo
            .iter()
            .chain(&self.redo)
            .flat_map(|step| step.change.spaces.values().flatten())
            .filter_map(|space| space.theme.clone())
            .collect()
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
        // A drop into another profile's space moves the pages to that profile's store.
        self.edit_moving_stores(
            |c| {
                c.tree
                    .subtree(item)
                    .into_iter()
                    .filter(|&i| c.tree.item(i).is_some_and(|i| !i.is_folder()))
                    .collect()
            },
            |c, tab| c.store_of_item(tab),
            |tree, now| tree.move_item(item, parent, after, current, now),
        )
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

    /// A handle that flushes the store from another thread (the crash hook); `None` without one.
    pub fn flush_handle(&self) -> Option<onyx_store::tabs::FlushHandle> {
        self.store.as_ref().map(TabStore::flush_handle)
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

    fn second_space(c: &mut Controller) -> Uuid {
        c.new_space("School", "circle", "#7C7C7C", false).unwrap()
    }

    fn tab_titles(c: &Controller) -> Vec<String> {
        let parent = Parent::Tabs {
            space_id: c.current_space(),
        };
        c.tree()
            .children(&parent)
            .iter()
            .map(|i| i.display_title().to_string())
            .collect()
    }

    #[test]
    fn new_tab_position_top_bottom_and_after_current() {
        let (_dir, mut c) = controller();
        for t in ["A", "B", "C"] {
            c.new_tab(url(1), t, SidebarSection::Tabs).unwrap();
        }
        // The default puts each new tab first.
        // (a new controller starts with one "New Tab")
        assert_eq!(tab_titles(&c), ["C", "B", "A", "New Tab"]);
        let prefs = |p| Prefs {
            new_tab_position: p,
            ..Prefs::default()
        };
        c.set_prefs(prefs(NewTabPosition::Bottom));
        c.new_tab(url(1), "D", SidebarSection::Tabs).unwrap();
        assert_eq!(tab_titles(&c), ["C", "B", "A", "New Tab", "D"]);
        // After the selected tab (D is selected, last); then after B once B is selected.
        c.set_prefs(prefs(NewTabPosition::AfterCurrent));
        c.new_tab(url(1), "E", SidebarSection::Tabs).unwrap();
        assert_eq!(tab_titles(&c), ["C", "B", "A", "New Tab", "D", "E"]);
        let b = c
            .tree()
            .items
            .iter()
            .find(|i| i.display_title() == "B")
            .unwrap()
            .id;
        c.select(b).unwrap();
        c.new_tab(url(1), "F", SidebarSection::Tabs).unwrap();
        assert_eq!(tab_titles(&c), ["C", "B", "F", "A", "New Tab", "D", "E"]);
    }

    #[test]
    fn close_other_and_close_below_use_sidebar_order_and_skip_pinned() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "Pin", SidebarSection::Pinned).unwrap();
        let pin = c.selected().unwrap();
        for t in ["A", "B", "C"] {
            c.new_tab(url(1), t, SidebarSection::Tabs).unwrap();
            c.set_prefs(Prefs {
                new_tab_position: NewTabPosition::Bottom,
                ..Prefs::default()
            });
        }
        // Order is now: "New Tab", A, B, C (Bottom from the second tab on; A went first).
        let order: Vec<_> = c
            .section_tabs(pin)
            .iter()
            .map(|id| c.tree().item(*id).unwrap().display_title().to_string())
            .collect();
        assert_eq!(order.len(), 4);
        let id_of = |c: &Controller, t: &str| {
            c.tree()
                .items
                .iter()
                .find(|i| i.display_title() == t)
                .unwrap()
                .id
        };
        let b = id_of(&c, "B");
        let pos = |c: &Controller, id| c.section_tabs(pin).iter().position(|t| *t == id).unwrap();
        let below = c.tabs_below(b);
        assert!(below.iter().all(|t| pos(&c, *t) > pos(&c, b)));
        assert_eq!(below.len(), 3 - pos(&c, b));
        let others = c.other_tabs(b);
        assert_eq!(others.len(), 3);
        assert!(!others.contains(&b) && !others.contains(&pin));
        // A pinned tab has nothing below it; "other tabs" still means the unpinned list.
        assert!(c.tabs_below(pin).is_empty());
        assert_eq!(c.other_tabs(pin).len(), 4);
    }

    #[test]
    fn duplicating_a_pinned_tab_makes_an_ordinary_tab() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "Pin", SidebarSection::Pinned).unwrap();
        let pin = c.selected().unwrap();
        let copy = c.duplicate(pin).unwrap();
        assert!(matches!(
            c.tree().section_of(copy),
            Some(Parent::Tabs { .. })
        ));
        assert!(matches!(
            c.tree().section_of(pin),
            Some(Parent::Pinned { .. })
        ));
        // A plain tab's copy still lands right after it.
        let plain = c.selected().unwrap();
        let again = c.duplicate(plain).unwrap();
        assert_eq!(
            c.tree().item(again).unwrap().parent,
            c.tree().item(plain).unwrap().parent
        );
    }

    #[test]
    fn startup_tabs_follow_the_two_options() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "Pin", SidebarSection::Pinned).unwrap();
        let pin = c.selected().unwrap();
        c.new_tab(url(2), "Plain", SidebarSection::Tabs).unwrap();
        let plain = c.selected().unwrap();
        c.new_folder("Folder", SidebarSection::Tabs).unwrap();
        // Neither option: nothing beyond the selected tab.
        assert!(c.startup_tabs(false, false).is_empty());
        // Pinned only: the pin, not the selected plain tab.
        assert_eq!(c.startup_tabs(false, true), [pin]);
        // All: every tab but the selected one and never a folder.
        let all = c.startup_tabs(true, false);
        assert!(all.contains(&pin) && !all.contains(&plain));
        assert!(
            all.iter()
                .all(|id| !c.tree().item(*id).unwrap().is_folder())
        );
    }

    #[test]
    fn after_current_from_a_pinned_tab_falls_back_to_the_top() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "Plain", SidebarSection::Tabs).unwrap();
        c.new_tab(url(1), "Pin", SidebarSection::Pinned).unwrap();
        c.set_prefs(Prefs {
            new_tab_position: NewTabPosition::AfterCurrent,
            ..Prefs::default()
        });
        c.new_tab(url(1), "New", SidebarSection::Tabs).unwrap();
        assert_eq!(tab_titles(&c), ["New", "Plain", "New Tab"]);
    }

    #[test]
    fn close_tab_archives_and_restore_returns_it_to_its_space() {
        let (dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        let space = c.current_space();
        c.close(id).unwrap();
        assert_eq!(c.archive().entries.len(), 1);
        assert!(dir.path().join("archive.json").exists());
        let other = second_space(&mut c);
        c.switch_space(other).unwrap();
        c.restore_archived(id).unwrap();
        assert!(c.archive().entries.is_empty());
        assert_eq!(c.tree().space_id_of(id), Some(space));
        assert_eq!(c.selected(), Some(id));
    }

    #[test]
    fn restore_into_current_space_when_its_space_was_deleted() {
        let (_dir, mut c) = controller();
        let other = second_space(&mut c);
        c.switch_space(other).unwrap();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        c.close(id).unwrap();
        let first = c.tree().ordered_spaces()[0].id;
        c.switch_space(first).unwrap();
        c.tree.delete_space(other, now()).unwrap();
        c.restore_archived(id).unwrap();
        assert_eq!(c.tree().space_id_of(id), Some(first));
    }

    #[test]
    fn pinned_close_is_not_archived() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Pinned).unwrap();
        let id = c.selected().unwrap();
        c.close(id).unwrap();
        assert!(c.archive().entries.is_empty());
    }

    #[test]
    fn private_close_is_not_archived() {
        let mut c = Controller::new_private(now());
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        c.close(id).unwrap();
        assert!(c.archive().entries.is_empty());
    }

    #[test]
    fn move_to_space_then_undo_restores_position() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        let space = c.current_space();
        let other = second_space(&mut c);
        c.move_to_space(id, other).unwrap();
        assert_eq!(c.tree().space_id_of(id), Some(other));
        c.undo().unwrap();
        assert_eq!(c.tree().space_id_of(id), Some(space));
    }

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
    fn a_chosen_closed_tab_reopens() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let one = c.selected().unwrap();
        c.new_tab(url(2), "Two", SidebarSection::Tabs).unwrap();
        let two = c.selected().unwrap();
        c.close(one).unwrap();
        c.close(two).unwrap();
        c.reopen_closed_at(0).unwrap();
        assert!(c.tree().item(one).is_some() && c.tree().item(two).is_none());
        assert_eq!(c.device().closed.len(), 1);
        c.reopen_closed_at(5).unwrap();
        assert_eq!(c.device().closed.len(), 1);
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

    fn titles_in(c: &Controller, parent: &Parent) -> Vec<Uuid> {
        c.tree().children(parent).iter().map(|i| i.id).collect()
    }

    fn tabs_section(c: &Controller) -> Parent {
        Parent::Tabs {
            space_id: c.current_space(),
        }
    }

    #[test]
    fn new_tabs_go_last_on_the_strip() {
        let mut c = Controller::new_private(now());
        c.set_tabs_on_strip(true);
        let url = |n: u8| Url::parse(&format!("https://example.com/{n}")).unwrap();
        c.new_tab(url(1), "a", SidebarSection::Tabs).unwrap();
        c.new_tab(url(2), "b", SidebarSection::Tabs).unwrap();
        let tabs = Parent::Tabs {
            space_id: c.current_space(),
        };
        let last = c.tree().children(&tabs).last().map(|i| i.id);
        assert_eq!(last, c.selected());
        c.set_tabs_on_strip(false);
        c.new_tab(url(3), "c", SidebarSection::Tabs).unwrap();
        assert_eq!(c.tree().children(&tabs).first().map(|i| i.id), c.selected());
    }

    #[test]
    fn new_tab_stamps_opened_at() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        assert!(c.device().opened_at.as_ref().unwrap().contains_key(&id));
    }

    #[test]
    fn duplicate_places_after_original_and_selects() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let one = c.selected().unwrap();
        c.new_tab(url(2), "Two", SidebarSection::Tabs).unwrap();
        let copy = c.duplicate(one).unwrap();
        let tabs = titles_in(&c, &tabs_section(&c));
        let at = tabs.iter().position(|&i| i == one).unwrap();
        assert_eq!(tabs[at + 1], copy);
        assert_eq!(c.selected(), Some(copy));
        assert_eq!(c.tree().item(copy).unwrap().url(), Some(&url(1)));
    }

    #[test]
    fn pin_then_undo_restores_section() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        let pinned = Parent::Pinned {
            space_id: c.current_space(),
        };
        c.set_parent(id, pinned.clone()).unwrap();
        assert_eq!(c.tree().section_of(id), Some(pinned));
        c.undo().unwrap();
        assert_eq!(c.tree().section_of(id), Some(tabs_section(&c)));
    }

    #[test]
    fn favourite_toggle_round_trip() {
        let (_dir, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        let space_id = c.current_space();
        c.set_parent(id, Parent::Favorites { space_id }).unwrap();
        assert_eq!(
            c.tree().section_of(id),
            Some(Parent::Favorites { space_id })
        );
        c.set_parent(id, Parent::Tabs { space_id }).unwrap();
        assert_eq!(c.tree().section_of(id), Some(Parent::Tabs { space_id }));
    }

    #[test]
    fn new_space_switches_and_undo_removes() {
        let (_dir, mut c) = controller();
        let first = c.current_space();
        let id = c.new_space("Work", "circle", "#7C7C7C", false).unwrap();
        assert_eq!(c.current_space(), id);
        c.undo().unwrap();
        assert!(c.tree().space(id).is_none());
        assert_eq!(c.current_space(), first);
    }

    #[test]
    fn set_space_theme_saves_and_undoes() {
        let (_dir, mut c) = controller();
        let space = c.current_space();
        let seen = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = std::rc::Rc::clone(&seen);
        c.subscribe(Box::new(move |e| {
            if matches!(e, Event::TreeChanged) {
                counter.set(counter.get() + 1);
            }
        }));
        let theme = onyx_core::theme::presets::PRESETS[0].theme();
        c.set_space_theme(space, Some(theme.clone())).unwrap();
        assert_eq!(seen.get(), 1);
        c.flush();
        assert!(c.save_error().is_none());
        assert_eq!(c.tree().space(space).unwrap().theme, Some(theme));
        c.undo().unwrap();
        assert_eq!(
            c.tree().space(space).unwrap().theme,
            Some(onyx_core::theme::presets::onyx_theme())
        );
        assert!(c.set_space_theme(Uuid::new_v4(), None).is_err());
    }

    #[test]
    fn stack_themes_hold_what_undo_and_redo_restore() {
        let (_dir, mut c) = controller();
        let space = c.current_space();
        let [a, b] = [0, 1].map(|i| onyx_core::theme::presets::PRESETS[i].theme());
        c.set_space_theme(space, Some(a.clone())).unwrap();
        c.set_space_theme(space, Some(b.clone())).unwrap();
        // Undo restores `a`, so the undo stack names it; the redo stack names `b`.
        assert!(c.stack_themes().contains(&a));
        c.undo().unwrap();
        assert!(c.stack_themes().contains(&b));
    }

    #[test]
    fn quiet_theme_change_leaves_no_undo_step() {
        let (_dir, mut c) = controller();
        let space = c.current_space();
        let [a, b] = [0, 1].map(|i| onyx_core::theme::presets::PRESETS[i].theme());
        c.set_space_theme(space, Some(a.clone())).unwrap();
        c.update_space(space, Some("Renamed"), None, None).unwrap();
        c.set_space_theme_quietly(space, Some(b.clone())).unwrap();
        assert_eq!(c.tree().space(space).unwrap().theme, Some(b.clone()));
        // Undo takes back the rename, not the schedule's switch, and keeps its theme.
        c.undo().unwrap();
        assert_ne!(c.tree().space(space).unwrap().name, "Renamed");
        assert_eq!(c.tree().space(space).unwrap().theme, Some(b));
        // The user's own theme edit is still the next step, back to what it replaced.
        c.undo().unwrap();
        assert_ne!(c.tree().space(space).unwrap().theme, Some(a));
        assert!(c.set_space_theme_quietly(Uuid::new_v4(), None).is_err());
    }

    #[test]
    fn step_tab_wraps_in_sidebar_order() {
        let (_dir, mut c) = controller();
        for n in 0..3 {
            c.new_tab(url(n), "T", SidebarSection::Tabs).unwrap();
        }
        let tabs = titles_in(&c, &tabs_section(&c));
        let (first, last) = (tabs[0], *tabs.last().unwrap());
        c.select(last).unwrap();
        c.step_tab(1).unwrap();
        assert_eq!(c.selected(), Some(first), "wraps to the first tab");
        c.step_tab(-1).unwrap();
        assert_eq!(c.selected(), Some(last));
    }

    #[test]
    fn step_space_wraps() {
        let (_dir, mut c) = controller();
        let first = c.current_space();
        let second = c.new_space("B", "circle", "#7C7C7C", false).unwrap();
        c.step_space(1).unwrap();
        assert_eq!(c.current_space(), first);
        c.step_space(-1).unwrap();
        assert_eq!(c.current_space(), second);
    }

    #[test]
    fn collapse_all_then_expand_all() {
        let (_dir, mut c) = controller();
        c.new_folder("F", SidebarSection::Tabs).unwrap();
        let folder = c
            .tree()
            .children(&tabs_section(&c))
            .iter()
            .find(|i| i.is_folder())
            .unwrap()
            .id;
        c.set_all_folders_open(true);
        assert!(c.device().open_folders.contains(&folder));
        c.set_all_folders_open(false);
        assert!(!c.device().open_folders.contains(&folder));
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
    fn unsynced_controller_shares_the_profile_store_and_stays_off_disk() {
        let store = Uuid::new_v4();
        let mut c = Controller::new_unsynced(now(), store, "#336699");
        assert!(c.is_private(), "no store of its own");
        let space = c.current_space();
        assert_eq!(c.tree().store_of(space), Some(store));
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        assert!(c.selected().is_some());
    }

    #[test]
    fn unsynced_records_round_trip_and_keep_the_main_window() {
        use onyx_core::device::UnsyncedTab;
        let dir = tempfile::tempdir().unwrap();
        let record = |n: usize| WindowRecord {
            id: Uuid::new_v4(),
            space_id: None,
            selected_item_by_space: Default::default(),
            split: None,
            frame: None,
            synced: Some(false),
            unsynced_tabs: Some(vec![UnsyncedTab {
                url: url(n),
                title: format!("t{n}"),
                selected: true,
            }]),
        };
        let saved = vec![record(1), record(2)];
        {
            let mut c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
            c.set_unsynced_records(saved.clone());
            // A synced record is refused here.
            let mut synced = record(3);
            synced.synced = None;
            c.set_unsynced_records([saved.clone(), vec![synced]].concat());
            c.flush();
        }
        let c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        assert_eq!(c.unsynced_records(), saved);
        assert_eq!(c.device().windows.len(), 3);
        assert_eq!(c.device().windows[0].synced, None);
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
