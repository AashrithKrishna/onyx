//! Intent signals: early hints (pointer, swipe, keyboard) that the user is about to open a
//! hidden tab, and the bookkeeping that decides what to warm. Pure policy with an explicit
//! `now` in seconds, like `coordinator`; no objc2.
//!
//! One tab is warm at a time. A warm tab that is not used within `EXPIRY` goes back to the
//! rung it came from and counts as a false warm. Outcomes feed small counters per signal
//! kind, which also decide how much each kind is trusted (a kind that keeps missing may no
//! longer reload a sleeping tab) and how long the pointer must rest before it counts as hover.

use std::collections::VecDeque;

use uuid::Uuid;

/// A warm tab not used within this long is cooled again (s).
pub const EXPIRY: f64 = 5.0;
/// instant.page's hover rule: a pointer resting this long on a row means intent (ms).
pub const DWELL_MS: f64 = 65.0;

/// Where a hint came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// The pointer is slowing down on its way to a sidebar row.
    Approach,
    /// The pointer rested on a row.
    Hover,
    /// Mouse down on a row (the click is about to complete).
    Press,
    /// The first finger movements of a space swipe.
    Swipe,
    /// Ctrl held: the likely Ctrl+Tab target.
    CtrlTab,
    /// Ctrl held: a neighbouring space's front tab (Ctrl+arrows, Ctrl+number).
    CtrlSpace,
    /// The Ctrl+Tab switcher's highlighted tab.
    Switcher,
    /// Letters typed in the command bar: the top matching open tab.
    Typing,
}

pub const KINDS: [Kind; 8] = [
    Kind::Approach,
    Kind::Hover,
    Kind::Press,
    Kind::Swipe,
    Kind::CtrlTab,
    Kind::CtrlSpace,
    Kind::Switcher,
    Kind::Typing,
];

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Approach => "approach",
            Kind::Hover => "hover",
            Kind::Press => "press",
            Kind::Swipe => "swipe",
            Kind::CtrlTab => "ctrl_tab",
            Kind::CtrlSpace => "ctrl_space",
            Kind::Switcher => "switcher",
            Kind::Typing => "typing",
        }
    }

    fn index(self) -> usize {
        KINDS.iter().position(|k| *k == self).unwrap_or(0)
    }

    /// Whether the kind is sure enough to reload a sleeping tab before it has proved itself.
    pub fn strong_by_default(self) -> bool {
        matches!(
            self,
            Kind::Hover | Kind::Press | Kind::Switcher | Kind::Swipe | Kind::CtrlTab | Kind::Typing
        )
    }
}

/// What the tab was before it was warmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Was {
    Frozen,
    Asleep,
}

/// Counters for one kind of hint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    pub warmed: u32,
    pub hits: u32,
    pub misses: u32,
    /// Seconds between the warm and the use, summed over the hits.
    pub head_start_sum: f64,
}

impl Counts {
    pub fn decided(&self) -> u32 {
        self.hits + self.misses
    }

    /// Hits over decided warms (0 with none decided).
    pub fn hit_rate(&self) -> f64 {
        match self.decided() {
            0 => 0.0,
            n => f64::from(self.hits) / f64::from(n),
        }
    }

    /// Misses over decided warms: warms of tabs that were never opened.
    pub fn false_rate(&self) -> f64 {
        match self.decided() {
            0 => 0.0,
            n => f64::from(self.misses) / f64::from(n),
        }
    }

    pub fn mean_head_start_ms(&self) -> f64 {
        match self.hits {
            0 => 0.0,
            n => self.head_start_sum * 1000.0 / f64::from(n),
        }
    }
}

/// A tab that is warm now because of a hint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Warm {
    pub tab: Uuid,
    pub kind: Kind,
    pub was: Was,
    pub at: f64,
}

/// What the owner of the ledger should do with a request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decision {
    /// Warm the tab now (and cool `replace`, which was warm before).
    Warm { replace: Option<Warm> },
    /// The tab is already the warm one.
    Keep,
    /// Not worth it (no room, too weak a hint for a sleeping tab, a distrusted kind).
    Refuse,
}

