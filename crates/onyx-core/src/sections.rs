//! Favourites (max count, shared grid), folder unpack and convert-to-space, and moving items
//! between spaces. Built on the step-2 intents; each merges their `Change`s into one.

use std::collections::HashSet;

use url::Url;
use uuid::Uuid;

use crate::changes::Change;
use crate::device::ClosedEntry;
use crate::model::{Date, Item, Parent, TreeError};
use crate::tree::{TabTree, is_agent_icon};

impl TabTree {
    /// The space whose grid holds `space`'s favourites: itself, or with sharing on the first live
    /// non-agent space.
    pub fn favorites_home(&self, space: Uuid, shared: bool) -> Option<Uuid> {
        if !shared {
            return self.space(space).map(|s| s.id);
        }
        self.ordered_spaces()
            .into_iter()
            .find(|s| !is_agent_icon(&s.icon))
            .map(|s| s.id)
    }

    fn favorite_with_url(&self, home: Uuid, url: &Url) -> Option<Uuid> {
        self.favorites(home)
            .into_iter()
            .find(|i| i.url() == Some(url))
            .map(|i| i.id)
    }

    fn check_room(&self, home: Uuid, max: usize) -> Result<(), TreeError> {
        self.space(home).ok_or(TreeError::MissingSpace)?;
        if self.favorites(home).len() >= max {
            return Err(TreeError::FavoritesFull);
        }
        Ok(())
    }

