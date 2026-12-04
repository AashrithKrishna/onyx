//! Merging Nook's tabs into a tree that already has data. Nook's files share Onyx's schema, so
//! records are matched by id: a space or item whose id Onyx already has (live or deleted) is
//! left alone, so a second merge adds nothing and nothing the user deleted comes back.

use std::collections::HashSet;

use onyx_core::model::Parent;
use onyx_core::order_key::OrderKey;
use onyx_core::swift_codable::Date;
use onyx_core::tree::TabTree;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NookMerge {
    pub spaces: usize,
    pub items: usize,
    /// Live Nook items not added: Onyx has them, or their parent is gone in Onyx.
    pub skipped: usize,
}

pub fn merge_nook(tree: &mut TabTree, nook: &TabTree, now: Date) -> NookMerge {
    let known: HashSet<Uuid> = tree
        .spaces
        .iter()
        .map(|s| s.id)
        .chain(tree.items.iter().map(|i| i.id))
        .collect();
    let mut out = NookMerge::default();

    for space in nook.ordered_spaces() {
        if known.contains(&space.id) {
            continue;
        }
        let mut s = space.clone();
        let last = tree.ordered_spaces().last().map(|l| l.order.clone());
        if let Some(key) = OrderKey::between(last.as_ref(), None) {
            s.order = key;
        }
        tree.spaces.push(s);
        out.spaces += 1;
    }

    // Parents first: add whatever has a live parent until nothing changes.
    let mut pending: Vec<_> = nook
        .items
        .iter()
        .filter(|i| i.deleted_at.is_none())
        .collect();
    let live = pending.len();
    pending.retain(|i| !known.contains(&i.id));
    loop {
        let before = pending.len();
        let mut rest = Vec::new();
        for item in pending {
            let parent_live = match &item.parent {
                Parent::Folder { item_id } => tree.item(*item_id).is_some(),
                p => p.space_id().is_some_and(|id| tree.space(id).is_some()),
            };
            if !parent_live {
                rest.push(item);
                continue;
            }
            let mut it = item.clone();
            if known.contains(&parent_id(&item.parent)) {
                // Onyx's own section or folder: go after its last child.
                let last = tree.children(&item.parent).last().map(|c| c.order.clone());
                if let Some(key) = OrderKey::between(last.as_ref(), None) {
                    it.order = key;
                }
            }
            tree.items.push(it);
            out.items += 1;
        }
        pending = rest;
        if pending.len() == before {
            break;
        }
    }
    out.skipped = live - out.items;
    tree.repair(now);
    out
}

fn parent_id(p: &Parent) -> Uuid {
    match p {
        Parent::Folder { item_id } => *item_id,
        Parent::Favorites { space_id }
        | Parent::Pinned { space_id }
        | Parent::Tabs { space_id } => *space_id,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use onyx_core::swift_codable::now;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    /// A Nook directory holding the synthetic fixtures from onyx-core.
    pub(crate) fn fake_nook() -> tempfile::TempDir {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../onyx-core/tests/fixtures");
        let dir = tempfile::tempdir().unwrap();
        fs::copy(
            fixtures.join("nook-v2-structure.json"),
            dir.path().join("structure.json"),
        )
        .unwrap();
        fs::copy(
            fixtures.join("nook-v2-device.json"),
            dir.path().join("device.json"),
        )
        .unwrap();
        dir
    }

    fn nook_tree() -> TabTree {
        onyx_browser::import_nook::load_copy(fake_nook().path()).unwrap()
    }

    fn onyx_tree() -> TabTree {
        TabTree::first_launch(
            "Personal",
            url::Url::parse("https://example.com/").unwrap(),
            now(),
        )
    }

    fn live(tree: &TabTree) -> (usize, usize) {
        (
            tree.ordered_spaces().len(),
            tree.items.iter().filter(|i| i.deleted_at.is_none()).count(),
        )
    }

    #[test]
    fn nook_merge_adds_only_unknown_items() {
        let nook = nook_tree();
        let mut tree = onyx_tree();
        let before = live(&tree);
        let m = merge_nook(&mut tree, &nook, now());
        let nook_live = live(&nook);
        assert_eq!(m.spaces, nook_live.0);
        assert_eq!(m.items, nook_live.1);
        assert_eq!(
            live(&tree),
            (before.0 + nook_live.0, before.1 + nook_live.1)
        );
    }

    #[test]
    fn nook_merge_twice_is_idempotent() {
        let nook = nook_tree();
        let mut tree = onyx_tree();
        merge_nook(&mut tree, &nook, now());
        let once = tree.clone();
        let m = merge_nook(&mut tree, &nook, now());
        assert_eq!((m.spaces, m.items), (0, 0));
        assert_eq!(tree, once);
    }

    #[test]
    fn nook_merge_skips_tombstoned_and_orphans() {
        let nook = nook_tree();
        // Onyx came from Nook, then the user deleted a tab and a whole space.
        let mut tree = nook.clone();
        let space = tree.ordered_spaces()[0].id;
        let victim = tree
            .items
            .iter()
            .find(|i| i.deleted_at.is_none() && !i.is_folder())
            .map(|i| i.id)
            .unwrap();
        tree.items
            .iter_mut()
            .find(|i| i.id == victim)
            .unwrap()
            .deleted_at = Some(now());
        let m = merge_nook(&mut tree, &nook, now());
        assert_eq!((m.spaces, m.items), (0, 0));
        assert!(tree.item(victim).is_none(), "a deleted tab came back");

        tree.spaces
            .iter_mut()
            .find(|s| s.id == space)
            .unwrap()
            .deleted_at = Some(now());
        tree.items
            .retain(|i| tree_parent_space(&nook, i.id) != Some(space));
        let m = merge_nook(&mut tree, &nook, now());
        assert_eq!(m.spaces, 0, "a deleted space came back");
        assert_eq!(m.items, 0, "orphans were added");
    }

    fn tree_parent_space(tree: &TabTree, item: Uuid) -> Option<Uuid> {
        tree.space_id_of(item)
    }

    fn mtimes(dir: &Path) -> Vec<(PathBuf, SystemTime, Vec<u8>)> {
        let mut out: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let p = e.unwrap().path();
                let m = fs::metadata(&p).unwrap().modified().unwrap();
                let b = fs::read(&p).unwrap();
                (p, m, b)
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn nook_merge_never_writes_nook_dir() {
        let dir = fake_nook();
        let before = mtimes(dir.path());
        let nook = onyx_browser::import_nook::load_copy(dir.path()).unwrap();
        merge_nook(&mut onyx_tree(), &nook, now());
        assert_eq!(mtimes(dir.path()), before);
    }

    #[test]
    fn merged_tree_needs_no_repair() {
        let mut tree = onyx_tree();
        merge_nook(&mut tree, &nook_tree(), now());
        assert!(!tree.clone().repair(now()));
    }
}
