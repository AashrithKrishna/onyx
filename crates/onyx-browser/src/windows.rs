//! The window-sync model, ported from Zen's `ZenWindowSync.sys.mjs`: which windows exist, which
//! one shows which tab, and who holds each tab's live page. A page lives in one window at a
//! time; focusing a window that shows a tab held elsewhere moves the page (Zen's
//! `#onTabSwitchOrWindowFocus`), and closing a window hands its pages to the most recently
//! focused synced window (`#moveAllActiveTabsToOtherWindowsForClose`). Pure: no AppKit.

use std::collections::HashMap;

use onyx_settings::{Key, Registry};
use uuid::Uuid;

pub struct SyncKeys {
    pub enabled: Key<bool>,
    pub only_pinned: Key<bool>,
    pub prefer_unsynced: Key<bool>,
    pub link_in_unsynced: Key<bool>,
    pub restore_unsynced: Key<bool>,
}

/// Zen 1.25b's values, except that unsynced windows do not restore (the owner's choice).
/// `session.restore_unsynced_windows` is the name step 10's catalogue already lists.
pub fn register(r: &mut Registry) -> SyncKeys {
    SyncKeys {
        enabled: r.register(
            "sync.enabled",
            true,
            "Sync windows",
            &["window sync", "windows", "synced", "tabs"],
        ),
        only_pinned: r.register(
            "sync.only_pinned",
            false,
            "Sync only pinned tabs between windows",
            &["window sync", "pinned", "windows"],
        ),
        prefer_unsynced: r.register(
            "sync.prefer_unsynced",
            false,
            "New windows start unsynced",
            &["window sync", "unsynced", "new window"],
        ),
        link_in_unsynced: r.register(
            "sync.link_in_unsynced",
            true,
            "Open links in a new window unsynced",
            &["window sync", "unsynced", "link", "new window"],
        ),
        // Step 10 may have registered it already: share its key.
        restore_unsynced: r
            .existing_key("session.restore_unsynced_windows")
            .unwrap_or_else(|| {
                r.register(
                    "session.restore_unsynced_windows",
                    false,
                    "Restore unsynced windows",
                    &["windows", "restore", "session", "unsynced"],
                )
            }),
    }
}

pub type WindowId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Synced,
    Unsynced,
    Private,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowState {
    pub id: WindowId,
    pub kind: WindowKind,
    pub space: Uuid,
    pub selected: Option<Uuid>,
    pub focused_at: u64,
}

#[derive(Default)]
pub struct WindowSet {
    windows: Vec<WindowState>,
    next_id: WindowId,
    clock: u64,
}

impl WindowSet {
    pub fn open(&mut self, kind: WindowKind, space: Uuid) -> WindowId {
        self.next_id += 1;
        self.clock += 1;
        let id = self.next_id;
        self.windows.push(WindowState {
            id,
            kind,
            space,
            selected: None,
            focused_at: self.clock,
        });
        id
    }

    /// Removes the window. Returns the synced window that takes its pages: the most recently
    /// focused other synced one. An unsynced or private window hands nothing over.
    pub fn close(&mut self, id: WindowId) -> Option<WindowId> {
        let at = self.windows.iter().position(|w| w.id == id)?;
        let closed = self.windows.remove(at);
        if closed.kind != WindowKind::Synced {
            return None;
        }
        self.windows
            .iter()
            .filter(|w| w.kind == WindowKind::Synced)
            .max_by_key(|w| w.focused_at)
            .map(|w| w.id)
    }

    pub fn focus(&mut self, id: WindowId) {
        self.clock += 1;
        let now = self.clock;
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.focused_at = now;
        }
    }

    pub fn state(&self, id: WindowId) -> Option<&WindowState> {
        self.windows.iter().find(|w| w.id == id)
    }

    pub fn synced_ids(&self) -> Vec<WindowId> {
        self.windows
            .iter()
            .filter(|w| w.kind == WindowKind::Synced)
            .map(|w| w.id)
            .collect()
    }

    pub fn set_selected(&mut self, id: WindowId, tab: Option<Uuid>) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.selected = tab;
        }
    }

    pub fn set_space(&mut self, id: WindowId, space: Uuid) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.space = space;
        }
    }
}

