//! Tab sleeping wiring. The memory coordinator (`onyx_browser::coordinator`) is the one owner of
//! when hidden tabs freeze or sleep: this module feeds it the facts (tabs, what is on screen,
//! protection flags, footprints, load times), runs its plan on a 5 s timer and on memory-pressure
//! events, and carries out each action after `confirm`. Hand-sleep commands, hover wake and
//! the page bookkeeping stay here and in `page_area::pages`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use dispatch2::{
    _dispatch_source_type_memorypressure, DispatchObject, DispatchQueue, DispatchRetained,
    DispatchSource, DispatchTime, dispatch_source_memorypressure_flags_t,
};
use objc2_app_kit::{NSApplication, NSWindow, NSWindowOcclusionState};
use onyx_browser::coordinator::{Action, Coordinator, Rung, SaveLevel};
use onyx_browser::habits::{self, Habits, Weights};
use uuid::Uuid;

use crate::features::window::{Browser, windows};

/// The Mac's memory in bytes.
pub fn physical_memory() -> u64 {
    objc2_foundation::NSProcessInfo::processInfo().physicalMemory()
}

/// Seconds between plans.
const TICK_SECS: u64 = 5;
/// A sleep runs this long after it is planned, so its save (`presave_tab`) has landed.
const PRESAVE_LEAD: f64 = 1.0;

#[derive(Default)]
struct State {
    coord: Option<Coordinator>,
    /// The tabs each window reports on screen (window id -> tabs).
    visible: HashMap<u64, HashSet<Uuid>>,
    /// Onyx resigned active and has not become active since.
    background: bool,
    load_start: HashMap<Uuid, Instant>,
}

thread_local! {
    /// The next-tab model (kept apart from STATE so closing a tab can reach it from inside the
    /// coordinator's borrow).
    static HABITS: RefCell<Option<Habits<Uuid>>> = const { RefCell::new(None) };
    static STATE: RefCell<State> = RefCell::default();
    static PRESSURE: RefCell<Option<DispatchRetained<DispatchSource>>> = const { RefCell::new(None) };
    static TICKING: Cell<bool> = const { Cell::new(false) };
    static SYNC_QUEUED: Cell<bool> = const { Cell::new(false) };
}

/// Weights are saved after the first trained switch, then after this many more.
const SAVE_EVERY: u32 = 10;
/// How sure the trained Habits model must be before its top guess is woken ahead of time.
const CONFIDENT: f32 = 0.5;

fn clock() -> (f64, u8, u8) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let secs = now as libc::time_t;
    // SAFETY: localtime_r fills the zeroed struct we pass and keeps no pointer to it.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    };
    (now, tm.tm_hour as u8, tm.tm_wday as u8)
}

fn with_habits<R>(dir: &std::path::Path, f: impl FnOnce(&mut Habits<Uuid>) -> R) -> Option<R> {
    HABITS.with(|h| {
        let mut h = h.try_borrow_mut().ok()?;
        let h = h.get_or_insert_with(|| {
            let w = std::fs::read(dir.join(habits::FILE)).map(|b| Weights::from_bytes(&b));
            Habits::new(w.unwrap_or_default())
        });
        Some(f(h))
    })
}

fn save_habits(dir: &std::path::Path, h: &Habits<Uuid>) {
    let _ = onyx_store::atomic::write(&dir.join(habits::FILE), &h.weights.to_bytes());
}

/// The other tabs, likeliest next first, with scores: what the intent builder (pointer, swipe
/// and keyboard hints) ranks by. Empty until the first selection.
pub fn predict(cx: &crate::context::AppContext) -> Vec<(Uuid, f32)> {
    with_habits(&cx.data_dir, |h| {
        let (now, hour, weekday) = clock();
        h.predict(now, hour, weekday)
    })
    .unwrap_or_default()
}

/// "Delete usage history": the learned weights go too (the file is removed by the trace).
pub fn reset_habits() {
    HABITS.with(|h| {
        if let Ok(mut h) = h.try_borrow_mut() {
            *h = None;
        }
    });
}

