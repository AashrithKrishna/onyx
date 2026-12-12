//! A tab-policy simulator. It replays a usage trace (see `usage_trace`) against several
//! ways of deciding which hidden tabs to keep in memory, and reports tab faults (selecting a
//! tab that had been put to sleep), modelled website memory and how often a simple predictor
//! names the next tab. Pure, deterministic and fast.
//!
//! Model: a tab's memory is its sampled footprint while it is the shown tab and
//! `FROZEN_FACTOR` of that while hidden (WebKit's suspend step frees 34-57%, see
//! TAB-MEMORY-RESEARCH). A sleeping tab holds nothing. Restoring a tab takes
//! `1 + mb / 250` seconds. The first selection of a tab is cold, not a fault.

use std::collections::{HashMap, HashSet, VecDeque};

use uuid::Uuid;

use crate::sleeper::{Rules, SleepMode, Sleeper};
use crate::usage_trace::{Record, TabState};

pub const FROZEN_FACTOR: f64 = 0.6;
const TICK: f64 = 10.0;
const DEFAULT_MB: f64 = 150.0;
/// The fault rate (per hour) the working-set policy tries to stay under.
const WS_TARGET_PER_HOUR: f64 = 6.0;
const WS_WINDOW: f64 = 600.0;

#[derive(Clone, Copy, Debug)]
pub struct Access {
    pub t: f64,
    pub tab: usize,
    pub space: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Trace {
    pub accesses: Vec<Access>,
    /// Footprint in MB by tab index.
    pub mb: Vec<f64>,
}

impl Trace {
    pub fn from_records(records: &[Record]) -> Trace {
        let (mut tabs, mut spaces) = (HashMap::new(), HashMap::new());
        let (mut sums, mut accesses): (Vec<(f64, f64)>, Vec<Access>) = (Vec::new(), Vec::new());
        let index = |m: &mut HashMap<String, usize>, k: &str| {
            let n = m.len();
            *m.entry(k.to_owned()).or_insert(n)
        };
        for r in records {
            match r {
                Record::Select { t, tab, space, .. } => {
                    let (tab, space) = (index(&mut tabs, tab), index(&mut spaces, space));
                    accesses.push(Access { t: *t, tab, space });
                }
                Record::Mem { tab, mb, .. } => {
                    let i = index(&mut tabs, tab);
                    if sums.len() <= i {
                        sums.resize(i + 1, (0.0, 0.0));
                    }
                    sums[i].0 += mb;
                    sums[i].1 += 1.0;
                }
                Record::Warm { .. } | Record::Outcome { .. } => {}
            }
        }
        sums.resize(tabs.len().max(sums.len()), (0.0, 0.0));
        accesses.sort_by(|a, b| a.t.total_cmp(&b.t));
        let mb = sums
            .iter()
            .map(|(s, n)| if *n > 0.0 { s / n } else { DEFAULT_MB })
            .collect();
        Trace { accesses, mb }
    }

    pub fn hours(&self) -> f64 {
        match (self.accesses.first(), self.accesses.last()) {
            (Some(a), Some(b)) => ((b.t - a.t) / 3600.0).max(0.01),
            _ => 0.01,
        }
    }
}

// ---- the world and the policies --------------------------------------------------------

struct World<'a> {
    tr: &'a Trace,
    resident: HashSet<usize>,
    last_used: HashMap<usize, f64>,
    selected: Option<usize>,
    previous: Option<usize>,
}

impl World<'_> {
    fn held(&self, tab: usize) -> f64 {
        let mb = self.tr.mb[tab];
        if self.selected == Some(tab) {
            mb
        } else {
            mb * FROZEN_FACTOR
        }
    }
    fn total(&self) -> f64 {
        self.resident.iter().map(|t| self.held(*t)).sum()
    }
}

trait Policy {
    /// The budget now in force in MB, if the policy works to one.
    fn budget(&self, nominal: f64) -> Option<f64>;
    fn access(&mut self, _tab: usize, _fault: bool, _now: f64, _w: &World) {}
    /// Tabs to evict regardless of the budget (time rules).
    fn tick(&mut self, _now: f64, _w: &World) -> Vec<usize> {
        Vec::new()
    }
    /// The next tab to evict from `cands` (never the shown or previous tab).
    fn pick(&mut self, cands: &[usize], w: &World) -> Option<usize>;
    fn evicted(&mut self, _tab: usize) {}
}

fn restore_cost(mb: f64) -> f64 {
    1.0 + mb / 250.0
}

fn by_lru(cands: &[usize], w: &World) -> Option<usize> {
    cands
        .iter()
        .copied()
        .min_by(|a, b| w.last_used[a].total_cmp(&w.last_used[b]).then(a.cmp(b)))
}