/// The result of an outcome, for the trace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outcome {
    pub warm: Warm,
    pub used: bool,
    /// Seconds the tab was warm before it was used (0 when unused).
    pub head_start: f64,
}

#[derive(Debug, Default)]
pub struct Ledger {
    current: Option<Warm>,
    counts: [Counts; 8],
    dwell: Option<f64>,
    hover_decided: u32,
    hover_missed: u32,
}

/// Outcomes a kind needs before its own record can promote or demote it.
const TRUST_AFTER: u32 = 4;

impl Ledger {
    pub fn current(&self) -> Option<Warm> {
        self.current
    }

    pub fn counts(&self, k: Kind) -> Counts {
        self.counts[k.index()]
    }

    /// All kinds together.
    pub fn total(&self) -> Counts {
        let mut t = Counts::default();
        for c in &self.counts {
            t.warmed += c.warmed;
            t.hits += c.hits;
            t.misses += c.misses;
            t.head_start_sum += c.head_start_sum;
        }
        t
    }

    /// Whether `kind` may reload a sleeping tab: strong kinds until they miss too often, weak
    /// kinds once they have proved themselves.
    pub fn may_reload(&self, kind: Kind) -> bool {
        // Hover, a press, the switcher and a swipe always may: they are the user's own choice of
        // a row. Trust only gates the guesses (approach, Ctrl, typed letters).
        if matches!(
            kind,
            Kind::Hover | Kind::Press | Kind::Switcher | Kind::Swipe
        ) {
            return true;
        }
        let c = self.counts(kind);
        if c.decided() < TRUST_AFTER {
            return kind.strong_by_default();
        }
        if kind.strong_by_default() {
            c.hit_rate() >= 0.2
        } else {
            c.hit_rate() >= 0.5
        }
    }

    /// A hint names `tab`. `room` is whether memory allows a warm (no pressure, in budget).
    pub fn request(&mut self, now: f64, tab: Uuid, kind: Kind, was: Was, room: bool) -> Decision {
        if self.current.is_some_and(|w| w.tab == tab) {
            return Decision::Keep;
        }
        if !room || (was == Was::Asleep && !self.may_reload(kind)) {
            return Decision::Refuse;
        }
        let replace = self.current.take();
        if let Some(old) = replace {
            self.settle(old, false, 0.0);
        }
        self.counts[kind.index()].warmed += 1;
        self.current = Some(Warm {
            tab,
            kind,
            was,
            at: now,
        });
        Decision::Warm { replace }
    }

    /// The user selected `tab`: a hit when it was the warm one. A hint that named another
    /// tab is not judged here (it expires or is replaced).
    pub fn used(&mut self, now: f64, tab: Uuid) -> Option<Outcome> {
        let w = self.current.filter(|w| w.tab == tab)?;
        self.current = None;
        let head = (now - w.at).max(0.0);
        self.settle(w, true, head);
        Some(Outcome {
            warm: w,
            used: true,
            head_start: head,
        })
    }

    /// The warm tab has gone unused for `EXPIRY`: returns it to be cooled (a false warm).
    pub fn expire(&mut self, now: f64) -> Option<Outcome> {
        let w = self.current.filter(|w| now - w.at >= EXPIRY)?;
        self.current = None;
        self.settle(w, false, 0.0);
        Some(Outcome {
            warm: w,
            used: false,
            head_start: 0.0,
        })
    }

    /// Takes the warm tab back without judging it (pressure arrived, the tab closed, or the
    /// swipe that named it reversed).
    pub fn cancel(&mut self) -> Option<Warm> {
        let w = self.current.take()?;
        let c = &mut self.counts[w.kind.index()];
        c.warmed = c.warmed.saturating_sub(1);
        Some(w)
    }