/// Seconds since launch: the coordinator's clock.
pub fn now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Runs `f` on the coordinator (made on first use for this Mac's memory). `None` when the
/// state is borrowed right now (a re-entrant call): callers skip, the next tick catches up.
pub fn with<R>(level: SaveLevel, f: impl FnOnce(&mut Coordinator) -> R) -> Option<R> {
    STATE.with(|s| {
        let mut s = s.try_borrow_mut().ok()?;
        let c = s
            .coord
            .get_or_insert_with(|| Coordinator::for_ram(level, physical_memory()));
        Some(f(c))
    })
}

fn level_now() -> SaveLevel {
    crate::context::context()
        .and_then(|cx| {
            let r = cx.settings.try_borrow().ok()?;
            let k = r.existing_key::<SaveLevel>("memory.saving_level")?;
            Some(r.get(&k))
        })
        .unwrap_or(SaveLevel::Balanced)
}

/// The user's "put frozen tabs to sleep after" choice, as the coordinator takes it.
fn sleep_override_now() -> Option<f64> {
    crate::context::context().and_then(|cx| {
        let r = cx.settings.try_borrow().ok()?;
        let k = r.existing_key::<String>("tabs.sleep_after")?;
        onyx_browser::coordinator::sleep_choice_secs(&r.get(&k))
    })
}

pub(crate) fn coord<R>(f: impl FnOnce(&mut Coordinator) -> R) -> Option<R> {
    let over = sleep_override_now();
    with(level_now(), |c| {
        // Every access re-reads it, so launch, a rebuilt coordinator and a changed setting all agree.
        c.set_sleep_override(over);
        f(c)
    })
}

/// The setting changed: every window's coordinator takes the new level now.
pub fn set_level(level: SaveLevel) {
    coord(|c| c.set_level(level));
    let _ = tick();
}

/// The setting changed: the coordinator takes the new delay now.
pub fn sleep_setting_changed() {
    coord(|_| ());
    let _ = tick();
}

/// The self-test hook: a fixed website-memory budget (MB) and stagger (s).
pub fn force_budget(mb: f64, stagger: f64) {
    coord(|c| {
        c.force_budget(mb);
        c.set_stagger(stagger);
    });
}

/// The tab's last load took this long (didStart to didFinish): its cost to bring back.
pub fn load_started(tab: Uuid) {
    STATE.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            s.load_start.insert(tab, Instant::now());
        }
    });
}

pub fn load_finished(tab: Uuid) {
    let took = STATE.with(|s| {
        s.try_borrow_mut()
            .ok()
            .and_then(|mut s| s.load_start.remove(&tab))
    });
    if let Some(t) = took {
        coord(|c| c.set_restore_cost(tab, t.elapsed().as_secs_f64(), now()));
    }
}

/// A footprint sample (MB) of a tab's web process, from the usage trace's 30 s sampler.
pub fn footprint(tab: Uuid, mb: f64) {
    coord(|c| c.set_footprint(tab, mb, now()));
}

/// The system's free memory in percent (`kern.memorystatus_level`, what the kernel itself
/// uses for pressure: free, reclaimable and compressible memory over the total).
fn system_free_percent() -> Option<f64> {
    let mut v: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name is a NUL-terminated string; `v` and `len` describe a valid c_int buffer.
    let r = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_level".as_ptr(),
            (&raw mut v).cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (r == 0).then_some(f64::from(v))
}

/// The 30 s sampler's reading of system memory: the coordinator's budget follows it.
pub fn sample_system_memory() {
    if let Some(p) = system_free_percent() {
        coord(|c| c.observe_memory(now(), p));
    }
}

/// What a tab row's status badge says: the tab is asleep or frozen (awake tabs have none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Asleep,
    Frozen,
}

impl Status {
    pub fn symbol(self) -> &'static str {
        match self {
            Status::Asleep => "moon.zzz",
            Status::Frozen => "snowflake",
        }
    }

    /// The VoiceOver label and badge tooltip.
    pub fn spoken(self) -> &'static str {
        match self {
            Status::Asleep => "Asleep, using no memory",
            Status::Frozen => "Frozen, paused to save memory",
        }
    }

    /// The hover card's top line; `waking` when hovering will wake the tab.
    pub fn note(self, waking: bool) -> String {
        let what = match self {
            Status::Asleep => "Asleep: using no memory.",
            Status::Frozen => "Frozen: paused to save memory.",
        };
        if waking {
            format!("{what} Waking it\u{2026}")
        } else {
            what.to_string()
        }
    }
}

