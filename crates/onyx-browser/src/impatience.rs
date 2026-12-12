//! Local "impatience" counters: signs that a wake made the owner wait. Clicks while a woken tab
//! is still coming back, a manual reload soon after a wake, leaving a woken tab within seconds,
//! and how long wakes take. Aggregates only (no addresses, titles or tab ids are kept), saved
//! on this Mac and recorded only while "Learn from how I switch tabs" is on. Pure, with an
//! explicit `now` in seconds.

use serde::{Deserialize, Serialize};

pub const FILE: &str = "impatience.json";
/// A reload this soon after a wake (s) counts.
pub const RELOAD_WITHIN: f64 = 10.0;
/// Leaving a woken tab this soon (s) counts.
pub const LEAVE_WITHIN: f64 = 2.0;
/// A wake that never finished is forgotten after this long (s).
const STALE: f64 = 30.0;
/// The latest wake times kept (for the median and the slow tail).
const KEEP: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Counters {
    pub wakes: u32,
    pub clicks_during_wake: u32,
    pub reloads_after_wake: u32,
    pub quick_leaves: u32,
    /// Milliseconds from selecting a sleeping tab until its page drew, newest last.
    pub wake_ms: Vec<f32>,
}

impl Counters {
    /// Counters read from saved bytes; empty when missing or unusable.
    pub fn from_bytes(b: &[u8]) -> Counters {
        serde_json::from_slice::<Counters>(b)
            .ok()
            .filter(|c| c.wake_ms.iter().all(|m| m.is_finite() && *m >= 0.0))
            .map(|mut c| {
                let extra = c.wake_ms.len().saturating_sub(KEEP);
                c.wake_ms.drain(..extra);
                c
            })
            .unwrap_or_default()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// The wake time at fraction `q` (0.5 median, 0.9 slow tail) in ms; 0 with no wakes.
    pub fn wake_quantile(&self, q: f64) -> f64 {
        if self.wake_ms.is_empty() {
            return 0.0;
        }
        let mut v = self.wake_ms.clone();
        v.sort_by(f32::total_cmp);
        let i = ((v.len() - 1) as f64 * q.clamp(0.0, 1.0)).round() as usize;
        f64::from(v[i])
    }
}

#[derive(Clone, Copy, Debug)]
struct Wake<K> {
    tab: K,
    start: f64,
    done: bool,
}

#[derive(Debug)]
pub struct Impatience<K: Copy + PartialEq> {
    pub counters: Counters,
    open: Vec<Wake<K>>,
}

impl<K: Copy + PartialEq> Default for Impatience<K> {
    fn default() -> Self {
        Impatience {
            counters: Counters::default(),
            open: Vec::new(),
        }
    }
}

impl<K: Copy + PartialEq> Impatience<K> {
    pub fn new(counters: Counters) -> Self {
        Impatience {
            counters,
            open: Vec::new(),
        }
    }

    /// The owner selected sleeping tab `tab`.
    pub fn wake_started(&mut self, now: f64, tab: K) {
        self.open.retain(|w| now - w.start <= STALE);
        self.open.retain(|w| w.tab != tab);
        self.open.push(Wake {
            tab,
            start: now,
            done: false,
        });
        self.counters.wakes = self.counters.wakes.saturating_add(1);
    }

    /// The woken page drew: returns the wake time in ms the first time for each wake.
    pub fn wake_finished(&mut self, now: f64, tab: K) -> Option<f64> {
        let w = self
            .open
            .iter_mut()
            .find(|w| w.tab == tab && !w.done && now - w.start <= STALE)?;
        w.done = true;
        let ms = ((now - w.start) * 1000.0).max(0.0);
        self.counters.wake_ms.push(ms as f32);
        if self.counters.wake_ms.len() > KEEP {
            self.counters.wake_ms.remove(0);
        }
        Some(ms)
    }

    /// A click landed on the page area while a woken tab had not drawn yet.
    pub fn click(&mut self, now: f64) -> bool {
        let waiting = self.open.iter().any(|w| !w.done && now - w.start <= STALE);
        if waiting {
            self.counters.clicks_during_wake += 1;
        }
        waiting
    }

