//! The memory coordinator core: decides each hidden tab's rung (Live, Frozen, Asleep) from a
//! GDSF keep score and a website-memory budget that a tab-fault feedback loop adjusts. Pure
//! policy, driven with an explicit `now` in f64 seconds like `sleeper`; no objc2.
//!
//! `plan` only proposes actions. The controller runs each one at its `at` time and calls
//! `confirm` right before doing it; `confirm` re-checks the tab and commits the new rung.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::sleeper::Flags;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rung {
    Live,
    Frozen,
    Asleep,
}

fn rank(r: Rung) -> u8 {
    match r {
        Rung::Live => 0,
        Rung::Frozen => 1,
        Rung::Asleep => 2,
    }
}

/// The "Memory saving" levels (`memory.saving_level`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveLevel {
    Balanced,
    Aggressive,
    Maximum,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    /// Starting website-memory budget (MB); the fault loop moves it within `min_mb..=max_mb`.
    pub budget_mb: f64,
    pub min_mb: f64,
    pub max_mb: f64,
    /// Seconds hidden before a tab freezes / falls asleep.
    pub freeze_after: f64,
    pub sleep_after: f64,
    /// Aggressive and Maximum: only the front tab plus one predicted next tab are kept awake
    /// (the budget and short timers do the work; informational for the settings UI).
    pub front_only: bool,
}

const GIB: u64 = 1 << 30;

impl SaveLevel {
    /// Presets for a Mac with 16 GB or more.
    pub fn preset(self) -> Preset {
        self.preset_for(16 * GIB)
    }

    /// Budgets come from the tab simulator: Balanced 1500 MB (1000 on 8 GB or less),
    /// Aggressive 750, Maximum 500.
    pub fn preset_for(self, ram_bytes: u64) -> Preset {
        match self {
            SaveLevel::Balanced if ram_bytes <= 8 * GIB => Preset {
                budget_mb: 1000.0,
                min_mb: 600.0,
                max_mb: 2000.0,
                freeze_after: 25.0,
                sleep_after: 1800.0,
                front_only: false,
            },
            SaveLevel::Balanced => Preset {
                budget_mb: 1500.0,
                min_mb: 750.0,
                max_mb: 3000.0,
                freeze_after: 25.0,
                sleep_after: 1800.0,
                front_only: false,
            },
            SaveLevel::Aggressive => Preset {
                budget_mb: 750.0,
                min_mb: 400.0,
                max_mb: 1500.0,
                freeze_after: 10.0,
                sleep_after: 300.0,
                front_only: true,
            },
            SaveLevel::Maximum => Preset {
                budget_mb: 500.0,
                min_mb: 250.0,
                max_mb: 1000.0,
                freeze_after: 5.0,
                sleep_after: 60.0,
                front_only: true,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub preset: Preset,
    pub ram_bytes: u64,
    /// At most one sleep action per this many seconds.
    pub stagger: f64,
    /// Target tab faults per hour; above it the budget grows, below it it shrinks.
    pub fault_target_per_hour: f64,
    /// The budget may move at most once per this many seconds.
    pub adapt_every: f64,
    /// Budget change per adaptation, as a fraction.
    pub grow: f64,
    pub shrink: f64,
    /// Use-frequency half-life (s).
    pub half_life: f64,
    /// Balanced only: a hot space (left lately) keeps its other tabs frozen instead of
    /// sleeping them at once; the budget and memory pressure still evict them.
    pub hot_frozen: bool,
}

impl Config {
    pub fn new(level: SaveLevel) -> Config {
        Config::for_ram(level, 16 * GIB)
    }

    pub fn for_ram(level: SaveLevel, ram_bytes: u64) -> Config {
        Config {
            preset: level.preset_for(ram_bytes),
            ram_bytes,
            stagger: 3.0,
            fault_target_per_hour: 6.0,
            adapt_every: 60.0,
            grow: 0.10,
            shrink: 0.05,
            half_life: 86_400.0,
            hot_frozen: true,
        }
    }

    /// Replace invalid values (non-finite, non-positive windows, min > max) with safe ones.
    fn sanitized(mut self) -> Config {
        let d = Config::for_ram(SaveLevel::Balanced, self.ram_bytes);
        let pos = |v: f64, dv: f64| if v.is_finite() && v > 0.0 { v } else { dv };
        let nonneg = |v: f64, dv: f64| if v.is_finite() && v >= 0.0 { v } else { dv };
        let p = &mut self.preset;
        p.min_mb = pos(p.min_mb, d.preset.min_mb);
        p.max_mb = pos(p.max_mb, d.preset.max_mb);
        if p.min_mb > p.max_mb {
            std::mem::swap(&mut p.min_mb, &mut p.max_mb);
        }
        p.budget_mb = if p.budget_mb.is_finite() {
            p.budget_mb
        } else {
            p.min_mb
        }
        .clamp(p.min_mb, p.max_mb);
        p.freeze_after = nonneg(p.freeze_after, d.preset.freeze_after);
        p.sleep_after = nonneg(p.sleep_after, d.preset.sleep_after).max(p.freeze_after);
        self.stagger = nonneg(self.stagger, d.stagger);
        self.fault_target_per_hour = nonneg(self.fault_target_per_hour, d.fault_target_per_hour);
        self.adapt_every = pos(self.adapt_every, d.adapt_every);
        self.grow = nonneg(self.grow, d.grow);
        self.shrink = nonneg(self.shrink, d.shrink).min(0.9);
        self.half_life = pos(self.half_life, d.half_life);
        self
    }
}

/// A move for the controller: run it at `at` (seconds), calling `confirm` first.
/// `to` Live is a wake of the predicted next tab.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Action {
    pub id: Uuid,
    pub to: Rung,
    pub at: f64,
}

#[derive(Clone, Debug)]
struct Tab {
    rung: Rung,
    visible: bool,
    /// When the tab was last shown, hidden, woken or unprotected.
    since: f64,
    freq: f64,
    freq_at: f64,
    footprint_mb: f64,
    /// Estimated cost to bring it back (seconds of load time, or any consistent weight).
    restore_cost: f64,
    flags: Flags,
    /// GDSF inflation value when the tab was last used.
    l_at_use: f64,
    /// Asleep because the budget evicted it (only those faults tune the budget).
    evicted: bool,
    /// Smallest footprint sampled since the page last loaded (infinite until sampled).
    base_mb: f64,
    /// When a bloat restart last ran (negative infinity if never).
    bloat_at: f64,
    /// The tab's space is shown in no window: it goes first.
    hidden_space: bool,
    /// The space the tab is in, and whether it is that space's selected (front) tab.
    space: Option<Uuid>,
    front: bool,
    /// A hidden copy of a page that is awake elsewhere: the lowest keep score.
    dup: bool,
}

/// How warm a space the user is not on is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Temp {
    /// Shown in a window, or "Keep this space awake": normal rules.
    Current,
    /// Left or returned to recently: only the front tab may stay Frozen.
    Hot,
    /// Not visited lately: every tab is Asleep.
    Cold,
}

#[derive(Clone, Debug, Default)]
struct SpaceState {
    shown: bool,
    keep: bool,
    /// Times the space was left or returned to.
    visits: Vec<f64>,
}

/// A space stays hot this long (10 minutes) after the user leaves or returns to it.
pub const HOT_SECS: f64 = 600.0;
/// A space visited at least twice within `BUSY_WINDOW` stays hot up to `BUSY_HOT_SECS`.
const BUSY_WINDOW: f64 = 600.0;
const BUSY_HOT_SECS: f64 = 600.0;
/// Keep-score multiplier for hidden duplicates.
const DUP_FACTOR: f64 = 0.001;

/// Keep-score multiplier for tabs in spaces no window shows.
const HIDDEN_SPACE_FACTOR: f64 = 0.5;
/// A hidden tab over this many times its footprint just after load, and over `BLOAT_MIN_MB`,
/// is restarted (slept, then woken lazily).
const BLOAT_FACTOR: f64 = 2.0;
const BLOAT_MIN_MB: f64 = 600.0;
/// The tab on screen is put to sleep while the owner is away when over this many times its baseline and MB.
const RESTART_FACTOR: f64 = 2.0;
const RESTART_MIN_MB: f64 = 500.0;
/// A tab is bloat-restarted at most this often (seconds).
const BLOAT_COOLDOWN: f64 = 1800.0;

#[derive(Clone, Copy, Debug)]
struct Pending {
    to: Rung,
    at: f64,
    evict: bool,
}

/// A proposal the controller never confirmed expires this long after its time.
const PENDING_GRACE: f64 = 60.0;

pub struct Coordinator {
    cfg: Config,
    budget_mb: f64,
    /// GDSF inflation: raised to the score of each confirmed eviction.
    l: f64,
    tabs: HashMap<Uuid, Tab>,
    pending: HashMap<Uuid, Pending>,
    predicted: Option<Uuid>,
    /// Faults on budget-evicted tabs since the last adaptation.
    faults: u32,
    last_adapt: Option<f64>,
    next_slot: f64,
    spaces: HashMap<Uuid, SpaceState>,
    hot_secs: f64,
    /// `hot_secs` was set by a test: use it as is.
    hot_fixed: bool,
    /// The user's "put frozen tabs to sleep after" (s; infinite = only when memory is needed).
    /// Replaces the level's `sleep_after` and the hot window; the budget is untouched.
    sleep_override: Option<f64>,
    /// Memory pressure holds the budget at the level's minimum until this time.
    pressure_until: f64,
    /// Closed loop on the system's free memory: smoothed free percent, the ceiling it sets on
    /// the budget, when and which way it last moved.
    free_ema: Option<f64>,
    cap_mb: f64,
    cap_at: f64,
    cap_dir: i8,
}

/// The "Put frozen tabs to sleep after" choices: seconds, `None` for the level's own delay and
/// infinity for "only when memory is needed" (the budget and memory pressure still apply).
pub fn sleep_choice_secs(choice: &str) -> Option<f64> {
    match choice {
        "5m" => Some(300.0),
        "15m" => Some(900.0),
        "30m" => Some(1800.0),
        "1h" => Some(3600.0),
        "2h" => Some(7200.0),
        "4h" => Some(14_400.0),
        "never" => Some(f64::INFINITY),
        _ => None,
    }
}

/// Free system memory (percent) below which the ceiling comes down, and above which it goes
/// back up; in between it holds (the dead band that stops oscillation).
const FREE_TIGHT: f64 = 25.0;
const FREE_RELAXED: f64 = 40.0;
/// Weight of the newest free-memory sample in the smoothed value.
const FREE_ALPHA: f64 = 0.3;
/// The ceiling moves at most this often, by this fraction, and changes direction only after
/// `CAP_REVERSE_HOLD` seconds since its last move.
const CAP_EVERY: f64 = 90.0;
const CAP_STEP: f64 = 0.08;
const CAP_REVERSE_HOLD: f64 = 300.0;

/// How long a memory-pressure event keeps the budget at its minimum (s).
const PRESSURE_HOLD: f64 = 120.0;

impl Coordinator {
    pub fn new(level: SaveLevel) -> Coordinator {
        Coordinator::with_config(Config::new(level))
    }

