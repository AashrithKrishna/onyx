//! Window sync: synced windows share one tab list; a live page lives in one window at a time
//! and moves to the window you focus; unsynced windows keep their own tabs. The decisions
//! come from `onyx_browser::windows`; this folder applies them to the app's windows.
//!
//! `Api` is the little the logic needs from the windows, so the rules are tested without
//! AppKit: the real one is in `handoff.rs`, the window list and state in `windows.rs`.

mod handoff;
pub mod windows;

use std::collections::HashMap;

use onyx_browser::windows::{
    Holder, Move, Shown, WindowId, WindowKind, WindowSet, plan_close, plan_focus,
};
use onyx_core::device::{UnsyncedTab, WindowRecord};
use uuid::Uuid;

use crate::features::PageGate;

/// What the sync logic asks of the windows.
pub trait Api {
    type Page;
    /// Tabs whose live page is in window `w`.
    fn live(&self, w: WindowId) -> Vec<Uuid>;
    fn release(&mut self, w: WindowId, tab: Uuid) -> Option<Self::Page>;
    fn adopt(&mut self, w: WindowId, tab: Uuid, page: Self::Page);
}

/// Which synced window holds each live page.
pub fn holder<A: Api>(api: &A, set: &WindowSet) -> Holder {
    let mut map = HashMap::new();
    for w in set.synced_ids() {
        for tab in api.live(w) {
            map.insert(tab, w);
        }
    }
    Holder(map)
}

/// One page, one release then one adopt, for each move.
fn apply<A: Api>(api: &mut A, moves: &[Move]) -> usize {
    let mut done = 0;
    for m in moves {
        if let Some(page) = api.release(m.from, m.tab) {
            api.adopt(m.to, m.tab, page);
            done += 1;
        }
    }
    done
}

/// Window `w` shows `tabs` (its selected tab, or a split's tabs): pages held by other synced
/// windows move here. Returns how many moved.
pub fn claim<A: Api>(api: &mut A, set: &WindowSet, w: WindowId, tabs: &[Uuid]) -> usize {
    let Some(state) = set.state(w) else { return 0 };
    let holder = holder(api, set);
    let focused = Shown {
        window: w,
        kind: state.kind,
        tabs: tabs.to_vec(),
    };
    let others: Vec<Shown> = set
        .synced_ids()
        .into_iter()
        .filter(|&o| o != w)
        .map(|o| Shown {
            window: o,
            kind: WindowKind::Synced,
            tabs: Vec::new(),
        })
        .collect();
    let moves = plan_focus(&holder, &focused, &others);
    apply(api, &moves)
}

/// Window `w` is closing: its live pages go to the most recently focused other synced
/// window before it leaves the set. With none, they go with the window.
pub fn closing<A: Api>(api: &mut A, set: &mut WindowSet, w: WindowId) -> usize {
    let holder = holder(api, set);
    let take_over = set.close(w);
    let moves = plan_close(&holder, w, take_over, &[]);
    apply(api, &moves)
}

/// May window `w` wake or create `tab`'s page? A key window that shows a tab held elsewhere
/// takes the page (one move) and may go on; a window that isn't in front shows the snapshot
/// while another holds the page, or while another Onyx window is key.
pub fn gate<A: Api>(
    api: &mut A,
    set: &WindowSet,
    w: WindowId,
    tab: Uuid,
    key: bool,
    other_onyx_window_key: bool,
) -> PageGate {
    let Some(state) = set.state(w) else {
        return PageGate::Allow;
    };
    if state.kind != WindowKind::Synced {
        return PageGate::Allow;
    }
    match holder(api, set).0.get(&tab) {
        Some(&owner) if owner != w => {
            if key {
                claim(api, set, w, &[tab]);
                PageGate::Allow
            } else {
                PageGate::SnapshotOnly
            }
        }
        _ if !key && other_onyx_window_key => PageGate::SnapshotOnly,
        _ => PageGate::Allow,
    }
}

/// Focus moves from `from` to `to`: `from` keeps what the shared controller shows now, and the
/// space and selection `to` last had come back (`None` if it is unknown).
pub fn swap(
    set: &mut WindowSet,
    from: Option<WindowId>,
    to: WindowId,
    current: (Option<Uuid>, Uuid),
) -> Option<(Uuid, Option<Uuid>)> {
    // The same window coming back (after another app was in front) keeps what it shows now: its
    // stored state is older and pulled up a different tab (YouTube -> Cmd-Tab -> back -> Gmail).
    if from == Some(to) {
        set.set_selected(to, current.0);
        set.set_space(to, current.1);
        return None;
    }
    if let Some(f) = from.filter(|&f| f != to) {
        set.set_selected(f, current.0);
        set.set_space(f, current.1);
    }
    set.state(to).map(|s| (s.space, s.selected))
}

