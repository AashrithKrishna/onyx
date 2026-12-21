//! Which bytes each connection fetches next: split the file, give a finished connection half
//! of the biggest part still left, fetch a stalled part twice near the end, and adjust how many
//! connections to use. Pure state, no IO, driven by `super::run`.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// A byte range `[start, end)` of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

/// Tuning, with defaults from Prism (8 connections) and IDM (no part under 1 MiB).
#[derive(Debug, Clone)]
pub struct Tuning {
    /// Connections to open at first.
    pub start_connections: usize,
    /// Never more than this many at once.
    pub max_connections: usize,
    /// A part is never split below this size.
    pub min_part: u64,
    /// A connection with no bytes for this long is stalled.
    pub stall_after: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            start_connections: 8,
            max_connections: 16,
            min_part: 1 << 20,
            stall_after: Duration::from_secs(8),
        }
    }
}

/// A connection's id, given out by `Plan::assign`.
pub type Worker = usize;

/// A sorted list of disjoint, non-adjacent spans.
#[derive(Debug, Default)]
struct Spans(Vec<Span>);

impl Spans {
    /// The parts of `s` not in the list.
    fn gaps(&self, s: Span) -> Vec<Span> {
        let mut out = Vec::new();
        let mut cursor = s.start;
        for x in &self.0[self.0.partition_point(|x| x.end <= s.start)..] {
            if x.start >= s.end {
                break;
            }
            if x.start > cursor {
                out.push(Span {
                    start: cursor,
                    end: x.start,
                });
            }
            cursor = cursor.max(x.end);
        }
        if cursor < s.end {
            out.push(Span {
                start: cursor,
                end: s.end,
            });
        }
        out
    }

    fn covers(&self, s: Span) -> bool {
        s.start >= s.end || self.gaps(s).is_empty()
    }

    /// Adds `s`; returns how many bytes were new.
    fn insert(&mut self, s: Span) -> u64 {
        if s.start >= s.end {
            return 0;
        }
        let added = self.gaps(s).iter().map(|g| g.end - g.start).sum();
        let i = self.0.partition_point(|x| x.end < s.start);
        let j = self.0.partition_point(|x| x.start <= s.end);
        if i < j {
            let merged = Span {
                start: s.start.min(self.0[i].start),
                end: s.end.max(self.0[j - 1].end),
            };
            self.0.splice(i..j, [merged]);
        } else {
            self.0.insert(i, s);
        }
        added
    }
}

/// `pieces` minus `cut`.
fn minus(pieces: Vec<Span>, cut: Span) -> Vec<Span> {
    let mut out = Vec::new();
    for p in pieces {
        if cut.end <= p.start || cut.start >= p.end {
            out.push(p);
            continue;
        }
        if cut.start > p.start {
            out.push(Span {
                start: p.start,
                end: cut.start,
            });
        }
        if cut.end < p.end {
            out.push(Span {
                start: cut.end,
                end: p.end,
            });
        }
    }
    out
}

fn overlaps(a: Span, b: Span) -> bool {
    a.start < b.end && b.start < a.end
}

#[derive(Debug)]
struct Conn {
    pos: u64,
    end: u64,
    last_progress: Instant,
    /// The server has sent this connection bytes: it is one the server accepted.
    fed: bool,
}

impl Conn {
    fn rest(&self) -> Span {
        Span {
            start: self.pos,
            end: self.end.max(self.pos),
        }
    }
}

/// Length of a throughput window.
const WINDOW: Duration = Duration::from_secs(2);
/// After a throttled end, no more connections are added for this long.
const COOL_OFF: Duration = Duration::from_secs(10);
/// Throttled ends this close together count as one burst (one cut).
const BURST: Duration = Duration::from_secs(1);