    pub fn for_ram(level: SaveLevel, ram_bytes: u64) -> Coordinator {
        Coordinator::with_config(Config::for_ram(level, ram_bytes))
    }

    pub fn with_config(cfg: Config) -> Coordinator {
        let cfg = cfg.sanitized();
        Coordinator {
            budget_mb: cfg.preset.budget_mb,
            cfg,
            l: 0.0,
            tabs: HashMap::new(),
            pending: HashMap::new(),
            predicted: None,
            faults: 0,
            last_adapt: None,
            next_slot: f64::NEG_INFINITY,
            pressure_until: f64::NEG_INFINITY,
            free_ema: None,
            cap_mb: cfg.preset.max_mb,
            cap_at: f64::NEG_INFINITY,
            cap_dir: 0,
            spaces: HashMap::new(),
            hot_secs: HOT_SECS,
            hot_fixed: false,
            sleep_override: None,
        }
    }

    /// Sets or clears the user's sleep delay (see `sleep_choice_secs`); survives level changes.
    pub fn set_sleep_override(&mut self, secs: Option<f64>) {
        self.sleep_override = secs.filter(|s| !s.is_nan() && *s >= 0.0);
    }

    /// Seconds a hidden tab waits before the timer puts it to sleep.
    pub fn sleep_after(&self) -> f64 {
        let p = self.cfg.preset;
        self.sleep_override
            .map_or(p.sleep_after, |s| s.max(p.freeze_after))
    }

    /// Seconds a space stays hot after the last visit: at least as long as a hidden tab waits
    /// to sleep (Balanced: 30 min), so leaving a space doesn't sleep it sooner than its tabs.
    pub fn hot_window(&self) -> f64 {
        self.sleep_override.unwrap_or(if self.hot_fixed {
            self.hot_secs // set by a test
        } else {
            self.hot_secs.max(self.cfg.preset.sleep_after)
        })
    }

    /// The self-test hook: shorten the hot window (the busy window scales with it).
    pub fn set_hot_secs(&mut self, secs: f64) {
        if secs.is_finite() && secs >= 0.0 {
            self.hot_secs = secs;
            self.hot_fixed = true;
        }
    }

    /// A space is shown in a window or not. Leaving and returning are both visits.
    pub fn set_space_shown(&mut self, space: Uuid, shown: bool, now: f64) {
        if !now.is_finite() {
            return;
        }
        // A space first seen while hidden was left since the last look: it starts hot.
        let first = !self.spaces.contains_key(&space);
        let st = self.spaces.entry(space).or_default();
        if st.shown != shown || first {
            st.shown = shown;
            st.visits.push(now);
            st.visits.retain(|v| now - v <= BUSY_WINDOW);
        }
    }

    /// "Keep this space awake": the coordinator never moves its tabs.
    pub fn set_space_keep_awake(&mut self, space: Uuid, keep: bool) {
        self.spaces.entry(space).or_default().keep = keep;
    }

