//! Brings a live folder's tabs in line with a source's entries (port of Nook's `reconcileLive`).

use std::collections::{HashMap, HashSet};

use onyx_core::changes::Change;
use onyx_core::model::{Date, Parent, TreeError};
use onyx_core::tree::TabTree;
use url::Url;
use uuid::Uuid;

use crate::source::{LiveEntry, LiveKind};

/// Missing entries are added at the top in source order and existing ones retitled. A tab the
/// source owns but no longer reports is closed, as is a second tab for one page; tabs in
/// `keeping` (open pages) wait for a later pass. URLs in `dismissed` are not added. Tabs the
/// source does not own are left alone. `MissingItem` when `folder` is not a live folder.
///
/// Call it only after a successful fetch; a failed one must leave the folder untouched.
pub fn reconcile(
    tree: &mut TabTree,
    folder: Uuid,
    entries: &[LiveEntry],
    dismissed: &HashSet<Url>,
    keeping: &HashSet<Uuid>,
    now: Date,
) -> Result<Change, TreeError> {
    let item = tree
        .item(folder)
        .filter(|i| i.is_folder())
        .ok_or(TreeError::MissingItem)?;
    let kind = item
        .live
        .as_ref()
        .and_then(|l| LiveKind::parse(&l.0))
        .ok_or(TreeError::MissingItem)?;
    let parent = Parent::Folder { item_id: folder };
    let children: Vec<(Uuid, Option<Url>)> = tree
        .children(&parent)
        .iter()
        .map(|c| (c.id, c.url().cloned()))
        .collect();
    let held: Vec<Url> = children.iter().filter_map(|(_, u)| u.clone()).collect();
    let titles: HashMap<&Url, &str> = entries
        .iter()
        .rev()
        .map(|e| (&e.url, e.title.as_str()))
        .collect();

    let mut change = Change::default();
    let mut present: HashSet<Url> = HashSet::new();
    for (id, url) in &children {
        let Some(url) = url.as_ref().filter(|u| kind.owns(u, &held)) else {
            continue;
        };
        if let (Some(title), true) = (titles.get(url), present.insert(url.clone())) {
            change.merge(tree.set_page_title(*id, title, now)?);
        } else if !keeping.contains(id) {
            change.merge(tree.close(*id, false, now)?.0);
        }
    }
    let mut after = None;
    for e in entries
        .iter()
        .filter(|e| !dismissed.contains(&e.url) && present.insert(e.url.clone()))
    {
        let id = Uuid::new_v4();
        change.merge(tree.create_tab(id, e.url.clone(), &e.title, parent.clone(), after, now)?);
        after = Some(id);
    }
    Ok(change)
}