/// The tab's badge: asleep when it has no live page (`awake` false), frozen when the
/// coordinator froze its live page.
pub fn status(tab: Uuid, awake: bool) -> Option<Status> {
    if !awake {
        return Some(Status::Asleep);
    }
    (coord(|c| c.rung(tab)).flatten() == Some(Rung::Frozen)).then_some(Status::Frozen)
}

/// Hovering woke a frozen tab: the coordinator treats it as live again (and won't refreeze it
/// until its grace period passes), and its row drops the badge.
pub fn unfreeze(tab: Uuid) {
    if coord(|c| c.rung(tab)) == Some(Some(Rung::Frozen)) {
        coord(|c| c.set_rung(tab, Rung::Live, now()));
        rung_changed(tab);
    }
}

/// Redraws just `tab`'s row in every window.
pub fn rung_changed(tab: Uuid) {
    for b in windows() {
        b.sidebar.reload_row(tab);
    }
}

fn window_of_page(tab: Uuid) -> Option<std::rc::Rc<Browser>> {
    windows().into_iter().find(|b| b.is_awake(tab))
}

fn window_of_tab(tab: Uuid) -> Option<std::rc::Rc<Browser>> {
    windows().into_iter().find(|b| {
        b.controller
            .try_borrow()
            .is_ok_and(|c| c.tree().item(tab).is_some())
    })
}

/// Brings the coordinator's picture in line with the windows: tabs that exist (created,
/// restored asleep, moved profile) are tracked and closed ones forgotten, rungs follow
/// what pages exist, protection flags and hidden spaces are refreshed.
fn sync_all() {
    let now = now();
    let mut seen: HashMap<Uuid, Uuid> = HashMap::new(); // tab -> space
    let mut live: HashSet<Uuid> = HashSet::new();
    let mut shown_spaces: HashSet<Uuid> = HashSet::new();
    let mut flags: Vec<(Uuid, onyx_browser::sleeper::Flags)> = Vec::new();
    let mut space_keep: HashMap<Uuid, bool> = HashMap::new();
    let mut front: HashSet<Uuid> = HashSet::new();
    let mut urls: Vec<(Uuid, url::Url, Uuid)> = Vec::new(); // tab, address, profile store
    for b in windows() {
        let (Ok(c), Ok(p)) = (b.controller.try_borrow(), b.pages.try_borrow()) else {
            return; // a modal or menu holds a window's state: try again next tick
        };
        shown_spaces.insert(c.current_space());
        for sp in c.tree().spaces.iter().filter(|s| s.deleted_at.is_none()) {
            space_keep.insert(sp.id, sp.keep_awake);
            front.extend(c.selected_in(sp.id));
        }
        for item in c
            .tree()
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none() && !i.is_folder())
        {
            if let Some(space) = c.tree().space_id_of(item.id) {
                seen.insert(item.id, space);
                if let (Some(u), Some(st)) = (c.tab_url(item.id), c.tree().store_of(space)) {
                    urls.push((item.id, u, st));
                }
            }
        }
        live.extend(p.ids());
        flags.extend(p.flags());
    }
    let on_screen: HashSet<Uuid> = STATE.with(|s| {
        s.try_borrow()
            .map(|s| s.visible.values().flatten().copied().collect())
            .unwrap_or_default()
    });
    let mut changed: Vec<Uuid> = Vec::new();
    let mut gone: Vec<Uuid> = Vec::new();
    coord(|c| {
        for (sp, keep) in &space_keep {
            c.set_space_shown(*sp, shown_spaces.contains(sp), now);
            c.set_space_keep_awake(*sp, *keep);
        }
        let entries: Vec<(onyx_browser::dupes::Entry, url::Url)> = urls
            .into_iter()
            .map(|(id, u, store)| {
                let visible = on_screen.contains(&id);
                let e = onyx_browser::dupes::Entry {
                    id,
                    store,
                    last_used: c.last_used(id).unwrap_or(0.0),
                    awake: live.contains(&id) || visible,
                    visible,
                };
                (e, u)
            })
            .collect();
        let dup: HashSet<Uuid> =
            onyx_browser::dupes::sleep_first(&onyx_browser::dupes::groups(&entries))
                .into_iter()
                .collect();
        for (id, space) in &seen {
            let is_live = live.contains(id);
            let before = c.rung(*id);
            match c.rung(*id) {
                None => c.track(
                    *id,
                    50.0,
                    if is_live { Rung::Live } else { Rung::Asleep },
                    now,
                ),
                Some(Rung::Asleep) if is_live => c.set_rung(*id, Rung::Live, now),
                Some(r) if r != Rung::Asleep && !is_live && !on_screen.contains(id) => {
                    c.set_rung(*id, Rung::Asleep, now);
                }
                _ => {}
            }
            if before.is_some() && c.rung(*id) != before {
                changed.push(*id);
            }
            c.set_hidden_space(*id, !shown_spaces.contains(space));
            c.set_tab_space(*id, *space, front.contains(id));
            c.set_duplicate(*id, dup.contains(id));
        }
        for id in c.ids() {
            if !seen.contains_key(&id) {
                c.forget(id);
                gone.push(id);
            }
        }
        for (id, f) in flags {
            c.set_flags(id, f, now);
        }
    });
    HABITS.with(|h| {
        if let Ok(mut h) = h.try_borrow_mut() {
            for id in gone {
                h.iter_mut().for_each(|h| h.forget(id));
            }
        }
    });
    for id in changed {
        rung_changed(id);
    }
    for b in windows() {
        b.sync_visible();
    }
}