/// Today's rules: the real `Sleeper` in Standard mode for a 16 GB Mac.
struct Today(Sleeper);
fn uid(t: usize) -> Uuid {
    Uuid::from_u128(t as u128 + 1)
}
impl Today {
    fn new() -> Today {
        let custom = Rules {
            sleep_after: 1800.0,
            max_awake: None,
            in_background: false,
            warning: crate::sleeper::Pressure::UnloadPercent(50),
            grace: 600.0,
        };
        Today(Sleeper::new(SleepMode::Standard.rules(&custom, 16 << 30)))
    }
}
impl Policy for Today {
    fn budget(&self, _: f64) -> Option<f64> {
        None
    }
    fn access(&mut self, tab: usize, _f: bool, now: f64, w: &World) {
        if let Some(p) = w.selected.filter(|p| *p != tab) {
            self.0.hidden(uid(p), now);
        }
        self.0.shown(uid(tab), now);
    }
    fn tick(&mut self, now: f64, w: &World) -> Vec<usize> {
        self.0
            .due(now)
            .into_iter()
            .filter_map(|u| w.resident.iter().copied().find(|t| uid(*t) == u))
            .collect()
    }
    fn pick(&mut self, _: &[usize], _: &World) -> Option<usize> {
        None
    }
    fn evicted(&mut self, tab: usize) {
        self.0.slept(uid(tab));
    }
}

/// Least recently used, with a cap on the number of awake tabs sized from the budget.
struct Lru {
    cap: usize,
}
impl Policy for Lru {
    fn budget(&self, _: f64) -> Option<f64> {
        None
    }
    fn tick(&mut self, _now: f64, w: &World) -> Vec<usize> {
        let mut by: Vec<usize> = w.resident.iter().copied().collect();
        by.sort_by(|a, b| w.last_used[b].total_cmp(&w.last_used[a]).then(a.cmp(b)));
        by.into_iter().skip(self.cap).collect()
    }
    fn pick(&mut self, _: &[usize], _: &World) -> Option<usize> {
        None
    }
}

/// Over budget: the heaviest hidden tab goes first.
struct Heaviest;
impl Policy for Heaviest {
    fn budget(&self, n: f64) -> Option<f64> {
        Some(n)
    }
    fn pick(&mut self, cands: &[usize], w: &World) -> Option<usize> {
        cands
            .iter()
            .copied()
            .max_by(|a, b| w.tr.mb[*a].total_cmp(&w.tr.mb[*b]).then(b.cmp(a)))
    }
}

/// Greedy-dual-size-frequency: keep-value = clock + frequency x restore cost / size.
#[derive(Default)]
struct Gdsf {
    clock: f64,
    freq: HashMap<usize, f64>,
    value: HashMap<usize, f64>,
}
impl Gdsf {
    fn score(&self, tab: usize, w: &World) -> f64 {
        let mb = w.tr.mb[tab];
        self.clock + self.freq.get(&tab).copied().unwrap_or(1.0) * restore_cost(mb) / mb
    }
}
impl Policy for Gdsf {
    fn budget(&self, n: f64) -> Option<f64> {
        Some(n)
    }
    fn access(&mut self, tab: usize, _f: bool, _now: f64, w: &World) {
        *self.freq.entry(tab).or_insert(0.0) += 1.0;
        let v = self.score(tab, w);
        self.value.insert(tab, v);
    }
    fn pick(&mut self, cands: &[usize], w: &World) -> Option<usize> {
        cands.iter().copied().min_by(|a, b| {
            let (va, vb) = (
                self.value
                    .get(a)
                    .copied()
                    .unwrap_or_else(|| self.score(*a, w)),
                self.value
                    .get(b)
                    .copied()
                    .unwrap_or_else(|| self.score(*b, w)),
            );
            va.total_cmp(&vb).then(a.cmp(b))
        })
    }
    fn evicted(&mut self, tab: usize) {
        if let Some(v) = self.value.get(&tab) {
            self.clock = self.clock.max(*v);
        }
    }
}

/// ARC-style: tabs used once sit on probation (t1), tabs used again are protected (t2); ghost
/// lists of evicted ids steer how much room probation gets.
#[derive(Default)]
struct Arc {
    t1: Vec<usize>,
    t2: Vec<usize>,
    b1: VecDeque<usize>,
    b2: VecDeque<usize>,
    p: f64,
    budget: f64,
}
impl Arc {
    fn remove(list: &mut Vec<usize>, tab: usize) -> bool {
        match list.iter().position(|t| *t == tab) {
            Some(i) => {
                list.remove(i);
                true
            }
            None => false,
        }
    }
    fn remove_q(q: &mut VecDeque<usize>, tab: usize) -> bool {
        match q.iter().position(|t| *t == tab) {
            Some(i) => {
                q.remove(i);
                true
            }
            None => false,
        }
    }
}
impl Policy for Arc {
    fn budget(&self, n: f64) -> Option<f64> {
        Some(n)
    }
    fn access(&mut self, tab: usize, fault: bool, _now: f64, w: &World) {
        let mb = w.tr.mb[tab];
        if !fault && (Self::remove(&mut self.t1, tab) || Self::remove(&mut self.t2, tab)) {
            self.t2.push(tab);
            return;
        }
        let ratio = |a: usize, b: usize| (a as f64 / b.max(1) as f64).max(1.0);
        if Self::remove_q(&mut self.b1, tab) {
            self.p = (self.p + ratio(self.b2.len(), self.b1.len() + 1) * mb).min(self.budget);
            self.t2.push(tab);
        } else if Self::remove_q(&mut self.b2, tab) {
            self.p = (self.p - ratio(self.b1.len(), self.b2.len() + 1) * mb).max(0.0);
            self.t2.push(tab);
        } else {
            Self::remove(&mut self.t1, tab);
            Self::remove(&mut self.t2, tab);
            self.t1.push(tab);
        }
    }
    fn pick(&mut self, cands: &[usize], w: &World) -> Option<usize> {
        let t1_mb: f64 = self
            .t1
            .iter()
            .filter(|t| w.resident.contains(t))
            .map(|t| w.held(*t))
            .sum();
        let first = |l: &Vec<usize>| l.iter().copied().find(|t| cands.contains(t));
        let (a, b) = if t1_mb > self.p {
            (first(&self.t1), first(&self.t2))
        } else {
            (first(&self.t2), first(&self.t1))
        };
        a.or(b).or_else(|| by_lru(cands, w))
    }
    fn evicted(&mut self, tab: usize) {
        if Self::remove(&mut self.t1, tab) {
            self.b1.push_back(tab);
        } else if Self::remove(&mut self.t2, tab) {
            self.b2.push_back(tab);
        }
        for q in [&mut self.b1, &mut self.b2] {
            while q.len() > 200 {
                q.pop_front();
            }
        }
    }
}