/// A dismissed page that left the source is forgotten, so it shows again if it returns.
pub fn forget_dismissed(dismissed: &HashSet<Url>, entries: &[LiveEntry]) -> HashSet<Url> {
    let reported: HashSet<&Url> = entries.iter().map(|e| &e.url).collect();
    dismissed
        .iter()
        .filter(|u| reported.contains(u))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::model::LiveSource;

    const NOW: Date = 100.0;

    fn u(n: u32) -> Url {
        Url::parse(&format!("https://github.com/o/r/pull/{n}")).unwrap()
    }
    fn e(n: u32, t: &str) -> LiveEntry {
        LiveEntry {
            url: u(n),
            title: t.into(),
        }
    }

    struct Setup {
        tree: TabTree,
        folder: Uuid,
        parent: Parent,
    }
    fn setup() -> Setup {
        let mut tree = TabTree::default();
        let space = Uuid::new_v4();
        tree.create_space(space, "S", "s", "#000", None, NOW)
            .unwrap();
        let folder = Uuid::new_v4();
        tree.create_folder(
            folder,
            "PRs",
            Parent::Pinned { space_id: space },
            None,
            Some(LiveSource("githubPulls".into())),
            NOW,
        )
        .unwrap();
        Setup {
            tree,
            folder,
            parent: Parent::Folder { item_id: folder },
        }
    }
    impl Setup {
        fn tab(&mut self, url: Url, title: &str) -> Uuid {
            let id = Uuid::new_v4();
            let after = self.tree.children(&self.parent).last().map(|i| i.id);
            self.tree
                .create_tab(id, url, title, self.parent.clone(), after, NOW)
                .unwrap();
            id
        }
        fn run(&mut self, entries: &[LiveEntry], dismissed: &[Url], keeping: &[Uuid]) -> Change {
            let (d, k) = (
                dismissed.iter().cloned().collect(),
                keeping.iter().copied().collect(),
            );
            reconcile(&mut self.tree, self.folder, entries, &d, &k, NOW + 1.0).unwrap()
        }
        fn titles(&self) -> Vec<String> {
            self.tree
                .children(&self.parent)
                .iter()
                .map(|i| i.display_title().to_owned())
                .collect()
        }
    }

    #[test]
    fn adds_missing_in_source_order() {
        let mut s = setup();
        s.run(&[e(1, "A"), e(2, "B"), e(3, "C")], &[], &[]);
        assert_eq!(s.titles(), ["A", "B", "C"]);
    }

    #[test]
    fn retitles_existing_without_duplicating() {
        let mut s = setup();
        s.tab(u(1), "old");
        s.run(&[e(1, "new")], &[], &[]);
        assert_eq!(s.titles(), ["new"]);
    }

    #[test]
    fn closes_owned_tab_no_longer_reported() {
        let mut s = setup();
        s.tab(u(1), "gone");
        s.tab(u(2), "stays");
        s.run(&[e(2, "stays")], &[], &[]);
        assert_eq!(s.titles(), ["stays"]);
    }

    #[test]
    fn keeps_open_tab_that_left_source() {
        let mut s = setup();
        let open = s.tab(u(1), "open");
        s.run(&[], &[], &[open]);
        assert_eq!(s.titles(), ["open"]);
    }

    #[test]
    fn leaves_foreign_url_tabs_alone() {
        let mut s = setup();
        s.tab(
            Url::parse("https://example.com/hand-added").unwrap(),
            "mine",
        );
        s.run(&[], &[], &[]);
        assert_eq!(s.titles(), ["mine"]);
    }

    #[test]
    fn skips_dismissed() {
        let mut s = setup();
        s.run(&[e(1, "A"), e(2, "B")], &[u(1)], &[]);
        assert_eq!(s.titles(), ["B"]);
    }

    #[test]
    fn dedupes_second_tab_for_same_url() {
        let mut s = setup();
        s.tab(u(1), "one");
        s.tab(u(1), "dupe");
        s.run(&[e(1, "one")], &[], &[]);
        assert_eq!(s.titles().len(), 1);
    }

    #[test]
    fn non_live_folder_or_tab_is_error() {
        let mut s = setup();
        let plain = Uuid::new_v4();
        s.tree
            .create_folder(
                plain,
                "Plain",
                s.tree.item(s.folder).unwrap().parent.clone(),
                None,
                None,
                NOW,
            )
            .unwrap();
        let (none, keep): (HashSet<Url>, HashSet<Uuid>) = Default::default();
        assert_eq!(
            reconcile(&mut s.tree, plain, &[], &none, &keep, NOW),
            Err(TreeError::MissingItem)
        );
        assert_eq!(
            reconcile(&mut s.tree, Uuid::new_v4(), &[], &none, &keep, NOW),
            Err(TreeError::MissingItem)
        );
    }

    #[test]
    fn change_undo_restores() {
        let mut s = setup();
        s.tab(u(1), "gone");
        let before = s.tree.clone();
        let change = s.run(&[e(2, "new")], &[], &[]);
        assert_ne!(s.tree, before);
        s.tree.apply(change);
        assert_eq!(s.tree, before);
    }

    #[test]
    fn forget_dismissed_drops_urls_that_left() {
        let d: HashSet<Url> = [u(1), u(2)].into();
        assert_eq!(forget_dismissed(&d, &[e(2, "B")]), [u(2)].into());
    }
}
