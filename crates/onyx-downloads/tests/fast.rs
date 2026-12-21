//! Integration tests for `onyx_downloads::fast` against a local test server.
mod support;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use onyx_downloads::fast::plan::Span;
use onyx_downloads::fast::plan::Tuning;
use onyx_downloads::fast::{
    Event, Handle, NotRanged, Probe, Request, ResumeState, part_path, probe, start,
};
use support::{Opts, OverLimit, SEED, Server, file_matches};

const MIB: u64 = 1 << 20;

fn req(url: url::Url) -> Request {
    Request {
        url: Some(url),
        ..Default::default()
    }
}

fn opts(size: u64) -> Opts {
    Opts {
        size,
        ..Default::default()
    }
}

struct Run {
    handle: Handle,
    rx: mpsc::Receiver<Event>,
    dest: PathBuf,
    start: Instant,
}

impl Run {
    fn part(&self) -> PathBuf {
        let mut p = self.dest.clone().into_os_string();
        p.push(".part");
        p.into()
    }

    /// All events up to and including `Finished`; cancels and panics after `limit`.
    fn finish(&self, limit: Duration) -> (Vec<(u64, u64)>, Result<PathBuf, String>) {
        let mut progress = Vec::new();
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Event::Progress { received, total }) => progress.push((received, total)),
                Ok(Event::Checkpoint(_)) => {}
                Ok(Event::Finished(r)) => return (progress, r),
                Err(_) => {
                    self.handle.cancel();
                    panic!("download did not finish within {limit:?}");
                }
            }
        }
    }
}

fn begin(url: url::Url, tuning: Tuning, dir: &Path) -> Result<Run, NotRanged> {
    begin_with(req(url), tuning, dir)
}

fn begin_with(r: Request, tuning: Tuning, dir: &Path) -> Result<Run, NotRanged> {
    let p: Probe = probe(&r)?;
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let dest = dir.join("out.bin");
    let handle = start(r, p, dest.clone(), tuning, vec![], move |e| {
        let _ = tx.lock().unwrap().send(e);
    });
    Ok(Run {
        handle,
        rx,
        dest,
        start: Instant::now(),
    })
}

/// Downloads and checks the result byte for byte; returns (run, progress, seconds).
fn download_ok(srv: &Server, tuning: Tuning, limit: Duration) -> (Vec<(u64, u64)>, f64) {
    download_req_ok(srv, req(srv.url()), tuning, limit)
}

fn download_req_ok(
    srv: &Server,
    r: Request,
    tuning: Tuning,
    limit: Duration,
) -> (Vec<(u64, u64)>, f64) {
    let dir = tempfile::tempdir().unwrap();
    let run = begin_with(r, tuning, dir.path()).expect("probe");
    let (progress, result) = run.finish(limit);
    let took = run.start.elapsed().as_secs_f64();
    let path = result.expect("download failed");
    assert_eq!(path, run.dest);
    assert!(
        file_matches(&path, SEED, srv.size()),
        "file differs from server content"
    );
    assert!(!run.part().exists(), ".part left behind");
    // Progress only goes up and ends at the total.
    assert!(
        progress.windows(2).all(|w| w[0].0 <= w[1].0),
        "progress went backwards: {progress:?}"
    );
    assert!(progress.iter().all(|p| p.1 == srv.size()));
    assert_eq!(
        progress.last().map(|p| p.0),
        Some(srv.size()),
        "progress must end at total"
    );
    (progress, took)
}

fn quick() -> Tuning {
    Tuning {
        stall_after: Duration::from_secs(2),
        ..Default::default()
    }
}

// ---- probe ----

#[test]
fn probe_ranged() {
    let srv = Server::start(opts(8 * MIB));
    let p = probe(&req(srv.url())).unwrap();
    assert_eq!(p.total, 8 * MIB);
    assert_eq!(p.final_url, srv.url());
    assert_eq!(p.validator.as_deref(), Some("\"v0\""));
}

#[test]
fn probe_no_ranges() {
    let srv = Server::start(Opts {
        ranges: false,
        ..opts(8 * MIB)
    });
    assert_eq!(probe(&req(srv.url())), Err(NotRanged::NoRanges));
}

#[test]
fn probe_too_small() {
    let srv = Server::start(opts(MIB));
    assert_eq!(probe(&req(srv.url())), Err(NotRanged::TooSmall));
}

#[test]
fn probe_follows_redirect() {
    let srv = Server::start(Opts {
        redirect: true,
        ..opts(8 * MIB)
    });
    let p = probe(&req(srv.redirect_url())).unwrap();
    assert_eq!(p.final_url, srv.url());
    assert_eq!(p.total, 8 * MIB);
}

#[test]
fn probe_needs_cookie() {
    let srv = Server::start(Opts {
        cookie: Some("sid=abc".into()),
        ..opts(8 * MIB)
    });
    assert!(probe(&req(srv.url())).is_err());
    let with = Request {
        cookies: Some("a=1; sid=abc".into()),
        ..req(srv.url())
    };
    assert_eq!(probe(&with).unwrap().total, 8 * MIB);
}