/// A tab was created, closed or moved: tracks and forgets now (after the controller's own
/// event has finished, once per burst) instead of at the next tick.
pub fn tree_changed() {
    if SYNC_QUEUED.with(|q| q.replace(true)) {
        return;
    }
    DispatchQueue::main().exec_async(|| {
        SYNC_QUEUED.with(|q| q.set(false));
        sync_all();
    });
}

/// One planning round: sync, plan, and schedule every proposed action (returned for tests).
pub fn tick() -> Vec<Action> {
    sync_all();
    let now = now();
    let actions = coord(|c| c.plan(now)).unwrap_or_default();
    for a in &actions {
        schedule(*a, now);
    }
    actions
}

fn schedule(a: Action, now: f64) {
    let mut delay = (a.at - now).max(0.0);
    if a.to == Rung::Asleep {
        // A planned sleep exists: save the tab's state and extras now so sleeping is instant.
        if let Some(b) = window_of_page(a.id) {
            b.presave_tab(a.id);
        }
        delay = delay.max(PRESAVE_LEAD);
    }
    let when = DispatchTime::try_from(Duration::from_secs_f64(delay)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || perform(a));
}

fn perform(a: Action) {
    let now = now();
    match a.to {
        Rung::Live => {
            // A tab a feature shows itself (a doc, a PDF) never gets a web page this way.
            let hosted = window_of_tab(a.id).is_some_and(|b| {
                crate::features::FEATURES
                    .iter()
                    .any(|f| f.page_content(&b.cx, a.id).is_some())
            });
            if hosted {
                return;
            }
            if coord(|c| c.confirm(a.id, Rung::Live, now)) == Some(true) {
                if let Some(b) = window_of_tab(a.id) {
                    b.page_for(a.id); // loads in the background, not attached
                }
                rung_changed(a.id);
            }
        }
        Rung::Frozen => {
            // WebKit freezes a hidden page on its own (`tabs.freeze_after_secs`).
            if coord(|c| c.confirm(a.id, Rung::Frozen, now)) == Some(true) {
                rung_changed(a.id);
            }
        }
        Rung::Asleep => {
            let Some(b) = window_of_page(a.id) else {
                return;
            };
            // Re-checked on the spot: shown, in a split on screen, or holding a live pop-up.
            if b.shown() == Some(a.id) || !b.can_sleep(a.id) {
                return;
            }
            if coord(|c| c.confirm(a.id, Rung::Asleep, now)) == Some(true) {
                b.sleep(vec![a.id]);
            }
        }
    }
}

