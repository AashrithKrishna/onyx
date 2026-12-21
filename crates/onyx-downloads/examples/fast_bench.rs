//! `cargo run -p onyx-downloads --example fast_bench --release`
//! Plain single-connection GET (ureq) against `fast::start`, on a local test server.
#[path = "../tests/support/mod.rs"]
mod support;

use std::io::Read;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use onyx_downloads::fast::plan::Tuning;
use onyx_downloads::fast::{Event, Request, probe, start};
use support::{Opts, Server};

const MIB: u64 = 1 << 20;

fn single(srv: &Server) -> f64 {
    let t = Instant::now();
    let mut body = ureq::get(srv.url().as_str())
        .call()
        .expect("GET")
        .into_body();
    let mut r = body.as_reader();
    let mut buf = vec![0u8; 256 << 10];
    let mut n = 0u64;
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(k) => n += k as u64,
            Err(e) => panic!("single read: {e}"),
        }
    }
    assert_eq!(n, srv.size());
    t.elapsed().as_secs_f64()
}

fn fast(srv: &Server) -> f64 {
    let dir = std::env::temp_dir().join(format!("fast-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let t = Instant::now();
    let req = Request {
        url: Some(srv.url()),
        ..Default::default()
    };
    let p = probe(&req).expect("probe");
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    start(
        req,
        p,
        dir.join("out.bin"),
        Tuning::default(),
        vec![],
        move |e| {
            let _ = tx.lock().unwrap().send(e);
        },
    );
    let secs = loop {
        match rx.recv_timeout(Duration::from_secs(120)).expect("timeout") {
            Event::Finished(r) => {
                r.expect("fast failed");
                break t.elapsed().as_secs_f64();
            }
            Event::Progress { .. } | Event::Checkpoint(_) => {}
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    secs
}

fn main() {
    let line = Some(6_750_000);
    let scenarios: [(&str, Opts); 4] = [
        (
            "6.75 MB/s line, no per-conn cap",
            Opts {
                line_bps: line,
                ..Default::default()
            },
        ),
        (
            "line + 1 MB/s per conn",
            Opts {
                line_bps: line,
                per_conn_bps: Some(1_000_000),
                ..Default::default()
            },
        ),
        (
            "line + 0.5 MB/s per conn",
            Opts {
                line_bps: line,
                per_conn_bps: Some(500_000),
                ..Default::default()
            },
        ),
        (
            "line, one-connection server",
            Opts {
                line_bps: line,
                max_conns: Some(1),
                ..Default::default()
            },
        ),
    ];
    println!(
        "{:<34} | {:>8} | {:>8} | {:>7}",
        "scenario", "single", "fast", "speedup"
    );
    for (name, o) in scenarios {
        let srv = Server::start(Opts {
            size: 40 * MIB,
            ..o
        });
        let (s, f) = (single(&srv), fast(&srv));
        println!("{name:<34} | {s:>7.1}s | {f:>7.1}s | {:>6.2}x", s / f);
    }
}
