//! Spaces and items with the rules that keep them a valid tree, ported from NookTabsCore's
//! `TabTree.swift` and `TabTree+Rows.swift`.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use crate::model::{Item, Parent, Row, Scope, SidebarSection, SpaceRecord};

/// Nook marks its agent space with this icon prefix; that space always sorts last.
const AGENT_ICON_PREFIX: &str = "nook.agent:";

pub(crate) fn is_agent_icon(icon: &str) -> bool {
    icon.starts_with(AGENT_ICON_PREFIX)
}

/// Spaces and items. Every mutation returns the `Change` that undoes it.
///
/// Records are kept in plain vectors in no particular order; ids are unique (`repair` drops
/// duplicates, keeping the first). Equality ignores vector order.
#[derive(Clone, Debug, Default)]
pub struct TabTree {
    pub spaces: Vec<SpaceRecord>,
    pub items: Vec<Item>,
}

impl PartialEq for TabTree {
    fn eq(&self, other: &Self) -> bool {
        fn by_id<T>(records: &[T], id: impl Fn(&T) -> Uuid) -> Vec<&T> {
            let mut out: Vec<&T> = records.iter().collect();
            out.sort_by_key(|r| id(r));
            out
        }
        by_id(&self.spaces, |s| s.id) == by_id(&other.spaces, |s| s.id)
            && by_id(&self.items, |i| i.id) == by_id(&other.items, |i| i.id)
    }
}

impl TabTree {
    pub const MAX_FOLDER_DEPTH: usize = 5;

    // MARK: - Raw records (tombstones included)

    pub(crate) fn raw_space(&self, id: Uuid) -> Option<&SpaceRecord> {
        self.spaces.iter().find(|s| s.id == id)
    }

    pub(crate) fn raw_item(&self, id: Uuid) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub(crate) fn raw_item_mut(&mut self, id: Uuid) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    /// Replaces the record with `id`, inserts `value`, or removes the record when `None`.
    pub(crate) fn set_item(&mut self, id: Uuid, value: Option<Item>) {
        let index = self.items.iter().position(|i| i.id == id);
        match (index, value) {
            (Some(i), Some(v)) => self.items[i] = v,
            (None, Some(v)) => self.items.push(v),
            (Some(i), None) => {
                self.items.remove(i);
            }
            (None, None) => {}
        }
    }

    pub(crate) fn set_space(&mut self, id: Uuid, value: Option<SpaceRecord>) {
        let index = self.spaces.iter().position(|s| s.id == id);
        match (index, value) {
            (Some(i), Some(v)) => self.spaces[i] = v,
            (None, Some(v)) => self.spaces.push(v),
            (Some(i), None) => {
                self.spaces.remove(i);
            }
            (None, None) => {}
        }
    }

    // MARK: - Lookup

    pub fn space(&self, id: Uuid) -> Option<&SpaceRecord> {
        self.raw_space(id).filter(|s| s.deleted_at.is_none())
    }

    pub fn item(&self, id: Uuid) -> Option<&Item> {
        self.raw_item(id).filter(|i| i.deleted_at.is_none())
    }

    /// Live spaces in display order; the agent space always sorts last.
    pub fn ordered_spaces(&self) -> Vec<&SpaceRecord> {
        let mut out: Vec<&SpaceRecord> = self
            .spaces
            .iter()
            .filter(|s| s.deleted_at.is_none())
            .collect();
        out.sort_by(|a, b| {
            (is_agent_icon(&a.icon), &a.order, a.id).cmp(&(is_agent_icon(&b.icon), &b.order, b.id))
        });
        out
    }