    fn settle(&mut self, w: Warm, used: bool, head: f64) {
        let c = &mut self.counts[w.kind.index()];
        if used {
            c.hits += 1;
            c.head_start_sum += head;
        } else {
            c.misses += 1;
        }
        if matches!(w.kind, Kind::Hover | Kind::Press) {
            self.hover_decided += 1;
            self.hover_missed += u32::from(!used);
            if self.hover_decided >= 10 {
                let rate = f64::from(self.hover_missed) / f64::from(self.hover_decided);
                let d = self.dwell_ms();
                self.dwell = Some(if rate > 0.5 {
                    (d + 20.0).min(200.0)
                } else if rate < 0.15 {
                    (d - 10.0).max(40.0)
                } else {
                    d
                });
                self.hover_decided = 0;
                self.hover_missed = 0;
            }
        }
    }

    /// How long the pointer must rest on a row to count as hover (ms): 65 until the user's own
    /// outcomes say a longer or shorter rest fits their mouse.
    pub fn dwell_ms(&self) -> f64 {
        self.dwell.unwrap_or(DWELL_MS)
    }
}

// MARK: pointer

/// A sidebar row's rectangle in the outline's coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowRect {
    pub id: Uuid,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl RowRect {
    fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// The pointer's recent path: (ms, x, y), and where the current movement began.
#[derive(Debug, Default)]
pub struct Pointer {
    samples: VecDeque<(f64, f64, f64)>,
    origin: Option<(f64, f64)>,
    peak: f64,
    /// The row the last projection named, and in how many samples in a row.
    named: Option<(Uuid, u32)>,
}

/// Samples older than this (ms) are dropped.
const WINDOW_MS: f64 = 160.0;
/// The furthest (points) a decelerating pointer is projected to travel.
const STOP_MAX: f64 = 600.0;
/// Pointer speeds (points per ms) between which a move counts as an approach.
const MIN_SPEED: f64 = 0.10;
const MAX_SPEED: f64 = 3.0;
/// Below this speed the pointer counts as at rest and the next movement starts afresh.
const REST_SPEED: f64 = 0.02;

/// Fraction of a reach already covered when its speed has fallen to `q` of its peak, for a
/// minimum-jerk reach (the shape of a hand moving a mouse to a target), on the slowing half.
fn covered_at(q: f64) -> f64 {
    let (mut lo, mut hi) = (0.5_f64, 1.0_f64);
    for _ in 0..30 {
        let u = (lo + hi) / 2.0;
        if 16.0 * u * u * (1.0 - u) * (1.0 - u) > q {
            lo = u;
        } else {
            hi = u;
        }
    }
    let u = (lo + hi) / 2.0;
    u * u * u * (10.0 - 15.0 * u + 6.0 * u * u)
}

impl Pointer {
    pub fn push(&mut self, t_ms: f64, x: f64, y: f64) {
        if self.samples.back().is_some_and(|s| t_ms < s.0) {
            self.clear();
        }
        self.samples.push_back((t_ms, x, y));
        while self.samples.front().is_some_and(|s| t_ms - s.0 > WINDOW_MS) {
            self.samples.pop_front();
        }
        let speed = self.speed();
        if speed < REST_SPEED {
            self.origin = Some((x, y));
            self.peak = 0.0;
        } else {
            self.origin.get_or_insert((x, y));
            self.peak = self.peak.max(speed);
        }
    }

    pub fn clear(&mut self) {
        *self = Pointer::default();
    }

    /// Velocity (points per ms) between two samples.
    fn velocity(a: (f64, f64, f64), b: (f64, f64, f64)) -> Option<(f64, f64)> {
        let dt = b.0 - a.0;
        (dt >= 4.0).then(|| ((b.1 - a.1) / dt, (b.2 - a.2) / dt))
    }

    /// The newest velocity: over the last 24 ms or more.
    fn newest(&self) -> Option<(f64, f64)> {
        let last = *self.samples.back()?;
        let from = self.samples.iter().rev().find(|s| last.0 - s.0 >= 24.0)?;
        Self::velocity(*from, last)
    }

    fn speed(&self) -> f64 {
        self.newest().map_or(0.0, |(vx, vy)| vx.hypot(vy))
    }

    /// Where the pointer is heading, if it is moving at a pace that is neither a crawl nor a
    /// flick and is past the fastest point of its reach: its position now, and where it will
    /// stop (from how far it has come and how much speed it has shed).
    pub fn projection(&self) -> Option<((f64, f64), (f64, f64))> {
        let last = *self.samples.back()?;
        let (vx, vy) = self.newest()?;
        let speed = vx.hypot(vy);
        let (ox, oy) = self.origin?;
        let q = speed / self.peak;
        if !(MIN_SPEED..=MAX_SPEED).contains(&speed) || q > 0.6 || self.peak <= 0.0 {
            return None;
        }
        // Still speeding up or steady a moment ago: not slowing yet.
        let before = self.samples.iter().find(|s| last.0 - s.0 >= 60.0)?;
        let older = Self::velocity(*before, last)?;
        if speed > older.0.hypot(older.1) * 0.98 && q > 0.8 {
            return None;
        }
        let traveled = (last.1 - ox).hypot(last.2 - oy);
        let remaining = (traveled * (1.0 / covered_at(q) - 1.0)).min(STOP_MAX);
        let (ux, uy) = (vx / speed, vy / speed);
        Some((
            (last.1, last.2),
            (last.1 + ux * remaining, last.2 + uy * remaining),
        ))
    }

    /// The row the pointer is heading for: the one under `projection` (unless it is already on
    /// that row), once two samples in a row name it.
    pub fn approach(&mut self, rows: impl FnOnce() -> Vec<RowRect>) -> Option<Uuid> {
        let row = self.projection().and_then(|((x, y), (px, py))| {
            let rows = rows();
            let here = rows.iter().find(|r| r.contains(x, y)).map(|r| r.id);
            rows.iter()
                .find(|r| r.contains(px, py))
                .map(|r| r.id)
                .filter(|id| Some(*id) != here)
        });
        self.named = match (row, self.named) {
            (Some(r), Some((n, c))) if r == n => Some((n, c + 1)),
            (Some(r), _) => Some((r, 1)),
            (None, _) => None,
        };
        self.named.filter(|(_, c)| *c == CONFIRM).map(|(r, _)| r)
    }
}

/// Samples in a row that must name the same row before it counts.
const CONFIRM: u32 = 2;

/// Tracks how long the pointer has rested on one row.
#[derive(Debug, Default)]
pub struct Rest {
    row: Option<(Uuid, f64)>,
}

impl Rest {
    /// The pointer is over `row` (or nothing) at `t_ms`.
    pub fn moved(&mut self, t_ms: f64, row: Option<Uuid>) {
        match (row, self.row) {
            (None, _) => self.row = None,
            (Some(r), Some((cur, _))) if r == cur => {}
            (Some(r), _) => self.row = Some((r, t_ms)),
        }
    }

    /// Whether the pointer has been on `row` since at least `dwell_ms` before `t_ms`.
    pub fn rested(&self, row: Uuid, t_ms: f64, dwell_ms: f64) -> bool {
        self.row
            .is_some_and(|(r, t0)| r == row && t_ms - t0 >= dwell_ms)
    }
}

// MARK: swipe

/// What a swipe's first movements say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeSignal {
    None,
    /// Sure enough: wake the space `dir` (+1 next, -1 previous) steps away.
    Warm(i32),
    /// The finger turned back: cool what the swipe warmed.
    Cancel,
}

