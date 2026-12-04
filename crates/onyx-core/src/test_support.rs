//! Test helpers ported from NookTabsCore's `Support.swift`.

use url::Url;
use uuid::Uuid;

use crate::changes::Change;
use crate::device::ClosedEntry;
use crate::model::{Date, Parent, Row};
use crate::tree::TabTree;

/// 1_800_000_000 Unix seconds, as an Apple-epoch date.
pub const FIXED_NOW: Date = 1_800_000_000.0 - crate::swift_codable::APPLE_EPOCH_OFFSET;

pub fn url(s: &str) -> Url {
    Url::parse(&format!("https://example.com/{}", s.replace(' ', "-"))).unwrap()
}

pub fn titles_of(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| r.item.display_title().to_owned())
        .collect()
}

/// Two spaces and their sections.
pub struct Fixture {
    pub tree: TabTree,
    pub space_a: Uuid,
    pub space_b: Uuid,
}

impl Fixture {
    pub fn new() -> Self {
        Self::with_ids(Uuid::new_v4(), Uuid::new_v4())
    }

    pub fn with_ids(space_a: Uuid, space_b: Uuid) -> Self {
        let mut tree = TabTree::default();
        tree.create_space(space_a, "A", "a", "#000", None, FIXED_NOW)
            .unwrap();
        tree.create_space(space_b, "B", "b", "#000", Some(space_a), FIXED_NOW)
            .unwrap();
        Fixture {
            tree,
            space_a,
            space_b,
        }
    }

    /// A tab at the end of `parent`.
    pub fn tab(&mut self, name: &str, parent: &Parent) -> Uuid {
        let last = self.tree.children(parent).last().map(|i| i.id);
        self.tab_after(name, parent, last)
    }

    pub fn tab_after(&mut self, name: &str, parent: &Parent, after: Option<Uuid>) -> Uuid {
        let id = Uuid::new_v4();
        self.tree
            .create_tab(id, url(name), name, parent.clone(), after, FIXED_NOW)
            .unwrap();
        id
    }

    pub fn folder(&mut self, name: &str, parent: &Parent) -> Uuid {
        let id = Uuid::new_v4();
        let last = self.tree.children(parent).last().map(|i| i.id);
        self.tree
            .create_folder(id, name, parent.clone(), last, None, FIXED_NOW)
            .unwrap();
        id
    }

    pub fn titles(&self, parent: &Parent) -> Vec<String> {
        self.tree
            .children(parent)
            .iter()
            .map(|i| i.display_title().to_owned())
            .collect()
    }
}

/// Every rule in the spec, checked against the whole tree.
pub fn check_invariants(tree: &TabTree) {
    for item in tree.items.iter().filter(|i| i.deleted_at.is_none()) {
        match &item.parent {
            Parent::Folder { item_id } => assert!(
                tree.accepts(item.is_folder(), *item_id),
                "bad parent {item_id}"
            ),
            section => {
                let space = section.space_id().unwrap();
                assert!(tree.space(space).is_some(), "parent space missing");
            }
        }
        let (folders, section) = tree
            .folder_chain(item.id)
            .unwrap_or_else(|| panic!("cycle at {}", item.id));
        let levels = folders.len() + usize::from(item.is_folder() || tree.has_children(item.id));
        assert!(levels <= TabTree::MAX_FOLDER_DEPTH, "too deep: {levels}");
        if matches!(section, Parent::Favorites { .. }) {
            assert!(
                folders.is_empty() && !item.is_folder(),
                "folder in favorites"
            );
        }
    }
}

/// Deterministic generator so failures replay.
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn coin(&mut self) -> bool {
        self.next() & 1 == 1
    }

    pub fn pick<T: Copy>(&mut self, xs: &[T]) -> Option<T> {
        (!xs.is_empty()).then(|| xs[self.below(xs.len())])
    }
}

pub fn stable_id(index: usize) -> Uuid {
    Uuid::from_u128(index as u128)
}

/// Totals from `random_edits`.
#[derive(Default)]
pub struct EditStats {
    pub applied: usize,
    pub deepest: usize,
    pub trails_seen: usize,
}