/// The records to save for the open windows: only unsynced ones, only with tabs, and only
/// when `restore` is on (otherwise nothing is kept). Private windows save nothing.
pub fn records(windows: &[(WindowKind, Vec<UnsyncedTab>)], restore: bool) -> Vec<WindowRecord> {
    if !restore {
        return Vec::new();
    }
    windows
        .iter()
        .filter(|(kind, tabs)| *kind == WindowKind::Unsynced && !tabs.is_empty())
        .map(|(_, tabs)| WindowRecord {
            id: Uuid::new_v4(),
            space_id: None,
            selected_item_by_space: HashMap::new(),
            split: None,
            frame: None,
            synced: Some(false),
            unsynced_tabs: Some(tabs.clone()),
        })
        .collect()
}

/// The tab lists to reopen at launch: none unless `restore` is on.
pub fn restorable(saved: &[WindowRecord], restore: bool) -> Vec<Vec<UnsyncedTab>> {
    if !restore {
        return Vec::new();
    }
    saved
        .iter()
        .filter(|w| w.synced == Some(false))
        .filter_map(|w| w.unsynced_tabs.clone())
        .filter(|t| !t.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_browser::windows::tab_is_synced;

    fn tab(n: u128) -> Uuid {
        Uuid::from_u128(n + 1)
    }

    /// Pages are plain markers; each window lists the tabs it holds.
    #[derive(Default)]
    struct Fake {
        held: HashMap<WindowId, Vec<Uuid>>,
        /// (release, adopt) counts, to prove one of each per move.
        calls: (u32, u32),
    }

    impl Api for Fake {
        type Page = ();
        fn live(&self, w: WindowId) -> Vec<Uuid> {
            self.held.get(&w).cloned().unwrap_or_default()
        }
        fn release(&mut self, w: WindowId, t: Uuid) -> Option<()> {
            let list = self.held.get_mut(&w)?;
            let at = list.iter().position(|x| *x == t)?;
            list.remove(at);
            self.calls.0 += 1;
            Some(())
        }
        fn adopt(&mut self, w: WindowId, t: Uuid, _: ()) {
            self.held.entry(w).or_default().push(t);
            self.calls.1 += 1;
        }
    }

    fn two_synced() -> (WindowSet, WindowId, WindowId) {
        let mut set = WindowSet::default();
        let a = set.open(WindowKind::Synced, Uuid::nil());
        let b = set.open(WindowKind::Synced, Uuid::nil());
        (set, a, b)
    }

    #[test]
    fn the_same_window_coming_back_keeps_its_tab() {
        let (mut set, a, _) = two_synced();
        let space = Uuid::nil();
        // A once showed tab 1 (Gmail); now it shows tab 2 (YouTube) when another app takes over.
        set.set_selected(a, Some(tab(1)));
        let back = swap(&mut set, Some(a), a, (Some(tab(2)), space));
        assert_eq!(back, None, "nothing to restore");
        assert_eq!(set.state(a).map(|s| s.selected), Some(Some(tab(2))));
    }

    #[test]
    fn focus_moves_page_and_cover_stays() {
        let (set, a, b) = two_synced();
        let mut api = Fake::default();
        api.held.insert(a, vec![tab(1)]);
        assert_eq!(claim(&mut api, &set, b, &[tab(1)]), 1);
        assert_eq!(api.calls, (1, 1), "one release, one adopt");
        assert!(api.live(a).is_empty());
        assert_eq!(api.live(b), vec![tab(1)]);
        // The window that gave the page up still lists the tab (its snapshot cover stays up
        // in the real window); claiming again moves nothing.
        assert_eq!(claim(&mut api, &set, b, &[tab(1)]), 0);
    }

    #[test]
    fn second_window_never_creates_a_second_page() {
        let (set, a, b) = two_synced();
        let mut api = Fake::default();
        api.held.insert(a, vec![tab(1)]);
        // B isn't key: it may only show the snapshot while A holds the page.
        assert_eq!(
            gate(&mut api, &set, b, tab(1), false, true),
            PageGate::SnapshotOnly
        );
        assert_eq!(api.live(b), Vec::<Uuid>::new());
        // B becomes key: the page moves, and it may go on.
        assert_eq!(gate(&mut api, &set, b, tab(1), true, false), PageGate::Allow);
        assert_eq!(api.live(b), vec![tab(1)]);
        // Now A is the one that must not create a page.
        assert_eq!(
            gate(&mut api, &set, a, tab(1), false, true),
            PageGate::SnapshotOnly
        );
        // Nobody holds tab 2: the first window to ask may create it (app in the background).
        assert_eq!(gate(&mut api, &set, a, tab(2), false, false), PageGate::Allow);
    }

    #[test]
    fn closing_window_hands_pages_to_most_recent_synced() {
        let mut set = WindowSet::default();
        let a = set.open(WindowKind::Synced, Uuid::nil());
        let b = set.open(WindowKind::Synced, Uuid::nil());
        let c = set.open(WindowKind::Synced, Uuid::nil());
        let unsynced = set.open(WindowKind::Unsynced, Uuid::nil());
        let private = set.open(WindowKind::Private, Uuid::nil());
        set.focus(b);
        set.focus(unsynced);
        set.focus(private);
        let mut api = Fake::default();
        api.held.insert(c, vec![tab(1), tab(2)]);
        assert_eq!(closing(&mut api, &mut set, c), 2);
        assert_eq!(api.live(b).len(), 2, "the most recent synced window took them");
        assert!(api.live(a).is_empty() && api.live(unsynced).is_empty());
        // The last synced windows: nothing to hand over to.
        assert_eq!(closing(&mut api, &mut set, b), 2);
        assert_eq!(api.live(a).len(), 2);
        assert_eq!(closing(&mut api, &mut set, a), 0);
    }

    #[test]
    fn selection_and_space_are_per_window() {
        let (mut set, a, b) = two_synced();
        let (s1, s2) = (tab(10), tab(11));
        // A is in space s1 on tab 1; focus moves to B with that on screen.
        assert!(swap(&mut set, Some(a), b, (Some(tab(1)), s1)).is_some());
        // B picks space s2 and tab 2; focus goes back to A: it gets its own back.
        assert_eq!(swap(&mut set, Some(b), a, (Some(tab(2)), s2)), Some((s1, Some(tab(1)))));
        // And B again.
        assert_eq!(swap(&mut set, Some(a), b, (Some(tab(1)), s1)), Some((s2, Some(tab(2)))));
    }

    #[test]
    fn unsynced_window_tabs_stay_local() {
        let mut set = WindowSet::default();
        let a = set.open(WindowKind::Synced, Uuid::nil());
        let u = set.open(WindowKind::Unsynced, Uuid::nil());
        let mut api = Fake::default();
        api.held.insert(a, vec![tab(1)]);
        api.held.insert(u, vec![tab(2)]);
        // The unsynced window's pages are not in the shared holder map, and it never claims.
        assert_eq!(holder(&api, &set).0.get(&tab(2)), None);
        assert_eq!(claim(&mut api, &set, u, &[tab(1)]), 0);
        assert_eq!(gate(&mut api, &set, u, tab(1), true, false), PageGate::Allow);
        assert_eq!(api.live(a), vec![tab(1)]);
        assert!(!tab_is_synced(false, true, WindowKind::Unsynced));
    }

    fn saved(n: usize) -> Vec<UnsyncedTab> {
        (0..n)
            .map(|i| UnsyncedTab {
                url: url::Url::parse(&format!("https://e.example/{i}")).unwrap(),
                title: format!("t{i}"),
                selected: i == 0,
            })
            .collect()
    }

    #[test]
    fn unsynced_tabs_saved_only_when_window_is_unsynced() {
        let windows = [
            (WindowKind::Synced, saved(2)),
            (WindowKind::Unsynced, saved(3)),
            (WindowKind::Private, saved(1)),
            (WindowKind::Unsynced, vec![]),
        ];
        let r = records(&windows, true);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].synced, Some(false));
        assert_eq!(r[0].unsynced_tabs.as_ref().map(Vec::len), Some(3));
        assert!(records(&windows, false).is_empty(), "setting off keeps nothing");
    }

    #[test]
    fn restore_unsynced_follows_setting() {
        let r = records(&[(WindowKind::Unsynced, saved(2))], true);
        assert_eq!(restorable(&r, true).len(), 1);
        assert!(restorable(&r, false).is_empty());
        // A synced record is never restored as an unsynced window.
        let mut synced = r.clone();
        synced[0].synced = None;
        assert!(restorable(&synced, true).is_empty());
    }

    #[test]
    fn private_window_unaffected() {
        let mut set = WindowSet::default();
        let a = set.open(WindowKind::Synced, Uuid::nil());
        let p = set.open(WindowKind::Private, Uuid::nil());
        let mut api = Fake::default();
        api.held.insert(a, vec![tab(1)]);
        api.held.insert(p, vec![tab(1)]);
        assert_eq!(holder(&api, &set).0.get(&tab(1)), Some(&a));
        assert_eq!(claim(&mut api, &set, p, &[tab(1)]), 0);
        assert_eq!(gate(&mut api, &set, p, tab(1), true, false), PageGate::Allow);
        assert!(records(&[(WindowKind::Private, saved(2))], true).is_empty());
        // Closing a private window hands nothing over.
        assert_eq!(closing(&mut api, &mut set, p), 0);
        assert_eq!(api.live(a), vec![tab(1)]);
    }

    #[test]
    fn only_pinned_hides_unpinned_from_other_windows() {
        // The rule for what other windows may see (the sidebar filter that uses it is not
        // wired; see the step 12 report).
        assert!(tab_is_synced(true, true, WindowKind::Synced));
        assert!(!tab_is_synced(true, false, WindowKind::Synced));
        assert!(tab_is_synced(false, false, WindowKind::Synced));
    }

    #[test]
    fn split_group_moves_as_a_whole() {
        let (set, a, b) = two_synced();
        let mut api = Fake::default();
        api.held.insert(a, vec![tab(1), tab(2), tab(3), tab(4)]);
        let group = [tab(1), tab(2), tab(3), tab(4)];
        assert_eq!(claim(&mut api, &set, b, &group), 4);
        assert!(api.live(a).is_empty());
        assert_eq!(api.live(b).len(), 4);
    }
}