    /// Adds a favourite to `home`'s grid. A URL already there changes nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn add_favorite(
        &mut self,
        id: Uuid,
        url: Url,
        title: &str,
        home: Uuid,
        after: Option<Uuid>,
        max: usize,
        now: Date,
    ) -> Result<Change, TreeError> {
        if self.favorite_with_url(home, &url).is_some() {
            return Ok(Change::default());
        }
        self.check_room(home, max)?;
        self.create_tab(
            id,
            url,
            title,
            Parent::Favorites { space_id: home },
            after,
            now,
        )
    }

    /// Moves an existing tab into `home`'s grid, last.
    pub fn make_favorite(
        &mut self,
        item: Uuid,
        home: Uuid,
        max: usize,
        current_url: Option<Url>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let target = self.item(item).ok_or(TreeError::MissingItem)?;
        if target.is_folder() {
            return Err(TreeError::FolderInFavorites);
        }
        let grid = Parent::Favorites { space_id: home };
        if target.parent == grid {
            return Ok(Change::default());
        }
        self.check_room(home, max)?;
        let last = self.favorites(home).last().map(|i| i.id);
        self.move_item(item, grid, last, current_url, now)
    }

    /// Moves every live favourite into the shared home, in space order and then grid order,
    /// remembering where each came from. Later duplicates by URL are closed. Ignores the max so
    /// nothing is lost.
    pub fn share_favorites(&mut self, now: Date) -> Change {
        let mut change = Change::default();
        let Some(home) = self.favorites_home(Uuid::nil(), true) else {
            return change;
        };
        let spaces: Vec<Uuid> = self
            .ordered_spaces()
            .iter()
            .filter(|s| !is_agent_icon(&s.icon))
            .map(|s| s.id)
            .collect();
        let mut seen: HashSet<Url> = HashSet::new();
        for space in spaces {
            let ids: Vec<Uuid> = self.favorites(space).iter().map(|i| i.id).collect();
            for id in ids {
                let url = self.item(id).and_then(Item::url).cloned();
                if url.as_ref().is_some_and(|u| !seen.insert(u.clone())) {
                    if let Ok((c, _)) = self.close(id, false, now) {
                        change.merge(c);
                    }
                    continue;
                }
                if space == home {
                    continue;
                }
                let last = self.favorites(home).last().map(|i| i.id);
                let grid = Parent::Favorites { space_id: home };
                if let Ok(c) = self.move_item(id, grid, last, None, now) {
                    change.merge(c);
                    self.set_origin(id, Some(space), &mut change);
                }
            }
        }
        change
    }

    /// Sends each shared favourite back to the space it came from (user decision 3). Ones added
    /// while shared, or whose space is gone, stay in the home grid.
    pub fn unshare_favorites(&mut self, now: Date) -> Change {
        let mut change = Change::default();
        let Some(home) = self.favorites_home(Uuid::nil(), true) else {
            return change;
        };
        let ids: Vec<Uuid> = self.favorites(home).iter().map(|i| i.id).collect();
        for id in ids {
            let origin = self.item(id).and_then(|i| i.origin_space);
            if let Some(space) = origin.filter(|&s| s != home && self.space(s).is_some()) {
                let last = self.favorites(space).last().map(|i| i.id);
                let grid = Parent::Favorites { space_id: space };
                if let Ok(c) = self.move_item(id, grid, last, None, now) {
                    change.merge(c);
                }
            }
            self.set_origin(id, None, &mut change);
        }
        change
    }

    fn set_origin(&mut self, id: Uuid, origin: Option<Uuid>, change: &mut Change) {
        if let Some(mut item) = self.item(id).cloned()
            && item.origin_space != origin
        {
            item.origin_space = origin;
            self.record(change, item);
        }
    }

    /// Moves every favourite of `from` to the end of `to`'s grid; used before deleting the
    /// shared home space.
    pub fn rehome_favorites(&mut self, from: Uuid, to: Uuid, now: Date) -> Change {
        let mut change = Change::default();
        let ids: Vec<Uuid> = self.favorites(from).iter().map(|i| i.id).collect();
        for id in ids {
            let last = self.favorites(to).last().map(|i| i.id);
            if let Ok(c) = self.move_item(id, Parent::Favorites { space_id: to }, last, None, now) {
                change.merge(c);
            }
        }
        change
    }

    fn folder_record(&self, folder: Uuid) -> Result<Item, TreeError> {
        let item = self.item(folder).cloned().ok_or(TreeError::MissingItem)?;
        if !item.is_folder() {
            return Err(TreeError::NotAFolder);
        }
        Ok(item)
    }

    /// Moves a folder's children into its parent at its position, in order, then closes the
    /// empty folder.
    pub fn unpack_folder(
        &mut self,
        folder: Uuid,
        now: Date,
    ) -> Result<(Change, ClosedEntry), TreeError> {
        let record = self.folder_record(folder)?;
        let mut change = Change::default();
        let mut after = folder;
        for child in self.children_owned(&Parent::Folder { item_id: folder }) {
            match self.move_item(child.id, record.parent.clone(), Some(after), None, now) {
                Ok(c) => change.merge(c),
                Err(e) => {
                    self.apply(change);
                    return Err(e);
                }
            }
            after = child.id;
        }
        let (c, entry) = self.close(folder, false, now)?;
        change.merge(c);
        Ok((change, entry))
    }

    /// Turns a folder into a space named after it, right after the folder's space and in the
    /// same profile. Children keep their nesting, in Pinned if the folder was pinned, else Tabs.
    pub fn folder_to_space(
        &mut self,
        folder: Uuid,
        new_space: Uuid,
        now: Date,
    ) -> Result<Change, TreeError> {
        let record = self.folder_record(folder)?;
        let section = self.section_of(folder).ok_or(TreeError::MissingItem)?;
        let src = section.space_id().ok_or(TreeError::MissingSpace)?;
        let source = self.space(src).cloned().ok_or(TreeError::MissingSpace)?;
        let mut change = self.create_space(
            new_space,
            record.display_title(),
            "folder",
            &source.accent_hex,
            Some(src),
            now,
        )?;
        if let Some(mut space) = self.space(new_space).cloned() {
            space.data_store_id = self.store_of(src);
            self.record_space(&mut change, space);
        }
        let target = match section {
            Parent::Pinned { .. } => Parent::Pinned {
                space_id: new_space,
            },
            _ => Parent::Tabs {
                space_id: new_space,
            },
        };
        let mut after = None;
        for child in self.children_owned(&Parent::Folder { item_id: folder }) {
            match self.move_item(child.id, target.clone(), after, None, now) {
                Ok(c) => change.merge(c),
                Err(e) => {
                    self.apply(change);
                    return Err(e);
                }
            }
            after = Some(child.id);
        }
        let (c, _) = self.close(folder, false, now)?;
        change.merge(c);
        Ok(change)
    }

    /// Moves an item (and its subtree) to another space, into the same kind of section:
    /// a favourite to that space's favourites home, a pinned item to Pinned, anything in Tabs or
    /// inside a folder to the Tabs root, last.
    #[allow(clippy::too_many_arguments)]
    pub fn move_to_space(
        &mut self,
        item: Uuid,
        space: Uuid,
        shared_favorites: bool,
        max: usize,
        current_url: Option<Url>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let parent = self
            .item(item)
            .ok_or(TreeError::MissingItem)?
            .parent
            .clone();
        self.space(space).ok_or(TreeError::MissingSpace)?;
        let target = match parent {
            Parent::Favorites { .. } => {
                let home = self
                    .favorites_home(space, shared_favorites)
                    .ok_or(TreeError::MissingSpace)?;
                return self.make_favorite(item, home, max, current_url, now);
            }
            Parent::Pinned { .. } => Parent::Pinned { space_id: space },
            _ => Parent::Tabs { space_id: space },
        };
        if parent == target {
            return Ok(Change::default());
        }
        let last = self.children(&target).last().map(|i| i.id);
        self.move_item(item, target, last, current_url, now)
    }

    /// Folder levels a new child of `parent` sits inside (0 for a section).
    pub fn folder_depth(&self, parent: &Parent) -> usize {
        match parent {
            Parent::Folder { item_id } => {
                self.folder_chain(*item_id).map_or(0, |(f, _)| f.len() + 1)
            }
            _ => 0,
        }
    }

    /// Items under a folder (whole subtree, tree order) whose title or URL host and path
    /// contain `query`, ignoring case.
    pub fn search_folder(&self, folder: Uuid, query: &str) -> Vec<Uuid> {
        let q = query.trim().to_lowercase();
        self.subtree(folder)
            .into_iter()
            .skip(1)
            .filter(|&id| {
                let Some(item) = self.item(id) else {
                    return false;
                };
                let place = item
                    .url()
                    .map(|u| format!("{}{}", u.host_str().unwrap_or(""), u.path()))
                    .unwrap_or_default();
                item.display_title().to_lowercase().contains(&q)
                    || place.to_lowercase().contains(&q)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    fn favs(f: &Fixture, space: Uuid) -> Vec<String> {
        f.titles(&Parent::Favorites { space_id: space })
    }

    const A: bool = true;
    const B: bool = false;

    /// Adds a favourite at the end of space A (`true`) or B.
    fn add(f: &mut Fixture, in_a: bool, name: &str) -> Result<Change, TreeError> {
        let space = if in_a { f.space_a } else { f.space_b };
        f.tree.add_favorite(
            Uuid::new_v4(),
            url(name),
            name,
            space,
            f.tree.favorites(space).last().map(|i| i.id),
            12,
            FIXED_NOW,
        )
    }

    #[test]
    fn thirteenth_favorite_is_refused() {
        let mut f = Fixture::new();
        for n in 0..12 {
            add(&mut f, A, &format!("f{n}")).unwrap();
        }
        let before = f.tree.clone();
        assert_eq!(add(&mut f, A, "f12"), Err(TreeError::FavoritesFull));
        assert!(f.tree == before);
        let tab = f.tab(
            "t",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        assert_eq!(
            f.tree.make_favorite(tab, f.space_a, 12, None, FIXED_NOW),
            Err(TreeError::FavoritesFull)
        );
    }

    #[test]
    fn duplicate_favorite_is_a_no_op() {
        let mut f = Fixture::new();
        add(&mut f, A, "x").unwrap();
        assert!(add(&mut f, A, "x").unwrap().is_empty());
        assert_eq!(favs(&f, f.space_a), ["x"]);
    }

    #[test]
    fn shared_home_is_first_live_space() {
        let mut f = Fixture::new();
        assert_eq!(f.tree.favorites_home(f.space_b, false), Some(f.space_b));
        assert_eq!(f.tree.favorites_home(f.space_b, true), Some(f.space_a));
        let agent = Uuid::new_v4();
        f.tree
            .create_space(agent, "Agent", "nook.agent:x", "#000", None, FIXED_NOW)
            .unwrap();
        f.tree.delete_space(f.space_a, FIXED_NOW).unwrap();
        assert_eq!(f.tree.favorites_home(f.space_a, true), Some(f.space_b));
    }

    #[test]
    fn share_favorites_merges_and_dedupes() {
        let mut f = Fixture::new();
        for n in ["x", "y"] {
            add(&mut f, A, n).unwrap();
        }
        for n in ["y", "z"] {
            add(&mut f, B, n).unwrap();
        }
        let b_y = f.tree.favorites(f.space_b)[0].id;
        let before = f.tree.clone();
        let change = f.tree.share_favorites(FIXED_NOW);
        assert_eq!(favs(&f, f.space_a), ["x", "y", "z"]);
        assert!(favs(&f, f.space_b).is_empty());
        assert!(f.tree.raw_item(b_y).unwrap().deleted_at.is_some());
        check_invariants(&f.tree);
        f.tree.apply(change);
        assert!(f.tree == before);
        assert_eq!(favs(&f, f.space_b), ["y", "z"]);
    }

    #[test]
    fn unshare_returns_favorites_to_their_space() {
        let mut f = Fixture::new();
        add(&mut f, A, "x").unwrap();
        add(&mut f, B, "z").unwrap();
        f.tree.share_favorites(FIXED_NOW);
        add(&mut f, A, "new").unwrap();
        let before = f.tree.clone();
        let change = f.tree.unshare_favorites(FIXED_NOW);
        assert_eq!(favs(&f, f.space_a), ["x", "new"]);
        assert_eq!(favs(&f, f.space_b), ["z"]);
        assert!(f.tree.items.iter().all(|i| i.origin_space.is_none()));
        f.tree.apply(change);
        assert!(f.tree == before);
    }

    #[test]
    fn rehome_keeps_shared_favorites_when_home_is_deleted() {
        let mut f = Fixture::new();
        add(&mut f, A, "x").unwrap();
        add(&mut f, A, "y").unwrap();
        f.tree.rehome_favorites(f.space_a, f.space_b, FIXED_NOW);
        f.tree.delete_space(f.space_a, FIXED_NOW).unwrap();
        let home = f.tree.favorites_home(f.space_b, true).unwrap();
        assert_eq!(home, f.space_b);
        assert_eq!(favs(&f, home), ["x", "y"]);
    }

    #[test]
    fn unpack_keeps_order_and_position() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        f.tab("t1", &tabs);
        let folder = f.folder("F", &tabs);
        f.tab("a", &Parent::Folder { item_id: folder });
        f.tab("b", &Parent::Folder { item_id: folder });
        f.tab("t2", &tabs);
        let before = f.tree.clone();
        let (change, entry) = f.tree.unpack_folder(folder, FIXED_NOW).unwrap();
        assert_eq!(f.titles(&tabs), ["t1", "a", "b", "t2"]);
        assert_eq!(entry.items.len(), 1);
        check_invariants(&f.tree);
        f.tree.apply(change);
        assert!(f.tree == before);
        let t1 = f.tree.children(&tabs)[0].id;
        assert_eq!(
            f.tree.unpack_folder(t1, FIXED_NOW).map(|_| ()),
            Err(TreeError::NotAFolder)
        );
    }

    #[test]
    fn folder_to_space_joins_same_profile_and_keeps_section() {
        let mut f = Fixture::new();
        f.tree
            .update_space(f.space_a, None, None, Some("#1E90FF"), FIXED_NOW)
            .unwrap();
        f.tree
            .set_profile(f.space_a, Some(f.space_b), None, FIXED_NOW)
            .unwrap();
        let pinned = Parent::Pinned {
            space_id: f.space_a,
        };
        let folder = f.folder("Work", &pinned);
        let inner = f.folder("Inner", &Parent::Folder { item_id: folder });
        f.tab("deep", &Parent::Folder { item_id: inner });
        f.tab("top", &Parent::Folder { item_id: folder });
        let before = f.tree.clone();
        let new = Uuid::new_v4();
        let change = f.tree.folder_to_space(folder, new, FIXED_NOW).unwrap();
        let space = f.tree.space(new).unwrap();
        assert_eq!(space.name, "Work");
        assert_eq!(space.icon, "folder");
        assert_eq!(space.accent_hex, "#1E90FF");
        assert_eq!(f.tree.store_of(new), f.tree.store_of(f.space_a));
        let order: Vec<Uuid> = f.tree.ordered_spaces().iter().map(|s| s.id).collect();
        assert_eq!(order, [f.space_a, new, f.space_b]);
        let new_pinned = Parent::Pinned { space_id: new };
        assert_eq!(f.titles(&new_pinned), ["Inner", "top"]);
        assert_eq!(f.titles(&Parent::Folder { item_id: inner }), ["deep"]);
        assert!(f.tree.item(folder).is_none());
        check_invariants(&f.tree);
        f.tree.apply(change);
        assert!(f.tree == before);
    }

    #[test]
    fn move_to_space_maps_sections() {
        let mut f = Fixture::new();
        let (a, b) = (f.space_a, f.space_b);
        add(&mut f, A, "fav").unwrap();
        let fav = f.tree.favorites(a)[0].id;
        let pin = f.tab("pin", &Parent::Pinned { space_id: a });
        let folder = f.folder("F", &Parent::Pinned { space_id: a });
        let child = f.tab("child", &Parent::Folder { item_id: folder });
        let nested = f.folder("N", &Parent::Folder { item_id: folder });
        f.tab("inside", &Parent::Folder { item_id: nested });
        let mv = |f: &mut Fixture, id| {
            f.tree
                .move_to_space(id, b, false, 12, None, FIXED_NOW)
                .unwrap()
        };
        mv(&mut f, fav);
        mv(&mut f, pin);
        mv(&mut f, child);
        mv(&mut f, nested);
        assert_eq!(favs(&f, b), ["fav"]);
        assert_eq!(f.titles(&Parent::Pinned { space_id: b }), ["pin"]);
        assert_eq!(f.titles(&Parent::Tabs { space_id: b }), ["child", "N"]);
        assert_eq!(f.titles(&Parent::Folder { item_id: nested }), ["inside"]);
        check_invariants(&f.tree);
        // With sharing on, a favourite goes to the shared home.
        let fav2 = f.tab("fav2", &Parent::Favorites { space_id: b });
        let c = f
            .tree
            .move_to_space(fav2, b, true, 12, None, FIXED_NOW)
            .unwrap();
        assert!(!c.is_empty());
        assert_eq!(favs(&f, a), ["fav2"]);
    }

    #[test]
    fn move_to_space_rejects_missing_space() {
        let mut f = Fixture::new();
        let t = f.tab(
            "t",
            &Parent::Tabs {
                space_id: f.space_a,
            },
        );
        let before = f.tree.clone();
        assert_eq!(
            f.tree
                .move_to_space(t, Uuid::new_v4(), false, 12, None, FIXED_NOW),
            Err(TreeError::MissingSpace)
        );
        assert!(f.tree == before);
    }

    #[test]
    fn search_folder_matches_titles_and_urls_in_subfolders() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let folder = f.folder("F", &tabs);
        let a = f.tab("Rust book", &Parent::Folder { item_id: folder });
        let sub = f.folder("Sub", &Parent::Folder { item_id: folder });
        let b = f.tab("other", &Parent::Folder { item_id: sub });
        f.tree
            .set_url(b, Url::parse("https://docs.rs/serde").unwrap(), FIXED_NOW)
            .unwrap();
        f.tab("rust outside", &tabs);
        assert_eq!(f.tree.search_folder(folder, "RUST"), [a]);
        assert_eq!(f.tree.search_folder(folder, "docs.rs/ser"), [b]);
        assert_eq!(f.tree.folder_depth(&tabs), 0);
        assert_eq!(f.tree.folder_depth(&Parent::Folder { item_id: sub }), 2);
    }
}