/// A space swipe's offset from its starting page, in points, sampled as the fingers move.
#[derive(Debug, Default)]
pub struct Swipe {
    dir: i32,
    peak: f64,
    warmed: bool,
}

/// Distance (points) after which a one-way movement is taken for a swipe.
const SURE_AT: f64 = 26.0;
/// How far back (points) from the peak counts as a reversal.
const REVERSAL: f64 = 14.0;

impl Swipe {
    pub fn begin(&mut self) {
        *self = Swipe::default();
    }

    /// `offset` is the shown offset minus the start page's: positive moves toward the next space.
    pub fn track(&mut self, offset: f64) -> SwipeSignal {
        let dir = if offset > 0.0 {
            1
        } else if offset < 0.0 {
            -1
        } else {
            0
        };
        let dist = offset.abs();
        if self.warmed {
            if dir != self.dir || self.peak - dist >= REVERSAL {
                self.warmed = false;
                self.dir = 0;
                self.peak = 0.0;
                return SwipeSignal::Cancel;
            }
            self.peak = self.peak.max(dist);
            return SwipeSignal::None;
        }
        if dir == 0 {
            return SwipeSignal::None;
        }
        if dir != self.dir {
            self.dir = dir;
            self.peak = 0.0;
        }
        self.peak = self.peak.max(dist);
        // Sure: far enough, and still near its furthest point (not already coming back).
        if self.peak >= SURE_AT && dist >= self.peak - REVERSAL / 2.0 {
            self.warmed = true;
            return SwipeSignal::Warm(dir);
        }
        SwipeSignal::None
    }
}

