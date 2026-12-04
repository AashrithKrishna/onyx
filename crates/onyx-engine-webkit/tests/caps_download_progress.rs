//! The download observer on a real web view: started, progress and finished, in order.

mod support;

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use onyx_engine::PageView;
use onyx_engine::caps::DownloadObserver;
use onyx_engine_webkit::{WebKitPage, set_download_observer};
use support::*;
use url::Url;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
enum Ev {
    Started(String, bool),
    Progress(u64),
    Finished(Result<PathBuf, ()>),
}

#[derive(Default)]
struct Recorder(RefCell<Vec<Ev>>, RefCell<Option<Uuid>>);

impl DownloadObserver for Recorder {
    fn started(&self, id: Uuid, _: &Url, name: &str, private: bool) {
        *self.1.borrow_mut() = Some(id);
        self.0.borrow_mut().push(Ev::Started(name.into(), private));
    }
    fn progress(&self, _: Uuid, received: u64, _: Option<u64>) {
        self.0.borrow_mut().push(Ev::Progress(received));
    }
    fn finished(&self, _: Uuid, r: Result<PathBuf, String>) {
        self.0.borrow_mut().push(Ev::Finished(r.map_err(|_| ())));
    }
}

/// Serves `chunks` pieces of `size / chunks` bytes, `gap_ms` apart, promising `promise` bytes.
fn slow_server(size: usize, chunks: usize, gap_ms: u64, promise: usize) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let head = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {promise}\r\n\r\n"
                );
                let _ = s.write_all(head.as_bytes());
                for _ in 0..chunks {
                    let _ = s.write_all(&vec![7u8; size / chunks]);
                    let _ = s.flush();
                    std::thread::sleep(Duration::from_millis(gap_ms));
                }
            });
        }
    });
    port
}

fn run_download(
    port: u16,
    name: &str,
    rec: &Rc<Recorder>,
) -> (std::path::PathBuf, tempfile::TempDir) {
    rec.0.borrow_mut().clear();
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(name);
    let page = WebKitPage::new(main_thread());
    let host = Rc::new(TestHost {
        save_to: Some(target.clone()),
        ..TestHost::default()
    });
    page.set_host(host);
    page.load(&Url::parse(&format!("http://127.0.0.1:{port}/file.bin")).unwrap());
    assert!(pump_until(30, || matches!(
        rec.0.borrow().last(),
        Some(Ev::Finished(_))
    )));
    (target, dir)
}

fn download_observer_gets_started_progress_finished_in_order(rec: &Rc<Recorder>) {
    let size = 1 << 20;
    let port = slow_server(size, 16, 40, size);
    let (target, _dir) = run_download(port, "f.bin", rec);
    let ev = rec.0.borrow().clone();
    assert_eq!(
        ev.first(),
        Some(&Ev::Started("f.bin".into(), false)),
        "{ev:?}"
    );
    assert_eq!(ev.last(), Some(&Ev::Finished(Ok(target.clone()))), "{ev:?}");
    let progress: Vec<u64> = ev
        .iter()
        .filter_map(|e| {
            if let Ev::Progress(n) = e {
                Some(*n)
            } else {
                None
            }
        })
        .collect();
    assert!(!progress.is_empty(), "no progress in {ev:?}");
    assert!(
        progress.windows(2).all(|w| w[0] <= w[1]),
        "progress went backwards: {progress:?}"
    );
    assert_eq!(
        ev.iter().filter(|e| matches!(e, Ev::Started(..))).count(),
        1
    );
    assert_eq!(std::fs::metadata(&target).unwrap().len() as usize, size);
}

fn download_observer_coalesces_progress(rec: &Rc<Recorder>) {
    // 64 chunks over about 0.8 s: at most one call per 100 ms, so well under 64.
    let size = 1 << 20;
    let port = slow_server(size, 64, 12, size);
    let t = std::time::Instant::now();
    let (_target, _dir) = run_download(port, "g.bin", rec);
    let secs = t.elapsed().as_secs_f64();
    let n = rec
        .0
        .borrow()
        .iter()
        .filter(|e| matches!(e, Ev::Progress(_)))
        .count();
    assert!(
        n as f64 <= secs * 10.0 + 2.0,
        "{n} progress calls in {secs} s"
    );
}

fn download_failure_reports_error_string(rec: &Rc<Recorder>) {
    // Promises far more than it sends, then closes.
    let port = slow_server(5, 1, 0, 100_000);
    let (_t, _dir) = run_download(port, "cut.bin", rec);
    assert_eq!(rec.0.borrow().last(), Some(&Ev::Finished(Err(()))));
}

fn cancel_download_ends_with_an_error(rec: &Rc<Recorder>) {
    // A slow, long download, cancelled once it has started.
    let size = 1 << 20;
    let port = slow_server(size, 64, 100, size);
    rec.0.borrow_mut().clear();
    let dir = tempfile::tempdir().unwrap();
    let page = WebKitPage::new(main_thread());
    page.set_host(Rc::new(TestHost {
        save_to: Some(dir.path().join("c.bin")),
        ..TestHost::default()
    }));
    page.load(&Url::parse(&format!("http://127.0.0.1:{port}/file.bin")).unwrap());
    assert!(pump_until(30, || matches!(
        rec.0.borrow().first(),
        Some(Ev::Started(..))
    )));
    onyx_engine_webkit::cancel_download(rec.1.borrow().expect("an id"));
    assert!(pump_until(30, || matches!(
        rec.0.borrow().last(),
        Some(Ev::Finished(_))
    )));
    assert_eq!(rec.0.borrow().last(), Some(&Ev::Finished(Err(()))));
}

fn main() {
    let rec = Rc::new(Recorder::default());
    set_download_observer(rec.clone());
    let mut failed = 0;
    type Case = fn(&Rc<Recorder>);
    let cases: [(&str, Case); 4] = [
        (
            "download_observer_gets_started_progress_finished_in_order",
            download_observer_gets_started_progress_finished_in_order,
        ),
        (
            "download_observer_coalesces_progress",
            download_observer_coalesces_progress,
        ),
        (
            "download_failure_reports_error_string",
            download_failure_reports_error_string,
        ),
        (
            "cancel_download_ends_with_an_error",
            cancel_download_ends_with_an_error,
        ),
    ];
    for (name, f) in cases {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&rec))) {
            Ok(()) => println!("ok: caps_download_progress::{name}"),
            Err(_) => {
                eprintln!("FAILED: caps_download_progress::{name}");
                failed += 1;
            }
        }
    }
    std::process::exit(i32::from(failed != 0));
}