fn arm_tick() {
    let when = DispatchTime::try_from(Duration::from_secs(TICK_SECS)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, || {
        let _ = tick();
        arm_tick();
    });
}

fn is_occluded(w: &NSWindow) -> bool {
    w.isMiniaturized() || !w.occlusionState().contains(NSWindowOcclusionState::Visible)
}

impl Browser {
    /// Reports the tabs this window shows (the selected tab and a split's panes) to the
    /// coordinator; none while Onyx is in the background and this window is minimised or
    /// covered. A tab that becomes visible while asleep is a tab fault.
    pub(crate) fn sync_visible(&self) {
        let (shown, split) = {
            let Ok(p) = self.pages.try_borrow() else {
                return;
            };
            (p.shown(), p.visible_split().to_vec())
        };
        let background = STATE.with(|s| {
            let Ok(mut s) = s.try_borrow_mut() else {
                return false;
            };
            if s.background && NSApplication::sharedApplication(self.cx.mtm).isActive() {
                s.background = false;
            }
            s.background
        });
        let mut want: HashSet<Uuid> = HashSet::new();
        if !(background && is_occluded(&self.window)) {
            want.extend(shown);
            want.extend(split);
        }
        let Some(old) = STATE.with(|s| {
            let mut s = s.try_borrow_mut().ok()?;
            Some(s.visible.insert(self.id, want.clone()).unwrap_or_default())
        }) else {
            return;
        };
        let now = now();
        let others: HashSet<Uuid> = STATE.with(|s| {
            s.try_borrow()
                .map(|s| {
                    s.visible
                        .iter()
                        .filter(|(w, _)| **w != self.id)
                        .flat_map(|(_, v)| v.iter().copied())
                        .collect()
                })
                .unwrap_or_default()
        });
        for t in want.difference(&old) {
            let fault = coord(|c| {
                if c.rung(*t).is_none() {
                    c.track(*t, 50.0, Rung::Live, now);
                }
                c.set_visible(*t, true, now)
            });
            // The trace records a selection itself; a split pane gets no selection.
            if fault == Some(true) && Some(*t) != shown {
                crate::features::usage_trace::record_fault(&self.cx, *t);
            }
        }
        for t in old.difference(&want).filter(|t| !others.contains(t)) {
            coord(|c| c.set_visible(*t, false, now));
        }
    }

    /// The selection moved to `to`: teaches the Habits model (never from private windows, and
    /// only while "usage history" is on) and tells the coordinator which tab to keep ready.
    pub(crate) fn note_selection(&self, _from: Option<Uuid>, to: Option<Uuid>) {
        let Some(to) = to else { return };
        crate::features::intent::used(self, to);
        let space = self.controller.borrow().tree().space_id_of(to);
        let (Some(space), false) = (space, self.controller.borrow().is_private()) else {
            coord(|c| c.set_predicted_next(None));
            return;
        };
        let train = crate::features::usage_trace::enabled(&self.cx);
        with_habits(&self.cx.data_dir, |h| {
            let (now, hour, weekday) = clock();
            let before = h.weights.updates;
            h.train = train;
            h.select(to, space, now, hour, weekday);
            if h.weights.updates != before && (before == 0 || h.weights.updates % SAVE_EVERY == 0) {
                save_habits(&self.cx.data_dir, h);
            }
        });
        // Only a confident, trained guess is kept ready: the coordinator reloads it if it is
        // asleep, which would undo every sleep of "the previous tab" while the model is untrained.
        let trained = with_habits(&self.cx.data_dir, |h| h.trained()).unwrap_or(false);
        let predicted = predict(&self.cx)
            .first()
            .filter(|p| trained && p.1 >= CONFIDENT)
            .map(|p| p.0);
        coord(|c| c.set_predicted_next(predicted.filter(|p| *p != to)));
    }

    /// Re-reports what this window shows (the page area calls it as the selection or split
    /// changes).
    pub(crate) fn run_sleeper(&self) {
        self.sync_visible();
    }

