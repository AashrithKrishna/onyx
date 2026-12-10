//! Every edit to the tree, ported from NookTabsCore's `Change.swift` and `TabTree+Changes.swift`.
//!
//! Each intent validates first and leaves the tree untouched when it fails, and returns the
//! `Change` that undoes it.

use std::collections::{HashMap, HashSet};

use url::Url;
use uuid::Uuid;

use crate::device::ClosedEntry;
use crate::model::{Date, Item, ItemKind, LiveSource, Parent, Scope, SpaceRecord, TreeError};
use crate::order_key::OrderKey;
use crate::tree::{TabTree, is_agent_icon, nesting_height};

/// The records a change touched, with their values before it. `None` means the record did not
/// exist. Applying a `Change` restores those values and returns the change that redoes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub spaces: HashMap<Uuid, Option<SpaceRecord>>,
    pub items: HashMap<Uuid, Option<Item>>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.spaces.is_empty() && self.items.is_empty()
    }

    /// Ids of every item this change touches.
    pub fn item_ids(&self) -> HashSet<Uuid> {
        self.items.keys().copied().collect()
    }

    /// Keeps the earliest recorded value when two changes are combined in order.
    pub fn merge(&mut self, later: Change) {
        for (id, v) in later.spaces {
            self.spaces.entry(id).or_insert(v);
        }
        for (id, v) in later.items {
            self.items.entry(id).or_insert(v);
        }
    }
}

/// The first space's accent: the tour's `--g2`.
pub const ONYX_ACCENT: &str = "#1d5a52";
/// The grey accent the first space used to get.
const OLD_DEFAULT_ACCENT: &str = "#7C7C7C";

fn is_synced(section: &Parent) -> bool {
    matches!(section, Parent::Favorites { .. } | Parent::Pinned { .. })
}

impl TabTree {
    /// The state a first launch starts with: one space with one tab.
    pub fn first_launch(space_name: &str, home: Url, now: Date) -> TabTree {
        let mut tree = TabTree::default();
        let space_id = Uuid::new_v4();
        let tabs = Parent::Tabs { space_id };
        tree.create_space(space_id, space_name, "house", ONYX_ACCENT, None, now)
            .and_then(|_| tree.create_tab(Uuid::new_v4(), home, "New Tab", tabs, None, now))
            .and_then(|_| {
                tree.set_space_theme(space_id, Some(crate::theme::presets::onyx_theme()), now)
            })
            .expect("a fresh space takes a tab and a theme");
        tree
    }

    /// Gives an install whose only space still has the old untouched default (grey accent, no
    /// theme) the Onyx theme. Changes the accent too, so it never matches again and a theme the
    /// user later clears stays cleared. Returns whether it changed anything.
    pub fn adopt_onyx_theme(&mut self, now: Date) -> bool {
        let spaces = self.ordered_spaces();
        let [only] = spaces.as_slice() else {
            return false;
        };
        if only.theme.is_some() || !only.accent_hex.eq_ignore_ascii_case(OLD_DEFAULT_ACCENT) {
            return false;
        }
        let id = only.id;
        let theme = crate::theme::presets::onyx_theme();
        self.set_space_theme(id, Some(theme), now).is_ok()
            && self
                .update_space(id, None, None, Some(ONYX_ACCENT), now)
                .is_ok()
    }

    // MARK: - Undo

    /// Restores the recorded values and returns the change that redoes this one.
    pub fn apply(&mut self, change: Change) -> Change {
        let mut redo = Change::default();
        for (id, value) in change.spaces {
            redo.spaces.insert(id, self.raw_space(id).cloned());
            self.set_space(id, value);
        }
        for (id, value) in change.items {
            redo.items.insert(id, self.raw_item(id).cloned());
            self.set_item(id, value);
        }
        redo
    }

    // MARK: - Items

    pub fn create_tab(
        &mut self,
        id: Uuid,
        url: Url,
        title: &str,
        parent: Parent,
        after: Option<Uuid>,
        now: Date,
    ) -> Result<Change, TreeError> {
        self.validate(&parent, None, false)?;
        let mut change = Change::default();
        let order = self.place_key(&parent, after, id, &mut change, now);
        let kind = ItemKind::Tab {
            url,
            page_title: title.to_owned(),
        };
        self.record(&mut change, new_item(id, parent, order, kind, None, now));
        Ok(change)
    }

    pub fn create_folder(
        &mut self,
        id: Uuid,
        title: &str,
        parent: Parent,
        after: Option<Uuid>,
        live: Option<LiveSource>,
        now: Date,
    ) -> Result<Change, TreeError> {
        self.validate(&parent, None, true)?;
        let mut change = Change::default();
        let order = self.place_key(&parent, after, id, &mut change, now);
        let mut item = new_item(
            id,
            parent,
            order,
            ItemKind::Folder {},
            Some(title.to_owned()),
            now,
        );
        item.live = live;
        self.record(&mut change, item);
        Ok(change)
    }

    /// Moves an item (and its subtree) under `parent`, directly after `after` (`None` = first).
    ///
    /// `current_url` is the page a tab currently shows. Moving a tab from the device scope into
    /// the synced scope makes it the home URL; moving out makes it the restore URL.
    pub fn move_item(
        &mut self,
        id: Uuid,
        parent: Parent,
        after: Option<Uuid>,
        current_url: Option<Url>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut moving = self.item(id).cloned().ok_or(TreeError::MissingItem)?;
        // Trails live in the Tabs section only. Moving into pinned or favourites flattens every
        // trail in the moved subtree, parents first. A parent tab moved alone leaves its
        // children in its place and validates as a plain tab.
        let trails: Vec<Uuid> = if self
            .section_of_parent(&parent)
            .is_some_and(|s| is_synced(&s))
        {
            self.subtree(id)
                .into_iter()
                .filter(|&t| {
                    self.raw_item(t).is_some_and(|i| !i.is_folder()) && self.has_children(t)
                })
                .collect()
        } else {
            Vec::new()
        };
        let placing = if trails.first() == Some(&id) {
            None
        } else {
            Some(id)
        };
        self.validate(&parent, placing, moving.is_folder())?;
        let before = self.scope(id);
        let mut change = Change::default();
        for trail in trails {
            self.promote_children(trail, &mut change, now);
        }
        moving.order = self.place_key(&parent, after, id, &mut change, now);
        moving.parent = parent;
        moving.modified_at = now;
        self.record(&mut change, moving.clone());
        if let (Some(url), ItemKind::Tab { page_title, .. }) = (current_url, &moving.kind)
            && self.scope(id) != before
        {
            moving.kind = ItemKind::Tab {
                url,
                page_title: page_title.clone(),
            };
            self.record(&mut change, moving);
        }
        Ok(change)
    }