/// Denning's working set with fault-rate control: LRU under a budget that grows when tab faults
/// come too often and shrinks when there are none.
struct WorkingSet {
    nominal: f64,
    cur: f64,
    faults: f64,
    window_start: Option<f64>,
}
impl WorkingSet {
    fn roll(&mut self, now: f64) {
        let start = *self.window_start.get_or_insert(now);
        if now - start >= WS_WINDOW {
            let rate = self.faults * 3600.0 / WS_WINDOW;
            if rate > WS_TARGET_PER_HOUR {
                self.cur = (self.cur * 1.2).min(self.nominal * 2.0);
            } else if self.faults == 0.0 {
                self.cur = (self.cur * 0.9).max(self.nominal * 0.5);
            }
            self.faults = 0.0;
            self.window_start = Some(now);
        }
    }
}
impl Policy for WorkingSet {
    fn budget(&self, _: f64) -> Option<f64> {
        Some(self.cur)
    }
    fn access(&mut self, _tab: usize, fault: bool, now: f64, _w: &World) {
        self.roll(now);
        if fault {
            self.faults += 1.0;
        }
    }
    fn tick(&mut self, now: f64, _w: &World) -> Vec<usize> {
        self.roll(now);
        Vec::new()
    }
    fn pick(&mut self, cands: &[usize], w: &World) -> Option<usize> {
        by_lru(cands, w)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyKind {
    Today,
    Lru,
    Budget,
    Gdsf,
    Arc,
    WorkingSet,
}

impl PolicyKind {
    pub const ALL: [PolicyKind; 6] = [
        PolicyKind::Today,
        PolicyKind::Lru,
        PolicyKind::Budget,
        PolicyKind::Gdsf,
        PolicyKind::Arc,
        PolicyKind::WorkingSet,
    ];
    pub fn name(self) -> &'static str {
        match self {
            PolicyKind::Today => "Today's sleeper (Standard, 16 GB)",
            PolicyKind::Lru => "LRU with a tab-count cap",
            PolicyKind::Budget => "Memory budget, heaviest first",
            PolicyKind::Gdsf => "GDSF score",
            PolicyKind::Arc => "ARC probation/protected",
            PolicyKind::WorkingSet => "Working set + fault-rate control",
        }
    }
}

// ---- the predictor ---------------------------------------------------------------------

/// A per-space first-order Markov model of the next tab, learned as the trace is replayed.
#[derive(Default)]
pub struct Predictor {
    counts: HashMap<(usize, usize), HashMap<usize, u32>>,
}

impl Predictor {
    /// The most likely next tabs after `prev` in `space`, best first.
    pub fn predict(&self, space: usize, prev: usize, n: usize) -> Vec<usize> {
        let mut v: Vec<(usize, u32)> = self
            .counts
            .get(&(space, prev))
            .map(|m| m.iter().map(|(t, c)| (*t, *c)).collect())
            .unwrap_or_default();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.into_iter().take(n).map(|x| x.0).collect()
    }
    pub fn learn(&mut self, space: usize, prev: usize, next: usize) {
        *self
            .counts
            .entry((space, prev))
            .or_default()
            .entry(next)
            .or_default() += 1;
    }
}

/// (top-1 hit rate, top-2 hit rate) over all selections after the first.
pub fn predictor_hit_rate(tr: &Trace) -> (f64, f64) {
    let mut p = Predictor::default();
    let (mut n, mut h1, mut h2) = (0.0, 0.0, 0.0);
    for w in tr.accesses.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a.tab == b.tab {
            continue;
        }
        let guess = if a.space == b.space {
            p.predict(a.space, a.tab, 2)
        } else {
            Vec::new()
        };
        n += 1.0;
        h1 += f64::from(u8::from(guess.first() == Some(&b.tab)));
        h2 += f64::from(u8::from(guess.contains(&b.tab)));
        p.learn(a.space, a.tab, b.tab);
    }
    if n == 0.0 {
        (0.0, 0.0)
    } else {
        (h1 / n, h2 / n)
    }
}