// ---- downloads ----

#[test]
fn full_download_uses_parallel_connections() {
    let srv = Server::start(opts(64 * MIB));
    download_ok(&srv, quick(), Duration::from_secs(20));
    assert!(
        srv.peak_parallel() >= 4,
        "peak parallel was {}",
        srv.peak_parallel()
    );
}

#[test]
fn download_via_redirect_and_cookie() {
    let srv = Server::start(Opts {
        redirect: true,
        cookie: Some("sid=abc".into()),
        ..opts(16 * MIB)
    });
    let r = Request {
        cookies: Some("sid=abc".into()),
        ..req(srv.redirect_url())
    };
    download_req_ok(&srv, r, quick(), Duration::from_secs(20));
}

#[test]
fn per_connection_cap_is_beaten_by_parallelism() {
    // One connection at 4 MB/s would need 4 s for 16 MiB.
    let srv = Server::start(Opts {
        per_conn_bps: Some(4_000_000),
        ..opts(16 * MIB)
    });
    let (_, took) = download_ok(&srv, quick(), Duration::from_secs(20));
    assert!(
        srv.peak_parallel() >= 4,
        "peak parallel was {}",
        srv.peak_parallel()
    );
    assert!(took < 3.5, "took {took:.2}s, no faster than one connection");
}

#[test]
fn shared_line_cap_still_completes() {
    let srv = Server::start(Opts {
        line_bps: Some(16_000_000),
        per_conn_bps: Some(2_000_000),
        ..opts(16 * MIB)
    });
    let (_, took) = download_ok(&srv, quick(), Duration::from_secs(20));
    assert!(took < 4.0, "took {took:.2}s");
}

#[test]
fn one_connection_server_503() {
    let srv = Server::start(Opts {
        max_conns: Some(1),
        ..opts(16 * MIB)
    });
    download_ok(&srv, quick(), Duration::from_secs(25));
}

#[test]
fn one_connection_server_ignores_range() {
    let srv = Server::start(Opts {
        max_conns: Some(1),
        over_limit: OverLimit::Ignore200,
        ..opts(16 * MIB)
    });
    download_ok(&srv, quick(), Duration::from_secs(25));
}

#[test]
fn limited_connections_503_and_200() {
    for over_limit in [OverLimit::Reject503, OverLimit::Ignore200] {
        let srv = Server::start(Opts {
            max_conns: Some(3),
            over_limit,
            ..opts(24 * MIB)
        });
        download_ok(&srv, quick(), Duration::from_secs(25));
    }
}

#[test]
fn dropped_connections_are_recovered() {
    let srv = Server::start(Opts {
        drop_after: Some((MIB / 2, 4)),
        per_conn_bps: Some(8_000_000),
        ..opts(32 * MIB)
    });
    download_ok(&srv, quick(), Duration::from_secs(25));
}

#[test]
fn stalled_connection_does_not_hang() {
    let srv = Server::start(Opts {
        stalls: 1,
        per_conn_bps: Some(16_000_000),
        ..opts(24 * MIB)
    });
    let tuning = Tuning {
        stall_after: Duration::from_millis(500),
        ..Default::default()
    };
    let (_, took) = download_ok(&srv, tuning, Duration::from_secs(15));
    assert!(took < 10.0, "took {took:.2}s");
}

#[test]
fn changed_file_fails_cleanly() {
    let srv = Server::start(Opts {
        change_at_range_get: Some(3),
        per_conn_bps: Some(8_000_000),
        ..opts(32 * MIB)
    });
    let dir = tempfile::tempdir().unwrap();
    let run = begin(srv.url(), quick(), dir.path()).expect("probe");
    let (_, result) = run.finish(Duration::from_secs(25));
    assert!(result.is_err(), "a changed file must fail, got {result:?}");
    assert!(!run.part().exists(), ".part left behind");
    assert!(
        !run.dest.exists(),
        "dest must not exist after a mixed download"
    );
}

#[test]
fn cancel_removes_part() {
    let srv = Server::start(Opts {
        line_bps: Some(4_000_000),
        ..opts(32 * MIB)
    });
    let dir = tempfile::tempdir().unwrap();
    let run = begin(srv.url(), quick(), dir.path()).expect("probe");
    // Wait for the first progress, then cancel.
    let first = run
        .rx
        .recv_timeout(Duration::from_secs(10))
        .expect("no progress");
    assert!(matches!(first, Event::Progress { .. }), "{first:?}");
    run.handle.cancel();
    let deadline = Instant::now() + Duration::from_secs(5);
    while run.part().exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!run.part().exists(), ".part still there after cancel");
    assert!(!run.dest.exists(), "dest must not exist after cancel");
}

// ---- resume ----

/// Starts (or resumes, with `resume` spans) and collects events.
fn run_with(srv: &Server, dest: &Path, resume: Vec<Span>) -> (Handle, mpsc::Receiver<Event>) {
    let r = req(srv.url());
    let p = probe(&r).expect("probe");
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let h = start(r, p, dest.to_path_buf(), quick(), resume, move |e| {
        let _ = tx.lock().unwrap().send(e);
    });
    (h, rx)
}