/// Zen's `BrowserWindowTracker` rule for "New window". `invert` is "New unsynced window",
/// which makes the other kind. With sync off every new window is unsynced.
pub fn new_window_kind(enabled: bool, prefer_unsynced: bool, invert: bool) -> WindowKind {
    if enabled && (!prefer_unsynced ^ invert) {
        WindowKind::Synced
    } else {
        WindowKind::Unsynced
    }
}

/// The kind for "Open link in new window" (Zen's `open-link-in-new-unsynced-window`).
pub fn link_window_kind(enabled: bool, link_in_unsynced: bool) -> WindowKind {
    if enabled && !link_in_unsynced {
        WindowKind::Synced
    } else {
        WindowKind::Unsynced
    }
}

/// Whether a tab is shared with other windows. A private or unsynced window's tabs never are;
/// with `only_pinned`, only pinned tabs are.
pub fn tab_is_synced(only_pinned: bool, pinned: bool, window: WindowKind) -> bool {
    window == WindowKind::Synced && (!only_pinned || pinned)
}

/// The tabs a window displays: its selected tab, or every tab of its split group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub window: WindowId,
    pub kind: WindowKind,
    pub tabs: Vec<Uuid>,
}

/// Which window holds each live page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Holder(pub HashMap<Uuid, WindowId>);