/// Next-tab hit rates over all selections that change tab: (top-1, top-2) for most recent,
/// the per-space Markov model and Habits.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ranking {
    pub recent: (f64, f64),
    pub markov: (f64, f64),
    pub habits: (f64, f64),
}

pub fn ranking_hit_rates(tr: &Trace) -> Ranking {
    let mut m = Predictor::default();
    let mut h = crate::habits::Habits::<usize>::new(crate::habits::Weights::default());
    let mut recent: Vec<usize> = Vec::new();
    let (mut n, mut r, mut k, mut g) = (0.0, (0.0, 0.0), (0.0, 0.0), (0.0, 0.0));
    let mut prev: Option<Access> = None;
    for a in &tr.accesses {
        let (hour, wd) = (
            ((a.t / 3600.0) % 24.0) as u8,
            (((a.t / 86400.0) as u64 + 4) % 7) as u8,
        );
        if let Some(p) = prev.filter(|p| p.tab != a.tab) {
            // `recent` holds the shown tab first, then the tabs left before it.
            let rg: Vec<usize> = recent
                .iter()
                .copied()
                .filter(|t| *t != p.tab)
                .take(2)
                .collect();
            let mg = if p.space == a.space {
                m.predict(p.space, p.tab, 2)
            } else {
                Vec::new()
            };
            let hg: Vec<usize> = h
                .predict(a.t, hour, wd)
                .into_iter()
                .take(2)
                .map(|x| x.0)
                .collect();
            n += 1.0;
            for (guess, acc) in [(&rg, &mut r), (&mg, &mut k), (&hg, &mut g)] {
                acc.0 += f64::from(u8::from(guess.first() == Some(&a.tab)));
                acc.1 += f64::from(u8::from(guess.iter().take(2).any(|t| *t == a.tab)));
            }
            m.learn(p.space, p.tab, a.tab);
        }
        if prev.is_none_or(|p| p.tab != a.tab) {
            h.select(a.tab, a.space, a.t, hour, wd);
            recent.retain(|t| *t != a.tab);
            recent.insert(0, a.tab);
        }
        prev = Some(*a);
    }
    let div = |x: (f64, f64)| {
        if n > 0.0 {
            (x.0 / n, x.1 / n)
        } else {
            (0.0, 0.0)
        }
    };
    Ranking {
        recent: div(r),
        markov: div(k),
        habits: div(g),
    }
}

/// A synthetic person with routines (assumed, not measured): six days of three blocks (morning,
/// midday, evening on UTC hours 6-10, 11-15, 18-22), each with its own tabs; weekends swap the
/// morning block. Inside a block the next tab is the block's next tab 40% of the time, straight
/// back 20%, any block tab 15%, any tab at all 25%.
pub fn routine_records(seed: u64) -> Vec<Record> {
    let mut rng = Rng::new(seed);
    let blocks: [[usize; 4]; 4] = [[0, 1, 2, 3], [4, 5, 6, 7], [8, 9, 10, 11], [12, 13, 2, 3]];
    let mut out = Vec::new();
    let mut cur = 0;
    for day in 0..42u32 {
        let weekend = day % 7 >= 5;
        for (start, b) in [(6.0, if weekend { 3 } else { 0 }), (11.0, 1), (18.0, 2)] {
            let mut t = 1_800_000_000.0 - 1_800_000_000.0 % 86400.0
                + f64::from(day) * 86400.0
                + start * 3600.0;
            let end = t + 4.0 * 3600.0;
            let mut prev = cur;
            while t < end {
                out.push(Record::Select {
                    t,
                    tab: format!("t{cur}"),
                    space: format!("s{}", cur / 8),
                    st: TabState::Asleep,
                });
                t += rng.lognormal(25.0, 1.0).clamp(2.0, 900.0);
                let r = rng.f();
                let blk = blocks[b];
                let pos = blk.iter().position(|x| *x == cur);
                let next = if r < 0.40 {
                    blk[pos.map_or(0, |i| (i + 1) % 4)]
                } else if r < 0.60 {
                    prev
                } else if r < 0.75 {
                    blk[rng.below(4)]
                } else {
                    rng.below(14)
                };
                if next != cur {
                    prev = cur;
                    cur = next;
                }
            }
        }
    }
    out
}

// ---- the engine ------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outcome {
    pub faults_per_hour: f64,
    /// Seconds a person waits per hour on tab faults.
    pub wait_secs_per_hour: f64,
    pub avg_mb: f64,
    pub peak_mb: f64,
    /// Share of faults a top-1 prewarm from the Markov predictor would have caught.
    pub caught: f64,
}