    /// The tab's space and whether it is the space's selected tab.
    pub fn set_tab_space(&mut self, id: Uuid, space: Uuid, front: bool) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.space = Some(space);
            t.front = front;
        }
    }

    /// The tab is a hidden copy of a page awake elsewhere in its profile.
    pub fn set_duplicate(&mut self, id: Uuid, dup: bool) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.dup = dup;
        }
    }

    pub fn temperature(&self, space: Uuid, now: f64) -> Temp {
        let Some(st) = self.spaces.get(&space) else {
            return Temp::Cold;
        };
        if st.shown || st.keep {
            return Temp::Current;
        }
        let Some(&last) = st.visits.last() else {
            return Temp::Cold;
        };
        let age = now - last;
        let recent = st
            .visits
            .iter()
            .filter(|v| now - **v <= BUSY_WINDOW)
            .count();
        let window = if recent >= 2 {
            let hot = self.hot_window();
            hot.max(BUSY_HOT_SECS * hot / HOT_SECS)
        } else {
            self.hot_window()
        };
        if age <= window { Temp::Hot } else { Temp::Cold }
    }

    /// Whether the tab's space temperature requires it asleep now.
    fn space_forces_sleep(&self, t: &Tab, now: f64) -> bool {
        match t.space.map(|s| self.temperature(s, now)) {
            Some(Temp::Cold) => true,
            Some(Temp::Hot) => !t.front && !(self.cfg.hot_frozen && !self.cfg.preset.front_only),
            _ => false,
        }
    }

    /// The front tab of a hot space: it may freeze but is never slept (not by the budget, not by
    /// the idle timer) unless the system reports memory pressure.
    fn hot_front(&self, t: &Tab, now: f64) -> bool {
        t.front
            && now >= self.pressure_until
            && t.space.map(|s| self.temperature(s, now)) == Some(Temp::Hot)
    }

    /// Whether the tab's space is "kept awake" (its tabs are never moved).
    fn space_kept(&self, t: &Tab) -> bool {
        t.space
            .and_then(|s| self.spaces.get(&s))
            .is_some_and(|s| s.keep)
    }

    pub fn config(&self) -> Config {
        self.cfg
    }

    /// Switch level: takes that level's preset (for this Mac's RAM) and resets the budget.
    pub fn set_level(&mut self, level: SaveLevel) {
        self.cfg.preset = level.preset_for(self.cfg.ram_bytes);
        self.budget_mb = self.cfg.preset.budget_mb;
        self.cap_mb = self.cfg.preset.max_mb;
    }

    pub fn set_stagger(&mut self, secs: f64) {
        if secs.is_finite() {
            self.cfg.stagger = secs.max(0.0);
        }
    }

    /// The tab the user is most likely to open next; it stays awake. `None` clears it.
    pub fn set_predicted_next(&mut self, id: Option<Uuid>) {
        self.predicted = id;
    }

    pub fn predicted(&self) -> Option<Uuid> {
        self.predicted
    }

    /// Whether `id` is asleep because the budget evicted it (waking it counts as a fault).
    pub fn evicted(&self, id: Uuid) -> bool {
        self.tabs.get(&id).is_some_and(|t| t.evicted)
    }

    /// The system reported memory pressure: for the next two minutes tabs are held to the
    /// level's minimum budget, then the normal budget returns.
    pub fn pressure(&mut self, now: f64) {
        if now.is_finite() {
            self.pressure_until = now + PRESSURE_HOLD;
        }
    }

    /// Whether memory allows warming hidden tab `id` now: no recent pressure, and what is
    /// resident plus the tab's last known footprint stays within the budget.
    pub fn room_for(&self, id: Uuid, now: f64) -> bool {
        let Some(t) = self.tabs.get(&id) else {
            return false;
        };
        let extra = if t.rung == Rung::Asleep {
            t.footprint_mb
        } else {
            0.0
        };
        now >= self.pressure_until && self.resident_mb() + extra <= self.limit_mb(now)
    }

    /// The budget `plan` enforces at `now`: the budget under the free-memory ceiling.
    pub fn limit_mb(&self, now: f64) -> f64 {
        let p = self.cfg.preset;
        let b = self.budget_mb.min(self.cap_mb.clamp(p.min_mb, p.max_mb));
        if now < self.pressure_until {
            b.min(p.min_mb)
        } else {
            b
        }
    }

    /// The ceiling the free-memory loop currently puts on the budget (MB).
    pub fn cap_mb(&self) -> f64 {
        self.cap_mb
    }

    /// One sample of the system's free memory (percent, free + reclaimable + compressed
    /// headroom, as the 30 s sampler reads it). A Mac that stays tight lowers the ceiling a
    /// step at a time down to the level's minimum; one with room raises it back to the
    /// maximum. The smoothed value, the dead band between the two thresholds, the move
    /// interval and the hold before reversing keep it from oscillating.
    pub fn observe_memory(&mut self, now: f64, free_pct: f64) {
        if !now.is_finite() || !free_pct.is_finite() {
            return;
        }
        let ema = match self.free_ema {
            Some(e) => e + FREE_ALPHA * (free_pct - e),
            None => free_pct,
        };
        self.free_ema = Some(ema);
        if now - self.cap_at < CAP_EVERY {
            return;
        }
        let dir: i8 = if ema < FREE_TIGHT {
            -1
        } else if ema > FREE_RELAXED {
            1
        } else {
            return;
        };
        if dir != self.cap_dir && self.cap_dir != 0 && now - self.cap_at < CAP_REVERSE_HOLD {
            return;
        }
        let p = self.cfg.preset;
        self.cap_mb = if dir < 0 {
            self.cap_mb.min(self.budget_mb) * (1.0 - CAP_STEP)
        } else {
            self.cap_mb * (1.0 + CAP_STEP)
        }
        .clamp(p.min_mb, p.max_mb);
        self.cap_at = now;
        self.cap_dir = dir;
    }

    pub fn budget_mb(&self) -> f64 {
        self.budget_mb
    }

    pub fn inflation(&self) -> f64 {
        self.l
    }

    /// Budget-eviction faults since the last adaptation.
    pub fn faults(&self) -> u32 {
        self.faults
    }

    /// Every tracked tab, in id order.
    pub fn ids(&self) -> Vec<Uuid> {
        let mut v: Vec<Uuid> = self.tabs.keys().copied().collect();
        v.sort();
        v
    }

    /// Pins the budget at `mb` (the self-test hook; the fault loop then has no room to move it).
    pub fn force_budget(&mut self, mb: f64) {
        if mb.is_finite() && mb > 0.0 {
            self.cfg.preset.min_mb = mb;
            self.cfg.preset.max_mb = mb;
            self.cfg.preset.budget_mb = mb;
            self.budget_mb = mb;
            // A real memory-pressure event (a busy Mac) must not decide a test's budget.
            self.pressure_until = f64::NEG_INFINITY;
        }
    }

    /// When the tab was last shown, hidden, woken or unprotected (seconds).
    pub fn last_used(&self, id: Uuid) -> Option<f64> {
        self.tabs.get(&id).map(|t| t.since)
    }

    pub fn rung(&self, id: Uuid) -> Option<Rung> {
        self.tabs.get(&id).map(|t| t.rung)
    }

    /// Register a tab (or refresh a known one) with its real footprint and rung.
    pub fn track(&mut self, id: Uuid, footprint_mb: f64, rung: Rung, now: f64) {
        if !footprint_mb.is_finite() || !now.is_finite() {
            return;
        }
        self.last_adapt.get_or_insert(now);
        let l = self.l;
        let t = self.tabs.entry(id).or_insert(Tab {
            rung,
            visible: false,
            since: now,
            freq: 0.0,
            freq_at: now,
            footprint_mb: 1.0,
            restore_cost: 1.0,
            flags: Flags::default(),
            l_at_use: l,
            evicted: false,
            base_mb: f64::INFINITY,
            bloat_at: f64::NEG_INFINITY,
            hidden_space: false,
            space: None,
            front: false,
            dup: false,
        });
        t.footprint_mb = footprint_mb.max(1.0);
        Self::report_rung(t, rung, now);
        self.pending.remove(&id);
    }

    /// The controller reports a tab's real state (restored unloaded tabs are Asleep,
    /// background wakes are Live).
    pub fn set_rung(&mut self, id: Uuid, rung: Rung, now: f64) {
        if !now.is_finite() {
            return;
        }
        if let Some(t) = self.tabs.get_mut(&id) {
            Self::report_rung(t, rung, now);
            self.pending.remove(&id);
        }
    }

    fn report_rung(t: &mut Tab, rung: Rung, now: f64) {
        if rung == Rung::Live && t.rung != Rung::Live {
            t.since = now;
        }
        if rung == Rung::Asleep {
            t.base_mb = f64::INFINITY; // the next load starts a new baseline
        }
        t.rung = rung;
        t.evicted = false;
    }

    pub fn set_footprint(&mut self, id: Uuid, mb: f64, _now: f64) {
        if let (Some(t), true) = (self.tabs.get_mut(&id), mb.is_finite()) {
            t.footprint_mb = mb.max(1.0);
            if t.rung != Rung::Asleep {
                t.base_mb = t.base_mb.min(t.footprint_mb);
            }
        }
    }

    /// Whether the tab's space is shown in no window (its keep score is halved).
    pub fn set_hidden_space(&mut self, id: Uuid, hidden: bool) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.hidden_space = hidden;
        }
    }

    pub fn set_restore_cost(&mut self, id: Uuid, cost: f64, _now: f64) {
        if let (Some(t), true) = (self.tabs.get_mut(&id), cost.is_finite()) {
            t.restore_cost = cost.max(0.01);
        }
    }

    pub fn set_flags(&mut self, id: Uuid, flags: Flags, now: f64) {
        if !now.is_finite() {
            return;
        }
        if let Some(t) = self.tabs.get_mut(&id) {
            if t.flags.pinned() && !flags.pinned() {
                t.since = now; // grace period after protection ends
            }
            t.flags = flags;
        }
    }

    pub fn forget(&mut self, id: Uuid) {
        self.tabs.remove(&id);
        self.pending.remove(&id);
        if self.predicted == Some(id) {
            self.predicted = None;
        }
    }

    /// A tab became visible or hidden (several can be visible: windows, split view, Glance).
    /// Returns true when it became visible while asleep (a tab fault). Only a fault on a tab
    /// the budget evicted tunes the budget.
    pub fn set_visible(&mut self, id: Uuid, visible: bool, now: f64) -> bool {
        if !now.is_finite() {
            return false;
        }
        let (l, half) = (self.l, self.cfg.half_life);
        let Some(t) = self.tabs.get_mut(&id) else {
            return false;
        };
        self.pending.remove(&id);
        if t.visible == visible {
            return false;
        }
        t.visible = visible;
        t.since = now;
        if !visible {
            return false;
        }
        let fault = t.rung == Rung::Asleep;
        if fault && t.evicted {
            self.faults += 1;
        }
        t.freq = decayed(t.freq, now - t.freq_at, half) + 1.0;
        t.freq_at = now;
        t.rung = Rung::Live;
        t.evicted = false;
        t.l_at_use = l;
        fault
    }

    pub fn hidden(&mut self, id: Uuid, now: f64) {
        self.set_visible(id, false, now);
    }

    /// GDSF keep score: inflation at last use + decayed frequency × restore cost ÷ footprint.
    pub fn score(&self, id: Uuid, now: f64) -> Option<f64> {
        self.tabs.get(&id).map(|t| self.score_of(t, now))
    }

    fn score_of(&self, t: &Tab, now: f64) -> f64 {
        let f = decayed(t.freq, now - t.freq_at, self.cfg.half_life);
        let score = t.l_at_use + f * t.restore_cost / t.footprint_mb.max(1.0);
        let score = if t.hidden_space {
            score * HIDDEN_SPACE_FACTOR
        } else {
            score
        };
        if t.dup { score * DUP_FACTOR } else { score }
    }

    fn bloated(t: &Tab, now: f64) -> bool {
        t.footprint_mb > BLOAT_MIN_MB
            && t.footprint_mb > BLOAT_FACTOR * t.base_mb
            && now - t.bloat_at >= BLOAT_COOLDOWN
    }

    /// The tab on screen has grown to over `RESTART_FACTOR` times its fresh baseline (and over
    /// `RESTART_MIN_MB`) and was not restarted within the cooldown: its (footprint, baseline) in MB.
    /// The caller still decides whether the owner is away and the page is safe to swap.
    pub fn restart_wanted(&self, id: Uuid, now: f64) -> Option<(f64, f64)> {
        let t = self.tabs.get(&id)?;
        (t.rung != Rung::Asleep
            && t.footprint_mb > RESTART_MIN_MB
            && t.footprint_mb > RESTART_FACTOR * t.base_mb
            && now - t.bloat_at >= BLOAT_COOLDOWN)
            .then_some((t.footprint_mb, t.base_mb))
    }

    /// The tab `id` on screen was slept for its memory: the cooldown starts and the page it wakes
    /// as gets a new baseline.
    pub fn note_restart(&mut self, id: Uuid, now: f64) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.bloat_at = now;
            t.base_mb = f64::INFINITY;
        }
    }

    /// Website memory held now: every tab not asleep, summed in id order.
    pub fn resident_mb(&self) -> f64 {
        self.sum_in_order(|_, t| t.rung != Rung::Asleep)
    }

    fn sum_in_order(&self, keep: impl Fn(&Uuid, &Tab) -> bool) -> f64 {
        let mut ids: Vec<&Uuid> = self.tabs.keys().collect();
        ids.sort();
        ids.into_iter()
            .filter(|id| keep(id, &self.tabs[id]))
            .map(|id| self.tabs[id].footprint_mb)
            .sum()
    }

    /// Fault-rate feedback over the faults since the last adaptation (which it consumes):
    /// above target grow the budget; below it shrink, but only when memory is actually near
    /// the budget (over 90%). Within min/max, at most once per `adapt_every`.
    pub fn adapt(&mut self, now: f64) {
        let Some(last) = self.last_adapt else { return };
        if !now.is_finite() || now - last < self.cfg.adapt_every {
            return;
        }
        let rate = f64::from(self.faults) * 3600.0 / (now - last);
        self.faults = 0;
        self.last_adapt = Some(now);
        let p = self.cfg.preset;
        if rate > self.cfg.fault_target_per_hour {
            self.budget_mb *= 1.0 + self.cfg.grow;
        } else if rate < self.cfg.fault_target_per_hour && self.resident_mb() > 0.9 * self.budget_mb
        {
            self.budget_mb *= 1.0 - self.cfg.shrink;
        }
        self.budget_mb = self.budget_mb.clamp(p.min_mb, p.max_mb);
    }

    /// Propose what to wake, freeze or sleep now. Nothing is committed: call `confirm` as each
    /// action runs. Sleeps carry staggered times (one per `stagger` seconds, continuing after
    /// earlier queues). One action per tab; repeating `plan` returns nothing already proposed.
    /// Visible, protected and predicted-next tabs are never frozen or slept.
    #[must_use]
    pub fn plan(&mut self, now: f64) -> Vec<Action> {
        if !now.is_finite() {
            return Vec::new();
        }
        self.adapt(now);
        self.pending.retain(|_, p| now <= p.at + PENDING_GRACE);
        let mut p = self.cfg.preset;
        p.sleep_after = self.sleep_after();
        let predicted = self.predicted;
        let mut ids: Vec<Uuid> = self.tabs.keys().copied().collect();
        ids.sort();
        let mut out = Vec::new();

        // Wake the predicted tab, one wake at a time.
        if let Some(pid) = predicted {
            let busy = self.pending.values().any(|x| x.to == Rung::Live);
            let asleep = self.tabs.get(&pid).is_some_and(|t| {
                !t.visible && t.rung != Rung::Live && !self.space_forces_sleep(t, now)
            });
            if asleep && !self.pending.contains_key(&pid) && !busy {
                self.pending.insert(
                    pid,
                    Pending {
                        to: Rung::Live,
                        at: now,
                        evict: false,
                    },
                );
                out.push(Action {
                    id: pid,
                    to: Rung::Live,
                    at: now,
                });
            }
        }

        // The rung each tab will have once pending and proposed actions run.
        let mut proj: HashMap<Uuid, Rung> = ids
            .iter()
            .map(|id| {
                (
                    *id,
                    self.pending.get(id).map_or(self.tabs[id].rung, |x| x.to),
                )
            })
            .collect();
        let forced = |t: &Tab| self.space_forces_sleep(t, now);
        let evictable = |id: &Uuid, t: &Tab| {
            !t.visible
                && !t.flags.pinned()
                && !self.space_kept(t)
                && (Some(*id) != predicted || forced(t))
                && !self.pending.contains_key(id)
        };

        let mut freezes: Vec<Uuid> = Vec::new();
        let mut timed: Vec<(Uuid, f64)> = Vec::new();
        for id in &ids {
            let t = &self.tabs[id];
            if !evictable(id, t) {
                continue;
            }
            let idle = now - t.since;
            let target = if self.hot_front(t, now) {
                if idle >= p.freeze_after {
                    Rung::Frozen
                } else {
                    continue;
                }
            } else if forced(t)
                || idle >= p.sleep_after
                || (idle >= p.freeze_after && Self::bloated(t, now))
            {
                Rung::Asleep
            } else if idle >= p.freeze_after {
                Rung::Frozen
            } else {
                continue;
            };
            if rank(target) > rank(t.rung) {
                proj.insert(*id, target);
                if target == Rung::Asleep {
                    timed.push((*id, idle));
                } else {
                    freezes.push(*id);
                }
            }
        }
        timed.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut sleeps: Vec<(Uuid, bool)> = timed.into_iter().map(|(id, _)| (id, false)).collect();

        // Budget: evict lowest score first (heaviest on ties), unless protected, visible and
        // predicted tabs alone already exceed it.
        let held = |keep: &dyn Fn(&Uuid, &Tab) -> bool| -> f64 {
            ids.iter()
                .filter(|id| proj[*id] != Rung::Asleep && keep(id, &self.tabs[*id]))
                .map(|id| self.tabs[id].footprint_mb)
                .sum()
        };
        let mut resident = held(&|_, _| true);
        let floor = held(&|id, t| !evictable(id, t));
        let limit = self.limit_mb(now);
        if resident > limit && floor <= limit {
            let mut cands: Vec<(Uuid, f64, f64)> = ids
                .iter()
                .filter(|id| {
                    proj[*id] != Rung::Asleep
                        && evictable(id, &self.tabs[*id])
                        && !self.hot_front(&self.tabs[*id], now)
                })
                .map(|id| {
                    (
                        *id,
                        self.score_of(&self.tabs[id], now),
                        self.tabs[id].footprint_mb,
                    )
                })
                .collect();
            cands.sort_by(|a, b| {
                a.1.total_cmp(&b.1)
                    .then(b.2.total_cmp(&a.2))
                    .then(a.0.cmp(&b.0))
            });
            for (id, _, mb) in cands {
                if resident <= limit {
                    break;
                }
                resident -= mb;
                proj.insert(id, Rung::Asleep);
                freezes.retain(|f| *f != id);
                sleeps.push((id, true));
            }
        }

        for id in freezes {
            self.pending.insert(
                id,
                Pending {
                    to: Rung::Frozen,
                    at: now,
                    evict: false,
                },
            );
            out.push(Action {
                id,
                to: Rung::Frozen,
                at: now,
            });
        }
        self.next_slot = self.next_slot.max(now);
        for (id, evict) in sleeps {
            let at = self.next_slot;
            self.next_slot += self.cfg.stagger;
            self.pending.insert(
                id,
                Pending {
                    to: Rung::Asleep,
                    at,
                    evict,
                },
            );
            out.push(Action {
                id,
                to: Rung::Asleep,
                at,
            });
        }
        out
    }

    /// Called by the controller as it runs an action. Re-checks the tab (visible, protected or
    /// predicted tabs are refused) and commits the rung. False means skip the action.
    pub fn confirm(&mut self, id: Uuid, to: Rung, now: f64) -> bool {
        if !now.is_finite() {
            return false;
        }
        let pend = self.pending.remove(&id);
        let Some(t) = self.tabs.get(&id) else {
            return false;
        };
        if to != Rung::Live
            && (t.visible
                || t.flags.pinned()
                || self.space_kept(t)
                || (self.predicted == Some(id) && !self.space_forces_sleep(t, now))
                || rank(to) <= rank(t.rung))
        {
            return false;
        }
        let evict = to == Rung::Asleep && pend.is_some_and(|p| p.to == to && p.evict);
        let score = self.score_of(t, now);
        let bloat = to == Rung::Asleep && !evict && Self::bloated(t, now);
        if evict {
            self.l = self.l.max(score);
        }
        let t = self.tabs.get_mut(&id).expect("checked above");
        if to == Rung::Live && t.rung != Rung::Live {
            t.since = now;
        }
        if to == Rung::Asleep {
            t.base_mb = f64::INFINITY;
        }
        if bloat {
            t.bloat_at = now;
        }
        t.rung = to;
        t.evicted = evict;
        true
    }
}