/// The plan for one download. Built and driven by the runner; see `super` for the protocol.
#[derive(Debug)]
pub struct Plan {
    total: u64,
    tuning: Tuning,
    written: Spans,
    received: u64,
    /// Not assigned to anyone; `assign` takes from the front.
    pool: Vec<Span>,
    conns: BTreeMap<Worker, Conn>,
    next_id: Worker,
    wanted: usize,
    last_cut: Option<Instant>,
    win_start: Option<Instant>,
    win_bytes: u64,
    /// The rate before the last raise, while waiting to see whether it helped.
    trial_from: Option<f64>,
    /// More connections stopped helping (or the server pushed back): no more raises.
    saturated: bool,
}

impl Plan {
    /// A plan for a file of `total` bytes, of which `done` spans are already on disk (resume).
    pub fn new(total: u64, done: &[Span], tuning: Tuning) -> Self {
        let mut written = Spans::default();
        let mut received = 0;
        for d in done {
            received += written.insert(Span {
                start: d.start,
                end: d.end.min(total),
            });
        }
        let gaps = written.gaps(Span {
            start: 0,
            end: total,
        });
        let left: u64 = gaps.iter().map(|g| g.end - g.start).sum();
        let want = (left / tuning.min_part.max(1)).clamp(1, tuning.start_connections.max(1) as u64);
        let size = left.div_ceil(want).max(1);
        let mut pool = Vec::new();
        for g in gaps {
            let mut s = g.start;
            while s < g.end {
                let e = s.saturating_add(size).min(g.end);
                pool.push(Span { start: s, end: e });
                s = e;
            }
        }
        let wanted = pool.len().clamp(1, tuning.start_connections.max(1));
        Self {
            total,
            tuning,
            written,
            received,
            pool,
            conns: BTreeMap::new(),
            next_id: 0,
            wanted,
            last_cut: None,
            win_start: None,
            win_bytes: 0,
            trial_from: None,
            saturated: false,
        }
    }

    /// How many connections should be open now (the runner opens or lets go to match).
    pub fn wanted_connections(&self) -> usize {
        self.wanted
    }

    /// The next span for a free connection, or `None` when nothing is left to fetch.
    pub fn assign(&mut self, now: Instant) -> Option<(Worker, Span)> {
        let span = self
            .take_pooled()
            .or_else(|| self.split())
            .or_else(|| self.duplicate(now))?;
        let id = self.next_id;
        self.next_id += 1;
        self.conns.insert(
            id,
            Conn {
                pos: span.start,
                end: span.end,
                last_progress: now,
                fed: false,
            },
        );
        if self.trial_from.is_some() {
            // Judge a raise only on time when all its connections were running.
            self.win_start = None;
        }
        Some((id, span))
    }

    fn take_pooled(&mut self) -> Option<Span> {
        while !self.pool.is_empty() {
            let mut gaps = self.written.gaps(self.pool.remove(0));
            if gaps.is_empty() {
                continue;
            }
            let first = gaps.remove(0);
            self.pool.splice(0..0, gaps);
            return Some(first);
        }
        None
    }

    fn alone(&self, id: Worker, c: &Conn) -> bool {
        self.conns
            .iter()
            .all(|(&o, other)| o == id || !overlaps(c.rest(), other.rest()))
    }

    /// Back half of the largest in-progress span (IDM).
    fn split(&mut self) -> Option<Span> {
        let (&id, c) = self
            .conns
            .iter()
            .filter(|(id, c)| self.alone(**id, c))
            .max_by_key(|(_, c)| c.end.saturating_sub(c.pos))?;
        let half = c.end.saturating_sub(c.pos) / 2;
        if half < self.tuning.min_part.max(1) {
            return None;
        }
        let c = self.conns.get_mut(&id)?;
        let back = Span {
            start: c.end - half,
            end: c.end,
        };
        c.end = back.start;
        Some(back)
    }

    /// The same rest as a stalled connection's, so whichever is first wins (BitTorrent end-game).
    fn duplicate(&self, now: Instant) -> Option<Span> {
        self.conns
            .iter()
            .filter(|(id, c)| {
                c.pos < c.end
                    && now.saturating_duration_since(c.last_progress) >= self.tuning.stall_after
                    && self.alone(**id, c)
            })
            .min_by_key(|(_, c)| c.last_progress)
            .map(|(_, c)| c.rest())
    }