pub fn run(tr: &Trace, kind: PolicyKind, budget_mb: f64) -> Outcome {
    let avg_tab = tr.mb.iter().sum::<f64>() / tr.mb.len().max(1) as f64;
    let mut policy: Box<dyn Policy> = match kind {
        PolicyKind::Today => Box::new(Today::new()),
        PolicyKind::Lru => Box::new(Lru {
            cap: ((budget_mb / (avg_tab * FROZEN_FACTOR)).floor() as usize).max(2),
        }),
        PolicyKind::Budget => Box::new(Heaviest),
        PolicyKind::Gdsf => Box::<Gdsf>::default(),
        PolicyKind::Arc => Box::new(Arc {
            budget: budget_mb,
            p: budget_mb / 2.0,
            ..Arc::default()
        }),
        PolicyKind::WorkingSet => Box::new(WorkingSet {
            nominal: budget_mb,
            cur: budget_mb,
            faults: 0.0,
            window_start: None,
        }),
    };
    let mut w = World {
        tr,
        resident: HashSet::new(),
        last_used: HashMap::new(),
        selected: None,
        previous: None,
    };
    let (mut seen, mut pred) = (HashSet::new(), Predictor::default());
    let (mut faults, mut wait, mut caught) = (0.0, 0.0, 0.0);
    let (mut sum, mut ticks, mut peak) = (0.0, 0.0, 0.0f64);
    let Some(start) = tr.accesses.first().map(|a| a.t) else {
        return Outcome::default();
    };
    let mut now = start;
    let shed = |policy: &mut dyn Policy, w: &mut World, now: f64, budget: f64| {
        let mut victims = policy.tick(now, w);
        victims.retain(|t| Some(*t) != w.selected);
        for t in victims {
            w.resident.remove(&t);
            policy.evicted(t);
        }
        if let Some(b) = policy.budget(budget) {
            while w.total() > b {
                let cands: Vec<usize> = w
                    .resident
                    .iter()
                    .copied()
                    .filter(|t| Some(*t) != w.selected && Some(*t) != w.previous)
                    .collect();
                let Some(v) = policy.pick(&cands, w) else {
                    break;
                };
                w.resident.remove(&v);
                policy.evicted(v);
            }
        }
    };
    let mut prev_access: Option<Access> = None;
    for a in &tr.accesses {
        while now + TICK < a.t {
            now += TICK;
            shed(policy.as_mut(), &mut w, now, budget_mb);
            let m = w.total();
            sum += m;
            ticks += 1.0;
            peak = peak.max(m);
        }
        now = a.t;
        let fault = !w.resident.contains(&a.tab);
        let first = seen.insert(a.tab);
        if fault && !first {
            faults += 1.0;
            wait += restore_cost(tr.mb[a.tab]);
            if let Some(p) = prev_access.filter(|p| p.space == a.space)
                && pred.predict(p.space, p.tab, 1).first() == Some(&a.tab)
            {
                caught += 1.0;
            }
        }
        if w.selected != Some(a.tab) {
            policy.access(a.tab, fault, now, &w);
            w.previous = w.selected;
            w.selected = Some(a.tab);
        } else {
            policy.access(a.tab, false, now, &w);
        }
        w.resident.insert(a.tab);
        w.last_used.insert(a.tab, now);
        for t in w.resident.clone() {
            w.last_used.entry(t).or_insert(now);
        }
        shed(policy.as_mut(), &mut w, now, budget_mb);
        let m = w.total();
        peak = peak.max(m);
        if let Some(p) = prev_access.filter(|p| p.tab != a.tab) {
            pred.learn(p.space, p.tab, a.tab);
        }
        prev_access = Some(*a);
    }
    let hours = tr.hours();
    Outcome {
        faults_per_hour: faults / hours,
        wait_secs_per_hour: wait / hours,
        avg_mb: if ticks > 0.0 { sum / ticks } else { peak },
        peak_mb: peak,
        caught: if faults > 0.0 { caught / faults } else { 0.0 },
    }
}

// ---- the real coordinator, with and without the 1.3.6 wake changes ----------------------

/// Which of the "fewer and earlier wakes" changes `run_coord` switches on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoordSim {
    /// A hot space keeps its other tabs frozen instead of asleep (Balanced).
    pub hot_frozen: bool,
}

impl CoordSim {
    pub const BEFORE: CoordSim = CoordSim { hot_frozen: false };
    pub const AFTER: CoordSim = CoordSim { hot_frozen: true };
}