    /// The owner reloaded `tab` by hand.
    pub fn reloaded(&mut self, now: f64, tab: K) -> bool {
        let hit = self
            .open
            .iter()
            .position(|w| w.tab == tab && now - w.start <= RELOAD_WITHIN);
        if let Some(i) = hit {
            self.open.remove(i);
            self.counters.reloads_after_wake += 1;
        }
        hit.is_some()
    }

    /// The owner left `tab` (selected another tab).
    pub fn left(&mut self, now: f64, tab: K) -> bool {
        let quick = self
            .open
            .iter()
            .any(|w| w.tab == tab && now - w.start <= LEAVE_WITHIN);
        if quick {
            self.counters.quick_leaves += 1;
        }
        self.open.retain(|w| w.tab != tab);
        quick
    }

    pub fn reset(&mut self) {
        *self = Impatience::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wake_that_draws_records_its_time() {
        let mut i = Impatience::<u32>::default();
        i.wake_started(10.0, 1);
        assert_eq!(i.wake_finished(10.4, 1).map(|m| m.round()), Some(400.0));
        assert_eq!(i.wake_finished(10.5, 1), None, "only once per wake");
        assert_eq!(i.counters.wakes, 1);
        assert_eq!(i.counters.wake_ms, vec![400.0]);
    }

    #[test]
    fn clicks_count_only_while_a_wake_is_waiting() {
        let mut i = Impatience::<u32>::default();
        assert!(!i.click(1.0));
        i.wake_started(2.0, 1);
        assert!(i.click(2.3));
        i.wake_finished(2.6, 1);
        assert!(!i.click(3.0));
        assert_eq!(i.counters.clicks_during_wake, 1);
        // a wake that never finished stops counting after a while
        i.wake_started(100.0, 2);
        assert!(!i.click(100.0 + STALE + 1.0));
    }

    #[test]
    fn reload_within_ten_seconds_of_a_wake_counts_once() {
        let mut i = Impatience::<u32>::default();
        i.wake_started(0.0, 1);
        assert!(!i.reloaded(11.0, 1));
        i.wake_started(20.0, 1);
        assert!(!i.reloaded(25.0, 2), "another tab");
        assert!(i.reloaded(25.0, 1));
        assert!(!i.reloaded(26.0, 1), "the wake is used up");
        assert_eq!(i.counters.reloads_after_wake, 1);
    }

    #[test]
    fn leaving_within_two_seconds_counts() {
        let mut i = Impatience::<u32>::default();
        i.wake_started(0.0, 1);
        assert!(i.left(1.5, 1));
        i.wake_started(10.0, 2);
        assert!(!i.left(12.5, 2));
        assert!(!i.left(13.0, 3), "never woken");
        assert_eq!(i.counters.quick_leaves, 1);
    }

    #[test]
    fn quantiles_and_saved_bytes() {
        let mut c = Counters::default();
        assert_eq!(c.wake_quantile(0.5), 0.0);
        c.wake_ms = vec![100.0, 900.0, 300.0, 200.0, 400.0];
        assert_eq!(c.wake_quantile(0.5), 300.0);
        assert_eq!(c.wake_quantile(0.9), 900.0);
        c.wakes = 5;
        assert_eq!(Counters::from_bytes(&c.to_bytes()), c);
        assert_eq!(Counters::from_bytes(b"not json"), Counters::default());
        assert_eq!(
            Counters::from_bytes(br#"{"wakes":1,"clicks_during_wake":0,"reloads_after_wake":0,"quick_leaves":0,"wake_ms":[-5.0]}"#),
            Counters::default()
        );
    }

    #[test]
    fn only_the_latest_wake_times_are_kept() {
        let mut i = Impatience::<u32>::default();
        for k in 0..(KEEP as u32 + 20) {
            let t = f64::from(k) * 100.0;
            i.wake_started(t, 1);
            i.wake_finished(t + 0.1, 1);
        }
        assert_eq!(i.counters.wake_ms.len(), KEEP);
    }
}