    /// `worker` wrote `bytes` more at the front of its span. Returns the new end of its span:
    /// it shrinks when another connection took the back half; the worker stops there.
    pub fn wrote(&mut self, worker: Worker, bytes: u64, now: Instant) -> u64 {
        let Some(c) = self.conns.get_mut(&worker) else {
            return 0;
        };
        c.last_progress = now;
        c.fed |= bytes > 0;
        let start = c.pos;
        let stop = start.saturating_add(bytes).min(c.end);
        c.pos = stop;
        self.received += self.written.insert(Span { start, end: stop });
        // A duplicate whose rest is already on disk has lost the race: it stops where it is.
        for c in self.conns.values_mut() {
            if self.written.covers(c.rest()) {
                c.end = c.pos;
            }
        }
        self.track(stop - start, now);
        self.conns.get(&worker).map_or(0, |c| c.end)
    }

    fn track(&mut self, bytes: u64, now: Instant) {
        let Some(start) = self.win_start else {
            self.win_start = Some(now);
            self.win_bytes = bytes;
            return;
        };
        self.win_bytes = self.win_bytes.saturating_add(bytes);
        let elapsed = now.saturating_duration_since(start);
        if elapsed < WINDOW {
            return;
        }
        let rate = self.win_bytes as f64 / elapsed.as_secs_f64();
        self.win_start = Some(now);
        self.win_bytes = 0;
        // aria2-style probing: add two connections; keep adding while each step speeds the
        // download up by 10%, stop for good at the first step that doesn't. A server that caps
        // each connection gains every time; one limited by the line gains nothing after one try.
        if let Some(before) = self.trial_from.take()
            && rate <= before * 1.1
        {
            self.saturated = true;
        }
        if !self.saturated && self.may_raise(now) {
            self.wanted = (self.wanted + 2).min(self.tuning.max_connections.max(1));
            self.trial_from = Some(rate);
        }
        if self.trial_from.is_some() && self.conns.len() < self.wanted {
            // The new connections aren't open yet; measure once they are.
            self.win_start = None;
        }
    }

    fn may_raise(&self, now: Instant) -> bool {
        let min = self.tuning.min_part.max(1);
        let splittable = self.pool.iter().any(|s| s.end - s.start >= min)
            || self
                .conns
                .values()
                .any(|c| c.end.saturating_sub(c.pos) >= min.saturating_mul(2));
        self.wanted < self.tuning.max_connections
            && self.conns.len() >= self.wanted
            && self
                .last_cut
                .is_none_or(|t| now.saturating_duration_since(t) >= COOL_OFF)
            && self
                .conns
                .values()
                .all(|c| now.saturating_duration_since(c.last_progress) < self.tuning.stall_after)
            && splittable
    }

    /// `worker` ended: `Ok` when its span is done, `Err` when the connection failed (its rest
    /// goes back to the pool). `throttled` is true for 429, 503 or a refused extra connection.
    pub fn ended(&mut self, worker: Worker, result: Result<(), ()>, throttled: bool, now: Instant) {
        let Some(c) = self.conns.remove(&worker) else {
            return;
        };
        // `Ok` with bytes missing is treated like a failure; a duplicate's twin keeps its part.
        let mut rest = self.written.gaps(c.rest());
        for o in self.conns.values() {
            rest = minus(rest, o.rest());
        }
        let _ = result;
        self.pool.extend(rest);
        if throttled {
            let fresh = self
                .last_cut
                .is_none_or(|t| now.saturating_duration_since(t) >= BURST);
            if fresh {
                self.wanted = (self.wanted / 2).max(1);
            }
            // The connections the server is actually feeding are what it allows.
            let fed = self.conns.values().filter(|c| c.fed).count();
            if fed > 0 {
                self.wanted = self.wanted.min(fed);
            }
            self.last_cut = Some(now);
            self.trial_from = None;
            self.saturated = true;
        }
    }

    /// Bytes on disk so far (duplicate fetches counted once).
    pub fn received(&self) -> u64 {
        self.received
    }