    pub fn rename(
        &mut self,
        id: Uuid,
        custom_title: Option<&str>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut target = self.item(id).cloned().ok_or(TreeError::MissingItem)?;
        target.custom_title = custom_title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
        if self.raw_item(id) == Some(&target) {
            return Ok(Change::default());
        }
        target.modified_at = now;
        let mut change = Change::default();
        self.record(&mut change, target);
        Ok(change)
    }

    /// Sets or clears (`None`) the item's own icon.
    pub fn set_icon(
        &mut self,
        id: Uuid,
        icon: Option<&str>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut target = self.item(id).cloned().ok_or(TreeError::MissingItem)?;
        target.custom_icon = icon.map(str::to_owned);
        if self.raw_item(id) == Some(&target) {
            return Ok(Change::default());
        }
        target.modified_at = now;
        let mut change = Change::default();
        self.record(&mut change, target);
        Ok(change)
    }

    pub fn set_url(&mut self, id: Uuid, url: Url, now: Date) -> Result<Change, TreeError> {
        self.edit_tab(id, now, |old_url, _| {
            (*old_url != url).then(|| std::mem::replace(old_url, url))
        })
    }

    pub fn set_page_title(
        &mut self,
        id: Uuid,
        title: &str,
        now: Date,
    ) -> Result<Change, TreeError> {
        self.edit_tab(id, now, |_, old_title| {
            (old_title != title).then(|| std::mem::replace(old_title, title.to_owned()))
        })
    }

    /// Runs `edit` on a tab's url and title; it returns `None` when nothing changed.
    fn edit_tab<T>(
        &mut self,
        id: Uuid,
        now: Date,
        edit: impl FnOnce(&mut Url, &mut String) -> Option<T>,
    ) -> Result<Change, TreeError> {
        let mut target = self.item(id).cloned().ok_or(TreeError::MissingItem)?;
        let ItemKind::Tab { url, page_title } = &mut target.kind else {
            return Err(TreeError::NotATab);
        };
        if edit(url, page_title).is_none() {
            return Ok(Change::default());
        }
        target.modified_at = now;
        let mut change = Change::default();
        self.record(&mut change, target);
        Ok(change)
    }

    /// Removes an item and its subtree. Synced items become tombstones so a future sync can
    /// send the delete; device items are removed. `promoting_children` closes a parent tab
    /// alone: its children first move up into its place.
    pub fn close(
        &mut self,
        id: Uuid,
        promoting_children: bool,
        now: Date,
    ) -> Result<(Change, ClosedEntry), TreeError> {
        let target = self.item(id).cloned().ok_or(TreeError::MissingItem)?;
        let section = self.section_of(id).ok_or(TreeError::MissingItem)?;
        let mut change = Change::default();
        if promoting_children && !target.is_folder() {
            self.promote_children(id, &mut change, now);
        }
        let ids = self.subtree(id);
        let items: Vec<Item> = ids
            .iter()
            .filter_map(|&i| self.raw_item(i).cloned())
            .collect();
        for item_id in ids {
            self.remove(&mut change, item_id, now);
        }
        let entry = ClosedEntry {
            items,
            section,
            closed_at: now,
            ended_page: None,
            guarded: None,
        };
        Ok((change, entry))
    }

    /// Puts closed records back with their original ids. The root returns to its original
    /// parent when that still accepts it, else the root of its original section, else
    /// `fallback`.
    pub fn reopen(
        &mut self,
        entry: &ClosedEntry,
        fallback: Parent,
        now: Date,
    ) -> Result<Change, TreeError> {
        let root = entry.items.first().ok_or(TreeError::MissingItem)?;
        let height = Self::height(root.id, &entry.items);
        let parent = [root.parent.clone(), entry.section.clone(), fallback]
            .into_iter()
            .find(|p| self.can_place(root, &entry.items, height, p))
            .ok_or(TreeError::MissingParent)?;
        let mut change = Change::default();
        for restored in &entry.items {
            let mut restored = restored.clone();
            if restored.id == root.id {
                restored.parent = parent.clone();
                let siblings = self.children(&parent);
                if parent != root.parent || siblings.iter().any(|s| s.order == restored.order) {
                    let last = siblings.last().map(|s| s.id);
                    restored.order = self.place_key(&parent, last, root.id, &mut change, now);
                }
            }
            restored.deleted_at = None;
            restored.modified_at = now;
            self.record(&mut change, restored);
        }
        Ok(change)
    }

    // MARK: - Spaces

    /// Adds a space after `after` (`None` = first). Shared logins (`data_store_id`) and
    /// `profile_name` are set by their own step.
    pub fn create_space(
        &mut self,
        id: Uuid,
        name: &str,
        icon: &str,
        accent_hex: &str,
        after: Option<Uuid>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut change = Change::default();
        let siblings: Vec<SpaceRecord> = self.ordered_spaces().into_iter().cloned().collect();
        let after = self.placement(after, &siblings, is_agent_icon(icon));
        let order = space_key(after, &siblings)
            .unwrap_or_else(|| self.renumber_spaces(&siblings, after, &mut change, now));
        let space = SpaceRecord {
            id,
            name: name.to_owned(),
            icon: icon.to_owned(),
            accent_hex: accent_hex.to_owned(),
            order,
            modified_at: now,
            deleted_at: None,
            data_store_id: None,
            profile_name: None,
            profile_icon: None,
            theme: None,
            keep_awake: false,
        };
        self.record_space(&mut change, space);
        Ok(change)
    }

    /// Changes a space's name, icon or accent. Nook also moves the theme's colour with a new
    /// accent; that waits for the theme port (step 5a).
    pub fn update_space(
        &mut self,
        id: Uuid,
        name: Option<&str>,
        icon: Option<&str>,
        accent_hex: Option<&str>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut target = self.space(id).cloned().ok_or(TreeError::MissingSpace)?;
        if let Some(name) = name {
            target.name = name.to_owned();
        }
        if let Some(icon) = icon {
            target.icon = icon.to_owned();
        }
        if let Some(accent) = accent_hex {
            target.accent_hex = accent.to_owned();
        }
        if self.raw_space(id) == Some(&target) {
            return Ok(Change::default());
        }
        target.modified_at = now;
        let mut change = Change::default();
        self.record_space(&mut change, target);
        Ok(change)
    }