fn slow(size: u64) -> Opts {
    Opts {
        size,
        line_bps: Some(8 * MIB),
        ..Default::default()
    }
}

/// Waits for `Finished`, returning the checkpoints seen on the way.
fn drain(rx: &mpsc::Receiver<Event>) -> (Vec<Vec<Span>>, Result<PathBuf, String>) {
    let mut cps = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_secs(30)).expect("timeout") {
            Event::Checkpoint(c) => cps.push(c),
            Event::Finished(r) => return (cps, r),
            Event::Progress { .. } => {}
        }
    }
}

/// Every byte inside `spans` of the .part matches the server content.
fn spans_on_disk(part: &Path, spans: &[Span], seed: u64) -> bool {
    let data = std::fs::read(part).unwrap();
    spans
        .iter()
        .all(|s| (s.start..s.end).all(|i| data[i as usize] == support::byte_at(seed, i)))
}

#[test]
fn suspend_then_resume_fetches_only_the_rest() {
    let size = 48 * MIB;
    let srv = Server::start(slow(size));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    let (h, rx) = run_with(&srv, &dest, vec![]);
    // Let about half arrive (Progress), then stop.
    loop {
        match rx.recv_timeout(Duration::from_secs(30)).expect("timeout") {
            Event::Progress { received, .. } if received >= size / 2 => break,
            Event::Finished(r) => panic!("finished early: {r:?}"),
            _ => {}
        }
    }
    h.suspend();
    let (cps, r) = drain(&rx);
    assert_eq!(r, Err("Interrupted".to_string()));
    assert!(part_path(&dest).exists(), ".part must be kept");
    let last = cps.last().expect("a checkpoint").clone();
    // Checkpoint never claims more than is on disk.
    assert!(spans_on_disk(&part_path(&dest), &last, srv.seed()));
    let done: u64 = last.iter().map(|s| s.end - s.start).sum();
    assert!(done >= size / 4 && done < size, "done {done}");

    let before = srv.served();
    let (_h, rx) = run_with(&srv, &dest, last);
    let (_, r) = drain(&rx);
    assert_eq!(r.unwrap(), dest);
    assert!(file_matches(&dest, srv.seed(), size));
    let second = srv.served() - before;
    assert!(
        second < size - done + 4 * MIB,
        "second run served {second} of {size}, {done} were already done"
    );
    assert!(!part_path(&dest).exists());
}

#[test]
fn resume_with_wrong_size_part_fails_and_keeps_file() {
    let srv = Server::start(opts(6 * MIB));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    std::fs::write(part_path(&dest), b"short").unwrap();
    let spans = vec![Span { start: 0, end: 5 }];
    let (_h, rx) = run_with(&srv, &dest, spans.clone());
    let (_, r) = drain(&rx);
    assert_eq!(
        r,
        Err("The partial file is missing or the wrong size".to_string())
    );
    assert_eq!(std::fs::read(part_path(&dest)).unwrap(), b"short");
    // Missing file: same error.
    std::fs::remove_file(part_path(&dest)).unwrap();
    let (_h, rx) = run_with(&srv, &dest, spans);
    assert!(drain(&rx).1.is_err());
    assert!(!part_path(&dest).exists());
}

#[test]
fn cancel_still_deletes_part_while_resuming_api_exists() {
    let srv = Server::start(slow(32 * MIB));
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    let (h, rx) = run_with(&srv, &dest, vec![]);
    std::thread::sleep(Duration::from_millis(500));
    h.cancel();
    let (_, r) = drain(&rx);
    assert_eq!(r, Err("Cancelled".to_string()));
    assert!(!part_path(&dest).exists());
}

#[test]
fn resume_state_matches_and_round_trips() {
    let u = |s: &str| url::Url::parse(s).unwrap();
    let st = ResumeState {
        url: u("https://a.example/f?token=1"),
        final_url: u("https://cdn.example/x/f"),
        validator: Some("\"v1\"".into()),
        total: 100,
        dest: PathBuf::from("/tmp/f.bin"),
        done: vec![Span { start: 0, end: 10 }],
    };
    let p = |v: Option<&str>, total| Probe {
        final_url: u("https://other.example/f"),
        total,
        validator: v.map(String::from),
    };
    assert!(st.matches(&p(Some("\"v1\""), 100)));
    assert!(!st.matches(&p(Some("\"v2\""), 100)));
    assert!(!st.matches(&p(Some("\"v1\""), 101)));
    assert!(!st.matches(&p(None, 100)));
    let none = ResumeState {
        validator: None,
        ..st.clone()
    };
    assert!(!none.matches(&p(None, 100)));
    assert_eq!(st.part_path(), PathBuf::from("/tmp/f.bin.part"));
    let json = serde_json::to_string(&st).unwrap();
    assert_eq!(serde_json::from_str::<ResumeState>(&json).unwrap(), st);
}