// MARK: typing

/// The command bar's top open tab as the user types: weak at first, strong once the same tab has
/// stayed on top for a few letters.
#[derive(Debug, Default)]
pub struct Typing {
    top: Option<(Uuid, u32)>,
}

impl Typing {
    pub fn reset(&mut self) {
        self.top = None;
    }

    /// `top` is the best matching open tab for `typed` (None when the top row is no open tab).
    /// Returns the tab and whether the hint is strong.
    pub fn typed(&mut self, typed: &str, top: Option<Uuid>) -> Option<(Uuid, bool)> {
        let (false, Some(t)) = (typed.trim().is_empty(), top) else {
            self.top = None;
            return None;
        };
        let n = match self.top {
            Some((id, n)) if id == t => n + 1,
            _ => 1,
        };
        self.top = Some((t, n));
        Some((t, n >= 3 && typed.trim().chars().count() >= 3))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> Uuid {
        Uuid::new_v4()
    }

    fn rows(n: usize) -> Vec<RowRect> {
        (0..n)
            .map(|i| RowRect {
                id: id(),
                x: 0.0,
                y: 30.0 * i as f64,
                w: 200.0,
                h: 30.0,
            })
            .collect()
    }

    /// Feeds a bell-shaped reach from `y0` to `y1` over `dur` ms, returning the first approach.
    fn reach(rs: &[RowRect], y0: f64, y1: f64, dur: f64) -> Option<Uuid> {
        let mut p = Pointer::default();
        let mut t = 0.0;
        while t <= dur {
            let u = t / dur;
            let m = u * u * u * (10.0 - 15.0 * u + 6.0 * u * u);
            p.push(t, 50.0, y0 + (y1 - y0) * m);
            if let Some(id) = p.approach(|| rs.to_vec()) {
                return Some(id);
            }
            t += 12.0;
        }
        None
    }

    #[test]
    fn decelerating_pointer_approaches_the_row_it_stops_on() {
        let rs = rows(20);
        assert_eq!(reach(&rs, 15.0, 15.0 + 30.0 * 12.0, 500.0), Some(rs[12].id));
        // And upward.
        assert_eq!(
            reach(&rs, 15.0 + 30.0 * 15.0, 15.0 + 30.0 * 4.0, 500.0),
            Some(rs[4].id)
        );
    }

    #[test]
    fn rest_counts_from_arrival() {
        let (a, b) = (id(), id());
        let mut r = Rest::default();
        r.moved(0.0, Some(a));
        r.moved(30.0, Some(a));
        assert!(!r.rested(a, 40.0, 65.0));
        assert!(r.rested(a, 70.0, 65.0));
        r.moved(80.0, Some(b));
        assert!(!r.rested(b, 100.0, 65.0));
        r.moved(90.0, None);
        assert!(!r.rested(b, 500.0, 65.0));
    }

    #[test]
    fn one_warm_tab_at_a_time_and_a_replaced_one_is_a_miss() {
        let mut l = Ledger::default();
        let (a, b) = (id(), id());
        assert_eq!(
            l.request(0.0, a, Kind::Hover, Was::Asleep, true),
            Decision::Warm { replace: None }
        );
        assert_eq!(
            l.request(0.5, a, Kind::Hover, Was::Asleep, true),
            Decision::Keep
        );
        let Decision::Warm { replace: Some(old) } =
            l.request(1.0, b, Kind::Hover, Was::Asleep, true)
        else {
            panic!("expected a replacement");
        };
        assert_eq!(old.tab, a);
        assert_eq!(l.counts(Kind::Hover).misses, 1);
        assert_eq!(l.current().map(|w| w.tab), Some(b));
    }

    #[test]
    fn use_is_a_hit_with_a_head_start_and_expiry_is_a_miss() {
        let mut l = Ledger::default();
        let (a, b) = (id(), id());
        l.request(10.0, a, Kind::Press, Was::Asleep, true);
        let o = l.used(10.25, a).unwrap();
        assert!(o.used && (o.head_start - 0.25).abs() < 1e-9);
        assert_eq!(l.counts(Kind::Press).hits, 1);
        assert!((l.counts(Kind::Press).mean_head_start_ms() - 250.0).abs() < 1e-6);
        l.request(20.0, b, Kind::Hover, Was::Frozen, true);
        assert!(l.expire(24.0).is_none());
        let o = l.expire(25.0).unwrap();
        assert!(!o.used && o.warm.tab == b);
        assert_eq!(l.counts(Kind::Hover).misses, 1);
        assert!(l.current().is_none());
        // Selecting some other tab judges nothing.
        l.request(30.0, a, Kind::Hover, Was::Frozen, true);
        assert!(l.used(31.0, b).is_none());
        assert!(l.current().is_some());
    }

    #[test]
    fn no_room_or_a_weak_kind_does_not_reload_a_sleeper() {
        let mut l = Ledger::default();
        let a = id();
        assert_eq!(
            l.request(0.0, a, Kind::Hover, Was::Asleep, false),
            Decision::Refuse
        );
        // Weak kinds may only thaw a frozen tab until they prove themselves.
        assert_eq!(
            l.request(0.0, a, Kind::Approach, Was::Asleep, true),
            Decision::Refuse
        );
        assert!(matches!(
            l.request(0.0, a, Kind::Approach, Was::Frozen, true),
            Decision::Warm { .. }
        ));
    }

    #[test]
    fn cancel_takes_the_warm_back_without_judging() {
        let mut l = Ledger::default();
        let a = id();
        l.request(0.0, a, Kind::Swipe, Was::Asleep, true);
        assert_eq!(l.cancel().map(|w| w.tab), Some(a));
        assert_eq!(l.counts(Kind::Swipe), Counts::default());
    }

    #[test]
    fn kinds_earn_and_lose_trust() {
        let mut l = Ledger::default();
        let mut t = 0.0;
        for _ in 0..4 {
            let a = id();
            l.request(t, a, Kind::CtrlSpace, Was::Frozen, true);
            l.used(t + 0.2, a);
            t += 10.0;
        }
        assert!(!l.may_reload(Kind::Approach));
        assert!(l.may_reload(Kind::CtrlSpace));
        for _ in 0..6 {
            let a = id();
            l.request(t, a, Kind::Typing, Was::Frozen, true);
            l.expire(t + 6.0);
            t += 10.0;
        }
        assert!(!l.may_reload(Kind::Typing));
        // Hover never loses it, however often it misses.
        for _ in 0..6 {
            let a = id();
            l.request(t, a, Kind::Hover, Was::Frozen, true);
            l.expire(t + 6.0);
            t += 10.0;
        }
        assert!(l.may_reload(Kind::Hover));
    }

    #[test]
    fn dwell_tunes_to_the_mouse() {
        let mut l = Ledger::default();
        assert_eq!(l.dwell_ms(), DWELL_MS);
        let mut t = 0.0;
        for _ in 0..10 {
            let a = id();
            l.request(t, a, Kind::Hover, Was::Frozen, true);
            l.expire(t + 6.0);
            t += 10.0;
        }
        assert_eq!(l.dwell_ms(), DWELL_MS + 20.0);
        for _ in 0..10 {
            let a = id();
            l.request(t, a, Kind::Hover, Was::Frozen, true);
            l.used(t + 0.3, a);
            t += 10.0;
        }
        assert_eq!(l.dwell_ms(), DWELL_MS + 10.0);
    }

    #[test]
    fn swipe_warms_when_sure_and_cancels_on_reversal() {
        let mut s = Swipe::default();
        assert_eq!(s.track(5.0), SwipeSignal::None);
        assert_eq!(s.track(14.0), SwipeSignal::None);
        assert_eq!(s.track(30.0), SwipeSignal::Warm(1));
        assert_eq!(s.track(60.0), SwipeSignal::None);
        assert_eq!(s.track(40.0), SwipeSignal::Cancel);
        s.begin();
        assert_eq!(s.track(-40.0), SwipeSignal::Warm(-1));
        // A wobble around the start never warms.
        s.begin();
        for o in [4.0, -6.0, 8.0, -10.0, 3.0] {
            assert_eq!(s.track(o), SwipeSignal::None);
        }
    }

    #[test]
    fn typing_is_strong_after_a_stable_top_tab() {
        let mut t = Typing::default();
        let a = id();
        assert_eq!(t.typed("g", Some(a)), Some((a, false)));
        assert_eq!(t.typed("gi", Some(a)), Some((a, false)));
        assert_eq!(t.typed("git", Some(a)), Some((a, true)));
        assert_eq!(t.typed("gith", None), None);
        assert_eq!(t.typed("", Some(a)), None);
        assert_eq!(t.typed("a", Some(a)), Some((a, false)));
    }

    /// Replays many synthetic reaches (bell-shaped speed, a little noise) down a sidebar and
    /// checks the first approach hint of each: how often it names the row the pointer really
    /// stops on, how often it fires at all, and how far ahead of arrival it is.
    #[test]
    fn approach_precision_on_synthetic_reaches() {
        let rs = rows(30);
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let (mut paths, mut fired, mut right, mut ahead_sum) = (0, 0, 0, 0.0);
        for _ in 0..2000 {
            let from = (rnd() * 28.0).floor() as usize;
            let to = (rnd() * 28.0).floor() as usize;
            if from.abs_diff(to) < 2 {
                continue;
            }
            paths += 1;
            let (y0, y1) = (rs[from].y + 15.0, rs[to].y + 15.0 + (rnd() - 0.5) * 16.0);
            let dur = 250.0 + rnd() * 450.0;
            let mut p = Pointer::default();
            let mut t = 0.0;
            let mut hint = None;
            while t <= dur + 100.0 {
                let u = (t / dur).min(1.0);
                let m = u * u * u * (10.0 - 15.0 * u + 6.0 * u * u);
                let y = y0 + (y1 - y0) * m + (rnd() - 0.5) * 1.0;
                p.push(t, 60.0 + rnd() * 20.0, y);
                if hint.is_none() && u < 1.0 {
                    hint = p.approach(|| rs.clone()).map(|id| (id, t));
                }
                t += 8.0 + rnd() * 8.0;
            }
            if let Some((id, at)) = hint {
                fired += 1;
                if id == rs[to].id {
                    right += 1;
                    ahead_sum += dur - at;
                }
            }
        }
        let precision = f64::from(right) / f64::from(fired.max(1));
        let recall = f64::from(fired) / f64::from(paths);
        eprintln!(
            "approach: {paths} reaches, fired {:.0}%, right row {:.0}% of those, mean lead {:.0} ms",
            recall * 100.0,
            precision * 100.0,
            ahead_sum / f64::from(right.max(1))
        );
        assert!(precision >= 0.6, "precision {precision}");
        assert!(recall >= 0.5, "recall {recall}");
    }
}
