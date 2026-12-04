//! Which live folders are due for a refresh. Pure: the caller supplies the clock.

use std::collections::HashSet;
use std::time::Duration;

use onyx_core::model::Date;
use uuid::Uuid;

/// Nook refreshed on events with a 120 s floor; Zen has a per-folder interval. Onyx: 10 min default.
pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(600);
pub const MIN_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FolderSchedule {
    pub interval: Duration,
    /// When the last fetch started; `None` if never.
    pub last_fetched: Option<Date>,
}

impl Default for FolderSchedule {
    fn default() -> Self {
        Self {
            interval: DEFAULT_INTERVAL,
            last_fetched: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct LiveScheduler {
    in_flight: HashSet<Uuid>,
    forced: HashSet<Uuid>,
}

impl LiveScheduler {
    /// Folders to fetch now, in the order given. Never one already in flight.
    pub fn due(&self, folders: &[(Uuid, FolderSchedule)], now: Date) -> Vec<Uuid> {
        folders
            .iter()
            .filter(|(id, s)| {
                !self.in_flight.contains(id) && (self.forced.contains(id) || is_due(s, now))
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// The folder's Refresh item: due on the next `due` call whatever its interval.
    pub fn request_refresh(&mut self, folder: Uuid) {
        self.forced.insert(folder);
    }

    pub fn started(&mut self, folder: Uuid) {
        self.in_flight.insert(folder);
        self.forced.remove(&folder);
    }

    /// The caller stores `last_fetched` itself (also on failure, so a broken source is not retried in a loop).
    pub fn finished(&mut self, folder: Uuid) {
        self.in_flight.remove(&folder);
    }
}

fn is_due(s: &FolderSchedule, now: Date) -> bool {
    let interval = s.interval.max(MIN_INTERVAL).as_secs_f64();
    // A last-fetched time in the future (clock moved back) counts as due.
    s.last_fetched
        .is_none_or(|last| now < last || now - last >= interval)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(last: Option<Date>, secs: u64) -> FolderSchedule {
        FolderSchedule {
            interval: Duration::from_secs(secs),
            last_fetched: last,
        }
    }

    #[test]
    fn never_fetched_is_due() {
        let id = Uuid::new_v4();
        assert_eq!(
            LiveScheduler::default().due(&[(id, FolderSchedule::default())], 0.0),
            [id]
        );
    }

    #[test]
    fn due_after_interval_not_before() {
        let (s, id) = (LiveScheduler::default(), Uuid::new_v4());
        assert!(s.due(&[(id, at(Some(1000.0), 600))], 1599.0).is_empty());
        assert_eq!(s.due(&[(id, at(Some(1000.0), 600))], 1600.0), [id]);
    }

    #[test]
    fn interval_below_floor_is_clamped() {
        let (s, id) = (LiveScheduler::default(), Uuid::new_v4());
        assert!(s.due(&[(id, at(Some(1000.0), 1))], 1030.0).is_empty());
        assert_eq!(s.due(&[(id, at(Some(1000.0), 1))], 1060.0), [id]);
    }

    #[test]
    fn in_flight_not_due() {
        let (mut s, id) = (LiveScheduler::default(), Uuid::new_v4());
        s.started(id);
        assert!(s.due(&[(id, FolderSchedule::default())], 0.0).is_empty());
        s.finished(id);
        assert_eq!(s.due(&[(id, FolderSchedule::default())], 0.0), [id]);
    }

    #[test]
    fn manual_refresh_overrides_interval_and_clears_on_started() {
        let (mut s, id) = (LiveScheduler::default(), Uuid::new_v4());
        let sched = [(id, at(Some(1000.0), 600))];
        s.request_refresh(id);
        assert_eq!(s.due(&sched, 1001.0), [id]);
        s.started(id);
        s.finished(id);
        assert!(s.due(&sched, 1001.0).is_empty());
    }

    #[test]
    fn last_fetched_in_the_future_is_due() {
        let (s, id) = (LiveScheduler::default(), Uuid::new_v4());
        assert_eq!(s.due(&[(id, at(Some(5000.0), 600))], 1000.0), [id]);
    }
}