    /// Live children of a parent in display order (`order`, then `id`).
    pub fn children(&self, parent: &Parent) -> Vec<&Item> {
        let mut out: Vec<&Item> = self
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none() && &i.parent == parent)
            .collect();
        out.sort_by(|a, b| (&a.order, a.id).cmp(&(&b.order, b.id)));
        out
    }

    pub(crate) fn children_owned(&self, parent: &Parent) -> Vec<Item> {
        self.children(parent).into_iter().cloned().collect()
    }

    pub fn favorites(&self, space_id: Uuid) -> Vec<&Item> {
        self.children(&Parent::Favorites { space_id })
    }

    /// Live items grouped by parent, each group in display order. One pass for whole-tree reads.
    pub(crate) fn children_by_parent(&self) -> HashMap<Parent, Vec<&Item>> {
        let mut groups: HashMap<Parent, Vec<&Item>> = HashMap::new();
        for item in self.items.iter().filter(|i| i.deleted_at.is_none()) {
            groups.entry(item.parent.clone()).or_default().push(item);
        }
        for group in groups.values_mut() {
            group.sort_by(|a, b| (&a.order, a.id).cmp(&(&b.order, b.id)));
        }
        groups
    }

    // MARK: - Ancestry

    /// Ids of the folders and parent tabs from the item's parent up to the section, nearest
    /// first. `None` on a cycle or a missing parent. Follows tombstones.
    pub(crate) fn folder_chain(&self, id: Uuid) -> Option<(Vec<Uuid>, Parent)> {
        let mut folders = Vec::new();
        let mut visited = HashSet::from([id]);
        let mut parent = self.raw_item(id)?.parent.clone();
        while let Parent::Folder { item_id } = parent {
            if !visited.insert(item_id) {
                return None;
            }
            let folder = self.raw_item(item_id)?;
            folders.push(item_id);
            parent = folder.parent.clone();
        }
        Some((folders, parent))
    }

    /// The section an item ultimately belongs to.
    pub fn section_of(&self, id: Uuid) -> Option<Parent> {
        self.folder_chain(id).map(|(_, section)| section)
    }

    pub fn scope(&self, id: Uuid) -> Scope {
        match self.section_of(id) {
            Some(Parent::Favorites { .. } | Parent::Pinned { .. }) => Scope::Synced,
            _ => Scope::Device,
        }
    }

    /// The space whose data store an item's page uses.
    pub fn space_id_of(&self, id: Uuid) -> Option<Uuid> {
        self.section_of(id)?.space_id()
    }

    /// Live ids of the item and everything under it, parents before children.
    pub fn subtree(&self, id: Uuid) -> Vec<Uuid> {
        if self.item(id).is_none() {
            return Vec::new();
        }
        let groups = self.children_by_parent();
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(next) = stack.pop() {
            out.push(next);
            if let Some(kids) = groups.get(&Parent::Folder { item_id: next }) {
                stack.extend(kids.iter().rev().map(|i| i.id));
            }
        }
        out
    }

    /// Number of folders and parent tabs an item sits inside.
    #[cfg(test)]
    pub(crate) fn folder_depth(&self, id: Uuid) -> usize {
        self.folder_chain(id).map_or(0, |(f, _)| f.len())
    }

    /// Deepest nesting inside an item, counting the item itself as 1 when it is a folder or a
    /// tab with children, else 0.
    pub(crate) fn folder_height(&self, id: Uuid) -> usize {
        if self.item(id).is_none() {
            return 0;
        }
        let groups = self.children_by_parent();
        nesting_height(
            id,
            &|x| self.raw_item(x).is_some_and(Item::is_folder),
            &groups,
        )
    }

    /// Whether `host_id` can take a child: a folder anywhere but favourites, or a tab in the
    /// Tabs section taking a tab (a trail). Pinned tabs and favourites never hold children.
    pub(crate) fn accepts(&self, child_is_folder: bool, host_id: Uuid) -> bool {
        let (Some(host), Some((_, section))) = (self.item(host_id), self.folder_chain(host_id))
        else {
            return false;
        };
        if host.is_folder() {
            return !matches!(section, Parent::Favorites { .. });
        }
        !child_is_folder && matches!(section, Parent::Tabs { .. })
    }

    /// Whether a new tab can go under tab `host_id` and stay within `MAX_FOLDER_DEPTH`.
    pub fn can_take_child(&self, host_id: Uuid) -> bool {
        self.item(host_id).is_some_and(|i| !i.is_folder())
            && self
                .validate(&Parent::Folder { item_id: host_id }, None, false)
                .is_ok()
    }

    /// The tab whose page opened `id`: its parent when that parent is a tab, not a folder.
    pub fn trail_parent(&self, id: Uuid) -> Option<Uuid> {
        let Parent::Folder { item_id } = self.item(id)?.parent else {
            return None;
        };
        self.item(item_id)
            .filter(|h| !h.is_folder())
            .map(|_| item_id)
    }

    /// The loose tabs of a space's Tabs section that Clear closes: all but the trails holding a
    /// `keeping` tab.
    pub fn tabs_to_clear(&self, space_id: Uuid, keeping: &[Uuid]) -> Vec<Uuid> {
        let mut kept = HashSet::new();
        for &id in keeping {
            let mut top = id;
            let mut seen = HashSet::from([id]);
            while let Some(up) = self.trail_parent(top) {
                if !seen.insert(up) {
                    break;
                }
                top = up;
            }
            kept.insert(top);
        }
        self.children(&Parent::Tabs { space_id })
            .into_iter()
            .filter(|i| !i.is_folder() && !kept.contains(&i.id))
            .map(|i| i.id)
            .collect()
    }

    /// Whether any live item sits directly under `id`.
    pub fn has_children(&self, id: Uuid) -> bool {
        let parent = Parent::Folder { item_id: id };
        self.items
            .iter()
            .any(|i| i.deleted_at.is_none() && i.parent == parent)
    }

    // MARK: - Rows

    /// Sidebar rows for one space: the pinned section, then the tabs section. The children of a
    /// folder or a parent tab appear only while it is open.
    pub fn visible_rows(&self, space: Uuid, open_folders: &HashSet<Uuid>) -> Vec<Row> {
        let groups = self.children_by_parent();
        let mut rows = Vec::new();
        fn walk(
            groups: &HashMap<Parent, Vec<&Item>>,
            open: &HashSet<Uuid>,
            rows: &mut Vec<Row>,
            parent: &Parent,
            depth: usize,
            section: SidebarSection,
        ) {
            for child in groups.get(parent).into_iter().flatten() {
                let key = Parent::Folder { item_id: child.id };
                let has_children = !child.is_folder() && groups.contains_key(&key);
                rows.push(Row {
                    item: (*child).clone(),
                    depth,
                    section,
                    has_children,
                });
                if (child.is_folder() || has_children) && open.contains(&child.id) {
                    walk(groups, open, rows, &key, depth + 1, section);
                }
            }
        }
        for section in [SidebarSection::Pinned, SidebarSection::Tabs] {
            let parent = section.parent(space);
            walk(&groups, open_folders, &mut rows, &parent, 0, section);
        }
        rows
    }

    /// Where a drop lands, given the visible rows of one section.
    ///
    /// `index` is the insertion slot (0..=rows.len()): the drop goes before `rows[index]`, at
    /// the same level. `into_folder` makes the drop the first child of the folder row at
    /// `index`. `dragged` is excluded as a neighbour so a drop next to itself keeps its place.
    pub fn drop_target(
        &self,
        section: &Parent,
        rows: &[Row],
        index: usize,
        into_folder: bool,
        dragged: Option<Uuid>,
    ) -> (Parent, Option<Uuid>) {
        let slot = index.min(rows.len());
        let before =
            |siblings: &[&Item], position: usize| (position > 0).then(|| siblings[position - 1].id);
        // A slot on the dragged item or inside its own subtree keeps the item where it is.
        if let Some(moving) = dragged.and_then(|d| self.item(d))
            && slot < rows.len()
        {
            let target = rows[slot].item.id;
            let inside = self
                .folder_chain(target)
                .is_some_and(|(f, _)| f.contains(&moving.id));
            if target == moving.id || inside {
                let siblings = self.children(&moving.parent);
                let position = siblings.iter().position(|i| i.id == moving.id).unwrap_or(0);
                return (moving.parent.clone(), before(&siblings, position));
            }
        }
        if into_folder
            && slot < rows.len()
            && rows[slot].item.is_folder()
            && Some(rows[slot].item.id) != dragged
        {
            return (
                Parent::Folder {
                    item_id: rows[slot].item.id,
                },
                None,
            );
        }
        let parent = rows
            .get(slot)
            .map_or_else(|| section.clone(), |r| r.item.parent.clone());
        let siblings: Vec<&Item> = self
            .children(&parent)
            .into_iter()
            .filter(|i| Some(i.id) != dragged)
            .collect();
        match rows
            .get(slot)
            .and_then(|r| siblings.iter().position(|i| i.id == r.item.id))
        {
            Some(position) => {
                let after = before(&siblings, position);
                (parent, after)
            }
            None => {
                let last = siblings.last().map(|i| i.id);
                (parent, last)
            }
        }
    }
}