fn decayed(freq: f64, dt: f64, half_life: f64) -> f64 {
    freq * 0.5f64.powf(dt.max(0.0) / half_life)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    const FRONT: u128 = 100;

    /// Tabs 1..=n hidden and live since t=0 with footprint `mb`; tab 100 visible (100 MB).
    fn setup(level: SaveLevel, n: u128, mb: f64) -> Coordinator {
        let mut c = Coordinator::new(level);
        c.track(id(FRONT), 100.0, Rung::Live, 0.0);
        c.set_visible(id(FRONT), true, 0.0);
        for i in 1..=n {
            c.track(id(i), mb, Rung::Live, 0.0);
        }
        c
    }

    fn run(c: &mut Coordinator, acts: &[Action], now: f64) {
        for a in acts {
            assert!(c.confirm(a.id, a.to, now), "{a:?}");
        }
    }

    /// Plan then confirm everything.
    fn step(c: &mut Coordinator, now: f64) -> Vec<Action> {
        let a = c.plan(now);
        run(c, &a, now);
        a
    }

    fn pin(c: &mut Coordinator, n: u128) {
        c.set_flags(
            id(n),
            Flags {
                audio: true,
                ..Default::default()
            },
            0.0,
        );
    }

    #[test]
    fn plan_only_proposes_and_confirm_commits() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        assert!(c.plan(24.0).is_empty());
        let a = c.plan(25.0);
        assert_eq!(
            a,
            vec![Action {
                id: id(1),
                to: Rung::Frozen,
                at: 25.0
            }]
        );
        assert_eq!(c.rung(id(1)), Some(Rung::Live));
        assert!(c.plan(26.0).is_empty()); // already proposed
        assert!(c.confirm(id(1), Rung::Frozen, 26.0));
        assert_eq!(c.rung(id(1)), Some(Rung::Frozen));
        assert!(c.plan(1799.0).is_empty());
        let a = c.plan(1800.0);
        assert_eq!(
            a,
            vec![Action {
                id: id(1),
                to: Rung::Asleep,
                at: 1800.0
            }]
        );
    }

    #[test]
    fn long_idle_live_tab_gets_one_final_action() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        let a = c.plan(5000.0);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].to, Rung::Asleep);
        assert!(c.plan(5000.0).is_empty());
    }

    #[test]
    fn confirm_refuses_visible_protected_and_predicted() {
        let mut c = setup(SaveLevel::Balanced, 3, 100.0);
        let a = c.plan(30.0);
        assert_eq!(a.len(), 3);
        c.set_visible(id(1), true, 31.0);
        pin(&mut c, 2);
        c.set_predicted_next(Some(id(3)));
        for n in 1..=3 {
            assert!(!c.confirm(id(n), Rung::Frozen, 32.0));
            assert_eq!(c.rung(id(n)), Some(Rung::Live));
        }
        assert!(!c.confirm(id(99), Rung::Frozen, 32.0));
    }

    #[test]
    fn protected_and_visible_tabs_never_move_even_over_budget() {
        let mut c = setup(SaveLevel::Maximum, 4, 400.0);
        pin(&mut c, 1);
        c.set_flags(
            id(2),
            Flags {
                dirty_form: true,
                ..Default::default()
            },
            0.0,
        );
        c.set_flags(
            id(3),
            Flags {
                user_kept: true,
                ..Default::default()
            },
            0.0,
        );
        c.set_visible(id(4), true, 0.0); // a second visible tab (split view)
        for t in [10.0, 100.0, 10_000.0] {
            step(&mut c, t);
        }
        for n in [1, 2, 3, 4, FRONT] {
            assert_eq!(c.rung(id(n)), Some(Rung::Live));
        }
    }

    #[test]
    fn eviction_takes_lowest_score_and_inflation_equals_it() {
        let mut c = setup(SaveLevel::Balanced, 3, 600.0); // 100 + 1800 > 1500
        for n in 1..=3 {
            c.set_visible(id(n), true, 1.0);
            c.set_visible(id(n), false, 1.5);
        }
        c.set_visible(id(2), true, 2.0);
        c.set_visible(id(2), false, 2.5);
        c.set_restore_cost(id(3), 0.5, 3.0);
        let victim = c.score(id(3), 10.0).unwrap();
        assert!(victim > 0.0);
        let a = c.plan(10.0);
        assert_eq!(a.len(), 1);
        assert_eq!((a[0].id, a[0].to), (id(3), Rung::Asleep));
        assert_eq!(c.inflation(), 0.0); // not until confirmed
        run(&mut c, &a, 10.0);
        assert!((c.inflation() - victim).abs() < 1e-12);
        assert_eq!(c.rung(id(2)), Some(Rung::Live));
    }

    #[test]
    fn heavier_goes_first_on_equal_score() {
        let mut c = setup(SaveLevel::Balanced, 2, 1000.0);
        c.set_footprint(id(2), 1100.0, 0.0);
        let a = c.plan(0.0);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, id(2));
    }

    #[test]
    fn eviction_stops_when_protected_and_visible_exceed_budget() {
        let mut c = setup(SaveLevel::Balanced, 2, 100.0);
        c.set_footprint(id(1), 2000.0, 0.0);
        pin(&mut c, 1);
        assert!(c.plan(0.0).is_empty()); // sleeping tab 2 cannot help
    }

    #[test]
    fn resident_is_within_budget_after_eviction() {
        let mut c = setup(SaveLevel::Balanced, 6, 500.0);
        step(&mut c, 1.0);
        assert!(c.resident_mb() <= c.budget_mb());
    }

    #[test]
    fn gdsf_aging_lets_new_tabs_beat_stale_frequent_ones() {
        let mut c = Coordinator::new(SaveLevel::Balanced);
        c.l = 5.0;
        c.track(id(1), 100.0, Rung::Live, 0.0);
        c.set_visible(id(1), true, 0.0);
        let mut d = Coordinator::new(SaveLevel::Balanced);
        d.track(id(1), 100.0, Rung::Live, 0.0);
        d.set_visible(id(1), true, 0.0);
        assert!(c.score(id(1), 0.0).unwrap() > d.score(id(1), 0.0).unwrap() + 4.9);
    }

    #[test]
    fn score_formula_and_decay() {
        let mut c = Coordinator::new(SaveLevel::Balanced);
        c.track(id(1), 200.0, Rung::Live, 0.0);
        c.set_restore_cost(id(1), 4.0, 0.0);
        for _ in 0..2 {
            c.set_visible(id(1), true, 0.0);
            c.set_visible(id(1), false, 0.0);
        }
        assert!((c.score(id(1), 0.0).unwrap() - 2.0 * 4.0 / 200.0).abs() < 1e-9);
        let half = c.config().half_life;
        assert!((c.score(id(1), half).unwrap() - 0.02).abs() < 1e-9);
    }

    #[test]
    fn unknown_ids_are_ignored_and_forgotten_tabs_stay_gone() {
        let mut c = Coordinator::new(SaveLevel::Balanced);
        c.set_footprint(id(1), 50.0, 0.0);
        c.set_restore_cost(id(1), 2.0, 0.0);
        c.set_flags(id(1), Flags::default(), 0.0);
        c.hidden(id(1), 0.0);
        c.set_rung(id(1), Rung::Asleep, 0.0);
        assert!(!c.set_visible(id(1), true, 0.0));
        assert_eq!(c.rung(id(1)), None);
        c.track(id(1), 50.0, Rung::Live, 0.0);
        c.forget(id(1));
        c.set_footprint(id(1), 50.0, 1.0);
        c.hidden(id(1), 1.0);
        assert_eq!(c.rung(id(1)), None);
        assert!(c.plan(100.0).is_empty());
    }

    #[test]
    fn non_finite_input_is_ignored() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        c.set_footprint(id(1), f64::NAN, 0.0);
        c.set_restore_cost(id(1), f64::INFINITY, 0.0);
        c.set_stagger(f64::NAN);
        c.track(id(2), f64::NAN, Rung::Live, 0.0);
        assert_eq!(c.rung(id(2)), None);
        assert!(c.plan(f64::NAN).is_empty());
        assert!(c.score(id(1), 0.0).unwrap().is_finite());
        assert_eq!(c.config().stagger, 3.0);
    }

    #[test]
    fn set_rung_reports_real_state() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        c.set_rung(id(1), Rung::Asleep, 5.0);
        assert_eq!(c.rung(id(1)), Some(Rung::Asleep));
        c.set_rung(id(1), Rung::Live, 50.0); // background wake restarts the idle clock
        assert!(c.plan(60.0).is_empty());
        assert_eq!(c.plan(75.0).len(), 1);
    }

    /// Make tab `n` asleep by budget eviction, then select it: a counted fault.
    fn evicted_fault(c: &mut Coordinator, n: u128, now: f64) {
        c.track(id(n), 50.0, Rung::Live, now);
        c.tabs.get_mut(&id(n)).unwrap().rung = Rung::Asleep;
        c.tabs.get_mut(&id(n)).unwrap().evicted = true;
        assert!(c.set_visible(id(n), true, now));
        c.set_visible(id(n), false, now);
    }

    #[test]
    fn fault_is_becoming_visible_while_asleep() {
        let mut c = setup(SaveLevel::Maximum, 1, 50.0);
        step(&mut c, 10.0);
        step(&mut c, 100.0);
        assert_eq!(c.rung(id(1)), Some(Rung::Asleep));
        assert!(c.set_visible(id(1), true, 300.0));
        assert!(!c.set_visible(id(1), true, 301.0));
        assert_eq!(c.rung(id(1)), Some(Rung::Live));
    }

    #[test]
    fn only_faults_on_budget_evicted_tabs_tune_the_budget() {
        let mut c = setup(SaveLevel::Maximum, 1, 50.0);
        step(&mut c, 10.0);
        step(&mut c, 100.0); // time-based sleep
        assert!(c.set_visible(id(1), true, 150.0));
        assert_eq!(c.faults, 0);
        let mut c = setup(SaveLevel::Balanced, 4, 600.0);
        let a = step(&mut c, 1.0);
        let n = a.iter().find(|a| a.to == Rung::Asleep).unwrap().id;
        assert!(c.set_visible(n, true, 2.0));
        assert_eq!(c.faults, 1);
    }

    #[test]
    fn unconfirmed_sleep_is_not_a_fault() {
        let mut c = setup(SaveLevel::Balanced, 4, 600.0);
        let a = c.plan(1.0);
        let n = a.iter().find(|a| a.to == Rung::Asleep).unwrap().id;
        assert!(!c.set_visible(n, true, 2.0));
        assert_eq!(c.faults, 0);
    }

    #[test]
    fn budget_grows_above_target_and_faults_are_consumed() {
        let mut c = setup(SaveLevel::Balanced, 0, 1.0);
        for n in 1..=20 {
            evicted_fault(&mut c, n, 10.0);
        }
        let b = c.budget_mb();
        c.adapt(65.0);
        assert!(c.budget_mb() > b);
        assert_eq!(c.faults, 0);
        let b = c.budget_mb();
        c.adapt(130.0); // no new faults, resident small: nothing happens
        assert_eq!(c.budget_mb(), b);
    }

    #[test]
    fn shrink_only_when_resident_near_budget() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        let b = c.budget_mb();
        c.adapt(61.0);
        assert_eq!(c.budget_mb(), b);
        c.set_footprint(id(1), 1500.0, 61.0);
        c.adapt(122.0);
        assert!(c.budget_mb() < b);
    }

    #[test]
    fn budget_reaches_and_holds_min_and_max() {
        let p = SaveLevel::Balanced.preset();
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        c.set_footprint(id(1), 6000.0, 0.0);
        let mut t = 0.0;
        for _ in 0..100 {
            t += 61.0;
            c.adapt(t);
        }
        assert_eq!(c.budget_mb(), p.min_mb);
        let mut c = setup(SaveLevel::Balanced, 0, 1.0);
        let mut t = 0.0;
        for k in 0..100 {
            t += 61.0;
            for j in 0..20 {
                evicted_fault(&mut c, 1000 + k * 20 + j, t);
            }
            c.adapt(t);
        }
        assert_eq!(c.budget_mb(), p.max_mb);
    }

    #[test]
    fn adapt_moves_at_most_once_per_interval() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        c.set_footprint(id(1), 1500.0, 0.0);
        c.adapt(61.0);
        let b = c.budget_mb();
        c.adapt(70.0);
        assert_eq!(c.budget_mb(), b);
    }

    #[test]
    fn sleeps_are_staggered_and_slots_carry_across_plans() {
        // The spec case: a plan at 201 right after one at 200 slots at 212.
        let mut c = setup(SaveLevel::Maximum, 5, 100.0);
        c.set_visible(id(5), true, 0.0);
        let a = c.plan(200.0);
        assert_eq!(
            a.iter().map(|a| a.at).collect::<Vec<_>>(),
            vec![200.0, 203.0, 206.0, 209.0]
        );
        c.set_visible(id(5), false, 200.5);
        c.set_rung(id(5), Rung::Frozen, 0.0);
        c.tabs.get_mut(&id(5)).unwrap().since = 0.0;
        let b = c.plan(201.0);
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].id, b[0].to, b[0].at), (id(5), Rung::Asleep, 212.0));
    }

    #[test]
    fn predicted_tab_stays_awake_and_is_woken_one_at_a_time() {
        let mut c = setup(SaveLevel::Maximum, 3, 10.0);
        c.set_predicted_next(Some(id(2)));
        step(&mut c, 10.0);
        assert_eq!(c.rung(id(2)), Some(Rung::Live));
        assert_eq!(c.rung(id(1)), Some(Rung::Frozen));
        step(&mut c, 10_000.0);
        assert_eq!(c.rung(id(2)), Some(Rung::Live));
        assert_eq!(c.rung(id(1)), Some(Rung::Asleep));
        // Switch the prediction to a sleeping tab: it is woken.
        c.set_predicted_next(Some(id(1)));
        let a = c.plan(10_001.0);
        assert_eq!(
            a[0],
            Action {
                id: id(1),
                to: Rung::Live,
                at: 10_001.0
            }
        );
        assert_eq!(a.iter().filter(|a| a.to == Rung::Live).count(), 1);
        c.set_predicted_next(Some(id(3)));
        assert!(c.plan(10_002.0).iter().all(|a| a.to != Rung::Live)); // one wake at a time
        run(&mut c, &a, 10_002.0);
        assert_eq!(c.predicted(), Some(id(3)));
        let b = c.plan(10_003.0);
        assert!(b.iter().any(|a| a.id == id(3) && a.to == Rung::Live));
    }

    #[test]
    fn aggressive_and_maximum_freeze_after_their_delay() {
        for (level, secs) in [(SaveLevel::Aggressive, 10.0), (SaveLevel::Maximum, 5.0)] {
            let mut c = setup(level, 1, 10.0);
            assert!(c.plan(secs - 0.1).is_empty());
            assert_eq!(c.plan(secs).len(), 1);
        }
    }

    #[test]
    fn protection_ending_starts_a_grace_period() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        pin(&mut c, 1);
        assert!(c.plan(1000.0).is_empty());
        c.set_flags(id(1), Flags::default(), 1000.0);
        assert!(c.plan(1010.0).is_empty());
        assert_eq!(c.plan(1025.0).len(), 1);
    }

    #[test]
    fn config_is_validated_and_ram_picks_the_balanced_budget() {
        let mut cfg = Config::new(SaveLevel::Balanced);
        cfg.preset.min_mb = 900.0;
        cfg.preset.max_mb = 100.0;
        cfg.half_life = 0.0;
        cfg.stagger = -1.0;
        cfg.adapt_every = f64::NAN;
        let c = Coordinator::with_config(cfg).config();
        assert!(c.preset.min_mb <= c.preset.max_mb);
        assert!(c.half_life > 0.0 && c.stagger >= 0.0 && c.adapt_every > 0.0);
        assert_eq!(
            Coordinator::for_ram(SaveLevel::Balanced, 8 * GIB).budget_mb(),
            1000.0
        );
        assert_eq!(
            Coordinator::for_ram(SaveLevel::Balanced, 16 * GIB).budget_mb(),
            1500.0
        );
        assert_eq!(Coordinator::new(SaveLevel::Aggressive).budget_mb(), 750.0);
        assert_eq!(Coordinator::new(SaveLevel::Maximum).budget_mb(), 500.0);
    }

    #[test]
    fn set_level_swaps_preset_and_keeps_ram() {
        let mut c = Coordinator::for_ram(SaveLevel::Balanced, 8 * GIB);
        c.set_level(SaveLevel::Balanced);
        assert_eq!(c.budget_mb(), 1000.0);
        c.set_level(SaveLevel::Maximum);
        assert_eq!(c.budget_mb(), 500.0);
        assert!(c.config().preset.front_only);
    }

    #[test]
    fn hidden_space_tabs_go_first() {
        let mut c = setup(SaveLevel::Maximum, 2, 300.0); // 700 MB held, budget 500
        for n in [1, 2] {
            c.set_visible(id(n), true, 1.0);
            c.hidden(id(n), 2.0);
        }
        c.set_hidden_space(id(2), true);
        let a = c.plan(10.0);
        assert_eq!(
            a.iter()
                .filter(|x| x.to == Rung::Asleep)
                .map(|x| x.id)
                .collect::<Vec<_>>(),
            vec![id(2)]
        );
    }

    #[test]
    fn hidden_space_halves_the_score() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        c.set_visible(id(1), true, 1.0);
        c.hidden(id(1), 2.0);
        let before = c.score(id(1), 2.0).unwrap();
        assert!(before > 0.0);
        c.set_hidden_space(id(1), true);
        assert_eq!(c.score(id(1), 2.0).unwrap(), before * 0.5);
    }

    const SP_A: u128 = 900;
    const SP_B: u128 = 901;

    /// Space A holds tabs 1 (front), 2, 3; space B (shown) holds the visible tab 100.
    fn spaces_setup() -> Coordinator {
        let mut c = setup(SaveLevel::Balanced, 3, 50.0);
        c.set_hot_secs(HOT_SECS); // these tests use the 10-minute window, not Balanced's 30
        c.cfg.hot_frozen = false; // and the older rule: a hot space sleeps all but its front tab
        c.set_space_shown(id(SP_A), true, -1000.0);
        c.set_space_shown(id(SP_B), false, 0.0);
        c.set_tab_space(id(FRONT), id(SP_B), true);
        for n in 1..=3 {
            c.set_tab_space(id(n), id(SP_A), n == 1);
        }
        // the user moves from A to B at t=10
        c.set_space_shown(id(SP_A), false, 10.0);
        c.set_space_shown(id(SP_B), true, 10.0);
        c
    }

    fn sleeps(a: &[Action]) -> Vec<Uuid> {
        let mut v: Vec<Uuid> = a
            .iter()
            .filter(|x| x.to == Rung::Asleep)
            .map(|x| x.id)
            .collect();
        v.sort();
        v
    }

    #[test]
    fn temperature_transitions() {
        let mut c = spaces_setup();
        assert_eq!(c.temperature(id(SP_B), 11.0), Temp::Current);
        assert_eq!(c.temperature(id(SP_A), 11.0), Temp::Hot);
        assert_eq!(c.temperature(id(SP_A), 10.0 + HOT_SECS), Temp::Hot);
        assert_eq!(c.temperature(id(SP_A), 10.1 + HOT_SECS), Temp::Cold);
        // returning and leaving again twice in 10 minutes keeps it hot up to 10 minutes
        c.set_space_shown(id(SP_A), true, 50.0);
        c.set_space_shown(id(SP_A), false, 60.0);
        assert_eq!(c.temperature(id(SP_A), 60.0 + 500.0), Temp::Hot);
        assert_eq!(c.temperature(id(SP_A), 60.0 + 600.1), Temp::Cold);
        c.set_space_shown(id(SP_A), true, 100.0);
        assert_eq!(c.temperature(id(SP_A), 5000.0), Temp::Current);
        assert_eq!(c.temperature(id(999), 1.0), Temp::Cold); // never reported
        c.set_space_shown(id(998), false, 1.0); // first seen hidden: starts hot
        assert_eq!(c.temperature(id(998), 2.0), Temp::Hot);
    }

    #[test]
    fn balanced_hot_space_keeps_its_tabs_frozen_but_a_cold_one_sleeps_them() {
        let mut c = spaces_setup();
        c.cfg.hot_frozen = true;
        // hot (left a moment ago): nothing sleeps, the other tabs only freeze after 25 s
        assert!(sleeps(&c.plan(11.0)).is_empty());
        let a = c.plan(40.0);
        assert!(a.iter().all(|x| x.to == Rung::Frozen), "{a:?}");
        // cold: everything sleeps
        let mut d = spaces_setup();
        d.cfg.hot_frozen = true;
        assert_eq!(
            sleeps(&d.plan(10.0 + d.hot_window() + 1.0)),
            vec![id(1), id(2), id(3)]
        );
        // the budget still evicts from a hot space
        let mut e = setup(SaveLevel::Balanced, 3, 900.0);
        e.cfg.hot_frozen = true;
        e.set_space_shown(id(SP_A), true, -1000.0);
        e.set_space_shown(id(SP_A), false, 10.0);
        for n in 1..=3 {
            e.set_tab_space(id(n), id(SP_A), n == 1);
        }
        assert!(!sleeps(&e.plan(11.0)).is_empty());
        // Maximum keeps the old rule
        let mut m = setup(SaveLevel::Maximum, 3, 10.0);
        m.cfg.hot_frozen = true;
        m.set_space_shown(id(SP_A), true, -1000.0);
        m.set_space_shown(id(SP_A), false, 10.0);
        for n in 1..=3 {
            m.set_tab_space(id(n), id(SP_A), n == 1);
        }
        assert_eq!(sleeps(&m.plan(11.0)), vec![id(2), id(3)]);
    }

    #[test]
    fn hot_space_sleeps_all_but_the_front_tab() {
        let mut c = spaces_setup();
        let a = c.plan(11.0);
        assert_eq!(sleeps(&a), vec![id(2), id(3)]);
        // staggered
        assert!(a[1].at > a[0].at || a[0].at > 11.0 || a.len() == 2);
        run(&mut c, &a, 20.0);
        assert_eq!(c.rung(id(1)), Some(Rung::Live));
        // the front tab follows the normal freeze timer while hot
        assert!(step(&mut c, 12.0).iter().all(|x| x.id != id(1)));
    }

    #[test]
    fn cold_space_sleeps_everything_even_the_front_tab() {
        let mut c = spaces_setup();
        let a = c.plan(10.0 + HOT_SECS + 1.0);
        assert_eq!(sleeps(&a), vec![id(1), id(2), id(3)]);
        run(&mut c, &a, 200.0);
        assert_eq!(c.resident_mb(), 100.0); // only the shown tab
    }

    #[test]
    fn hot_front_tab_is_never_budget_evicted_or_idle_slept_without_pressure() {
        let mut c = spaces_setup();
        c.force_budget(120.0);
        let a = c.plan(11.0);
        assert!(!sleeps(&a).contains(&id(1))); // the front tab is exempt
        run(&mut c, &a, 12.0);
        // long idle while hot: frozen at most
        let a = c.plan(500.0);
        assert!(a.iter().all(|x| x.id != id(1) || x.to == Rung::Frozen));
        run(&mut c, &a, 500.0);
        // system pressure lifts the exemption
        c.pressure(501.0);
        assert!(sleeps(&c.plan(502.0)).contains(&id(1)));
    }

    #[test]
    fn sleep_override_survives_level_change_and_moves_the_hot_window() {
        let mut c = Coordinator::new(SaveLevel::Maximum);
        assert_eq!(c.sleep_after(), 60.0);
        c.set_sleep_override(sleep_choice_secs("2h"));
        for l in [
            SaveLevel::Balanced,
            SaveLevel::Aggressive,
            SaveLevel::Maximum,
        ] {
            c.set_level(l);
            assert_eq!(c.sleep_after(), 7200.0);
            assert_eq!(c.hot_window(), 7200.0);
        }
        c.set_sleep_override(sleep_choice_secs("default"));
        assert_eq!(c.sleep_after(), 60.0);
        assert_eq!(c.hot_window(), HOT_SECS);
        c.set_level(SaveLevel::Balanced);
        assert_eq!(c.hot_window(), 1800.0); // a left space keeps its tabs as long as they wait to sleep
    }

    #[test]
    fn timer_sleep_follows_the_override() {
        let mut c = setup(SaveLevel::Maximum, 1, 10.0);
        c.set_visible(id(1), true, 0.0);
        c.hidden(id(1), 0.0);
        c.set_sleep_override(sleep_choice_secs("15m"));
        assert!(sleeps(&c.plan(800.0)).is_empty());
        assert_eq!(sleeps(&c.plan(901.0)), vec![id(1)]);
    }

    #[test]
    fn only_when_needed_never_time_sleeps_but_the_budget_still_evicts() {
        let mut c = setup(SaveLevel::Maximum, 2, 400.0); // 800 MB held, budget 500
        for n in [1, 2] {
            c.set_visible(id(n), true, 0.0);
            c.hidden(id(n), 0.0);
        }
        c.set_sleep_override(sleep_choice_secs("never"));
        assert_eq!(c.sleep_after(), f64::INFINITY);
        // past the level's own 60 s, so only the budget can do it
        assert!(!sleeps(&c.plan(100.0)).is_empty());
        let mut d = setup(SaveLevel::Maximum, 2, 10.0); // far under budget
        for n in [1, 2] {
            d.set_visible(id(n), true, 0.0);
            d.hidden(id(n), 0.0);
        }
        d.set_sleep_override(sleep_choice_secs("never"));
        assert!(sleeps(&d.plan(1.0e7)).is_empty());
    }

    #[test]
    fn hot_window_follows_the_override() {
        let mut c = spaces_setup();
        c.set_sleep_override(sleep_choice_secs("1h"));
        assert_eq!(c.temperature(id(SP_A), 10.0 + 3600.0), Temp::Hot);
        assert_eq!(c.temperature(id(SP_A), 10.1 + 3600.0), Temp::Cold);
        c.set_sleep_override(sleep_choice_secs("never"));
        assert_eq!(c.temperature(id(SP_A), 1.0e9), Temp::Hot);
    }

    #[test]
    fn hot_window_can_be_shortened() {
        let mut c = spaces_setup();
        c.set_hot_secs(5.0);
        assert_eq!(c.temperature(id(SP_A), 14.0), Temp::Hot);
        assert_eq!(c.temperature(id(SP_A), 16.0), Temp::Cold);
    }

    #[test]
    fn protected_tabs_win_over_space_temperature() {
        let mut c = spaces_setup();
        pin(&mut c, 2); // audio
        c.set_flags(
            id(3),
            Flags {
                dirty_form: true,
                ..Default::default()
            },
            0.0,
        );
        let a = c.plan(10.0 + HOT_SECS + 1.0);
        assert_eq!(sleeps(&a), vec![id(1)]);
        assert!(!c.confirm(id(2), Rung::Asleep, 300.0));
        assert!(!c.confirm(id(3), Rung::Asleep, 300.0));
    }

    #[test]
    fn keep_space_awake_keeps_all_tabs() {
        let mut c = spaces_setup();
        c.set_space_keep_awake(id(SP_A), true);
        assert_eq!(c.temperature(id(SP_A), 5000.0), Temp::Current);
        assert!(
            c.plan(10.0 + HOT_SECS + 1.0)
                .iter()
                .all(|x| x.to != Rung::Asleep)
        );
        assert!(!c.confirm(id(2), Rung::Asleep, 300.0));
        c.set_space_keep_awake(id(SP_A), false);
        assert!(!sleeps(&c.plan(300.0)).is_empty());
    }

    #[test]
    fn predicted_tab_in_a_forced_space_is_not_woken_or_kept() {
        let mut c = spaces_setup();
        run(
            &mut c,
            &[Action {
                id: id(2),
                to: Rung::Asleep,
                at: 0.0,
            }],
            11.0,
        );
        c.set_predicted_next(Some(id(2)));
        let a = c.plan(11.0);
        assert!(a.iter().all(|x| x.to != Rung::Live));
        assert!(sleeps(&a).contains(&id(3)));
        let mut c = spaces_setup();
        c.set_predicted_next(Some(id(3)));
        assert!(sleeps(&c.plan(12.0)).contains(&id(3)));
    }

    #[test]
    fn hidden_duplicate_sleeps_first_under_budget() {
        let mut c = setup(SaveLevel::Maximum, 2, 300.0); // 700 MB held, budget 500
        for n in [1, 2] {
            c.set_visible(id(n), true, 1.0);
            c.hidden(id(n), 2.0);
        }
        c.set_visible(id(1), true, 3.0); // tab 1 used more: higher score
        c.hidden(id(1), 4.0);
        c.set_duplicate(id(1), true);
        let a = c.plan(10.0);
        assert_eq!(sleeps(&a), vec![id(1)]);
        c.set_duplicate(id(1), false);
        assert!(c.score(id(1), 10.0).unwrap() > c.score(id(2), 10.0).unwrap());
    }

    #[test]
    fn bloated_hidden_tab_is_restarted_but_not_a_visible_or_protected_one() {
        let mut c = setup(SaveLevel::Balanced, 2, 100.0);
        for n in [1, 2, FRONT] {
            c.set_footprint(id(n), 100.0, 1.0); // baseline after load
        }
        pin(&mut c, 2);
        for n in [1, 2, FRONT] {
            c.set_footprint(id(n), 650.0, 40.0); // over 2x and over 600 MB
        }
        let a = c.plan(40.0);
        assert!(
            a.contains(&Action {
                id: id(1),
                to: Rung::Asleep,
                at: 40.0
            }),
            "{a:?}"
        );
        assert!(a.iter().all(|x| x.id == id(1)), "{a:?}"); // not the protected or visible one
        // Not a budget eviction: waking it later is no fault for the budget.
        assert!(c.confirm(id(1), Rung::Asleep, 40.0));
        assert!(c.set_visible(id(1), true, 50.0));
        assert_eq!(c.faults, 0);
        // The new load starts a new baseline.
        c.hidden(id(1), 60.0);
        c.set_footprint(id(1), 100.0, 70.0);
        assert!(
            c.plan(100.0)
                .iter()
                .all(|x| x.id != id(1) || x.to != Rung::Asleep)
        );
    }

    #[test]
    fn the_tab_on_screen_is_a_restart_candidate_past_2x_and_500_mb_once_per_cooldown() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        c.set_footprint(id(1), 200.0, 1.0);
        c.set_footprint(id(1), 450.0, 2.0); // over 2x, under 500 MB
        assert_eq!(c.restart_wanted(id(1), 2.0), None);
        c.set_footprint(id(1), 520.0, 3.0);
        assert_eq!(c.restart_wanted(id(1), 3.0), Some((520.0, 200.0)));
        c.note_restart(id(1), 3.0);
        c.set_footprint(id(1), 900.0, 4.0); // new baseline is 900
        assert_eq!(c.restart_wanted(id(1), 4.0), None);
        c.set_footprint(id(1), 2000.0, 5.0);
        assert_eq!(c.restart_wanted(id(1), 5.0), None); // cooldown
        assert!(c.restart_wanted(id(1), 5.0 + BLOAT_COOLDOWN).is_some());
    }

    #[test]
    fn bloat_restart_runs_at_most_once_per_30_minutes() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        c.set_footprint(id(1), 500.0, 1.0);
        c.set_footprint(id(1), 1300.0, 40.0);
        assert!(c.plan(40.0).iter().any(|x| x.to == Rung::Asleep));
        assert!(c.confirm(id(1), Rung::Asleep, 40.0));
        // It wakes, reloads, and balloons again within the cooldown: left alone.
        c.set_rung(id(1), Rung::Live, 100.0);
        c.hidden(id(1), 100.0);
        c.set_footprint(id(1), 500.0, 101.0);
        c.set_footprint(id(1), 1300.0, 140.0);
        assert!(c.plan(140.0).iter().all(|x| x.to != Rung::Asleep));
        // After the cooldown it is eligible again.
        c.set_footprint(id(1), 1300.0, 2000.0);
        assert!(c.plan(2000.0).iter().any(|x| x.to == Rung::Asleep));
    }

    #[test]
    fn slow_growth_is_not_bloat_until_it_passes_2x() {
        let mut c = setup(SaveLevel::Balanced, 1, 100.0);
        c.set_footprint(id(1), 500.0, 1.0);
        c.set_footprint(id(1), 900.0, 40.0); // 1.8x the minimum of 500
        assert!(step(&mut c, 40.0).iter().all(|x| x.to != Rung::Asleep));
        c.set_footprint(id(1), 1100.0, 41.0); // 2.2x
        assert!(c.plan(41.0).iter().any(|x| x.to == Rung::Asleep));
    }

    #[test]
    fn pressure_lowers_the_limit_for_a_while_then_restores_it() {
        let mut c = setup(SaveLevel::Balanced, 8, 150.0); // 1300 MB held, budget 1500
        assert!(c.plan(1.0).iter().all(|a| a.to != Rung::Asleep));
        c.pressure(2.0);
        assert_eq!(c.limit_mb(3.0), c.config().preset.min_mb);
        assert!(c.plan(3.0).iter().any(|a| a.to == Rung::Asleep));
        assert_eq!(c.limit_mb(200.0), c.budget_mb());
    }

    /// A Mac with `ram_gb` of memory of which `other_gb` is not website memory: free percent
    /// as the loop would read it with the coordinator's limit in use.
    fn free_pct(ram_gb: f64, other_gb: f64, limit_mb: f64) -> f64 {
        100.0 * (ram_gb - other_gb - limit_mb / 1024.0) / ram_gb
    }

    /// Runs the closed loop for `hours` with a 30 s sampler; returns the limit trace.
    fn settle(c: &mut Coordinator, ram_gb: f64, other_gb: f64, hours: f64) -> Vec<f64> {
        let mut out = Vec::new();
        let mut t = 0.0;
        while t < hours * 3600.0 {
            let f = free_pct(ram_gb, other_gb, c.limit_mb(t));
            c.observe_memory(t, f);
            out.push(c.limit_mb(t));
            t += 30.0;
        }
        out
    }

    #[test]
    fn tight_and_roomy_macs_settle_at_different_budgets() {
        let mut big = Coordinator::for_ram(SaveLevel::Balanced, 16 * GIB);
        let mut small = Coordinator::for_ram(SaveLevel::Balanced, 8 * GIB);
        // The 16 GB Mac has room: it keeps its budget. The 8 GB Mac is squeezed to the minimum.
        let b = settle(&mut big, 16.0, 6.0, 3.0);
        let s = settle(&mut small, 8.0, 6.0, 3.0);
        assert_eq!(*b.last().unwrap(), 1500.0);
        assert_eq!(*s.last().unwrap(), 600.0);
    }

    #[test]
    fn a_mildly_tight_mac_stops_in_the_dead_band() {
        let mut c = Coordinator::for_ram(SaveLevel::Balanced, 8 * GIB);
        let v = settle(&mut c, 8.0, 5.4, 4.0);
        let end = *v.last().unwrap();
        assert!((600.0..1000.0).contains(&end), "{end}");
        // It moved down only, then stayed put for the last two hours.
        assert!(v.windows(2).all(|w| w[1] <= w[0]));
        assert!(v[v.len() / 2..].windows(2).all(|w| w[1] == w[0]));
    }

    #[test]
    fn noise_around_a_threshold_does_not_oscillate() {
        let mut c = Coordinator::for_ram(SaveLevel::Balanced, 16 * GIB);
        c.observe_memory(-30.0, 32.0); // settled in the dead band
        let mut moves = 0;
        let mut last = c.limit_mb(0.0);
        for i in 0..240 {
            let t = f64::from(i) * 30.0;
            c.observe_memory(t, if i % 2 == 0 { 20.0 } else { 45.0 });
            let l = c.limit_mb(t);
            if l != last {
                moves += 1;
                last = l;
            }
        }
        // 2 hours of 20/45 alternation: the smoothed value sits in the dead band.
        assert_eq!(moves, 0);
    }

    #[test]
    fn the_ceiling_returns_after_the_squeeze_ends_but_not_at_once() {
        let mut c = Coordinator::for_ram(SaveLevel::Balanced, 16 * GIB);
        for i in 0..40 {
            c.observe_memory(f64::from(i) * 30.0, 10.0);
        }
        let low = c.limit_mb(1200.0);
        assert!(low < 1500.0);
        // Plenty free again: no growth inside the reverse hold, growth after it, never above max.
        c.observe_memory(1230.0, 90.0);
        for i in 0..4 {
            c.observe_memory(1260.0 + f64::from(i) * 30.0, 90.0);
        }
        assert_eq!(c.limit_mb(1400.0), low);
        for i in 0..200 {
            c.observe_memory(1500.0 + f64::from(i) * 30.0, 90.0);
        }
        assert_eq!(c.limit_mb(8000.0), 1500.0);
        assert!(c.cap_mb() <= c.config().preset.max_mb);
    }

    #[test]
    fn bad_samples_are_ignored() {
        let mut c = Coordinator::new(SaveLevel::Balanced);
        c.observe_memory(f64::NAN, 5.0);
        c.observe_memory(10.0, f64::NAN);
        assert_eq!(c.limit_mb(10.0), 1500.0);
    }

    #[test]
    fn forget_clears_predicted() {
        let mut c = setup(SaveLevel::Maximum, 1, 10.0);
        c.set_predicted_next(Some(id(1)));
        c.forget(id(1));
        assert_eq!(c.predicted(), None);
        assert_eq!(c.rung(id(1)), None);
    }

    proptest! {
        #[test]
        fn invariants_hold_for_random_histories(
            ops in proptest::collection::vec((0u8..11, 1u128..8, 1.0f64..900.0, 0.0f64..400.0), 1..150),
            level in 0u8..3,
        ) {
            let level = [SaveLevel::Balanced, SaveLevel::Aggressive, SaveLevel::Maximum][level as usize];
            let mut c = Coordinator::new(level);
            let mut now = 0.0;
            let mut last_l = 0.0;
            for (op, n, mb, dt) in ops {
                now += dt;
                let t = id(n);
                match op {
                    0 => { c.track(t, mb, Rung::Live, now); }
                    1 => { c.set_visible(t, true, now); }
                    2 => c.hidden(t, now),
                    3 => c.set_footprint(t, mb, now),
                    4 => c.set_flags(t, Flags { audio: mb > 600.0, ..Default::default() }, now),
                    5 => c.set_predicted_next(Some(t)),
                    6 => c.forget(t),
                    7 => c.set_restore_cost(t, mb / 50.0, now),
                    8 => c.set_level([SaveLevel::Balanced, SaveLevel::Aggressive, SaveLevel::Maximum][(mb as usize) % 3]),
                    9 => c.set_rung(t, if mb > 500.0 { Rung::Asleep } else { Rung::Frozen }, now),
                    _ => c.track(t, mb, Rung::Asleep, now),
                }
                // Faults feed the loop: sometimes select an evicted asleep tab.
                if op == 1 {
                    c.adapt(now);
                }
                let predicted = c.predicted();
                let held: HashMap<Uuid, Rung> = c.tabs.iter()
                    .filter(|(k, v)| (v.visible || v.flags.pinned()) && Some(**k) != predicted)
                    .map(|(k, v)| (*k, v.rung)).collect();
                let acts = c.plan(now);
                let mut seen = std::collections::HashSet::new();
                for a in &acts {
                    prop_assert!(seen.insert(a.id), "two actions for one tab");
                    prop_assert!(a.at >= now);
                    if a.to != Rung::Live {
                        prop_assert!(!held.contains_key(&a.id), "protected or visible tab proposed");
                    }
                }
                let sleeps: Vec<f64> = acts.iter().filter(|a| a.to == Rung::Asleep).map(|a| a.at).collect();
                for w in sleeps.windows(2) {
                    prop_assert!(w[1] - w[0] >= c.config().stagger - 1e-9);
                }
                run(&mut c, &acts, now);
                for (k, r) in &held {
                    prop_assert_eq!(c.rung(*k), Some(*r));
                }
                let p = c.config().preset;
                prop_assert!(c.budget_mb() >= p.min_mb && c.budget_mb() <= p.max_mb);
                prop_assert!(c.inflation() >= last_l);
                last_l = c.inflation();
                for k in c.tabs.keys() {
                    prop_assert!(c.score(*k, now).unwrap().is_finite());
                }
                let floor: f64 = c.tabs.iter()
                    .filter(|(k, v)| v.rung != Rung::Asleep && (v.visible || v.flags.pinned() || c.predicted() == Some(**k)))
                    .map(|(_, v)| v.footprint_mb).sum();
                if floor <= c.budget_mb() {
                    prop_assert!(c.resident_mb() <= c.budget_mb() + 1e-6);
                }
                prop_assert!(c.plan(now).is_empty());
            }
        }
    }
}
