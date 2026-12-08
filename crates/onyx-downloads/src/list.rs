//! The download list: records, validated state changes, and what the indicator shows.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use url::Url;
use uuid::Uuid;

/// Seconds since the Unix epoch.
pub type Date = f64;

/// How long of a window speed is measured over, in seconds.
pub const SPEED_WINDOW: f64 = 3.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Asked for; no progress yet.
    Waiting,
    Running,
    /// Not offered (WebKit cannot resume reliably); kept so old files load.
    Paused,
    Done,
    Failed(String),
    Cancelled,
}

impl State {
    /// Still moving: waiting for its first byte, or running.
    pub fn is_active(&self) -> bool {
        matches!(self, State::Waiting | State::Running)
    }

    pub fn is_finished(&self) -> bool {
        !self.is_active() && *self != State::Paused
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: Uuid,
    pub url: Url,
    pub name: String,
    pub path: Option<PathBuf>,
    pub received: u64,
    pub total: Option<u64>,
    pub state: State,
    pub started: Date,
    pub finished: Option<Date>,
    pub private: bool,
    pub quarantined: Option<bool>,
}

pub struct DownloadList {
    keep: usize,
    /// Oldest first.
    items: Vec<Item>,
    samples: HashMap<Uuid, VecDeque<(Date, u64)>>,
}

impl DownloadList {
    pub fn new(keep: usize) -> Self {
        DownloadList {
            keep: keep.max(1),
            items: Vec::new(),
            samples: HashMap::new(),
        }
    }

    pub fn set_keep(&mut self, keep: usize) {
        self.keep = keep.max(1);
        self.trim();
    }

    /// Adds records loaded from disk (they are finished or failed).
    pub fn extend_loaded(&mut self, items: impl IntoIterator<Item = Item>) {
        self.items.extend(items);
        self.items.sort_by(|a, b| a.started.total_cmp(&b.started));
        self.trim();
    }

    pub fn start(&mut self, url: Url, name: &str, private: bool, now: Date) -> Uuid {
        let id = Uuid::new_v4();
        self.start_as(id, url, name, private, now);
        id
    }

    /// Like `start`, with an id the caller already knows the download by.
    pub fn start_as(&mut self, id: Uuid, url: Url, name: &str, private: bool, now: Date) {
        self.items.push(Item {
            id,
            url,
            name: crate::sanitize_name(name),
            path: None,
            received: 0,
            total: None,
            state: State::Waiting,
            started: now,
            finished: None,
            private,
            quarantined: None,
        });
        self.trim();
    }

    fn get_mut(&mut self, id: Uuid) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    pub fn get(&self, id: Uuid) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Progress is ignored once an item has ended.
    pub fn progress(&mut self, id: Uuid, received: u64, total: Option<u64>, now: Date) {
        let Some(item) = self.get_mut(id).filter(|i| i.state.is_active()) else {
            return;
        };
        item.received = received;
        item.total = total.filter(|t| *t > 0);
        item.state = State::Running;
        let s = self.samples.entry(id).or_default();
        s.push_back((now, received));
        while s.front().is_some_and(|(t, _)| now - t > SPEED_WINDOW) {
            s.pop_front();
        }
    }

    pub fn finish(&mut self, id: Uuid, path: PathBuf, now: Date) {
        if let Some(item) = self.get_mut(id).filter(|i| i.state.is_active()) {
            item.state = State::Done;
            item.finished = Some(now);
            if let Some(t) = item.total {
                item.received = t;
            }
            item.path = Some(path);
        }
        self.samples.remove(&id);
    }

    pub fn fail(&mut self, id: Uuid, msg: &str, now: Date) {
        if let Some(item) = self.get_mut(id).filter(|i| i.state.is_active()) {
            item.state = State::Failed(msg.to_string());
            item.finished = Some(now);
        }
        self.samples.remove(&id);
    }

    pub fn cancel(&mut self, id: Uuid, now: Date) {
        if let Some(item) = self.get_mut(id).filter(|i| i.state.is_active()) {
            item.state = State::Cancelled;
            item.finished = Some(now);
        }
        self.samples.remove(&id);
    }