/// Replays `tr` through the real `Coordinator` (Balanced level, `budget_mb` to start; the fault
/// loop moves it between half and double), driven like the app: a 10 s planning tick, the
/// space rules, Habits for the predicted and likely tabs.
pub fn run_coord(tr: &Trace, budget_mb: f64, o: CoordSim) -> Outcome {
    use crate::coordinator::{Action, Config, Coordinator, Rung, SaveLevel};
    let mut cfg = Config::new(SaveLevel::Balanced);
    cfg.preset.budget_mb = budget_mb;
    cfg.preset.min_mb = budget_mb * 0.5;
    cfg.preset.max_mb = budget_mb * 2.0;
    cfg.hot_frozen = o.hot_frozen;
    let mut c = Coordinator::with_config(cfg);
    let Some(start) = tr.accesses.first().map(|a| a.t) else {
        return Outcome::default();
    };
    let sp = |s: usize| Uuid::from_u128(1_000_000 + s as u128);
    let mut habits = crate::habits::Habits::<usize>::new(crate::habits::Weights::default());
    let (mut seen, mut space_of): (HashSet<usize>, HashMap<usize, usize>) =
        (HashSet::new(), HashMap::new());
    let mut front: HashMap<usize, usize> = HashMap::new();
    let mut queue: Vec<Action> = Vec::new();
    let mut selected: Option<usize> = None;
    let mut shown_space: Option<usize> = None;
    let (mut faults, mut wait) = (0.0, 0.0);
    let (mut sum, mut ticks, mut peak) = (0.0, 0.0, 0.0f64);
    let held = |c: &Coordinator, tab: usize, sel: Option<usize>| {
        let mb = tr.mb[tab];
        if sel == Some(tab) || c.rung(uid(tab)) == Some(Rung::Live) {
            mb
        } else {
            mb * FROZEN_FACTOR
        }
    };
    // Plans, then runs every action that is due.
    let service = |c: &mut Coordinator,
                   queue: &mut Vec<Action>,
                   space_of: &HashMap<usize, usize>,
                   front: &HashMap<usize, usize>,
                   sel: Option<usize>,
                   now: f64| {
        for (tab, space) in space_of {
            c.set_tab_space(uid(*tab), sp(*space), front.get(space) == Some(tab));
            let mb = {
                let m = tr.mb[*tab];
                if sel == Some(*tab) || c.rung(uid(*tab)) == Some(Rung::Live) {
                    m
                } else {
                    m * FROZEN_FACTOR
                }
            };
            c.set_footprint(uid(*tab), mb, now);
        }
        queue.extend(c.plan(now));
        queue.sort_by(|a, b| a.at.total_cmp(&b.at));
        let due = queue.iter().take_while(|a| a.at <= now).count();
        for a in queue.drain(..due) {
            let _ = c.confirm(a.id, a.to, now);
        }
    };
    let total = |c: &Coordinator, seen: &HashSet<usize>, sel: Option<usize>| -> f64 {
        seen.iter()
            .filter(|t| c.rung(uid(**t)) != Some(Rung::Asleep))
            .map(|t| held(c, *t, sel))
            .sum()
    };
    let mut now = start;
    let top = |habits: &crate::habits::Habits<usize>,
               t: f64,
               space: Option<usize>,
               sp_of: &HashMap<usize, usize>| {
        let (hour, wd) = (
            ((t / 3600.0) % 24.0) as u8,
            (((t / 86400.0) as u64 + 4) % 7) as u8,
        );
        habits
            .predict(t, hour, wd)
            .into_iter()
            .filter(|(k, _)| space.is_none_or(|s| sp_of.get(k) == Some(&s)))
            .collect::<Vec<_>>()
    };
    for a in &tr.accesses {
        while now + TICK < a.t {
            now += TICK;
            service(&mut c, &mut queue, &space_of, &front, selected, now);
            let m = total(&c, &seen, selected);
            sum += m;
            ticks += 1.0;
            peak = peak.max(m);
        }
        now = a.t;
        let id = uid(a.tab);
        let first = seen.insert(a.tab);
        space_of.insert(a.tab, a.space);
        if first {
            c.track(id, tr.mb[a.tab] * FROZEN_FACTOR, Rung::Asleep, now);
            c.set_restore_cost(id, restore_cost(tr.mb[a.tab]), now);
        }
        if selected != Some(a.tab) {
            if let Some(p) = selected {
                c.hidden(uid(p), now);
            }
            let fault = c.rung(id) == Some(Rung::Asleep);
            if fault && !first {
                faults += 1.0;
                wait += restore_cost(tr.mb[a.tab]);
            }
            if shown_space != Some(a.space) {
                if let Some(old) = shown_space {
                    c.set_space_shown(sp(old), false, now);
                }
                c.set_space_shown(sp(a.space), true, now);
            }
            c.set_visible(id, true, now);
            shown_space = Some(a.space);
            front.insert(a.space, a.tab);
            let (hour, wd) = (
                ((a.t / 3600.0) % 24.0) as u8,
                (((a.t / 86400.0) as u64 + 4) % 7) as u8,
            );
            habits.select(a.tab, a.space, a.t, hour, wd);
            selected = Some(a.tab);
            let ranked = top(&habits, a.t, None, &space_of);
            let trained = habits.trained();
            c.set_predicted_next(
                ranked
                    .first()
                    .filter(|p| trained && p.1 >= 0.5)
                    .map(|p| uid(p.0)),
            );
        }
        service(&mut c, &mut queue, &space_of, &front, selected, now);
        peak = peak.max(total(&c, &seen, selected));
    }
    let hours = tr.hours();
    Outcome {
        faults_per_hour: faults / hours,
        wait_secs_per_hour: wait / hours,
        avg_mb: if ticks > 0.0 { sum / ticks } else { peak },
        peak_mb: peak,
        caught: 0.0,
    }
}

/// Mean of `run_coord` over several seeds of a profile.
pub fn average_coord(p: Profile, budget: f64, o: CoordSim, seeds: &[u64]) -> Outcome {
    let n = seeds.len() as f64;
    let mut acc = Outcome::default();
    for s in seeds {
        let t = Trace::from_records(&synthetic_records(p, *s));
        let r = run_coord(&t, budget, o);
        acc.faults_per_hour += r.faults_per_hour / n;
        acc.wait_secs_per_hour += r.wait_secs_per_hour / n;
        acc.avg_mb += r.avg_mb / n;
        acc.peak_mb = acc.peak_mb.max(r.peak_mb);
    }
    acc
}

// ---- synthetic traces -----------------------------------------------------------------

