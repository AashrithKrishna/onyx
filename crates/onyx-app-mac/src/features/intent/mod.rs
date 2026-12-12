//! Intent: early hints (pointer, swipe, keyboard) that a hidden tab is about to be opened, and
//! the warm-up they trigger. `onyx_browser::intent` holds the policy; this module feeds it
//! the signals, does the warming (a frozen tab is thawed, a sleeping one reloads behind its
//! picture, not attached) and cools a warm tab that goes unused. Warming never happens under
//! memory pressure or over the budget, never in private windows, and never inside a swipe
//! frame (the swipe's hint runs after it).

use std::cell::RefCell;
use std::time::Instant;

use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use onyx_browser::intent::{
    Counts, Decision, Kind, Ledger, Pointer, Rest, RowRect, Swipe, SwipeSignal, Typing, Warm, Was,
};
use onyx_browser::coordinator::Rung;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::Feature;
use crate::features::sleeper::{self, coord, now};
use crate::features::window::{Browser, windows};

pub struct IntentFeature;
pub static FEATURE: IntentFeature = IntentFeature;

#[derive(Default)]
struct State {
    ledger: Ledger,
    pointer: Pointer,
    rest: Rest,
    swipe: Swipe,
    typing: Typing,
    ctrl_down: bool,
    /// Bumped by every key, click and modifier change: a Ctrl hold is only clean if it did not move.
    ctrl_gen: u64,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static T0: Instant = Instant::now();
    /// The self-test pretends the pager is moving.
    static FORCE_MOVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().map(|mut s| f(&mut s)))
}

fn ms() -> f64 {
    T0.with(|t| t.elapsed().as_secs_f64() * 1000.0)
}

/// Self-test hook: act as if a swipe were running.
pub fn force_moving(on: bool) {
    FORCE_MOVING.with(|f| f.set(on));
}

fn swiping() -> bool {
    FORCE_MOVING.with(std::cell::Cell::get) || crate::features::pager::is_moving()
}

/// Forgets every outcome (the self-test starts from a clean ledger).
pub fn reset() {
    with(|s| s.ledger = Ledger::default());
}

/// The counters of one kind (for the self-test).
pub fn counts(kind: Kind) -> Counts {
    with(|s| s.ledger.counts(kind)).unwrap_or_default()
}

/// All kinds together.
pub fn total() -> Counts {
    with(|s| s.ledger.total()).unwrap_or_default()
}

/// The tab that is warm now because of a hint.
pub fn warm_now() -> Option<Warm> {
    with(|s| s.ledger.current()).flatten()
}

/// How long the pointer rests on a row before it counts as hover (ms), tuned to this mouse.
pub fn dwell_ms() -> u64 {
    with(|s| s.ledger.dwell_ms()).unwrap_or(onyx_browser::intent::DWELL_MS) as u64
}

/// The tab most likely to be wanted next among `candidates` (best first): the Habits model's
/// highest-ranked listed tab, else the first.
pub fn likely_next(cx: &crate::context::AppContext, candidates: &[Uuid]) -> Option<Uuid> {
    sleeper::predict(cx)
        .into_iter()
        .map(|(t, _)| t)
        .find(|t| candidates.contains(t))
        .or_else(|| candidates.first().copied())
}