    pub fn set_quarantined(&mut self, id: Uuid, q: bool) {
        if let Some(i) = self.get_mut(id) {
            i.quarantined = Some(q);
        }
    }

    /// Notes where the item's file now is (after a move) or that it is gone.
    pub fn set_path(&mut self, id: Uuid, path: Option<PathBuf>) {
        if let Some(i) = self.get_mut(id) {
            i.path = path;
        }
    }

    pub fn remove(&mut self, id: Uuid) {
        self.items.retain(|i| i.id != id);
        self.samples.remove(&id);
    }

    /// Removes everything that is not moving.
    pub fn clear_finished(&mut self) {
        self.items.retain(|i| i.state.is_active());
    }

    /// Removes finished items that ended before `cutoff` (the "remove after a day or a week" setting).
    pub fn remove_finished_before(&mut self, cutoff: Date) {
        self.items
            .retain(|i| i.state.is_active() || i.finished.is_none_or(|f| f >= cutoff));
    }

    /// Newest first.
    pub fn items(&self) -> Vec<&Item> {
        self.items.iter().rev().collect()
    }

    pub fn active(&self) -> usize {
        self.items.iter().filter(|i| i.state.is_active()).count()
    }

    /// The combined progress of the moving items, or `None` when none is moving or any has no
    /// known size.
    pub fn fraction(&self) -> Option<f64> {
        let moving: Vec<&Item> = self.items.iter().filter(|i| i.state.is_active()).collect();
        if moving.is_empty() {
            return None;
        }
        let (mut got, mut all) = (0u64, 0u64);
        for i in moving {
            all += i.total?;
            got += i.received.min(i.total?);
        }
        (all > 0).then(|| got as f64 / all as f64)
    }

    /// Bytes per second over the last three seconds of samples.
    pub fn speed(&self, id: Uuid, now: Date) -> Option<f64> {
        let s = self.samples.get(&id)?;
        let recent: Vec<&(Date, u64)> = s.iter().filter(|(t, _)| now - t <= SPEED_WINDOW).collect();
        let (first, last) = (recent.first()?, recent.last()?);
        let dt = last.0 - first.0;
        (recent.len() >= 2 && dt > 0.0).then(|| last.1.saturating_sub(first.1) as f64 / dt)
    }

    /// Seconds left at the current speed.
    pub fn eta(&self, id: Uuid, now: Date) -> Option<f64> {
        let item = self.get(id)?;
        let left = item.total?.saturating_sub(item.received) as f64;
        let speed = self.speed(id, now).filter(|s| *s > 0.0)?;
        Some(left / speed)
    }