impl Holder {
    /// Applies planned moves: each tab's page now lives in `to`.
    pub fn apply(&mut self, moves: &[Move]) {
        for m in moves {
            if self.0.get(&m.tab) == Some(&m.from) {
                self.0.insert(m.tab, m.to);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub tab: Uuid,
    pub from: WindowId,
    pub to: WindowId,
}

/// Port of `#onTabSwitchOrWindowFocus`: each tab the focused window shows whose live page is
/// held by another synced window moves here. A tab nobody holds (asleep) gives no move: the
/// page area wakes it as usual. An unsynced or private window never takes part.
pub fn plan_focus(holder: &Holder, focused: &Shown, others: &[Shown]) -> Vec<Move> {
    if focused.kind != WindowKind::Synced {
        return Vec::new();
    }
    focused
        .tabs
        .iter()
        .filter_map(|&tab| {
            let from = *holder.0.get(&tab)?;
            let source = others.iter().find(|o| o.window == from)?;
            (from != focused.window && source.kind == WindowKind::Synced).then_some(Move {
                tab,
                from,
                to: focused.window,
            })
        })
        .collect()
}

/// Port of `#moveAllActiveTabsToOtherWindowsForClose`: every page the closing window holds
/// moves to `take_over`, those it shows first. With no other synced window nothing moves and
/// the pages go with the window.
pub fn plan_close(
    holder: &Holder,
    closing: WindowId,
    take_over: Option<WindowId>,
    shown_by_take_over: &[Uuid],
) -> Vec<Move> {
    let Some(to) = take_over.filter(|&t| t != closing) else {
        return Vec::new();
    };
    let mut tabs: Vec<Uuid> = holder
        .0
        .iter()
        .filter(|&(_, &w)| w == closing)
        .map(|(&t, _)| t)
        .collect();
    tabs.sort_by_key(|t| (!shown_by_take_over.contains(t), *t));
    tabs.into_iter()
        .map(|tab| Move {
            tab,
            from: closing,
            to,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn tab(n: u128) -> Uuid {
        Uuid::from_u128(n + 1)
    }

    fn shown(window: WindowId, kind: WindowKind, tabs: &[u128]) -> Shown {
        Shown {
            window,
            kind,
            tabs: tabs.iter().map(|&n| tab(n)).collect(),
        }
    }

    #[test]
    fn keys_register_with_zen_defaults() {
        let mut r = Registry::default();
        let k = register(&mut r);
        assert!(r.get(&k.enabled));
        assert!(!r.get(&k.only_pinned));
        assert!(!r.get(&k.prefer_unsynced));
        assert!(r.get(&k.link_in_unsynced));
        assert!(
            !r.get(&k.restore_unsynced),
            "unsynced windows don't restore"
        );
        assert!(r.search("window sync").contains(&"sync.enabled"));
    }

    #[test]
    fn restore_key_is_shared_when_already_registered() {
        let mut r = Registry::default();
        r.register(
            "session.restore_unsynced_windows",
            false,
            "Restore unsynced windows",
            &["x"],
        );
        let k = register(&mut r);
        r.set(&k.restore_unsynced, true);
        assert_eq!(
            r.value_json("session.restore_unsynced_windows").unwrap(),
            true
        );
    }

    #[test]
    fn new_window_kind_table() {
        use WindowKind::{Synced as S, Unsynced as U};
        // (enabled, prefer, invert, kind)
        let table = [
            (true, false, false, S),
            (true, false, true, U),
            (true, true, false, U),
            (true, true, true, S),
            (false, false, false, U),
            (false, false, true, U),
            (false, true, false, U),
            (false, true, true, U),
        ];
        for (e, p, i, want) in table {
            assert_eq!(new_window_kind(e, p, i), want, "{e} {p} {i}");
        }
    }

    #[test]
    fn link_window_kind_table() {
        use WindowKind::{Synced as S, Unsynced as U};
        for (e, l, want) in [
            (true, true, U),
            (true, false, S),
            (false, true, U),
            (false, false, U),
        ] {
            assert_eq!(link_window_kind(e, l), want, "{e} {l}");
        }
    }

    #[test]
    fn private_is_never_synced() {
        for only in [false, true] {
            for pinned in [false, true] {
                assert!(!tab_is_synced(only, pinned, WindowKind::Private));
                assert!(!tab_is_synced(only, pinned, WindowKind::Unsynced));
            }
        }
    }

    #[test]
    fn only_pinned_shares_only_pinned() {
        assert!(tab_is_synced(true, true, WindowKind::Synced));
        assert!(!tab_is_synced(true, false, WindowKind::Synced));
        assert!(tab_is_synced(false, false, WindowKind::Synced));
    }

    #[test]
    fn close_hands_over_to_most_recent_synced() {
        let space = Uuid::nil();
        let mut set = WindowSet::default();
        let a = set.open(WindowKind::Synced, space);
        let b = set.open(WindowKind::Synced, space);
        let c = set.open(WindowKind::Synced, space);
        let unsynced = set.open(WindowKind::Unsynced, space);
        let private = set.open(WindowKind::Private, space);
        set.focus(b);
        set.focus(private);
        set.focus(unsynced);
        assert_eq!(set.close(c), Some(b), "private and unsynced are skipped");
        assert_eq!(set.synced_ids(), vec![a, b]);
        assert_eq!(set.close(unsynced), None);
        assert_eq!(set.close(b), Some(a));
        assert_eq!(set.close(a), None);
        assert_eq!(set.close(a), None);
    }

    #[test]
    fn window_state_tracks_selection_and_space() {
        let mut set = WindowSet::default();
        let a = set.open(WindowKind::Synced, Uuid::nil());
        set.set_selected(a, Some(tab(3)));
        set.set_space(a, tab(9));
        let s = set.state(a).unwrap();
        assert_eq!((s.selected, s.space), (Some(tab(3)), tab(9)));
    }

    fn held(pairs: &[(u128, WindowId)]) -> Holder {
        Holder(pairs.iter().map(|&(t, w)| (tab(t), w)).collect())
    }

    #[test]
    fn focus_moves_held_page_once() {
        let h = held(&[(1, 2)]);
        let f = shown(1, WindowKind::Synced, &[1]);
        let o = [shown(2, WindowKind::Synced, &[1])];
        let moves = plan_focus(&h, &f, &o);
        assert_eq!(
            moves,
            vec![Move {
                tab: tab(1),
                from: 2,
                to: 1
            }]
        );
        let mut h = h;
        h.apply(&moves);
        assert!(
            plan_focus(&h, &f, &o).is_empty(),
            "second focus moves nothing"
        );
    }

    #[test]
    fn focus_moves_every_tab_of_a_split() {
        let h = held(&[(1, 2), (2, 2), (3, 1), (4, 3)]);
        let f = shown(1, WindowKind::Synced, &[1, 2, 3, 4]);
        let o = [
            shown(2, WindowKind::Synced, &[1]),
            shown(3, WindowKind::Synced, &[4]),
        ];
        let moves = plan_focus(&h, &f, &o);
        assert_eq!(moves.len(), 3);
        assert!(moves.iter().all(|m| m.to == 1 && m.tab != tab(3)));
    }

    #[test]
    fn asleep_tab_gives_no_move() {
        let f = shown(1, WindowKind::Synced, &[1]);
        assert!(
            plan_focus(&Holder::default(), &f, &[shown(2, WindowKind::Synced, &[])]).is_empty()
        );
    }

    #[test]
    fn closing_window_moves_all_its_pages() {
        let h = held(&[(1, 5), (2, 5), (3, 6)]);
        let moves = plan_close(&h, 5, Some(6), &[tab(2)]);
        assert_eq!(moves.len(), 2);
        assert_eq!(
            moves[0].tab,
            tab(2),
            "what the take-over window shows goes first"
        );
        assert!(moves.iter().all(|m| m.from == 5 && m.to == 6));
    }

    #[test]
    fn closing_last_synced_window_moves_nothing() {
        assert!(plan_close(&held(&[(1, 5)]), 5, None, &[]).is_empty());
        assert!(plan_close(&held(&[(1, 5)]), 5, Some(5), &[]).is_empty());
    }

    #[test]
    fn private_window_never_in_plan() {
        let h = held(&[(1, 2)]);
        let others = [shown(2, WindowKind::Private, &[1])];
        assert!(plan_focus(&h, &shown(1, WindowKind::Synced, &[1]), &others).is_empty());
        let others = [shown(2, WindowKind::Synced, &[1])];
        assert!(plan_focus(&h, &shown(1, WindowKind::Private, &[1]), &others).is_empty());
        assert!(plan_focus(&h, &shown(1, WindowKind::Unsynced, &[1]), &others).is_empty());
    }

    #[derive(Clone, Debug)]
    enum Op {
        Open(u8),
        Focus(usize),
        Close(usize),
        Wake(usize, u8),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0u8..3).prop_map(Op::Open),
            (0usize..8).prop_map(Op::Focus),
            (0usize..8).prop_map(Op::Close),
            (0usize..8, 0u8..6).prop_map(|(w, t)| Op::Wake(w, t)),
        ]
    }

    proptest! {
        #[test]
        fn no_tab_is_ever_held_twice(ops in proptest::collection::vec(op(), 1..60)) {
            let mut set = WindowSet::default();
            let mut holder = Holder::default();
            let mut order: Vec<WindowId> = Vec::new();
            for op in ops {
                match op {
                    Op::Open(k) => {
                        let kind = [WindowKind::Synced, WindowKind::Unsynced, WindowKind::Private][k as usize];
                        order.push(set.open(kind, Uuid::nil()));
                    }
                    Op::Focus(i) if !order.is_empty() => {
                        let id = order[i % order.len()];
                        set.focus(id);
                        let sel = set.state(id).unwrap().selected;
                        let f = Shown { window: id, kind: set.state(id).unwrap().kind, tabs: sel.into_iter().collect() };
                        let others: Vec<Shown> = order.iter().filter(|&&o| o != id).map(|&o| {
                            let s = set.state(o).unwrap();
                            Shown { window: o, kind: s.kind, tabs: s.selected.into_iter().collect() }
                        }).collect();
                        let moves = plan_focus(&holder, &f, &others);
                        for m in &moves {
                            prop_assert_eq!(holder.0.get(&m.tab), Some(&m.from));
                        }
                        holder.apply(&moves);
                    }
                    Op::Wake(i, t) if !order.is_empty() => {
                        // A synced window selects tab t and wakes it unless someone holds it.
                        let id = order[i % order.len()];
                        if set.state(id).unwrap().kind == WindowKind::Synced {
                            set.set_selected(id, Some(tab(t.into())));
                            holder.0.entry(tab(t.into())).or_insert(id);
                        }
                    }
                    Op::Close(i) if !order.is_empty() => {
                        let id = order.remove(i % order.len());
                        let before: Vec<Uuid> = holder.0.iter().filter(|&(_, &w)| w == id).map(|(&t, _)| t).collect();
                        let take = set.close(id);
                        let moves = plan_close(&holder, id, take, &[]);
                        holder.apply(&moves);
                        holder.0.retain(|_, w| *w != id);
                        if take.is_some() {
                            for t in before {
                                prop_assert_eq!(holder.0.get(&t), take.as_ref());
                            }
                        }
                    }
                    _ => {}
                }
                // Every holder is a window that still exists, and only synced windows hold.
                for w in holder.0.values() {
                    prop_assert!(order.contains(w));
                }
            }
        }
    }
}