thread_local! {
    /// Counts the sleeping rows the pointer has rested on (only the latest may predecode).
    static PREDECODE_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The pointer is on a sleeping tab's row and policy will not warm it, so a click would wake it
/// behind its picture: decode that picture once the pointer has rested 150 ms (a pass over
/// the rows decodes nothing).
fn predecode_later(b: &Browser, tab: Uuid) {
    let seq = PREDECODE_SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let me = b.id;
    crate::later(150, move || {
        let Some(b) = crate::features::window::find(me) else {
            return;
        };
        if PREDECODE_SEQ.with(|s| s.get()) == seq && !b.is_awake(tab) && b.shown() != Some(tab) && !swiping() {
            b.predecode_snapshot(tab);
        }
    });
}

/// A hint names `tab`: warms it when policy allows.
pub fn hint(b: &Browser, tab: Uuid, kind: Kind) {
    if b.controller.try_borrow().map_or(true, |c| c.is_private()) {
        return;
    }
    let hosted = crate::features::FEATURES
        .iter()
        .any(|f| f.page_content(&b.cx, tab).is_some());
    let page_tab = b
        .controller
        .try_borrow()
        .is_ok_and(|c| c.tree().item(tab).is_some_and(|i| !i.is_folder()));
    if hosted || !page_tab || b.shown() == Some(tab) {
        return;
    }
    let awake = b.is_awake(tab);
    let was = if !awake {
        // Never make a web view while the sidebar is moving between spaces.
        if swiping() {
            return;
        }
        let ago = b.pages.try_borrow().ok().and_then(|p| p.hand_slept_ago(tab));
        if !onyx_browser::sleeper::wakes_on_hover(false, ago) {
            return predecode_later(b, tab);
        }
        Was::Asleep
    } else if sleeper::status(tab, true) == Some(sleeper::Status::Frozen) {
        Was::Frozen
    } else {
        return;
    };
    let t = now();
    let room = coord(|c| c.room_for(tab, t)).unwrap_or(false);
    let Some(decision) = with(|s| s.ledger.request(t, tab, kind, was, room)) else {
        return if was == Was::Asleep { predecode_later(b, tab) };
    };
    let Decision::Warm { replace } = decision else {
        return if was == Was::Asleep { predecode_later(b, tab) };
    };
    if let Some(old) = replace {
        record_outcome(b, old, false, 0.0);
        cool(old);
    }
    match was {
        Was::Asleep => {
            b.predecoded.borrow_mut().take();
            b.page_for(tab); // loads in the background, not attached
            coord(|c| c.set_rung(tab, Rung::Live, now()));
            b.run_sleeper();
            sleeper::rung_changed(tab);
        }
        Was::Frozen => sleeper::unfreeze(tab),
    }
    crate::features::usage_trace::record_warm(&b.cx, tab, kind.name());
    crate::later((onyx_browser::intent::EXPIRY * 1000.0) as u64 + 100, expire);
}

/// The status the hover card should explain for `tab` while a hint is waking it (the tab has
/// already left that rung).
pub fn waking(tab: Uuid) -> Option<sleeper::Status> {
    warm_now().filter(|w| w.tab == tab).map(|w| match w.was {
        Was::Asleep => sleeper::Status::Asleep,
        Was::Frozen => sleeper::Status::Frozen,
    })
}

/// The selection moved to `to`.
pub fn used(b: &Browser, to: Uuid) {
    let Some(Some(o)) = with(|s| s.ledger.used(now(), to)) else {
        return;
    };
    record_outcome(b, o.warm, true, o.head_start * 1000.0);
}

fn record_outcome(b: &Browser, w: Warm, used: bool, head_ms: f64) {
    crate::features::usage_trace::record_outcome(&b.cx, w.tab, w.kind.name(), used, head_ms);
}

fn expire() {
    let Some(Some(o)) = with(|s| s.ledger.expire(now())) else {
        return;
    };
    if let Some(b) = windows().into_iter().find(|b| b.is_awake(o.warm.tab)) {
        record_outcome(&b, o.warm, false, 0.0);
    }
    cool(o.warm);
}

/// Memory pressure arrived: whatever was warmed goes back at once.
pub fn pressure() {
    if let Some(Some(w)) = with(|s| s.ledger.cancel()) {
        cool(w);
    }
}

/// Puts a warm tab back where it was, unless the user or the coordinator now needs it.
fn cool(w: Warm) {
    let Some(b) = windows().into_iter().find(|b| b.is_awake(w.tab)) else {
        return;
    };
    if b.shown() == Some(w.tab) || coord(|c| c.predicted()).flatten() == Some(w.tab) {
        return;
    }
    match w.was {
        Was::Frozen => {
            coord(|c| c.set_rung(w.tab, Rung::Frozen, now()));
            sleeper::rung_changed(w.tab);
        }
        Was::Asleep => {
            if b.can_sleep(w.tab) && coord(|c| c.confirm(w.tab, Rung::Asleep, now())) == Some(true) {
                b.sleep(vec![w.tab]);
            }
        }
    }
}

// MARK: pointer

/// The pointer moved over the sidebar (`x`, `y` in the outline's coordinates) and is on `row`
/// (a tab) or nothing. `rows` lists the visible tab rows, asked for only when the pointer is
/// slowing toward one.
pub fn pointer(b: &Browser, x: f64, y: f64, row: Option<Uuid>, rows: impl FnOnce() -> Vec<RowRect>) {
    pointer_at(b, ms(), x, y, row, rows);
}

/// `pointer` with the time given (ms), for the self-test.
pub fn pointer_at(
    b: &Browser,
    t: f64,
    x: f64,
    y: f64,
    row: Option<Uuid>,
    rows: impl FnOnce() -> Vec<RowRect>,
) {
    let named = with(|s| {
        s.pointer.push(t, x, y);
        s.rest.moved(t, row);
        s.pointer.approach(rows)
    })
    .flatten();
    if let Some(id) = named {
        hint(b, id, Kind::Approach);
    }
}

pub fn pointer_left() {
    with(|s| {
        s.pointer.clear();
        s.rest.moved(0.0, None);
    });
}

/// Mouse down on a tab row.
pub fn press(b: &Browser, tab: Uuid) {
    hint(b, tab, Kind::Press);
}

// MARK: swipe

/// The swipe began.
pub fn swipe_begin() {
    with(|s| s.swipe.begin());
}

/// The pager's shown offset moved: `offset` points from the starting page (positive toward the
/// next space); `space_in` names the space `dir` steps away. Cheap; any warming runs after the
/// frame.
pub fn swipe_track(offset: f64, space_in: impl FnOnce(i32) -> Option<Uuid>) {
    let Some(sig) = with(|s| s.swipe.track(offset)) else {
        return;
    };
    match sig {
        SwipeSignal::None => {}
        SwipeSignal::Warm(dir) => {
            let Some(space) = space_in(dir) else { return };
            crate::later(20, move || {
                let Some(b) = crate::features::window::browser() else {
                    return;
                };
                let front = b.controller.try_borrow().ok().and_then(|c| c.selected_in(space));
                if let Some(tab) = front {
                    hint(&b, tab, Kind::Swipe);
                }
            });
        }
        SwipeSignal::Cancel => {
            crate::later(20, || {
                if warm_now().is_some_and(|w| w.kind == Kind::Swipe)
                    && let Some(Some(w)) = with(|s| s.ledger.cancel())
                {
                    cool(w);
                }
            });
        }
    }
}

// MARK: keyboard and command bar

/// Ctrl went down on its own: warm the likely Ctrl+Tab target, else a neighbouring space's
/// front tab. `tab_targets` is the switcher's list (current first).
pub(crate) fn ctrl_held(b: &Browser) {
    let (tabs, neighbours) = {
        let Ok(c) = b.controller.try_borrow() else { return };
        let tabs = crate::features::command_bar::switcher_targets(b);
        let spaces: Vec<Uuid> = c.tree().ordered_spaces().iter().map(|s| s.id).collect();
        let at = spaces.iter().position(|s| *s == c.current_space()).unwrap_or(0);
        let front = |i: Option<usize>| i.and_then(|i| spaces.get(i)).and_then(|s| c.selected_in(*s));
        let next = front(Some(at + 1));
        let prev = front(at.checked_sub(1));
        (tabs, [next, prev].into_iter().flatten().collect::<Vec<_>>())
    };
    let cold = |id: &Uuid| !b.is_awake(*id) || sleeper::status(*id, true).is_some();
    if let Some(t) = tabs.get(1).filter(|t| cold(t)) {
        return hint(b, *t, Kind::CtrlTab);
    }
    let cold_neighbours: Vec<Uuid> = neighbours.into_iter().filter(cold).collect();
    if let Some(t) = likely_next(&b.cx, &cold_neighbours) {
        hint(b, t, Kind::CtrlSpace);
    }
}

/// The Ctrl+Tab switcher highlights `tab`.
pub fn switcher(b: &Browser, tab: Uuid) {
    hint(b, tab, Kind::Switcher);
}

/// The command bar's results changed for `typed`; `top` is the first result when it is an
/// open tab.
pub fn typed(b: &Browser, typed: &str, top: Option<Uuid>) {
    let Some(Some((tab, strong))) = with(|s| s.typing.typed(typed, top)) else {
        return;
    };
    // Early letters only thaw a frozen tab; a steady top match may reload a sleeping one.
    if strong || b.is_awake(tab) {
        hint(b, tab, Kind::Typing);
    }
}

pub fn typing_done() {
    with(|s| s.typing.reset());
}

/// How long Ctrl must be held by itself before it counts as a hint (ms).
const CTRL_HOLD_MS: u64 = 150;

impl Feature for IntentFeature {
    fn on_event(&self, _cx: &AppContext, event: &NSEvent) -> bool {
        match event.r#type() {
            // Any key or click spoils a Ctrl hold (Ctrl+click, Ctrl+A, Ctrl+Tab).
            NSEventType::KeyDown
            | NSEventType::LeftMouseDown
            | NSEventType::RightMouseDown
            | NSEventType::OtherMouseDown => {
                with(|s| s.ctrl_gen += 1);
            }
            NSEventType::FlagsChanged => {
                let f = event.modifierFlags();
                let only_ctrl = f.contains(NSEventModifierFlags::Control)
                    && !f.intersects(
                        NSEventModifierFlags::Command
                            | NSEventModifierFlags::Option
                            | NSEventModifierFlags::Shift,
                    );
                let gen_ = with(|s| {
                    s.ctrl_down = only_ctrl;
                    s.ctrl_gen += 1;
                    s.ctrl_gen
                });
                if let (true, Some(g)) = (only_ctrl, gen_) {
                    // Only if nothing else happened for the whole hold, and after the event.
                    crate::later(CTRL_HOLD_MS, move || {
                        if with(|s| s.ctrl_gen == g && s.ctrl_down) == Some(true)
                            && let Some(b) = crate::features::window::browser()
                        {
                            ctrl_held(&b);
                        }
                    });
                }
            }
            _ => {}
        }
        false
    }

    fn on_memory_pressure(&self, _cx: &AppContext) {
        pressure();
    }
}