    /// Drops the oldest finished items beyond the cap; moving items always stay.
    fn trim(&mut self) {
        while self.items.len() > self.keep {
            let Some(i) = self.items.iter().position(|i| !i.state.is_active()) else {
                break;
            };
            let id = self.items.remove(i).id;
            self.samples.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u() -> Url {
        Url::parse("https://example.com/f.zip").unwrap()
    }

    #[test]
    fn old_finished_items_are_removed_and_running_ones_stay() {
        let mut l = DownloadList::new(10);
        let old = l.start(u(), "old", false, 0.0);
        l.finish(old, "/tmp/old".into(), 10.0);
        let new = l.start(u(), "new", false, 0.0);
        l.finish(new, "/tmp/new".into(), 100.0);
        let run = l.start(u(), "run", false, 0.0);
        l.remove_finished_before(50.0);
        assert!(l.get(old).is_none() && l.get(new).is_some() && l.get(run).is_some());
    }

    #[test]
    fn finished_item_cannot_resume() {
        let mut l = DownloadList::new(10);
        let id = l.start(u(), "f.zip", false, 0.0);
        l.progress(id, 10, Some(100), 1.0);
        l.finish(id, "/tmp/f.zip".into(), 2.0);
        l.progress(id, 20, Some(100), 3.0);
        let i = l.get(id).unwrap();
        assert_eq!(i.state, State::Done);
        assert_eq!(i.received, 100);
        assert_eq!(l.active(), 0);
    }

    #[test]
    fn progress_ignored_after_cancel_or_fail() {
        let mut l = DownloadList::new(10);
        let a = l.start(u(), "a", false, 0.0);
        let b = l.start(u(), "b", false, 0.0);
        l.progress(a, 5, Some(50), 1.0);
        l.cancel(a, 2.0);
        l.progress(a, 40, Some(50), 3.0);
        l.fail(b, "disk full", 2.0);
        l.progress(b, 40, Some(50), 3.0);
        assert_eq!(l.get(a).unwrap().received, 5);
        assert_eq!(l.get(a).unwrap().state, State::Cancelled);
        assert_eq!(l.get(b).unwrap().state, State::Failed("disk full".into()));
        assert_eq!(l.get(b).unwrap().received, 0);
        // A failed item cannot be finished either.
        l.finish(b, "/x".into(), 4.0);
        assert!(matches!(l.get(b).unwrap().state, State::Failed(_)));
    }

    #[test]
    fn fraction_combines_running_items_and_is_none_when_idle_or_unknown_total() {
        let mut l = DownloadList::new(10);
        assert_eq!(l.fraction(), None);
        let a = l.start(u(), "a", false, 0.0);
        let b = l.start(u(), "b", false, 0.0);
        l.progress(a, 50, Some(100), 1.0);
        assert_eq!(l.fraction(), None, "b has no size yet");
        l.progress(b, 150, Some(300), 1.0);
        assert_eq!(l.fraction(), Some(0.5));
        l.progress(b, 300, Some(300), 2.0);
        assert_eq!(l.fraction(), Some(350.0 / 400.0));
        l.finish(a, "/a".into(), 3.0);
        l.finish(b, "/b".into(), 3.0);
        assert_eq!(l.fraction(), None);
    }

    #[test]
    fn speed_uses_last_three_seconds() {
        let mut l = DownloadList::new(10);
        let id = l.start(u(), "a", false, 0.0);
        l.progress(id, 0, Some(10_000), 0.0);
        l.progress(id, 5_000, Some(10_000), 1.0);
        // A long stall, then 1000 bytes in the last 2 seconds.
        l.progress(id, 6_000, Some(10_000), 8.0);
        l.progress(id, 7_000, Some(10_000), 10.0);
        let s = l.speed(id, 10.0).unwrap();
        assert!((s - 500.0).abs() < 1e-9, "{s}");
        let eta = l.eta(id, 10.0).unwrap();
        assert!((eta - 6.0).abs() < 1e-9, "{eta}");
        assert_eq!(l.speed(id, 30.0), None, "stale samples");
    }

    #[test]
    fn list_capped_at_keep_newest_first() {
        let mut l = DownloadList::new(3);
        let ids: Vec<Uuid> = (0..5)
            .map(|n| {
                let id = l.start(u(), &format!("f{n}"), false, f64::from(n));
                l.finish(id, format!("/f{n}").into(), f64::from(n));
                id
            })
            .collect();
        let names: Vec<_> = l.items().iter().map(|i| i.name.clone()).collect();
        assert_eq!(names, ["f4", "f3", "f2"]);
        assert!(l.get(ids[0]).is_none());
    }

    #[test]
    fn running_items_survive_the_cap() {
        let mut l = DownloadList::new(2);
        let run = l.start(u(), "run", false, 0.0);
        for n in 1..4 {
            let id = l.start(u(), "x", false, f64::from(n));
            l.finish(id, "/x".into(), 9.0);
        }
        assert!(l.get(run).is_some());
    }

    #[test]
    fn clear_finished_keeps_running() {
        let mut l = DownloadList::new(10);
        let run = l.start(u(), "run", false, 0.0);
        let done = l.start(u(), "done", false, 0.0);
        let failed = l.start(u(), "failed", false, 0.0);
        l.finish(done, "/d".into(), 1.0);
        l.fail(failed, "x", 1.0);
        l.clear_finished();
        assert_eq!(l.items().len(), 1);
        assert!(l.get(run).is_some());
    }

    #[test]
    fn names_are_sanitised_at_start() {
        let mut l = DownloadList::new(10);
        let id = l.start(u(), "../x.txt", false, 0.0);
        assert!(!l.get(id).unwrap().name.contains('/'));
    }
}