    pub(crate) fn sleep(&self, ids: Vec<Uuid>) {
        if !ids.is_empty() {
            eprintln!("onyx: putting {} tabs to sleep", ids.len());
        }
        let mut slept = false;
        for id in ids {
            let page = self.take_for_sleep(id);
            if let Some(page) = page {
                page.ns_view().removeFromSuperview();
                // WebKit would keep this page's process cached for a while.
                onyx_engine_webkit::private::clear_web_process_cache(page.web_view());
                slept = true;
            }
        }
        // Sleeping rows are drawn dimmed, so redraw them.
        if slept {
            self.sidebar.reload();
        }
    }

    /// Puts every live tab to sleep except the one on screen (and its split).
    pub(crate) fn sleep_others(&self) {
        let ids = self.pages.borrow().sleepable();
        self.pages.borrow_mut().mark_hand_slept(&ids);
        self.sleep(ids);
    }

    /// Puts `id` to sleep; when it is the tab on screen, the previous (or neighbouring) tab takes
    /// the screen first.
    pub(crate) fn sleep_tab(&self, id: Uuid) {
        // A tab playing sound, using the camera, with an unsent form or an open sign-in pop-up
        // stays awake: say so instead of switching away for nothing.
        let live = self.pages.borrow().get(id).is_some();
        if live && !self.pages.borrow().sleepable_if_hidden(id) {
            self.toast("This tab is busy (sound, camera, a form or a pop-up), so it stays awake.");
            return;
        }
        // A background tab sleeps right away; only the shown one waits for the switch away.
        self.pages.borrow_mut().mark_hand_slept(&[id]);
        if self.controller.borrow().selected() != Some(id) {
            self.sleep(vec![id]);
            return;
        }
        {
            self.controller.borrow_mut().select_other_than(id);
            if self.controller.borrow().selected() == Some(id) {
                return;
            }
        }
        // After the controller's own events (queued first), so the selection has moved on.
        let me = self.id;
        DispatchQueue::main().exec_async(move || {
            if let Some(b) = crate::features::window::find(me) {
                b.sleep(vec![id]);
            }
        });
    }

    /// Whether `tab` has a live page in this window.
    pub(crate) fn is_awake(&self, tab: Uuid) -> bool {
        self.pages.borrow().get(tab).is_some()
    }

    /// Whether `tab` may be put to sleep by hand: awake, not in the split on screen, not
    /// protected. The tab on screen counts: another tab takes its place first.
    pub(crate) fn can_sleep(&self, tab: Uuid) -> bool {
        self.pages.borrow().sleepable_if_hidden(tab)
    }

    /// The system says memory is short: the hooks of the features run, and the coordinator
    /// plans at once (see `on_memory_pressure` below).
    pub fn on_memory_pressure(&self) {
        for f in crate::features::FEATURES {
            f.on_memory_pressure(&self.cx);
        }
    }

    /// Onyx went to the background: windows that are minimised or covered stop counting their
    /// tabs as on screen.
    pub fn on_background(&self) {
        STATE.with(|s| {
            if let Ok(mut s) = s.try_borrow_mut() {
                s.background = true;
            }
        });
        self.sync_visible();
    }
}

/// Self-test only: the hidden test app is never active, so after a resign-active it counts as
/// "in the background" for good; a step that clicks a tab like a user would clears that first.
pub(crate) fn clear_background() {
    STATE.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            s.background = false;
        }
    });
}

/// Starts the coordinator's 5 s timer and forwards the system's memory-pressure warnings to it.
pub fn watch_memory_pressure() {
    if !TICKING.with(|t| t.replace(true)) {
        arm_tick();
    }
    let mask = dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_WARN.0
        | dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_CRITICAL.0;
    // SAFETY: a memory-pressure source takes no handle; the mask holds memory-pressure flags;
    // the main queue outlives the source.
    let source = unsafe {
        DispatchSource::new(
            &raw const _dispatch_source_type_memorypressure as *mut _,
            0,
            mask as usize,
            Some(DispatchQueue::main()),
        )
    };
    source.set_event_handler_f(on_memory_pressure);
    source.resume();
    PRESSURE.with(|p| *p.borrow_mut() = Some(source));
}

extern "C" fn on_memory_pressure(_context: *mut std::ffi::c_void) {
    for b in windows() {
        b.on_memory_pressure();
    }
    eprintln!("onyx: memory pressure, planning");
    coord(|c| c.pressure(now()));
    let _ = tick();
}