    /// Sets or clears a space's theme.
    pub fn set_space_theme(
        &mut self,
        id: Uuid,
        theme: Option<crate::theme::SpaceTheme>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut target = self.space(id).cloned().ok_or(TreeError::MissingSpace)?;
        if target.theme == theme {
            return Ok(Change::default());
        }
        target.theme = theme;
        target.modified_at = now;
        let mut change = Change::default();
        self.record_space(&mut change, target);
        Ok(change)
    }

    /// Turns "Keep this space awake" on or off.
    pub fn set_space_keep_awake(
        &mut self,
        id: Uuid,
        keep: bool,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut target = self.space(id).cloned().ok_or(TreeError::MissingSpace)?;
        if target.keep_awake == keep {
            return Ok(Change::default());
        }
        target.keep_awake = keep;
        target.modified_at = now;
        let mut change = Change::default();
        self.record_space(&mut change, target);
        Ok(change)
    }

    /// Reorders a space, placing it directly after `after` (`None` = first).
    pub fn move_space(
        &mut self,
        id: Uuid,
        after: Option<Uuid>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut target = self.space(id).cloned().ok_or(TreeError::MissingSpace)?;
        let mut change = Change::default();
        let siblings: Vec<SpaceRecord> = self
            .ordered_spaces()
            .into_iter()
            .filter(|s| s.id != id)
            .cloned()
            .collect();
        let after = self.placement(after, &siblings, is_agent_icon(&target.icon));
        target.order = space_key(after, &siblings)
            .unwrap_or_else(|| self.renumber_spaces(&siblings, after, &mut change, now));
        target.modified_at = now;
        self.record_space(&mut change, target);
        Ok(change)
    }

    /// Deletes a space and closes everything in it as one closed entry per section root.
    pub fn delete_space(
        &mut self,
        id: Uuid,
        now: Date,
    ) -> Result<(Change, Vec<ClosedEntry>), TreeError> {
        let mut target = self.space(id).cloned().ok_or(TreeError::MissingSpace)?;
        // The agent space borrows another space's logins, so it is never the last one left.
        if !self
            .ordered_spaces()
            .iter()
            .any(|s| s.id != id && !is_agent_icon(&s.icon))
        {
            return Err(TreeError::LastSpace);
        }
        let mut change = Change::default();
        let mut closed = Vec::new();
        for section in [
            Parent::Favorites { space_id: id },
            Parent::Pinned { space_id: id },
            Parent::Tabs { space_id: id },
        ] {
            let roots: Vec<Uuid> = self.children(&section).iter().map(|i| i.id).collect();
            for root in roots {
                let (c, entry) = self.close(root, false, now)?;
                change.merge(c);
                closed.push(entry);
            }
        }
        target.deleted_at = Some(now);
        target.modified_at = now;
        self.record_space(&mut change, target);
        Ok((change, closed))
    }

    // MARK: - Validation

    /// Fails when `parent` cannot hold the item. `placing` is the id being moved (`None` for
    /// a new item).
    pub(crate) fn validate(
        &self,
        parent: &Parent,
        placing: Option<Uuid>,
        is_folder: bool,
    ) -> Result<(), TreeError> {
        match parent {
            Parent::Favorites { space_id } => {
                self.space(*space_id).ok_or(TreeError::MissingSpace)?;
                if is_folder {
                    return Err(TreeError::FolderInFavorites);
                }
            }
            Parent::Pinned { space_id } | Parent::Tabs { space_id } => {
                self.space(*space_id).ok_or(TreeError::MissingSpace)?;
            }
            Parent::Folder { item_id } => {
                let host = self.item(*item_id).ok_or(TreeError::MissingParent)?;
                let (folders, section) = self.folder_chain(*item_id).ok_or(TreeError::Cycle)?;
                if let Some(id) = placing
                    && (id == *item_id || folders.contains(&id))
                {
                    return Err(TreeError::Cycle);
                }
                if host.is_folder() {
                    if matches!(section, Parent::Favorites { .. }) {
                        return Err(TreeError::FolderInFavorites);
                    }
                } else {
                    // A trail: a tab in the Tabs section holding tabs.
                    if !matches!(section, Parent::Tabs { .. }) {
                        return Err(TreeError::ChildOutsideTabs);
                    }
                    if is_folder {
                        return Err(TreeError::FolderInTab);
                    }
                }
                // Folder levels on the deepest path: ancestors, the new parent, the subtree.
                let depth = folders.len() + 1;
                let height = placing.map_or(usize::from(is_folder), |id| self.folder_height(id));
                if depth + height > Self::MAX_FOLDER_DEPTH {
                    return Err(TreeError::TooDeep);
                }
            }
        }
        Ok(())
    }

    // MARK: - Helpers

    pub(crate) fn record(&mut self, change: &mut Change, item: Item) {
        let id = item.id;
        change
            .items
            .entry(id)
            .or_insert_with(|| self.raw_item(id).cloned());
        self.set_item(id, Some(item));
    }

    pub(crate) fn record_space(&mut self, change: &mut Change, space: SpaceRecord) {
        let id = space.id;
        change
            .spaces
            .entry(id)
            .or_insert_with(|| self.raw_space(id).cloned());
        self.set_space(id, Some(space));
    }

    fn remove(&mut self, change: &mut Change, item_id: Uuid, now: Date) {
        let Some(mut target) = self.raw_item(item_id).cloned() else {
            return;
        };
        change
            .items
            .entry(item_id)
            .or_insert_with(|| Some(target.clone()));
        if self.scope(item_id) == Scope::Synced {
            target.deleted_at = Some(now);
            target.modified_at = now;
            self.set_item(item_id, Some(target));
        } else {
            self.set_item(item_id, None);
        }
    }

    /// Moves a tab's children up into its place, right after it, in their order.
    fn promote_children(&mut self, id: Uuid, change: &mut Change, now: Date) {
        let Some(host_parent) = self.raw_item(id).map(|h| h.parent.clone()) else {
            return;
        };
        let mut after = id;
        for mut moved in self.children_owned(&Parent::Folder { item_id: id }) {
            let child_id = moved.id;
            moved.order = self.place_key(&host_parent, Some(after), child_id, change, now);
            moved.parent = host_parent.clone();
            moved.modified_at = now;
            self.record(change, moved);
            after = child_id;
        }
    }

    /// The section a parent value belongs to.
    pub(crate) fn section_of_parent(&self, parent: &Parent) -> Option<Parent> {
        match parent {
            Parent::Folder { item_id } => self.section_of(*item_id),
            section => Some(section.clone()),
        }
    }

