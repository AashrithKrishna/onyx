//! Ctrl+Tab: which tabs the switcher lists, in which order, and the card's highlight state
//! (ported from Nook's `TabSwitcherState`).
use std::collections::HashSet;

use onyx_core::device::DeviceState;
use onyx_core::model::SidebarSection;
use onyx_core::tree::TabTree;
use uuid::Uuid;

use crate::runtime::TabRuntime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitcherOrder {
    Mru,
    Sidebar,
    ReverseSidebar,
    RecentlyOpened,
}

impl SwitcherOrder {
    /// Unknown values fall back to `Mru`.
    pub fn from_setting(s: &str) -> Self {
        match s {
            "sidebar" => Self::Sidebar,
            "reverse_sidebar" => Self::ReverseSidebar,
            "recently_opened" => Self::RecentlyOpened,
            _ => Self::Mru,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwitcherOptions {
    pub order: SwitcherOrder,
    pub all_spaces: bool,
    pub favourites: bool,
    pub pinned: bool,
    pub sleeping: bool,
    pub max: usize,
}

impl Default for SwitcherOptions {
    fn default() -> Self {
        Self {
            order: SwitcherOrder::Mru,
            all_spaces: false,
            favourites: false,
            pinned: true,
            sleeping: true,
            max: 8,
        }
    }
}

/// Tabs only, each once, in the configured order and cut to `opts.max`. For `Mru` the current
/// tab leads, so index 1 is the tab you came from.
pub fn switcher_items(
    tree: &TabTree,
    device: &DeviceState,
    space: Uuid,
    current: Option<Uuid>,
    opts: &SwitcherOptions,
    rt: &dyn TabRuntime,
) -> Vec<Uuid> {
    let mut spaces = vec![space];
    if opts.all_spaces {
        spaces.extend(
            tree.ordered_spaces()
                .iter()
                .map(|s| s.id)
                .filter(|&s| s != space),
        );
    }
    let open: HashSet<Uuid> = tree.items.iter().map(|i| i.id).collect();
    let mut seen = HashSet::new();
    let mut list = Vec::new();
    let mut push = |id: Uuid, is_tab: bool, list: &mut Vec<Uuid>| {
        if is_tab && (opts.sleeping || !rt.is_asleep(id)) && seen.insert(id) {
            list.push(id);
        }
    };
    for &sp in &spaces {
        if opts.favourites {
            for i in tree.favorites(sp) {
                push(i.id, !i.is_folder(), &mut list);
            }
        }
        for row in tree.visible_rows(sp, &open) {
            if row.section != SidebarSection::Pinned || opts.pinned {
                push(row.item.id, !row.item.is_folder(), &mut list);
            }
        }
    }
    match opts.order {
        SwitcherOrder::Sidebar => {}
        SwitcherOrder::ReverseSidebar => list.reverse(),
        SwitcherOrder::Mru => {
            let stamp = |id: &Uuid| device.last_active.as_ref().and_then(|m| m.get(id)).copied();
            // Stable: unstamped tabs keep sidebar order after the stamped ones.
            list.sort_by(|a, b| match (stamp(a), stamp(b)) {
                (Some(x), Some(y)) => y.total_cmp(&x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            });
            if let Some(cur) = current.filter(|&c| tree.item(c).is_some_and(|i| !i.is_folder())) {
                list.retain(|&i| i != cur);
                list.insert(0, cur);
            }
        }
        SwitcherOrder::RecentlyOpened => {
            let opened = |id: &Uuid| device.opened_at.as_ref().and_then(|m| m.get(id)).copied();
            let modified = |id: &Uuid| tree.item(*id).map_or(0.0, |i| i.modified_at);
            list.sort_by(|a, b| match (opened(a), opened(b)) {
                (Some(x), Some(y)) => y.total_cmp(&x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => modified(b).total_cmp(&modified(a)),
            });
        }
    }
    list.truncate(opts.max);
    list
}

/// Where the card's highlight is. Holds two or more tabs.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitcherState {
    items: Vec<Uuid>,
    index: usize,
    /// Whether the card is drawn; it waits `PRESENT_DELAY` so a quick tap flashes nothing.
    pub presented: bool,
}

impl SwitcherState {
    pub const PRESENT_DELAY: f64 = 0.1;

    /// Opens on the previous tab (or the last, going backwards); `None` with fewer than two.
    pub fn start(items: Vec<Uuid>, step: i32) -> Option<Self> {
        (items.len() > 1).then(|| Self {
            index: if step >= 0 { 1 } else { items.len() - 1 },
            items,
            presented: false,
        })
    }

    pub fn should_present(elapsed: f64) -> bool {
        elapsed >= Self::PRESENT_DELAY
    }

    pub fn advance(&mut self, by: i32) {
        let n = self.items.len() as i64;
        self.index = (self.index as i64 + i64::from(by)).rem_euclid(n) as usize;
    }

    pub fn highlighted(&self) -> Uuid {
        self.items[self.index]
    }

    pub fn items(&self) -> &[Uuid] {
        &self.items
    }

    pub fn index(&self) -> usize {
        self.index
    }

    /// A tab closed under the card. `false` means fewer than two remain: cancel the switcher.
    pub fn drop_item(&mut self, id: Uuid) -> bool {
        if let Some(pos) = self.items.iter().position(|&i| i == id) {
            self.items.remove(pos);
            if pos < self.index {
                self.index -= 1;
            }
            if self.index >= self.items.len() {
                self.index = 0;
            }
        }
        self.items.len() > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{MemoryUse, NoRuntime};
    use onyx_core::model::Parent;
    use std::collections::HashMap;

    struct Asleep(HashSet<Uuid>);
    impl TabRuntime for Asleep {
        fn is_asleep(&self, i: Uuid) -> bool {
            self.0.contains(&i)
        }
        fn memory(&self, _: Uuid) -> Option<MemoryUse> {
            None
        }
        fn sleep(&mut self, _: Uuid) -> bool {
            false
        }
    }

    struct Fx {
        tree: TabTree,
        device: DeviceState,
        a: Uuid,
        b: Uuid,
        fav: Vec<Uuid>,
        pin: Vec<Uuid>,
        folder_tabs: Vec<Uuid>,
        loose: Vec<Uuid>,
        other: Uuid,
    }

    fn url(n: &str) -> url::Url {
        url::Url::parse(&format!("https://example.com/{n}")).unwrap()
    }

    /// Space A: 2 favourites, 2 pinned, a folder with 2 tabs, 3 loose tabs; space B: 1 tab.
    fn fx() -> Fx {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut tree = TabTree::default();
        tree.create_space(a, "A", "a", "#000", None, 1.0).unwrap();
        tree.create_space(b, "B", "b", "#000", Some(a), 1.0)
            .unwrap();
        let add = |tree: &mut TabTree, name: &str, parent: Parent| {
            let id = Uuid::new_v4();
            let last = tree.children(&parent).last().map(|i| i.id);
            tree.create_tab(id, url(name), name, parent, last, 1.0)
                .unwrap();
            id
        };
        let favs = Parent::Favorites { space_id: a };
        let pins = Parent::Pinned { space_id: a };
        let tabs = Parent::Tabs { space_id: a };
        let fav = vec![
            add(&mut tree, "f1", favs.clone()),
            add(&mut tree, "f2", favs),
        ];
        let pin = vec![
            add(&mut tree, "p1", pins.clone()),
            add(&mut tree, "p2", pins),
        ];
        let folder = Uuid::new_v4();
        tree.create_folder(folder, "dir", tabs.clone(), None, None, 1.0)
            .unwrap();
        let inside = Parent::Folder { item_id: folder };
        let folder_tabs = vec![
            add(&mut tree, "d1", inside.clone()),
            add(&mut tree, "d2", inside),
        ];
        let loose = ["t1", "t2", "t3"]
            .map(|n| add(&mut tree, n, tabs.clone()))
            .to_vec();
        let other = add(&mut tree, "o1", Parent::Tabs { space_id: b });
        Fx {
            tree,
            device: DeviceState::default(),
            a,
            b,
            fav,
            pin,
            folder_tabs,
            loose,
            other,
        }
    }

    fn all() -> SwitcherOptions {
        SwitcherOptions {
            favourites: true,
            max: 99,
            ..SwitcherOptions::default()
        }
    }

    fn items(f: &Fx, cur: Option<Uuid>, o: &SwitcherOptions) -> Vec<Uuid> {
        switcher_items(&f.tree, &f.device, f.a, cur, o, &NoRuntime)
    }

    #[test]
    fn mru_order_puts_current_first_then_by_last_active() {
        let mut f = fx();
        let (t1, t2, t3) = (f.loose[0], f.loose[1], f.loose[2]);
        f.device.last_active = Some(HashMap::from([
            (t1, 10.0),
            (t2, 30.0),
            (t3, 20.0),
            (f.pin[0], 5.0),
        ]));
        let o = SwitcherOptions {
            order: SwitcherOrder::Mru,
            ..all()
        };
        let got = items(&f, Some(t3), &o);
        assert_eq!(&got[..4], &[t3, t2, t1, f.pin[0]]);
        assert_eq!(got.len(), 9, "unstamped tabs follow");
    }

    #[test]
    fn sidebar_order_is_pinned_folders_depth_first_then_tabs() {
        let f = fx();
        let o = SwitcherOptions {
            order: SwitcherOrder::Sidebar,
            ..all()
        };
        let want: Vec<Uuid> = [&f.fav[..], &f.pin, &f.folder_tabs, &f.loose].concat();
        assert_eq!(items(&f, None, &o), want);
    }

    #[test]
    fn reverse_sidebar_is_exact_reverse() {
        let f = fx();
        let fwd = items(
            &f,
            None,
            &SwitcherOptions {
                order: SwitcherOrder::Sidebar,
                ..all()
            },
        );
        let mut back = items(
            &f,
            None,
            &SwitcherOptions {
                order: SwitcherOrder::ReverseSidebar,
                ..all()
            },
        );
        back.reverse();
        assert_eq!(fwd, back);
    }

    #[test]
    fn recently_opened_orders_by_opened_at_unstamped_last() {
        let mut f = fx();
        let (t1, t2) = (f.loose[0], f.loose[1]);
        f.device.opened_at = Some(HashMap::from([(t1, 50.0), (t2, 60.0)]));
        let o = SwitcherOptions {
            order: SwitcherOrder::RecentlyOpened,
            ..all()
        };
        let got = items(&f, None, &o);
        assert_eq!(&got[..2], &[t2, t1]);
        assert_eq!(got.len(), 9);
    }

    #[test]
    fn favourites_and_pinned_options_filter() {
        let f = fx();
        let base = SwitcherOptions {
            order: SwitcherOrder::Sidebar,
            max: 99,
            ..SwitcherOptions::default()
        };
        let none = items(
            &f,
            None,
            &SwitcherOptions {
                pinned: false,
                ..base
            },
        );
        assert!(
            none.iter()
                .all(|i| !f.fav.contains(i) && !f.pin.contains(i))
        );
        let with_pins = items(&f, None, &base);
        assert!(f.pin.iter().all(|p| with_pins.contains(p)));
        assert!(f.fav.iter().all(|p| !with_pins.contains(p)));
        let with_favs = items(
            &f,
            None,
            &SwitcherOptions {
                favourites: true,
                ..base
            },
        );
        assert!(f.fav.iter().all(|p| with_favs.contains(p)));
    }

    #[test]
    fn no_item_listed_twice_when_favourite_and_in_tabs() {
        let f = fx();
        let got = items(
            &f,
            Some(f.fav[0]),
            &SwitcherOptions {
                order: SwitcherOrder::Mru,
                ..all()
            },
        );
        let set: HashSet<_> = got.iter().collect();
        assert_eq!(set.len(), got.len());
        assert_eq!(got[0], f.fav[0]);
    }

    #[test]
    fn sleeping_excluded_when_option_off() {
        let f = fx();
        let rt = Asleep(HashSet::from([f.loose[0]]));
        let o = SwitcherOptions {
            sleeping: false,
            ..all()
        };
        let got = switcher_items(&f.tree, &f.device, f.a, None, &o, &rt);
        assert!(!got.contains(&f.loose[0]));
        let o = SwitcherOptions {
            sleeping: true,
            ..all()
        };
        assert!(switcher_items(&f.tree, &f.device, f.a, None, &o, &rt).contains(&f.loose[0]));
    }

    #[test]
    fn only_sleeping_tabs_gives_empty_list_not_panic() {
        let f = fx();
        let every: HashSet<Uuid> = f.tree.items.iter().map(|i| i.id).collect();
        let o = SwitcherOptions {
            sleeping: false,
            ..all()
        };
        assert!(switcher_items(&f.tree, &f.device, f.a, None, &o, &Asleep(every)).is_empty());
        assert!(SwitcherState::start(vec![], 1).is_none());
    }

    #[test]
    fn scope_all_spaces_includes_other_spaces() {
        let f = fx();
        let o = SwitcherOptions {
            all_spaces: true,
            ..all()
        };
        let got = items(&f, None, &o);
        assert!(got.contains(&f.other));
        assert_eq!(got.last(), Some(&f.other), "current space first");
        assert_eq!(f.b, f.tree.space_id_of(f.other).unwrap());
    }

    #[test]
    fn scope_space_excludes_them() {
        let f = fx();
        assert!(!items(&f, None, &all()).contains(&f.other));
    }

    #[test]
    fn max_truncates_after_ordering() {
        let f = fx();
        let o = SwitcherOptions {
            order: SwitcherOrder::ReverseSidebar,
            max: 3,
            ..all()
        };
        let got = items(&f, None, &o);
        assert_eq!(got, vec![f.loose[2], f.loose[1], f.loose[0]]);
    }

    #[test]
    fn order_setting_falls_back_to_mru() {
        assert_eq!(
            SwitcherOrder::from_setting("sidebar"),
            SwitcherOrder::Sidebar
        );
        assert_eq!(SwitcherOrder::from_setting("nonsense"), SwitcherOrder::Mru);
    }

    fn ids(n: usize) -> Vec<Uuid> {
        (0..n).map(|_| Uuid::new_v4()).collect()
    }

    #[test]
    fn start_needs_two_items() {
        assert!(SwitcherState::start(ids(1), 1).is_none());
        assert!(SwitcherState::start(ids(2), 1).is_some());
    }

    #[test]
    fn start_forward_opens_on_previous_tab() {
        let v = ids(4);
        assert_eq!(
            SwitcherState::start(v.clone(), 1).unwrap().highlighted(),
            v[1]
        );
    }

    #[test]
    fn start_backward_opens_on_last() {
        let v = ids(4);
        assert_eq!(
            SwitcherState::start(v.clone(), -1).unwrap().highlighted(),
            v[3]
        );
    }

    #[test]
    fn shift_steps_back_and_wraps() {
        let v = ids(3);
        let mut s = SwitcherState::start(v.clone(), 1).unwrap();
        s.advance(-1);
        assert_eq!(s.highlighted(), v[0]);
        s.advance(-1);
        assert_eq!(s.highlighted(), v[2]);
        s.advance(1);
        assert_eq!(s.highlighted(), v[0]);
    }

    #[test]
    fn quick_tap_does_not_present() {
        assert!(!SwitcherState::should_present(0.05));
        assert!(SwitcherState::should_present(0.1));
    }

    #[test]
    fn closing_highlighted_tab_moves_highlight_and_cancels_below_two() {
        let v = ids(3);
        let mut s = SwitcherState::start(v.clone(), 1).unwrap();
        assert!(s.drop_item(v[1]));
        assert_eq!(s.highlighted(), v[2]);
        assert!(!s.drop_item(v[2]), "one tab left cancels");
        // Closing a tab before the highlight keeps the same tab highlighted.
        let mut s = SwitcherState::start(ids(4), 1).unwrap();
        s.advance(1);
        let h = s.highlighted();
        let first = s.items()[0];
        s.drop_item(first);
        assert_eq!(s.highlighted(), h);
        // Closing the last-listed highlighted tab wraps to the front.
        let mut s = SwitcherState::start(ids(3), -1).unwrap();
        let last = s.highlighted();
        let front = s.items()[0];
        s.drop_item(last);
        assert_eq!(s.highlighted(), front);
        assert_eq!(s.index(), 0);
    }
}