/// A small deterministic generator (splitmix64), so results are repeatable without a crate.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
    pub fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn f(&mut self) -> f64 {
        (self.bits() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f()
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.f() * n as f64) as usize % n.max(1)
    }
    /// Log-normal with the given median and log-sigma.
    pub fn lognormal(&mut self, median: f64, sigma: f64) -> f64 {
        let (u, v) = (self.f().max(1e-12), self.f());
        let z = (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos();
        median * (sigma * z).exp()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub name: &'static str,
    pub tabs: usize,
    pub spaces: usize,
    /// Median website footprint of a tab in MB.
    pub median_mb: f64,
    pub hours: f64,
}

pub const PROFILES: [Profile; 3] = [
    Profile {
        name: "light (11 tabs, 2 spaces)",
        tabs: 11,
        spaces: 2,
        median_mb: 130.0,
        hours: 8.0,
    },
    Profile {
        name: "typical (18 tabs, 3 spaces)",
        tabs: 18,
        spaces: 3,
        median_mb: 150.0,
        hours: 8.0,
    },
    Profile {
        name: "heavy (30 tabs, 3 spaces)",
        tabs: 30,
        spaces: 3,
        median_mb: 170.0,
        hours: 8.0,
    },
];

/// A synthetic day of tab use as trace records, built to match the shape the literature
/// describes (see TABSIM-RESULTS.md): a working set of 3-6 tabs that drifts, heavy-tailed
/// dwell times, a long-tail revisit of everything else, bursts of quick scanning and idle gaps.
pub fn synthetic_records(p: Profile, seed: u64) -> Vec<Record> {
    let mut rng = Rng::new(seed);
    let mut tab_mb: Vec<f64> = (0..p.tabs)
        .map(|_| rng.lognormal(p.median_mb, 0.8).clamp(40.0, 1400.0))
        .collect();
    let space_of = |slot: usize| slot * p.spaces / p.tabs;
    let mut next_id = p.tabs;
    let mut ids: Vec<usize> = (0..p.tabs).collect();
    // Popularity: Zipf by a shuffled rank.
    let mut rank: Vec<usize> = (0..p.tabs).collect();
    for i in (1..rank.len()).rev() {
        rank.swap(i, rng.below(i + 1));
    }
    let zipf = |slot: usize, rank: &[usize]| 1.0 / (rank[slot] as f64 + 1.0);
    // The working set lives mostly in one space: its tabs are slots of that space's block.
    let in_space = |sp: usize, rng: &mut Rng| {
        let (lo, hi) = (
            sp * p.tabs / p.spaces,
            ((sp + 1) * p.tabs / p.spaces).max(sp * p.tabs / p.spaces + 1),
        );
        lo + rng.below(hi - lo)
    };
    let home = rng.below(p.spaces);
    let mut ws: Vec<usize> = (0..rng.below(4) + 3)
        .map(|_| in_space(home, &mut rng))
        .collect();
    let (mut t, end) = (1_800_000_000.0_f64, 1_800_000_000.0 + p.hours * 3600.0);
    let mut cur = ws[0];
    let mut prev = cur;
    let mut burst = 0;
    let mut drift_at = t + 2100.0;
    let mut out = Vec::new();
    let mut last_mem = t;
    let mut seen_mem = HashSet::new();
    while t < end {
        let tab_id = ids[cur];
        out.push(Record::Select {
            t,
            tab: format!("t{tab_id}"),
            space: format!("s{}", space_of(cur)),
            st: TabState::Asleep,
        });
        let mem_due = t - last_mem >= 30.0;
        if mem_due || seen_mem.insert(tab_id) {
            let mb = tab_mb[cur] * rng.range(0.9, 1.1);
            out.push(Record::Mem {
                t: t + 1.0,
                tab: format!("t{tab_id}"),
                mb,
            });
            last_mem = t;
        }
        let dwell = if burst > 0 {
            rng.range(1.5, 5.0)
        } else {
            rng.lognormal(20.0, 1.2).clamp(1.0, 1500.0)
        };
        t += dwell;
        if burst == 0 && rng.f() < 0.025 {
            t += rng.range(300.0, 2700.0);
        }
        if t >= drift_at {
            for _ in 0..rng.below(2) + 1 {
                let i = rng.below(ws.len());
                let sp = if rng.f() < 0.8 {
                    space_of(ws[i])
                } else {
                    rng.below(p.spaces)
                };
                ws[i] = in_space(sp, &mut rng);
            }
            drift_at = t + rng.range(1800.0, 3600.0);
        }
        let r = rng.f();
        let next = if burst > 0 {
            burst -= 1;
            rng.below(p.tabs)
        } else if r < 0.02 {
            burst = rng.below(6) + 4;
            rng.below(p.tabs)
        } else if r < 0.60 {
            // The working set: mostly straight back to the tab just left (ping-pong), then the
            // tab's usual successor, else any member.
            let r2 = rng.f();
            let pick = if r2 < 0.5 && prev != cur {
                prev
            } else if r2 < 0.8 {
                ws[(ws.iter().position(|x| *x == cur).unwrap_or(0) + 1) % ws.len()]
            } else {
                ws[rng.below(ws.len())]
            };
            if pick == cur {
                ws[rng.below(ws.len())]
            } else {
                pick
            }
        } else if r < 0.97 {
            // Anything else, by popularity: usually in the current space.
            let (here, sp) = (rng.f() < 0.7, space_of(cur));
            let ok = |s: &usize| !here || space_of(*s) == sp;
            let total: f64 = (0..p.tabs).filter(ok).map(|s| zipf(s, &rank)).sum();
            let mut x = rng.f() * total;
            (0..p.tabs)
                .filter(ok)
                .find(|s| {
                    x -= zipf(*s, &rank);
                    x <= 0.0
                })
                .unwrap_or(0)
        } else {
            // A new page replaces the least used tab slot.
            let slot = (0..p.tabs).max_by_key(|s| rank[*s]).unwrap_or(0);
            ids[slot] = next_id;
            tab_mb[slot] = rng.lognormal(p.median_mb, 0.8).clamp(40.0, 1400.0);
            next_id += 1;
            rank[slot] = rng.below(p.tabs / 2 + 1);
            slot
        };
        prev = cur;
        cur = next;
    }
    out
}

/// Mean of `run` over several seeds of a profile.
pub fn average(p: Profile, kind: PolicyKind, budget: f64, seeds: &[u64]) -> Outcome {
    let n = seeds.len() as f64;
    let mut acc = Outcome::default();
    for s in seeds {
        let o = run(
            &Trace::from_records(&synthetic_records(p, *s)),
            kind,
            budget,
        );
        acc.faults_per_hour += o.faults_per_hour / n;
        acc.wait_secs_per_hour += o.wait_secs_per_hour / n;
        acc.avg_mb += o.avg_mb / n;
        acc.peak_mb = acc.peak_mb.max(o.peak_mb);
        acc.caught += o.caught / n;
    }
    acc
}

/// Faults per hour at average memory `mb`, interpolated along a policy's budget curve
/// (points of (average MB, faults/h)); `None` outside the measured range.
pub fn faults_at(points: &[(f64, f64)], mb: f64) -> Option<f64> {
    let mut p = points.to_vec();
    p.sort_by(|a, b| a.0.total_cmp(&b.0));
    p.windows(2)
        .find(|w| mb >= w[0].0 && mb <= w[1].0)
        .map(|w| {
            let f = (mb - w[0].0) / (w[1].0 - w[0].0).max(1e-9);
            w[0].1 + f * (w[1].1 - w[0].1)
        })
}

pub const BUDGETS_MB: [f64; 5] = [512.0, 768.0, 1024.0, 1536.0, 2048.0];

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(t: f64, tab: &str, space: &str) -> Record {
        Record::Select {
            t,
            tab: tab.into(),
            space: space.into(),
            st: TabState::Asleep,
        }
    }

    #[test]
    fn a_tight_budget_faults_more_than_a_loose_one() {
        let tr = Trace::from_records(&synthetic_records(PROFILES[1], 1));
        for k in [
            PolicyKind::Budget,
            PolicyKind::Gdsf,
            PolicyKind::Arc,
            PolicyKind::WorkingSet,
        ] {
            let tight = run(&tr, k, 512.0);
            let loose = run(&tr, k, 4096.0);
            assert!(tight.faults_per_hour >= loose.faults_per_hour, "{k:?}");
            assert!(tight.avg_mb <= loose.avg_mb + 1.0, "{k:?}");
        }
    }

    #[test]
    fn a_huge_budget_only_faults_through_todays_time_rules() {
        let tr = Trace::from_records(&synthetic_records(PROFILES[0], 2));
        assert_eq!(run(&tr, PolicyKind::Budget, 1e9).faults_per_hour, 0.0);
    }

    #[test]
    fn two_tabs_ping_pong_is_predicted() {
        let mut v = Vec::new();
        for i in 0..40 {
            v.push(rec(
                f64::from(i) * 5.0,
                if i % 2 == 0 { "a" } else { "b" },
                "s",
            ));
        }
        let (top1, _) = predictor_hit_rate(&Trace::from_records(&v));
        assert!(top1 > 0.9, "{top1}");
    }

    #[test]
    fn faults_are_interpolated_between_budget_points() {
        let pts = [(500.0, 20.0), (1000.0, 10.0)];
        assert_eq!(faults_at(&pts, 750.0), Some(15.0));
        assert_eq!(faults_at(&pts, 1200.0), None);
    }

    #[test]
    fn the_first_selection_is_cold_not_a_fault() {
        let tr = Trace::from_records(&[rec(0.0, "a", "s"), rec(10.0, "b", "s")]);
        assert_eq!(run(&tr, PolicyKind::Lru, 1000.0).faults_per_hour, 0.0);
    }

    #[test]
    fn records_map_to_tabs_and_footprints() {
        let tr = Trace::from_records(&[
            rec(0.0, "a", "s"),
            Record::Mem {
                t: 1.0,
                tab: "a".into(),
                mb: 100.0,
            },
            Record::Mem {
                t: 31.0,
                tab: "a".into(),
                mb: 200.0,
            },
            rec(40.0, "b", "s"),
        ]);
        assert_eq!(tr.mb, vec![150.0, DEFAULT_MB]);
    }
}