    /// A key for a new position after `after` among `parent`'s children. Renumbers the
    /// siblings (recorded in `change`) when no key fits between the neighbours.
    fn place_key(
        &mut self,
        parent: &Parent,
        after: Option<Uuid>,
        excluding: Uuid,
        change: &mut Change,
        now: Date,
    ) -> OrderKey {
        let siblings: Vec<Item> = self
            .children_owned(parent)
            .into_iter()
            .filter(|i| i.id != excluding)
            .collect();
        let index = slot_after(after, siblings.iter().map(|s| s.id));
        let lower = index.checked_sub(1).map(|i| &siblings[i].order);
        if let Some(key) = OrderKey::between(lower, siblings.get(index).map(|s| &s.order)) {
            return key;
        }
        let keys = OrderKey::sequence(siblings.len() + 1);
        for (i, mut sibling) in siblings.into_iter().enumerate() {
            sibling.order = keys[if i >= index { i + 1 } else { i }].clone();
            sibling.modified_at = now;
            self.record(change, sibling);
        }
        keys[index].clone()
    }

    /// Where a space goes: the agent space after every other, any other space ahead of it.
    fn placement(
        &self,
        after: Option<Uuid>,
        siblings: &[SpaceRecord],
        is_agent: bool,
    ) -> Option<Uuid> {
        if is_agent {
            return siblings.last().map(|s| s.id);
        }
        match after {
            Some(a) if self.space(a).is_some_and(|s| is_agent_icon(&s.icon)) => siblings
                .iter()
                .rev()
                .find(|s| !is_agent_icon(&s.icon))
                .map(|s| s.id),
            _ => after,
        }
    }

    fn renumber_spaces(
        &mut self,
        siblings: &[SpaceRecord],
        after: Option<Uuid>,
        change: &mut Change,
        now: Date,
    ) -> OrderKey {
        let index = slot_after(after, siblings.iter().map(|s| s.id));
        let keys = OrderKey::sequence(siblings.len() + 1);
        for (i, sibling) in siblings.iter().enumerate() {
            let mut renumbered = sibling.clone();
            renumbered.order = keys[if i >= index { i + 1 } else { i }].clone();
            renumbered.modified_at = now;
            self.record_space(change, renumbered);
        }
        keys[index].clone()
    }

    fn can_place(&self, root: &Item, entry_items: &[Item], height: usize, parent: &Parent) -> bool {
        // A closed trail never goes back into favourites or pinned: trails live in Tabs only.
        let holds_trail = entry_items.iter().any(|r| {
            !r.is_folder()
                && entry_items
                    .iter()
                    .any(|c| c.parent == Parent::Folder { item_id: r.id })
        });
        match parent {
            Parent::Favorites { space_id } => {
                !root.is_folder() && !holds_trail && self.space(*space_id).is_some()
            }
            Parent::Pinned { space_id } => !holds_trail && self.space(*space_id).is_some(),
            Parent::Tabs { space_id } => self.space(*space_id).is_some(),
            Parent::Folder { item_id } => {
                if !self.accepts(root.is_folder(), *item_id) {
                    return false;
                }
                let Some((folders, section)) = self.folder_chain(*item_id) else {
                    return false;
                };
                if holds_trail && is_synced(&section) {
                    return false;
                }
                folders.len() + 1 + height <= Self::MAX_FOLDER_DEPTH
            }
        }
    }

    fn height(root_id: Uuid, records: &[Item]) -> usize {
        let folders: HashSet<Uuid> = records
            .iter()
            .filter(|r| r.is_folder())
            .map(|r| r.id)
            .collect();
        let mut groups: HashMap<Parent, Vec<&Item>> = HashMap::new();
        for r in records {
            groups.entry(r.parent.clone()).or_default().push(r);
        }
        nesting_height(root_id, &|id| folders.contains(&id), &groups)
    }
}

/// The insertion index right after `after` among `ids`; 0 when `after` is `None` or absent.
fn slot_after(after: Option<Uuid>, mut ids: impl Iterator<Item = Uuid>) -> usize {
    after
        .and_then(|a| ids.position(|id| id == a))
        .map_or(0, |i| i + 1)
}

fn space_key(after: Option<Uuid>, siblings: &[SpaceRecord]) -> Option<OrderKey> {
    let index = slot_after(after, siblings.iter().map(|s| s.id));
    let lower = index.checked_sub(1).map(|i| &siblings[i].order);
    OrderKey::between(lower, siblings.get(index).map(|s| &s.order))
}