    pub fn is_complete(&self) -> bool {
        self.received >= self.total
    }

    /// The spans on disk, for saving progress.
    pub fn done_spans(&self) -> Vec<Span> {
        self.written.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    fn tuning(min_part: u64) -> Tuning {
        Tuning {
            start_connections: 8,
            max_connections: 16,
            min_part,
            stall_after: Duration::from_secs(8),
        }
    }

    fn sp(start: u64, end: u64) -> Span {
        Span { start, end }
    }

    fn len(s: Span) -> u64 {
        s.end - s.start
    }

    #[test]
    fn even_split() {
        let t0 = Instant::now();
        let mut p = Plan::new(80 * MIB, &[], tuning(MIB));
        assert_eq!(p.wanted_connections(), 8);
        let spans: Vec<Span> = (0..8).map(|_| p.assign(t0).unwrap().1).collect();
        assert!(spans.iter().all(|s| len(*s) == 10 * MIB));
        assert_eq!(spans[0].start, 0);
        assert_eq!(spans[7].end, 80 * MIB);
        for w in spans.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
    }

    #[test]
    fn small_file_gets_fewer_parts() {
        let t0 = Instant::now();
        let mut p = Plan::new(3 * MIB, &[], tuning(MIB));
        assert_eq!(p.wanted_connections(), 3);
        let mut p1 = Plan::new(MIB + MIB / 2, &[], tuning(MIB));
        assert_eq!(p1.wanted_connections(), 1);
        assert_eq!(p1.assign(t0).unwrap().1, sp(0, MIB + MIB / 2));
        assert!(p1.assign(t0).is_none());
        assert_eq!((0..3).filter(|_| p.assign(t0).is_some()).count(), 3);
    }

    #[test]
    fn empty_file_is_complete() {
        let mut p = Plan::new(0, &[], tuning(MIB));
        assert!(p.is_complete());
        assert!(p.assign(Instant::now()).is_none());
    }

    #[test]
    fn resume_skips_done() {
        let t0 = Instant::now();
        let done = [
            sp(0, 10 * MIB),
            sp(5 * MIB, 12 * MIB),
            sp(20 * MIB, 40 * MIB),
        ];
        let mut p = Plan::new(40 * MIB, &done, tuning(MIB));
        assert_eq!(p.received(), 32 * MIB);
        assert_eq!(
            p.done_spans(),
            vec![sp(0, 12 * MIB), sp(20 * MIB, 40 * MIB)]
        );
        let mut got = Vec::new();
        while let Some((_, s)) = p.assign(t0) {
            got.push(s);
        }
        assert_eq!(got.iter().map(|s| len(*s)).sum::<u64>(), 8 * MIB);
        assert!(got.iter().all(|s| s.start >= 12 * MIB && s.end <= 20 * MIB));
    }

    #[test]
    fn finished_worker_splits_the_biggest_rest() {
        let t0 = Instant::now();
        let mut p = Plan::new(16 * MIB, &[], tuning(MIB));
        let (a, sa) = p.assign(t0).unwrap(); // 0..2
        let (b, sb) = p.assign(t0).unwrap();
        assert_eq!((sa, sb), (sp(0, 2 * MIB), sp(2 * MIB, 4 * MIB)));
        // Drain the pool, keep only a and b busy.
        let mut others = Vec::new();
        while let Some((w, _)) = p.assign(t0) {
            others.push(w);
            if others.len() == 6 {
                break;
            }
        }
        for w in &others {
            assert_eq!(
                p.wrote(*w, 2 * MIB, t0),
                p.conns.get(w).map_or(0, |c| c.end)
            );
            p.ended(*w, Ok(()), false, t0);
        }
        // a writes 0.5 MiB, then a third connection asks: b has the most left (2 MiB, a has 1.5).
        p.wrote(a, MIB / 2, t0);
        let (c, sc) = p.assign(t0).unwrap();
        assert_eq!(sc, sp(3 * MIB, 4 * MIB));
        assert_eq!(p.wrote(b, 1, t0), 3 * MIB); // b learns its end shrank
        assert_ne!(c, b);
        // Too little left to split again (all rests < 2 * min_part).
        assert!(p.assign(t0).is_none());
    }

    #[test]
    fn end_game_duplicates_a_stalled_part() {
        let t0 = Instant::now();
        let mut tun = tuning(MIB);
        tun.start_connections = 1;
        let mut p = Plan::new(MIB, &[], tun);
        let (a, s) = p.assign(t0).unwrap();
        assert_eq!(s, sp(0, MIB));
        p.wrote(a, 100, t0);
        assert!(p.assign(t0 + Duration::from_secs(7)).is_none());
        let t1 = t0 + Duration::from_secs(9);
        let (b, sb) = p.assign(t1).unwrap();
        assert_eq!(sb, sp(100, MIB));
        assert!(p.assign(t1).is_none(), "never a third copy");
        // b wins.
        assert_eq!(p.wrote(b, MIB, t1), MIB);
        p.ended(b, Ok(()), false, t1);
        assert!(p.is_complete());
        assert_eq!(p.received(), MIB);
        // a wakes up: it must stop where it is and add nothing.
        assert_eq!(p.wrote(a, 500, t1), 100);
        assert_eq!(p.received(), MIB);
        p.ended(a, Ok(()), false, t1);
        assert_eq!(p.done_spans(), vec![sp(0, MIB)]);
    }

    #[test]
    fn failed_rest_is_reassigned_but_not_when_a_twin_has_it() {
        let t0 = Instant::now();
        let mut tun = tuning(MIB);
        tun.start_connections = 1;
        let mut p = Plan::new(MIB, &[], tun);
        let (a, _) = p.assign(t0).unwrap();
        p.wrote(a, 10, t0);
        p.ended(a, Err(()), false, t0);
        assert_eq!(p.assign(t0).unwrap().1, sp(10, MIB));
        // With a twin alive, the failure puts nothing back.
        let t1 = t0 + Duration::from_secs(20);
        let (b, _) = p.assign(t1).unwrap_or_else(|| (usize::MAX, sp(0, 0)));
        assert_eq!(b, 2);
        p.ended(1, Err(()), false, t1);
        assert!(p.pool.is_empty());
    }

    #[test]
    fn throttling_cuts_connections_and_waits_to_raise() {
        let t0 = Instant::now();
        let mut p = Plan::new(80 * MIB, &[], tuning(MIB));
        let ids: Vec<Worker> = (0..8).map(|_| p.assign(t0).unwrap().0).collect();
        p.ended(ids[7], Err(()), true, t0);
        assert_eq!(p.wanted_connections(), 4);
        p.ended(ids[6], Err(()), true, t0 + Duration::from_millis(100));
        assert_eq!(p.wanted_connections(), 4, "one cut per burst");
        p.ended(ids[5], Err(()), true, t0 + Duration::from_secs(2));
        assert_eq!(p.wanted_connections(), 2);
        for (i, id) in ids.iter().take(4).enumerate() {
            p.ended(
                *id,
                Err(()),
                true,
                t0 + Duration::from_secs(4 + i as u64 * 2),
            );
        }
        assert_eq!(p.wanted_connections(), 1);
    }

    #[test]
    fn more_connections_while_they_help_and_no_more_when_they_dont() {
        // Each connection capped at 1 MiB/s: every raise helps, up to the maximum.
        let mut t = Instant::now();
        let mut p = Plan::new(400 * MIB, &[], tuning(MIB));
        let mut ids: Vec<Worker> = Vec::new();
        for _ in 0..20 {
            while ids.len() < p.wanted_connections() {
                ids.push(p.assign(t).unwrap().0);
            }
            for _ in 0..4 {
                t += Duration::from_millis(500);
                for id in &ids {
                    p.wrote(*id, MIB / 2, t);
                }
            }
        }
        assert_eq!(
            p.wanted_connections(),
            16,
            "capped connections: raise to the max"
        );

        // A line-limited server: the total rate stays flat, so one try and stop.
        let mut t = Instant::now();
        let mut p = Plan::new(400 * MIB, &[], tuning(MIB));
        let mut ids: Vec<Worker> = Vec::new();
        for _ in 0..20 {
            while ids.len() < p.wanted_connections() {
                ids.push(p.assign(t).unwrap().0);
            }
            let each = 8 * MIB / ids.len() as u64 / 2;
            for _ in 0..4 {
                t += Duration::from_millis(500);
                for id in &ids {
                    p.wrote(*id, each, t);
                }
            }
        }
        assert_eq!(
            p.wanted_connections(),
            10,
            "flat throughput: one try of +2, then stop"
        );
    }

    /// Deterministic pseudo-random runner with a one-connection-only server option.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n.max(1)
        }
    }

    fn simulate(seed: u64, total: u64, min_part: u64, dead: usize, one_conn: bool) {
        let mut rng = Lcg(seed);
        let mut t = Instant::now();
        let tun = Tuning {
            start_connections: 6,
            max_connections: 10,
            min_part,
            stall_after: Duration::from_secs(2),
        };
        let mut p = Plan::new(total, &[], tun);
        let mut disk = vec![false; total as usize];
        // worker -> (position, end it knows, silent forever)
        let mut open: BTreeMap<Worker, (u64, u64, bool)> = BTreeMap::new();
        let mut dead_left = dead;
        let mut silent_since: Vec<(Worker, Instant)> = Vec::new();
        for _ in 0..2_000_000 {
            t += Duration::from_millis(1 + rng.next(40));
            if p.is_complete() {
                break;
            }
            // The runner gives up on a connection that stays silent.
            for (w, _) in silent_since
                .extract_if(.., |(_, at)| t.duration_since(*at) > Duration::from_secs(6))
            {
                p.ended(w, Err(()), false, t);
                open.remove(&w);
            }
            if open.len() < p.wanted_connections()
                && let Some((w, s)) = p.assign(t)
            {
                if one_conn && !open.is_empty() {
                    p.ended(w, Err(()), true, t);
                    t += Duration::from_secs(2);
                    continue;
                }
                let silent = dead_left > 0 && rng.next(4) == 0 && !p.is_complete();
                if silent {
                    dead_left -= 1;
                    silent_since.push((w, t));
                }
                open.insert(w, (s.start, s.end, silent));
                continue;
            }
            let live: Vec<Worker> = open.iter().filter(|(_, v)| !v.2).map(|(k, _)| *k).collect();
            if live.is_empty() {
                continue;
            }
            let w = live[rng.next(live.len() as u64) as usize];
            let (pos, end, _) = open[&w];
            match rng.next(40) {
                0 => {
                    p.ended(w, Err(()), false, t);
                    open.remove(&w);
                }
                _ => {
                    let n = (1 + rng.next(min_part * 2)).min(end - pos);
                    for b in pos..pos + n {
                        disk[b as usize] = true;
                    }
                    let new_end = p.wrote(w, n, t);
                    assert!(new_end <= end, "ends only shrink");
                    if pos + n >= new_end {
                        p.ended(w, Ok(()), false, t);
                        open.remove(&w);
                    } else {
                        open.insert(w, (pos + n, new_end, false));
                    }
                }
            }
            if p.is_complete() {
                assert!(
                    disk.iter().all(|b| *b),
                    "complete only when every byte is on disk"
                );
            }
            assert!(p.received() <= total);
        }
        assert!(p.is_complete(), "seed {seed} did not finish");
        assert!(disk.iter().all(|b| *b));
        assert_eq!(p.done_spans(), vec![sp(0, total)]);
    }

    #[test]
    fn random_schedules_write_every_byte() {
        for seed in 0..60 {
            simulate(seed, 20_000 + seed * 997, 400, (seed % 3) as usize, false);
        }
    }

    #[test]
    fn one_connection_server_finishes() {
        for seed in 0..10 {
            simulate(seed, 30_000, 500, 0, true);
        }
    }
}