/// Nesting levels at and below `id`: 1 for a folder or a tab with children, plus the deepest
/// child's height. Stops counting past `MAX_FOLDER_DEPTH + 1`, so a cycle in unrepaired records
/// (a corrupt closed entry) reads as too deep instead of recursing forever.
pub(crate) fn nesting_height(
    id: Uuid,
    is_folder: &dyn Fn(Uuid) -> bool,
    children: &HashMap<Parent, Vec<&Item>>,
) -> usize {
    fn level(
        id: Uuid,
        is_folder: &dyn Fn(Uuid) -> bool,
        children: &HashMap<Parent, Vec<&Item>>,
        budget: usize,
    ) -> usize {
        let kids = children
            .get(&Parent::Folder { item_id: id })
            .map_or(&[][..], Vec::as_slice);
        if !is_folder(id) && kids.is_empty() {
            return 0;
        }
        if budget == 0 {
            return 1;
        }
        1 + kids
            .iter()
            .map(|k| level(k.id, is_folder, children, budget - 1))
            .max()
            .unwrap_or(0)
    }
    level(id, is_folder, children, TabTree::MAX_FOLDER_DEPTH + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    #[test]
    fn visible_rows_expand_only_open_folders() {
        let mut f = Fixture::new();
        let pinned = Parent::Pinned {
            space_id: f.space_a,
        };
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let outer = f.folder("outer", &pinned);
        let inner = f.folder("inner", &Parent::Folder { item_id: outer });
        f.tab("deep", &Parent::Folder { item_id: inner });
        f.tab("p1", &pinned);
        f.tab("t1", &tabs);

        let closed = f.tree.visible_rows(f.space_a, &HashSet::new());
        assert_eq!(titles_of(&closed), ["outer", "p1", "t1"]);

        let open = f
            .tree
            .visible_rows(f.space_a, &HashSet::from([outer, inner]));
        assert_eq!(titles_of(&open), ["outer", "inner", "deep", "p1", "t1"]);
        assert_eq!(
            open.iter().map(|r| r.depth).collect::<Vec<_>>(),
            [0, 1, 2, 0, 0]
        );
        use SidebarSection::{Pinned, Tabs};
        assert_eq!(
            open.iter().map(|r| r.section).collect::<Vec<_>>(),
            [Pinned, Pinned, Pinned, Pinned, Tabs]
        );
    }

    #[test]
    fn drop_target_resolves_parent_and_neighbor() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let a = f.tab("a", &tabs);
        let folder = f.folder("F", &tabs);
        let into = Parent::Folder { item_id: folder };
        f.tab("child", &into);
        let b = f.tab("b", &tabs);
        let rows: Vec<Row> = f
            .tree
            .visible_rows(f.space_a, &HashSet::from([folder]))
            .into_iter()
            .filter(|r| r.section == SidebarSection::Tabs)
            .collect();
        // rows: a, F, child, b
        let t = |i, into_folder, dragged| f.tree.drop_target(&tabs, &rows, i, into_folder, dragged);

        assert_eq!(t(0, false, None), (tabs.clone(), None));
        assert_eq!(t(1, false, None), (tabs.clone(), Some(a)));
        assert_eq!(t(1, true, None), (into.clone(), None));
        assert_eq!(t(2, false, None), (into.clone(), None));
        assert_eq!(t(3, false, None), (tabs.clone(), Some(folder)));
        assert_eq!(t(4, false, None), (tabs.clone(), Some(b)));
        // Dragging b between F's child and b keeps b after F.
        assert_eq!(t(3, false, Some(b)), (tabs.clone(), Some(folder)));
        // A folder cannot be dropped into itself.
        assert_eq!(t(1, true, Some(folder)), (tabs.clone(), Some(a)));
        // Dropping an item on its own slot, or a folder among its own children, keeps its place.
        assert_eq!(t(0, false, Some(a)), (tabs.clone(), None));
        assert_eq!(t(2, false, Some(folder)), (tabs.clone(), Some(a)));
        assert_eq!(t(1, false, Some(folder)), (tabs.clone(), Some(a)));
    }

    #[test]
    fn rows_show_trails_while_open() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let parent = f.tab("parent", &tabs);
        f.tab("child", &Parent::Folder { item_id: parent });
        f.tab("next", &tabs);

        let closed = f.tree.visible_rows(f.space_a, &HashSet::new());
        assert_eq!(titles_of(&closed), ["parent", "next"]);
        assert_eq!(
            closed.iter().map(|r| r.has_children).collect::<Vec<_>>(),
            [true, false]
        );
        let open = f.tree.visible_rows(f.space_a, &HashSet::from([parent]));
        assert_eq!(titles_of(&open), ["parent", "child", "next"]);
        assert_eq!(open.iter().map(|r| r.depth).collect::<Vec<_>>(), [0, 1, 0]);
    }

    #[test]
    fn clear_keeps_current_trail_and_split() {
        let mut f = Fixture::new();
        let tabs = Parent::Tabs {
            space_id: f.space_a,
        };
        let a = f.tab("a", &tabs);
        let child = f.tab("child", &Parent::Folder { item_id: a });
        let grand = f.tab("grand", &Parent::Folder { item_id: child });
        let b = f.tab("b", &tabs);
        let c = f.tab("c", &tabs);
        f.folder("folder", &tabs);
        let pinned = f.tab(
            "pinned",
            &Parent::Pinned {
                space_id: f.space_a,
            },
        );
        let other = f.tab(
            "other",
            &Parent::Tabs {
                space_id: f.space_b,
            },
        );
        let clear = |keep: &[Uuid]| -> HashSet<Uuid> {
            f.tree.tabs_to_clear(f.space_a, keep).into_iter().collect()
        };
        assert_eq!(clear(&[]), HashSet::from([a, b, c]));
        assert_eq!(clear(&[grand]), HashSet::from([b, c]));
        assert_eq!(clear(&[b, c]), HashSet::from([a]));
        assert_eq!(clear(&[pinned, other]), HashSet::from([a, b, c]));
        assert!(clear(&[a, b, c]).is_empty());
    }
}
