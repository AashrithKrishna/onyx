//! Integration tests for `onyx_downloads::fast` against a local test server.
mod support;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use onyx_downloads::fast::plan::Tuning;
use onyx_downloads::fast::{Event, Handle, NotRanged, Probe, Request, probe, start};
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
    let handle = start(r, p, dest.clone(), tuning, move |e| {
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
