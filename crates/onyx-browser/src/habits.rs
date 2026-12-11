//! "Habits": a tiny on-device model of which tab you open next. A softmax over the other
//! tabs with nine hand-made features (recency, frequency, what usually follows the current
//! tab, time of day, weekday, same space, dwell), trained online with one SGD step after
//! every switch. Until it has seen `MIN_UPDATES` switches it just answers "most recent".
//! Only the weights (a few hundred bytes) are saved; tab statistics live in memory.
//! Pure: callers pass the clock, the hour and the weekday.

use std::collections::HashMap;
use std::hash::Hash;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "habits.json";
pub const NF: usize = 11;
/// Switches seen before the model's answer replaces "most recent".
pub const MIN_UPDATES: u32 = 40;
const LR: f32 = 0.1;
const DECAY: f32 = 1e-4;
/// Learned weights start as "most recent first".
const START: [f32; NF] = [2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
/// How many of the latest switches count as "lately".
const WINDOW: usize = 24;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weights {
    pub w: [f32; NF],
    pub updates: u32,
}

impl Default for Weights {
    fn default() -> Weights {
        Weights {
            w: START,
            updates: 0,
        }
    }
}

impl Weights {
    /// Weights read from saved bytes; the defaults when they are missing or unusable.
    pub fn from_bytes(b: &[u8]) -> Weights {
        serde_json::from_slice::<Weights>(b)
            .ok()
            .filter(|w| w.w.iter().all(|x| x.is_finite() && x.abs() < 100.0))
            .unwrap_or_default()
    }
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
struct Stat<K> {
    last: f64,
    count: f32,
    hour: [f32; 6],
    weekday: [f32; 7],
    dwell_sum: f32,
    dwell_n: f32,
    space: Option<K>,
}

impl<K> Default for Stat<K> {
    fn default() -> Self {
        Stat {
            last: 0.0,
            count: 0.0,
            hour: [0.0; 6],
            weekday: [0.0; 7],
            dwell_sum: 0.0,
            dwell_n: 0.0,
            space: None,
        }
    }
}

pub struct Habits<K: Copy + Eq + Hash> {
    pub weights: Weights,
    /// False keeps the weights as they are (the usage-history switch is off).
    pub train: bool,
    stats: HashMap<K, Stat<K>>,
    follows: HashMap<(K, K), f32>,
    out_total: HashMap<K, f32>,
    total: f32,
    /// The shown tab and when it was selected.
    current: Option<(K, f64)>,
    /// The latest tabs selected, newest last.
    recent: std::collections::VecDeque<K>,
}

fn dot(w: &[f32; NF], x: &[f32; NF]) -> f32 {
    w.iter().zip(x).map(|(a, b)| a * b).sum()
}

impl<K: Copy + Eq + Hash + Ord> Habits<K> {
    pub fn new(weights: Weights) -> Habits<K> {
        Habits {
            weights,
            train: true,
            stats: HashMap::new(),
            follows: HashMap::new(),
            out_total: HashMap::new(),
            total: 0.0,
            current: None,
            recent: std::collections::VecDeque::new(),
        }
    }

    /// Candidates (every known tab but the shown one) with their feature rows, most recent first.
    fn rows(&self, cur: K, now: f64, hour: u8, weekday: u8) -> Vec<(K, [f32; NF])> {
        let mut c: Vec<(K, &Stat<K>)> = self
            .stats
            .iter()
            .filter(|(k, _)| **k != cur)
            .map(|(k, s)| (*k, s))
            .collect();
        c.sort_by(|a, b| b.1.last.total_cmp(&a.1.last).then(a.0.cmp(&b.0)));
        let max_count = c.iter().map(|(_, s)| s.count).fold(1.0, f32::max);
        let hb = usize::from(hour / 4) % 6;
        let wd = usize::from(weekday) % 7;
        let cur_space = self.stats.get(&cur).and_then(|s| s.space);
        let out = self.out_total.get(&cur).copied().unwrap_or(0.0);
        c.into_iter()
            .enumerate()
            .map(|(rank, (k, s))| {
                let n = s.count.max(1.0);
                let back = self.out_total.get(&k).copied().unwrap_or(0.0);
                let x = [
                    1.0 / (1.0 + rank as f32),
                    (-((now - s.last).max(0.0) as f32) / 300.0).exp(),
                    s.count / max_count,
                    if out > 0.0 {
                        self.follows.get(&(cur, k)).copied().unwrap_or(0.0) / out
                    } else {
                        0.0
                    },
                    if back > 0.0 {
                        self.follows.get(&(k, cur)).copied().unwrap_or(0.0) / back
                    } else {
                        0.0
                    },
                    f32::from(u8::from(s.space.is_some() && s.space == cur_space)),
                    s.hour[hb] / n,
                    s.weekday[wd] / n,
                    self.recent.iter().filter(|r| **r == k).count() as f32 / 6.0,
                    if out > 0.0 {
                        self.follows.get(&(cur, k)).copied().unwrap_or(0.0) / (out + 3.0)
                    } else {
                        0.0
                    },
                    if s.dwell_n > 0.0 {
                        (1.0 + s.dwell_sum / s.dwell_n).ln() / 601f32.ln()
                    } else {
                        0.0
                    },
                ];
                (k, x)
            })
            .collect()
    }

    /// The other tabs, likeliest first, with probabilities (or 1/(1+rank) scores while the
    /// model is still learning). Call it before `select` for the tab being left.
    pub fn predict(&self, now: f64, hour: u8, weekday: u8) -> Vec<(K, f32)> {
        let Some((cur, _)) = self.current else {
            return Vec::new();
        };
        let rows = self.rows(cur, now, hour, weekday);
        if self.weights.updates < MIN_UPDATES {
            return rows.iter().map(|(k, x)| (*k, x[0])).collect();
        }
        let logits: Vec<f32> = rows.iter().map(|(_, x)| dot(&self.weights.w, x)).collect();
        let m = logits.iter().copied().fold(f32::MIN, f32::max);
        let exp: Vec<f32> = logits.iter().map(|l| (l - m).exp()).collect();
        let z: f32 = exp.iter().sum();
        let mut v: Vec<(K, f32)> = rows
            .iter()
            .zip(exp)
            .map(|((k, _), e)| (*k, e / z))
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }

    /// The user switched to `tab` (in `space`). Trains on what was predicted, then records it.
    pub fn select(&mut self, tab: K, space: K, now: f64, hour: u8, weekday: u8) {
        if let Some((cur, since)) = self.current {
            if cur == tab {
                return;
            }
            let rows = self.rows(cur, now, hour, weekday);
            if let Some(t) = rows
                .iter()
                .position(|(k, _)| *k == tab)
                .filter(|_| self.train)
            {
                let logits: Vec<f32> = rows.iter().map(|(_, x)| dot(&self.weights.w, x)).collect();
                let m = logits.iter().copied().fold(f32::MIN, f32::max);
                let exp: Vec<f32> = logits.iter().map(|l| (l - m).exp()).collect();
                let z: f32 = exp.iter().sum();
                let mut g = [0.0f32; NF];
                for (i, (_, x)) in rows.iter().enumerate() {
                    let d = exp[i] / z - f32::from(u8::from(i == t));
                    for (gj, xj) in g.iter_mut().zip(x) {
                        *gj += d * xj;
                    }
                }
                for (w, g) in self.weights.w.iter_mut().zip(g) {
                    *w = *w * (1.0 - DECAY) - LR * g;
                }
                self.weights.updates = self.weights.updates.saturating_add(1);
            }
            if let Some(s) = self.stats.get_mut(&cur) {
                s.last = now;
                s.dwell_sum += ((now - since) as f32).clamp(0.0, 1800.0);
                s.dwell_n += 1.0;
            }
            *self.follows.entry((cur, tab)).or_default() += 1.0;
            *self.out_total.entry(cur).or_default() += 1.0;
        }
        let s = self.stats.entry(tab).or_default();
        s.count += 1.0;
        s.hour[usize::from(hour / 4) % 6] += 1.0;
        s.weekday[usize::from(weekday) % 7] += 1.0;
        s.space = Some(space);
        s.last = now;
        self.total += 1.0;
        self.recent.push_back(tab);
        if self.recent.len() > WINDOW {
            self.recent.pop_front();
        }
        self.current = Some((tab, now));
    }

    /// A closed tab leaves the candidates.
    pub fn forget(&mut self, tab: K) {
        self.stats.remove(&tab);
        self.follows.retain(|(a, b), _| *a != tab && *b != tab);
        self.out_total.remove(&tab);
        self.recent.retain(|t| *t != tab);
        if self.current.is_some_and(|(c, _)| c == tab) {
            self.current = None;
        }
    }

    pub fn trained(&self) -> bool {
        self.weights.updates >= MIN_UPDATES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_as_most_recent() {
        let mut h = Habits::<u32>::new(Weights::default());
        for t in [1, 2, 3] {
            h.select(t, 0, f64::from(t) * 10.0, 9, 1);
        }
        let p = h.predict(40.0, 9, 1);
        assert_eq!(p.iter().map(|x| x.0).collect::<Vec<_>>(), vec![2, 1]);
    }

    #[test]
    fn learns_a_cycle_that_most_recent_gets_wrong() {
        // 1 -> 2 -> 3 -> 1 ...: the most recent tab is never the next one.
        let mut h = Habits::<u32>::new(Weights::default());
        let mut hits = 0;
        for i in 0..600u32 {
            let t = i % 3 + 1;
            if i > 450 && h.predict(f64::from(i) * 10.0, 9, 1).first().map(|x| x.0) == Some(t) {
                hits += 1;
            }
            h.select(t, 0, f64::from(i) * 10.0, 9, 1);
        }
        assert!(hits > 140, "hits {hits}");
    }

    #[test]
    fn time_of_day_feature_separates_work_and_evening_tabs() {
        let mut h = Habits::<u32>::new(Weights::default());
        // Tab 10 is a morning tab, tab 20 an evening one; both are visited from tab 1.
        for d in 0..80u32 {
            let (hr, t) = if d % 2 == 0 { (9, 10) } else { (21, 20) };
            let now = f64::from(d) * 1000.0;
            h.select(1, 0, now, hr, 1);
            h.select(t, 0, now + 5.0, hr, 1);
        }
        h.select(1, 0, 90_000.0, 21, 1);
        assert_eq!(h.predict(90_001.0, 21, 1)[0].0, 20);
        h.select(10, 0, 90_010.0, 9, 1);
        h.select(1, 0, 90_020.0, 9, 1);
        assert_eq!(h.predict(90_021.0, 9, 1)[0].0, 10);
    }

    #[test]
    fn weights_round_trip_and_bad_bytes_fall_back() {
        let mut w = Weights::default();
        w.w[3] = 1.5;
        w.updates = 7;
        assert_eq!(Weights::from_bytes(&w.to_bytes()), w);
        assert_eq!(Weights::from_bytes(b"nonsense"), Weights::default());
    }

    #[test]
    fn forget_prunes_follow_pairs_and_totals() {
        let mut h = Habits::<u32>::new(Weights::default());
        for t in [1, 2, 3, 1, 2] {
            h.select(t, 0, f64::from(t), 9, 1);
        }
        h.forget(1);
        assert!(h.follows.keys().all(|(a, b)| *a != 1 && *b != 1));
        assert!(!h.out_total.contains_key(&1));
        assert!(!h.recent.contains(&1));
    }

    #[test]
    fn forget_removes_the_tab() {
        let mut h = Habits::<u32>::new(Weights::default());
        h.select(1, 0, 1.0, 9, 1);
        h.select(2, 0, 2.0, 9, 1);
        h.forget(1);
        assert!(h.predict(3.0, 9, 1).is_empty());
    }
}
