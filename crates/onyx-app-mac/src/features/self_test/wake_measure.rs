//! Wake measurement (only with `ONYX_WAKE_MEASURE=1`): wakes real sites many times and prints, per
//! wake, the phases, the main-thread hitches and whether the page jumped. Not a pass/fail check.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use onyx_core::model::SidebarSection;
use uuid::Uuid;

use super::steps::{b, ctl, eval, got, open};
use super::*;

const SITES: &[&str] = &[
    "https://en.wikipedia.org/wiki/Apple",
    "https://github.com/rust-lang/rust",
    "https://www.theverge.com/",
    "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
    "https://x.com/explore",
    "https://news.ycombinator.com/",
];
const WAKES: u32 = 4;

thread_local! {
    static DONE: Cell<bool> = const { Cell::new(false) };
    static OTHER: Cell<Option<Uuid>> = const { Cell::new(None) };
    static HITCH: RefCell<Vec<(f64, f64)>> = const { RefCell::new(Vec::new()) };
    static MONITOR: Cell<bool> = const { Cell::new(false) };
    static T0: Cell<Option<Instant>> = const { Cell::new(None) };
    static SELECT_MS: Cell<f64> = const { Cell::new(0.0) };
    static REVEAL: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn on() -> bool {
    std::env::var("ONYX_WAKE_MEASURE").is_ok()
}

fn monitor(last: Instant) {
    if !MONITOR.get() {
        return;
    }
    let now = Instant::now();
    let gap = now.duration_since(last).as_secs_f64() * 1000.0;
    if gap > 16.0 && let Some(t0) = T0.get() {
        HITCH.with(|h| h.borrow_mut().push((now.duration_since(t0).as_secs_f64() * 1000.0, gap)));
    }
    crate::later(1, move || monitor(now));
}

fn site(i: usize) {
    let limit = std::env::var("ONYX_WAKE_SITES").ok().and_then(|v| v.parse().ok()).unwrap_or(SITES.len());
    if i >= limit.min(SITES.len()) {
        return cache_probe(0);
    }
    if i == 0 {
        // A spare web view is always waiting: what it costs.
        crate::later(3000, || {
            let b = super::steps::b();
            let mb: Vec<String> = b
                .spare_process_ids()
                .into_iter()
                .filter_map(onyx_engine_webkit::memory::footprint)
                .map(|f| format!("{:.1}", f as f64 / 1048576.0))
                .collect();
            eprintln!("WM spare web views: {} footprint MB [{}]", mb.len(), mb.join(", "));
        });
    }
    let url = url::Url::parse(SITES[i]).expect("url");
    let _ = ctl().borrow_mut().new_tab(url, "wm", SidebarSection::Tabs);
    let tab = ctl().borrow().selected().expect("tab");
    crate::later(8000, move || {
        eval("wm pre", "scrollTo(0,1200);dispatchEvent(new Event('wheel'));scrollY+'|'+document.documentElement.scrollHeight");
        crate::later(1000, move || wake(i, tab, 0));
    });
}

fn wake(i: usize, tab: Uuid, n: u32) {
    if n >= WAKES {
        let _ = ctl().borrow_mut().close(tab);
        return crate::later(500, move || site(i + 1));
    }
    eval("wm pre", "scrollY+'|'+document.documentElement.scrollHeight");
    crate::later(300, move || {
        let pre = got("wm pre");
        let _ = ctl().borrow_mut().select(OTHER.get().expect("other"));
        crate::later(2000, move || {
            b().sleep(vec![tab]);
            crate::later(800, move || {
                HITCH.with(|h| h.borrow_mut().clear());
                REVEAL.set(None);
                crate::features::page_area::REVEAL_PROBE.with(|p| {
                    *p.borrow_mut() = Some(Box::new(|_| REVEAL.set(Some(Instant::now()))))
                });
                let t0 = Instant::now();
                T0.set(Some(t0));
                MONITOR.set(true);
                crate::later(1, move || monitor(t0));
                let _ = ctl().borrow_mut().select(tab);
                SELECT_MS.set(t0.elapsed().as_secs_f64() * 1000.0);
                poll(i, n, pre, t0);
            });
        });
    });
}

fn poll(i: usize, n: u32, pre: String, t0: Instant) {
    let covering = b().covering.get().is_some();
    let waited = t0.elapsed();
    if (covering && waited < Duration::from_secs(10)) || waited < Duration::from_millis(100) {
        return crate::later(10, move || poll(i, n, pre, t0));
    }
    crate::later(300, move || {
        MONITOR.set(false);
        eval("wm post", "scrollY+'|'+document.documentElement.scrollHeight");
        crate::later(1500, move || {
            let post1 = got("wm post");
            eval("wm post", "scrollY+'|'+document.documentElement.scrollHeight");
            crate::later(300, move || report(i, n, &pre, &post1, &got("wm post"), t0));
        });
    });
}

fn report(i: usize, n: u32, pre: &str, post1: &str, post2: &str, t0: Instant) {
    let ms = |t: Instant| t.saturating_duration_since(t0).as_secs_f64() * 1000.0;
    let mut phases = String::new();
    for (label, t) in crate::features::page_area::WAKE_TRACE.with(|t| t.borrow().clone()) {
        phases.push_str(&format!(" [{:.0} {label}]", ms(t)));
    }
    let hitches = HITCH.with(|h| h.borrow().clone());
    let total: f64 = hitches.iter().map(|h| h.1).sum();
    let worst = hitches.iter().map(|h| h.1).fold(0.0, f64::max);
    let list: Vec<String> = hitches.iter().take(12).map(|(at, g)| format!("{at:.0}+{g:.0}")).collect();
    let reveal = REVEAL.get().map(|t| format!("{:.0}", ms(t))).unwrap_or("never".into());
    eprintln!(
        "WM {} wake{n}: select() call returned after {:.0} ms; input blocked until {reveal} ms; scroll|height before {pre}, after {post1}, +1.5s {post2}; hitches {} (>16 ms), worst {worst:.0} ms, sum {total:.0} ms at [{}]; phases:{phases}",
        SITES[i],
        SELECT_MS.get(),
        hitches.len(),
        list.join(" ")
    );
    wake_next(i, n);
}

fn wake_next(i: usize, n: u32) {
    let tab = ctl().borrow().selected().expect("tab");
    crate::later(300, move || wake(i, tab, n + 1));
}

pub fn steps() -> Vec<Step> {
    vec![
        step("wake measure", "start", 200, || {
            if !on() {
                DONE.set(true);
                return skip("ONYX_WAKE_MEASURE not set");
            }
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            OTHER.set(Some(open("/p?t=Other", "Other")));
            crate::later(1500, || site(0));
            pass("started")
        }),
        step("wake measure", "finished", 3000, || expect(DONE.get(), "done", "running"))
            .retry(200),
    ]
}

/// Does a woken tab ask the server for its page again? Three local pages (no cache headers,
/// `no-cache` with an ETag, `max-age=60`) are opened, put to sleep and woken; the server counts
/// the requests for each.
fn cache_probe(k: usize) {
    const PATHS: [&str; 3] = ["/p?t=CacheDefault", "/cache-nc", "/cache-60"];
    let Some(path) = PATHS.get(k) else {
        DONE.set(true);
        return;
    };
    super::clear_hits();
    let tab = {
        let _ = ctl().borrow_mut().new_tab(super::url(path), "cp", SidebarSection::Tabs);
        ctl().borrow().selected().expect("tab")
    };
    crate::later(2500, move || {
        let first = super::hits_for(path).len();
        let _ = ctl().borrow_mut().select(OTHER.get().expect("other"));
        crate::later(1500, move || {
            b().sleep(vec![tab]);
            crate::later(800, move || {
                let _ = ctl().borrow_mut().select(tab);
                crate::later(3500, move || {
                    let after = super::hits_for(path).len();
                    eprintln!("WM cache {path}: server requests before sleep {first}, after wake {after}");
                    let _ = ctl().borrow_mut().close(tab);
                    crate::later(300, move || cache_probe(k + 1));
                });
            });
        });
    });
}