fn new_item(
    id: Uuid,
    parent: Parent,
    order: OrderKey,
    kind: ItemKind,
    custom_title: Option<String>,
    now: Date,
) -> Item {
    Item {
        id,
        parent,
        order,
        kind,
        custom_title,
        custom_icon: None,
        modified_at: now,
        deleted_at: None,
        live: None,
        origin_space: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;
    use TreeError::*;

    fn folder(id: Uuid) -> Parent {
        Parent::Folder { item_id: id }
    }

    #[test]
    fn create_places_after_sibling() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let a = f.tab("a", &tabs);
        f.tab("c", &tabs);
        f.tab_after("b", &tabs, Some(a));
        f.tree
            .create_tab(
                Uuid::new_v4(),
                url("first"),
                "first",
                tabs.clone(),
                None,
                FIXED_NOW,
            )
            .unwrap();
        assert_eq!(f.titles(&tabs), ["first", "a", "b", "c"]);
        check_invariants(&f.tree);
    }

    #[test]
    fn scope_follows_section() {
        let mut f = Fixture::new();
        let pinned_folder = f.folder(
            "F",
            &Parent::Pinned {
                space_id: f.space_a,
            },
        );
        let in_pinned = f.tab("x", &folder(pinned_folder));
        let regular = f.tab(
            "y",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        let favorite = f.tab(
            "z",
            &Parent::Favorites {
                space_id: f.space_a,
            },
        );
        assert_eq!(f.tree.scope(in_pinned), Scope::Synced);
        assert_eq!(f.tree.scope(favorite), Scope::Synced);
        assert_eq!(f.tree.scope(regular), Scope::Device);
        for id in [favorite, regular, in_pinned] {
            assert_eq!(f.tree.space_id_of(id), Some(f.space_a));
        }
        // Moving the folder into the tabs section moves its subtree into the device scope.
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        f.tree
            .move_item(pinned_folder, tabs, None, None, FIXED_NOW)
            .unwrap();
        assert_eq!(f.tree.scope(in_pinned), Scope::Device);
        check_invariants(&f.tree);
    }

    #[test]
    fn pin_sets_home_url_from_current_page() {
        let mut f = Fixture::new();
        let t = f.tab(
            "start",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        let pinned = Parent::Pinned {
            space_id: f.space_a,
        };
        f.tree
            .move_item(t, pinned, None, Some(url("now")), FIXED_NOW)
            .unwrap();
        assert_eq!(f.tree.item(t).unwrap().url(), Some(&url("now")));
        // A move inside the same scope keeps the home URL.
        let favorites = Parent::Favorites {
            space_id: f.space_a,
        };
        f.tree
            .move_item(t, favorites, None, Some(url("elsewhere")), FIXED_NOW)
            .unwrap();
        assert_eq!(f.tree.item(t).unwrap().url(), Some(&url("now")));
    }

    #[test]
    fn rejects_cycles_depth_and_favorite_folders() {
        let mut f = Fixture::new();
        let mut parent = Parent::Pinned {
            space_id: f.space_a,
        };
        let mut folders = Vec::new();
        for i in 0..TabTree::MAX_FOLDER_DEPTH {
            let id = f.folder(&format!("f{i}"), &parent);
            folders.push(id);
            parent = folder(id);
        }
        let before = f.tree.clone();
        let t = &mut f.tree;
        let n = FIXED_NOW;
        assert_eq!(
            t.create_folder(Uuid::new_v4(), "six", parent.clone(), None, None, n),
            Err(TooDeep)
        );
        assert_eq!(
            t.move_item(folders[0], folder(folders[3]), None, None, n),
            Err(Cycle)
        );
        assert_eq!(
            t.move_item(folders[2], folder(folders[2]), None, None, n),
            Err(Cycle)
        );
        let fav = Parent::Favorites {
            space_id: f.space_a,
        };
        assert_eq!(
            t.move_item(folders[4], fav, None, None, n),
            Err(FolderInFavorites)
        );
        let nowhere = Parent::Tabs {
            space_id: Uuid::new_v4(),
        };
        assert_eq!(
            t.create_tab(Uuid::new_v4(), url("x"), "x", nowhere, None, n),
            Err(MissingSpace)
        );
        assert!(f.tree == before);

        // A tab may sit in the deepest folder; a two-level folder may not move under level 4.
        assert!(
            f.tree
                .create_tab(Uuid::new_v4(), url("deep"), "deep", parent, None, FIXED_NOW)
                .is_ok()
        );
        let shallow = f.folder(
            "s",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        f.folder("s2", &folder(shallow));
        assert_eq!(
            f.tree
                .move_item(shallow, folder(folders[3]), None, None, FIXED_NOW),
            Err(TooDeep)
        );
        assert!(
            f.tree
                .move_item(shallow, folder(folders[2]), None, None, FIXED_NOW)
                .is_ok()
        );
        check_invariants(&f.tree);
    }

    #[test]
    fn close_tombstones_synced_and_removes_device() {
        let mut f = Fixture::new();
        let pf = f.folder(
            "F",
            &Parent::Pinned {
                space_id: f.space_a,
            },
        );
        let child = f.tab("c", &folder(pf));
        let regular = f.tab(
            "r",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );

        let (_, entry) = f.tree.close(pf, false, FIXED_NOW).unwrap();
        assert_eq!(
            entry.items.iter().map(|i| i.id).collect::<Vec<_>>(),
            [pf, child]
        );
        assert_eq!(f.tree.raw_item(pf).unwrap().deleted_at, Some(FIXED_NOW));
        assert_eq!(f.tree.raw_item(child).unwrap().deleted_at, Some(FIXED_NOW));
        assert!(f.tree.item(child).is_none());

        f.tree.close(regular, false, FIXED_NOW).unwrap();
        assert!(f.tree.raw_item(regular).is_none());
        check_invariants(&f.tree);
    }

    #[test]
    fn reopen_returns_to_original_place_or_falls_back() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let tabs_b = Parent::Tabs {
            space_id: f.space_b,
        };
        let fo = f.folder("F", &tabs);
        let a = f.tab("a", &folder(fo));
        let b = f.tab("b", &folder(fo));
        f.tab("c", &folder(fo));

        let (_, closed_b) = f.tree.close(b, false, FIXED_NOW).unwrap();
        f.tree.reopen(&closed_b, tabs.clone(), FIXED_NOW).unwrap();
        assert_eq!(f.titles(&folder(fo)), ["a", "b", "c"]);

        // Folder deleted since: the tab returns to the root of the folder's section.
        let (_, closed_a) = f.tree.close(a, false, FIXED_NOW).unwrap();
        f.tree.close(fo, false, FIXED_NOW).unwrap();
        f.tree.reopen(&closed_a, tabs_b, FIXED_NOW).unwrap();
        assert_eq!(f.tree.item(a).unwrap().parent, tabs);

        // Space deleted since: the fallback parent.
        let p = f.tab(
            "p",
            &Parent::Pinned {
                space_id: f.space_b,
            },
        );
        let (_, closed_p) = f.tree.close(p, false, FIXED_NOW).unwrap();
        f.tree.delete_space(f.space_b, FIXED_NOW).unwrap();
        f.tree.reopen(&closed_p, tabs.clone(), FIXED_NOW).unwrap();
        assert_eq!(f.tree.item(p).unwrap().parent, tabs);
        assert_eq!(f.tree.item(p).unwrap().deleted_at, None);
        check_invariants(&f.tree);
    }

    #[test]
    fn delete_space_closes_favorites_pinned_and_tabs() {
        let mut f = Fixture::new();
        let b = f.space_b;
        f.tab("fav", &Parent::Favorites { space_id: b });
        f.tab("p", &Parent::Pinned { space_id: b });
        f.tab("t", &Parent::Tabs { space_id: b });
        let (_, closed) = f.tree.delete_space(b, FIXED_NOW).unwrap();
        assert_eq!(closed.len(), 3);
        assert!(f.tree.space(b).is_none());
        assert!(f.tree.favorites(b).is_empty());
        assert_eq!(
            f.tree.delete_space(f.space_a, FIXED_NOW).unwrap_err(),
            LastSpace
        );
        check_invariants(&f.tree);
    }

    #[test]
    fn favorites_are_per_space() {
        let mut f = Fixture::new();
        let a = f.tab(
            "a",
            &Parent::Favorites {
                space_id: f.space_a,
            },
        );
        let b = f.tab(
            "b",
            &Parent::Favorites {
                space_id: f.space_b,
            },
        );
        let ids = |t: &TabTree, s| t.favorites(s).iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(&f.tree, f.space_a), [a]);
        assert_eq!(ids(&f.tree, f.space_b), [b]);

        // Moving a favourite to the other space's grid stays in the synced scope.
        let fav_b = Parent::Favorites {
            space_id: f.space_b,
        };
        f.tree
            .move_item(a, fav_b, Some(b), Some(url("cur")), FIXED_NOW)
            .unwrap();
        assert!(ids(&f.tree, f.space_a).is_empty());
        assert_eq!(ids(&f.tree, f.space_b), [b, a]);
        assert_eq!(f.tree.item(a).unwrap().url(), Some(&url("a")));
        assert_eq!(f.tree.space_id_of(a), Some(f.space_b));
        check_invariants(&f.tree);
    }

    #[test]
    fn move_space_reorders() {
        let mut f = Fixture::new();
        let (a, b) = (f.space_a, f.space_b);
        let order = |t: &TabTree| t.ordered_spaces().iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(order(&f.tree), [a, b]);
        f.tree.move_space(b, None, FIXED_NOW).unwrap();
        assert_eq!(order(&f.tree), [b, a]);
        f.tree.move_space(b, Some(a), FIXED_NOW).unwrap();
        assert_eq!(order(&f.tree), [a, b]);
        assert_eq!(
            f.tree.move_space(Uuid::new_v4(), None, FIXED_NOW),
            Err(MissingSpace)
        );
    }

    #[test]
    fn rename_trims_and_clears() {
        let mut f = Fixture::new();
        let t = f.tab(
            "page",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        f.tree.rename(t, Some("  Mine  "), FIXED_NOW).unwrap();
        assert_eq!(f.tree.item(t).unwrap().display_title(), "Mine");
        f.tree.rename(t, Some("   "), FIXED_NOW).unwrap();
        assert_eq!(f.tree.item(t).unwrap().custom_title, None);
        assert_eq!(f.tree.item(t).unwrap().display_title(), "page");
        assert!(f.tree.rename(t, None, FIXED_NOW).unwrap().is_empty());
    }

    #[test]
    fn set_url_and_title_record_only_real_changes() {
        let mut f = Fixture::new();
        let t = f.tab(
            "page",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        assert!(
            f.tree
                .set_url(t, url("page"), FIXED_NOW)
                .unwrap()
                .is_empty()
        );
        assert!(
            !f.tree
                .set_url(t, url("other"), FIXED_NOW)
                .unwrap()
                .is_empty()
        );
        assert!(
            !f.tree
                .set_page_title(t, "Other", FIXED_NOW)
                .unwrap()
                .is_empty()
        );
        assert_eq!(f.tree.item(t).unwrap().display_title(), "Other");
        let fo = f.folder(
            "F",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        assert_eq!(f.tree.set_url(fo, url("x"), FIXED_NOW), Err(NotATab));
    }

    #[test]
    fn renumbers_when_keys_collide() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let a = f.tab("a", &tabs);
        let b = f.tab("b", &tabs);
        // Force equal keys, as a merge from two devices could produce.
        let shared = f.tree.item(a).unwrap().order.clone();
        f.tree.raw_item_mut(b).unwrap().order = shared;
        let before = f.tree.clone();
        let first = f.tree.children(&tabs)[0].id;
        let change = f
            .tree
            .create_tab(
                Uuid::new_v4(),
                url("mid"),
                "mid",
                tabs.clone(),
                Some(first),
                FIXED_NOW,
            )
            .unwrap();
        let kids = f.tree.children(&tabs);
        assert_eq!(kids.len(), 3);
        assert_eq!(
            kids.iter().map(|i| &i.order).collect::<HashSet<_>>().len(),
            3
        );
        f.tree.apply(change);
        assert!(f.tree == before);
    }

    /// Random edits never break a rule, a failed edit changes nothing, and every change undoes
    /// and redoes exactly.
    #[test]
    fn random_edits_keep_rules_and_undo() {
        for seed in [1, 2, 3, 42, 2026] {
            let (_, stats) = random_edits(seed, 1_000);
            assert!(
                stats.applied > 400,
                "only {} edits succeeded",
                stats.applied
            );
            assert!(
                stats.deepest >= 3,
                "nesting only reached depth {}",
                stats.deepest
            );
            assert!(
                stats.trails_seen > 50,
                "trails formed after only {} edits",
                stats.trails_seen
            );
        }
    }

    #[test]
    fn first_launch_has_one_space_with_one_tab() {
        let tree = TabTree::first_launch("Personal", url("home"), FIXED_NOW);
        check_invariants(&tree);
        let spaces = tree.ordered_spaces();
        assert_eq!(spaces.len(), 1);
        assert_eq!(spaces[0].name, "Personal");
        assert_eq!(
            tree.children(&Parent::Tabs {
                space_id: spaces[0].id
            })
            .len(),
            1
        );
    }

    #[test]
    fn first_launch_space_wears_the_onyx_theme() {
        let tree = TabTree::first_launch("Personal", url("home"), FIXED_NOW);
        let space = tree.ordered_spaces()[0];
        assert_eq!(space.accent_hex, ONYX_ACCENT);
        assert_eq!(space.theme, Some(crate::theme::presets::onyx_theme()));
    }

    #[test]
    fn adopt_onyx_theme_only_touches_an_untouched_lone_default() {
        let old = |tree: &mut TabTree| {
            let id = tree.ordered_spaces()[0].id;
            tree.set_space_theme(id, None, FIXED_NOW).unwrap();
            tree.update_space(id, None, None, Some("#7c7c7c"), FIXED_NOW)
                .unwrap();
            id
        };
        let mut tree = TabTree::first_launch("Personal", url("home"), FIXED_NOW);
        let id = old(&mut tree);
        assert!(tree.adopt_onyx_theme(FIXED_NOW));
        assert_eq!(
            tree.space(id).unwrap().theme,
            Some(crate::theme::presets::onyx_theme())
        );
        assert_eq!(tree.space(id).unwrap().accent_hex, ONYX_ACCENT);
        // Idempotent, and a theme cleared afterwards stays cleared.
        assert!(!tree.adopt_onyx_theme(FIXED_NOW));
        tree.set_space_theme(id, None, FIXED_NOW).unwrap();
        assert!(!tree.adopt_onyx_theme(FIXED_NOW));
        assert_eq!(tree.space(id).unwrap().theme, None);

        // A user's own theme is never overwritten.
        let mut tree = TabTree::first_launch("Personal", url("home"), FIXED_NOW);
        let id = old(&mut tree);
        let mine = crate::theme::SpaceTheme::default();
        tree.set_space_theme(id, Some(mine.clone()), FIXED_NOW)
            .unwrap();
        assert!(!tree.adopt_onyx_theme(FIXED_NOW));
        assert_eq!(tree.space(id).unwrap().theme, Some(mine));

        // A chosen accent, or a second space, leaves it alone.
        let mut tree = TabTree::first_launch("Personal", url("home"), FIXED_NOW);
        let id = old(&mut tree);
        tree.update_space(id, None, None, Some("#123456"), FIXED_NOW)
            .unwrap();
        assert!(!tree.adopt_onyx_theme(FIXED_NOW));
        tree.update_space(id, None, None, Some("#7C7C7C"), FIXED_NOW)
            .unwrap();
        tree.create_space(Uuid::new_v4(), "Work", "house", "#7C7C7C", None, FIXED_NOW)
            .unwrap();
        assert!(!tree.adopt_onyx_theme(FIXED_NOW));
    }

    // MARK: - Trails

    #[test]
    fn only_tabs_section_tabs_hold_tabs() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let parent = f.tab("parent", &tabs);
        assert!(f.tree.can_take_child(parent));
        let child = f.tab("child", &folder(parent));
        assert!(f.tree.has_children(parent));
        assert_eq!(f.tree.scope(child), Scope::Device);
        assert_eq!(f.tree.space_id_of(child), Some(f.space_a));
        assert_eq!(f.tree.trail_parent(child), Some(parent));
        assert_eq!(f.tree.trail_parent(parent), None);

        let n = FIXED_NOW;
        assert_eq!(
            f.tree
                .create_folder(Uuid::new_v4(), "f", folder(parent), None, None, n),
            Err(FolderInTab)
        );
        let pinned = f.tab(
            "pinned",
            &Parent::Pinned {
                space_id: f.space_a,
            },
        );
        assert_eq!(
            f.tree
                .create_tab(Uuid::new_v4(), url("x"), "x", folder(pinned), None, n),
            Err(ChildOutsideTabs)
        );
        assert!(!f.tree.can_take_child(pinned));
        let favorite = f.tab(
            "fav",
            &Parent::Favorites {
                space_id: f.space_a,
            },
        );
        assert_eq!(
            f.tree
                .create_tab(Uuid::new_v4(), url("x"), "x", folder(favorite), None, n),
            Err(ChildOutsideTabs)
        );
        // A tab inside a folder in the Tabs section still counts as the Tabs section.
        let fo = f.folder("folder", &tabs);
        let in_folder = f.tab("in folder", &folder(fo));
        assert_eq!(f.tree.trail_parent(in_folder), None);
        f.tab("grandchild", &folder(in_folder));
        check_invariants(&f.tree);
    }

    #[test]
    fn trails_count_toward_depth() {
        let mut f = Fixture::new();
        let mut host = f.tab(
            "0",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        for level in 1..=TabTree::MAX_FOLDER_DEPTH {
            host = f.tab(&level.to_string(), &folder(host));
        }
        // A tab may sit five levels deep, as in folders; a sixth level is refused.
        assert!(!f.tree.can_take_child(host));
        let r = f.tree.create_tab(
            Uuid::new_v4(),
            url("deep"),
            "deep",
            folder(host),
            None,
            FIXED_NOW,
        );
        assert_eq!(r, Err(TooDeep));
        check_invariants(&f.tree);
    }

    #[test]
    fn close_promotes_children_in_order() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        f.tab("before", &tabs);
        let parent = f.tab("parent", &tabs);
        f.tab("after", &tabs);
        for name in ["one", "two", "three"] {
            f.tab(name, &folder(parent));
        }
        let grand = f.tree.children(&folder(parent))[1].id;
        f.tab("grand", &folder(grand));

        let (change, entry) = f.tree.close(parent, true, FIXED_NOW).unwrap();
        assert_eq!(f.titles(&tabs), ["before", "one", "two", "three", "after"]);
        assert_eq!(f.titles(&folder(grand)), ["grand"]);
        assert_eq!(
            entry.items.iter().map(|i| i.id).collect::<Vec<_>>(),
            [parent]
        );
        check_invariants(&f.tree);

        // Undo puts the trail back exactly.
        f.tree.apply(change);
        assert_eq!(f.titles(&folder(parent)), ["one", "two", "three"]);
        check_invariants(&f.tree);
    }

    #[test]
    fn close_without_promotion_takes_the_trail() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let parent = f.tab("parent", &tabs);
        f.tab("child", &folder(parent));
        let (_, entry) = f.tree.close(parent, false, FIXED_NOW).unwrap();
        assert_eq!(entry.items.len(), 2);
        assert!(f.tree.children(&tabs).is_empty());

        // Reopen brings the whole trail back.
        f.tree.reopen(&entry, tabs, FIXED_NOW).unwrap();
        assert_eq!(f.titles(&folder(parent)), ["child"]);
        check_invariants(&f.tree);
    }

    #[test]
    fn pinning_a_parent_leaves_its_children() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let pinned = Parent::Pinned {
            space_id: f.space_a,
        };
        let parent = f.tab("parent", &tabs);
        f.tab("after", &tabs);
        f.tab("child", &folder(parent));

        f.tree
            .move_item(parent, pinned.clone(), None, Some(url("cur")), FIXED_NOW)
            .unwrap();
        assert_eq!(f.titles(&pinned), ["parent"]);
        assert_eq!(f.titles(&tabs), ["child", "after"]);
        check_invariants(&f.tree);

        // Into a folder in the pinned section, the same.
        let trail = f.tab("trail", &tabs);
        f.tab("leaf", &folder(trail));
        let pf = f.folder("pf", &pinned);
        f.tree
            .move_item(trail, folder(pf), None, None, FIXED_NOW)
            .unwrap();
        assert!(f.tree.children(&folder(trail)).is_empty());
        assert!(f.titles(&tabs).contains(&"leaf".to_owned()));
        check_invariants(&f.tree);

        // A folder carrying a trail flattens it on the way into pinned.
        let fo = f.folder("folder", &tabs);
        let inner = f.tab("inner", &folder(fo));
        let deep = f.tab("deep", &folder(inner));
        f.tab("deeper", &folder(deep));
        f.tab("sibling", &folder(fo));
        f.tree.move_item(fo, pinned, None, None, FIXED_NOW).unwrap();
        assert_eq!(
            f.titles(&folder(fo)),
            ["inner", "deep", "deeper", "sibling"]
        );
        check_invariants(&f.tree);
    }

    #[test]
    fn moving_a_trail_within_tabs_carries_it() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let parent = f.tab("parent", &tabs);
        f.tab("child", &folder(parent));
        let fo = f.folder("folder", &tabs);
        f.tree
            .move_item(parent, folder(fo), None, None, FIXED_NOW)
            .unwrap();
        assert_eq!(f.titles(&folder(parent)), ["child"]);
        // A tab cannot move under its own child.
        let child = f.tree.children(&folder(parent))[0].id;
        assert_eq!(
            f.tree
                .move_item(parent, folder(child), None, None, FIXED_NOW),
            Err(Cycle)
        );
        check_invariants(&f.tree);
    }

    #[test]
    fn keep_awake_toggles_undoes_and_round_trips() {
        let mut f = Fixture::new();
        let before = f.tree.clone();
        assert!(!f.tree.space(f.space_a).unwrap().keep_awake);
        let change = f
            .tree
            .set_space_keep_awake(f.space_a, true, FIXED_NOW)
            .unwrap();
        assert!(f.tree.space(f.space_a).unwrap().keep_awake);
        assert!(
            f.tree
                .set_space_keep_awake(f.space_a, true, FIXED_NOW)
                .unwrap()
                .is_empty()
        );
        let json = serde_json::to_string(f.tree.space(f.space_a).unwrap()).unwrap();
        assert!(json.contains("keepAwake"));
        f.tree.apply(change);
        assert!(f.tree == before);
        let json = serde_json::to_string(f.tree.space(f.space_a).unwrap()).unwrap();
        assert!(!json.contains("keepAwake"));
    }

    #[test]
    fn set_space_theme_then_undo_restores_old_theme() {
        let mut f = Fixture::new();
        let before = f.tree.clone();
        let theme = crate::theme::SpaceTheme::default();
        let change = f
            .tree
            .set_space_theme(f.space_a, Some(theme.clone()), FIXED_NOW)
            .unwrap();
        assert_eq!(f.tree.space(f.space_a).unwrap().theme, Some(theme.clone()));
        // Setting the same theme again changes nothing.
        let same = f
            .tree
            .set_space_theme(f.space_a, Some(theme), FIXED_NOW)
            .unwrap();
        assert!(same.is_empty());
        f.tree.apply(change);
        assert!(f.tree == before);
        assert_eq!(
            f.tree.set_space_theme(Uuid::new_v4(), None, FIXED_NOW),
            Err(MissingSpace)
        );
    }

    // MARK: - Review focus 4: close, undo, reopen

    #[test]
    fn close_then_undo_restores_position() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        // The last tab in a space.
        let only = f.tab("only", &tabs);
        let before = f.tree.clone();
        let (change, _) = f.tree.close(only, false, FIXED_NOW).unwrap();
        assert!(f.tree.children(&tabs).is_empty());
        f.tree.apply(change);
        assert!(f.tree == before);

        // A tab in the middle comes back between its neighbours.
        f.tab("b", &tabs);
        f.tab_after("a", &tabs, None);
        let before = f.tree.clone();
        let (change, _) = f.tree.close(only, false, FIXED_NOW).unwrap();
        f.tree.apply(change);
        assert!(f.tree == before);
        assert_eq!(f.titles(&tabs), ["a", "only", "b"]);
    }

    #[test]
    fn close_folder_closes_children_and_reopen_restores_all() {
        let mut f = Fixture::new();
        for section in [
            Parent::Tabs {
                space_id: f.space_a,
            },
            Parent::Pinned {
                space_id: f.space_a,
            },
        ] {
            let fo = f.folder("F", &section);
            let inner = f.folder("inner", &folder(fo));
            f.tab("x", &folder(fo));
            f.tab("y", &folder(inner));
            let before = f.tree.clone();

            let (_, entry) = f.tree.close(fo, false, FIXED_NOW).unwrap();
            assert_eq!(entry.items.len(), 4);
            assert!(f.tree.children(&section).is_empty());
            assert!(entry.items.iter().all(|i| f.tree.item(i.id).is_none()));

            f.tree
                .reopen(
                    &entry,
                    Parent::Tabs {
                        space_id: f.space_b,
                    },
                    FIXED_NOW,
                )
                .unwrap();
            assert_eq!(f.titles(&section), ["F"]);
            assert_eq!(f.titles(&folder(fo)), ["inner", "x"]);
            assert_eq!(f.titles(&folder(inner)), ["y"]);
            for item in &before.items {
                let now = f.tree.item(item.id).unwrap();
                assert_eq!((&now.parent, &now.order), (&item.parent, &item.order));
            }
            check_invariants(&f.tree);
        }
    }

    #[test]
    fn closed_trail_never_reopens_into_pinned() {
        let mut f = Fixture::new();
        let parent = f.tab(
            "parent",
            &Parent::Tabs {
                space_id: f.space_b,
            },
        );
        f.tab("child", &folder(parent));
        let (_, entry) = f.tree.close(parent, false, FIXED_NOW).unwrap();
        f.tree.delete_space(f.space_b, FIXED_NOW).unwrap();
        let pinned = Parent::Pinned {
            space_id: f.space_a,
        };
        assert_eq!(f.tree.reopen(&entry, pinned, FIXED_NOW), Err(MissingParent));
    }

    #[test]
    fn reopening_a_cyclic_entry_fails_without_hanging() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let a = f.folder("a", &tabs);
        let b = f.folder("b", &folder(a));
        let (_, mut entry) = f.tree.close(a, false, FIXED_NOW).unwrap();
        // A corrupt file: a's parent is b, b's parent is a.
        entry.items[0].parent = folder(b);
        entry.section = folder(b);
        let other = f.folder("other", &tabs);
        assert_eq!(
            f.tree.reopen(&entry, folder(other), FIXED_NOW),
            Err(MissingParent)
        );
    }

    #[test]
    fn undo_of_undo_is_redo() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let a = f.tab("a", &tabs);
        let fo = f.folder("F", &tabs);
        let before = f.tree.clone();
        let change = f
            .tree
            .move_item(a, folder(fo), None, None, FIXED_NOW)
            .unwrap();
        let after = f.tree.clone();
        let redo = f.tree.apply(change);
        assert!(f.tree == before);
        let undo_again = f.tree.apply(redo);
        assert!(f.tree == after);
        f.tree.apply(undo_again);
        assert!(f.tree == before);
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]
        #[test]
        fn random_intents_keep_tree_valid(seed in proptest::prelude::any::<u64>(), steps in 1usize..=200) {
            let (mut tree, _) = random_edits(seed, steps);
            // `check_invariants` covers cycles, depth and live parents.
            check_invariants(&tree);
            proptest::prop_assert!(!tree.repair(FIXED_NOW), "repair found something to fix");
        }
    }
}