/// Runs `steps` random intents (and undos) on a two-space fixture. After each edit the tree
/// keeps every rule, a failed edit changes nothing, and the change undoes and redoes exactly.
pub fn random_edits(seed: u64, steps: usize) -> (TabTree, EditStats) {
    let mut rng = SplitMix64(seed);
    let mut f = Fixture::with_ids(stable_id(0), stable_id(1));
    let mut closed: Vec<ClosedEntry> = Vec::new();
    let mut history: Vec<Change> = Vec::new();
    let mut stats = EditStats::default();
    let now = FIXED_NOW;

    for step in 0..steps {
        let mut live: Vec<Uuid> = f
            .tree
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none())
            .map(|i| i.id)
            .collect();
        live.sort();
        let folders: Vec<Uuid> = live
            .iter()
            .copied()
            .filter(|&i| f.tree.raw_item(i).unwrap().is_folder())
            .collect();
        // Any live item can be asked to hold children, so trails and their rejections occur.
        let hosts: Vec<Uuid> = folders
            .iter()
            .copied()
            .chain(live.iter().copied().filter(|i| !folders.contains(i)))
            .collect();
        let spaces: Vec<Uuid> = f.tree.ordered_spaces().iter().map(|s| s.id).collect();
        let random_parent = |rng: &mut SplitMix64| -> Parent {
            // Folders are favoured so deep nesting and depth-limit rejections both occur.
            match rng.below(6) {
                0 => Parent::Favorites {
                    space_id: rng.pick(&spaces).unwrap(),
                },
                1 => Parent::Pinned {
                    space_id: rng.pick(&spaces).unwrap(),
                },
                2 | 3 if !folders.is_empty() => Parent::Folder {
                    item_id: rng.pick(&folders).unwrap(),
                },
                4 if !hosts.is_empty() => Parent::Folder {
                    item_id: rng.pick(&hosts).unwrap(),
                },
                _ => Parent::Tabs {
                    space_id: rng.pick(&spaces).unwrap(),
                },
            }
        };
        let random_after =
            |rng: &mut SplitMix64, tree: &TabTree, parent: &Parent| -> Option<Uuid> {
                let siblings: Vec<Uuid> = tree.children(parent).iter().map(|i| i.id).collect();
                if rng.coin() {
                    None
                } else {
                    rng.pick(&siblings)
                }
            };

        let before = f.tree.clone();
        let op = rng.below(19);
        let result: Result<Change, crate::model::TreeError> = match op {
            0 | 1 => {
                let p = random_parent(&mut rng);
                let after = random_after(&mut rng, &f.tree, &p);
                let name = format!("t{step}");
                f.tree
                    .create_tab(stable_id(step + 2), url(&name), &name, p, after, now)
            }
            2 | 10 => {
                let p = random_parent(&mut rng);
                let after = random_after(&mut rng, &f.tree, &p);
                f.tree.create_folder(
                    stable_id(step + 2),
                    &format!("f{step}"),
                    p,
                    after,
                    None,
                    now,
                )
            }
            3 | 4 => {
                let Some(id) = rng.pick(&live) else { continue };
                let p = random_parent(&mut rng);
                let after = random_after(&mut rng, &f.tree, &p);
                f.tree
                    .move_item(id, p, after, Some(url(&format!("cur{step}"))), now)
            }
            5 => {
                let Some(id) = rng.pick(&live) else { continue };
                let title = rng.coin().then(|| format!("n{step}"));
                f.tree.rename(id, title.as_deref(), now)
            }
            6 => {
                let Some(id) = rng.pick(&live) else { continue };
                let promote = rng.coin();
                f.tree.close(id, promote, now).map(|(change, entry)| {
                    closed.push(entry);
                    change
                })
            }
            7 => {
                let Some(entry) = closed.pop() else { continue };
                f.tree.reopen(
                    &entry,
                    Parent::Tabs {
                        space_id: spaces[0],
                    },
                    now,
                )
            }
            8 => {
                let after = if rng.coin() { None } else { rng.pick(&spaces) };
                f.tree.create_space(
                    stable_id(step + 2),
                    &format!("s{step}"),
                    "i",
                    "#000",
                    after,
                    now,
                )
            }
            9 => {
                let id = rng.pick(&spaces).unwrap();
                f.tree.delete_space(id, now).map(|(change, entries)| {
                    closed.extend(entries);
                    change
                })
            }
            11 => {
                let id = rng.pick(&spaces).unwrap();
                let after = if rng.coin() { None } else { rng.pick(&spaces) };
                f.tree.move_space(id, after, now)
            }
            13 => {
                let id = rng.pick(&spaces).unwrap();
                let name = format!("fav{step}");
                let shared = rng.coin();
                let home = f.tree.favorites_home(id, shared).unwrap();
                f.tree.add_favorite(
                    stable_id(step + 2),
                    url(&name),
                    &name,
                    home,
                    None,
                    1 + rng.below(4),
                    now,
                )
            }
            14 => {
                if rng.coin() {
                    Ok(f.tree.share_favorites(now))
                } else {
                    Ok(f.tree.unshare_favorites(now))
                }
            }
            15 => {
                let Some(id) = rng.pick(&live) else { continue };
                let space = rng.pick(&spaces).unwrap();
                let current = Some(url(&format!("cur{step}")));
                f.tree
                    .move_to_space(id, space, rng.coin(), 1 + rng.below(4), current, now)
            }
            16 => {
                let Some(id) = rng.pick(&live) else { continue };
                f.tree.unpack_folder(id, now).map(|(change, entry)| {
                    closed.push(entry);
                    change
                })
            }
            17 => {
                let Some(id) = rng.pick(&folders) else {
                    continue;
                };
                f.tree.folder_to_space(id, stable_id(step + 2), now)
            }
            18 => {
                let Some(id) = rng.pick(&live) else { continue };
                let home = rng.pick(&spaces).unwrap();
                f.tree.make_favorite(id, home, 1 + rng.below(4), None, now)
            }
            _ => {
                let Some(last) = history.pop() else { continue };
                f.tree.apply(last);
                closed.retain(|e| !e.items.iter().any(|i| f.tree.item(i.id).is_some()));
                check_invariants(&f.tree);
                continue;
            }
        };
        match result {
            Ok(change) => {
                check_invariants(&f.tree);
                let after = f.tree.clone();
                let redo = f.tree.apply(change.clone());
                assert!(f.tree == before, "undo mismatch at step {step} op {op}");
                f.tree.apply(redo);
                assert!(f.tree == after, "redo mismatch at step {step} op {op}");
                history.push(change);
                stats.applied += 1;
                let live = f.tree.items.iter().filter(|i| i.deleted_at.is_none());
                if live
                    .clone()
                    .any(|i| !i.is_folder() && f.tree.has_children(i.id))
                {
                    stats.trails_seen += 1;
                }
                let deepest = live.map(|i| f.tree.depth_of(i.id)).max().unwrap_or(0);
                stats.deepest = stats.deepest.max(deepest);
            }
            Err(e) => assert!(
                f.tree == before,
                "failed op {op} at step {step} changed the tree: {e}"
            ),
        }
    }
    (f.tree, stats)
}
