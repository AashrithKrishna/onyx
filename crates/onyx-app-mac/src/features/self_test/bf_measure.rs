//! Back-forward cache measurement (only with `ONYX_BF_MEASURE=1`): browses a chain of real pages
//! in one tab, prints the web content memory after each step, then (with `ONYX_BF_FLUSH=1`)
//! posts WebKit's low-memory note and prints memory and the time Back takes. Not a pass/fail check.

use std::cell::Cell;
use std::time::{Duration, Instant};

use onyx_core::model::SidebarSection;
use onyx_engine::PageView;

use super::steps::{b, ctl};
use super::*;

unsafe extern "C" {
    fn notify_post(name: *const std::ffi::c_char) -> u32;
    fn responsibility_get_pid_responsible_for_pid(pid: libc::pid_t) -> libc::pid_t;
}

const CHAINS: &[&[&str]] = &[
    &[
        "https://www.youtube.com/",
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        "https://www.youtube.com/watch?v=9bZkp7q19f0",
    ],
    &[
        "https://news.ycombinator.com/",
        "https://en.wikipedia.org/wiki/Apple",
        "https://www.theverge.com/",
    ],
    &[
        "https://github.com/rust-lang/rust",
        "https://github.com/rust-lang/cargo",
        "https://en.wikipedia.org/wiki/Rust_(programming_language)",
    ],
];

thread_local! {
    static DONE: Cell<bool> = const { Cell::new(false) };
}

fn flush_on() -> bool {
    std::env::var("ONYX_BF_FLUSH").is_ok()
}

/// (web content processes, total MB, shown page's MB, shown pid) of everything Onyx is responsible for.
fn sample() -> (usize, f64, f64, i32) {
    let me = std::process::id() as i32;
    // SAFETY: a null buffer asks for the count.
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut pids = vec![0i32; n.max(0) as usize + 64];
    // SAFETY: the buffer is writable for the byte size passed.
    let got = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * 4) as i32) };
    pids.truncate(got.max(0) as usize);
    // SAFETY: plain pid in, pid out. A launched app's helpers are charged to whoever launched it.
    let mine_owner = unsafe { responsibility_get_pid_responsible_for_pid(me) };
    let (mut count, mut total) = (0, 0.0);
    for p in pids.into_iter().filter(|p| *p > 0) {
        // SAFETY: plain pid in, pid out.
        let mut name = [0u8; 128];
        // SAFETY: writable buffer of the stated size.
        let len = unsafe { libc::proc_name(p, name.as_mut_ptr().cast(), 128) };
        if !String::from_utf8_lossy(&name[..len.max(0) as usize]).replace(' ', "").contains("WebContent") {
            continue;
        }
        // SAFETY: plain pid in, pid out.
        let owner = unsafe { responsibility_get_pid_responsible_for_pid(p) };
        let parent = {
            // SAFETY: zeroed POD filled by the kernel.
            let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            // SAFETY: buffer of the stated size.
            unsafe { libc::proc_pidinfo(p, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size_of::<libc::proc_bsdinfo>() as i32) };
            info.pbi_ppid as i32
        };
        if owner != mine_owner && parent != me {
            continue;
        }
        if let Some(f) = onyx_engine_webkit::memory::footprint(p) {
            count += 1;
            total += f as f64 / 1_048_576.0;
        }
    }
    let pid = b().shown_page().and_then(|p| p.web_process_id()).unwrap_or(0);
    let mine = onyx_engine_webkit::memory::footprint(pid).map_or(0.0, |f| f as f64 / 1_048_576.0);
    (count, total, mine, pid)
}

fn say(chain: usize, what: &str) {
    let (n, total, mine, pid) = sample();
    let cache = b()
        .shown_page()
        .and_then(|p| onyx_engine_webkit::private::web_process_cache_size(p.web_view()))
        .map_or("?".to_owned(), |c| c.to_string());
    eprintln!("BF chain{chain} {what}: {n} WebContent, total {total:.0} MB, shown pid {pid} {mine:.0} MB, process cache {cache}");
}

fn chain(c: usize) {
    let limit = std::env::var("ONYX_BF_CHAINS").ok().and_then(|v| v.parse().ok()).unwrap_or(CHAINS.len());
    if c >= limit.min(CHAINS.len()) {
        DONE.set(true);
        return;
    }
    let urls = CHAINS[c];
    let url = url::Url::parse(urls[0]).expect("url");
    let _ = ctl().borrow_mut().new_tab(url, "bf", SidebarSection::Tabs);
    crate::later(9000, move || {
        say(c, "page 1");
        go(c, 1);
    });
}

fn go(c: usize, i: usize) {
    let urls = CHAINS[c];
    if i >= urls.len() {
        return after(c);
    }
    if let Some(p) = b().shown_page() {
        p.load(&url::Url::parse(urls[i]).expect("url"));
    }
    crate::later(9000, move || {
        say(c, &format!("page {}", i + 1));
        go(c, i + 1)
    });
}

fn after(c: usize) {
    if flush_on() {
        // SAFETY: a NUL-terminated name; posts the system-wide low-memory note WebKit listens for.
        let ok = unsafe { notify_post(c"org.WebKit.lowMemory".as_ptr()) == 0 };
        crate::later(4000, move || {
            say(c, &format!("after flush (ran {ok})"));
            back(c, CHAINS[c].len() - 2);
        });
    } else {
        back(c, CHAINS[c].len() - 2);
    }
}

fn back(c: usize, want: usize) {
    let Some(p) = b().shown_page() else { return close(c) };
    let t0 = Instant::now();
    p.go_back();
    wait_back(c, want, t0);
}

fn wait_back(c: usize, want: usize, t0: Instant) {
    let Some(p) = b().shown_page() else { return close(c) };
    let url = p.current_url().map(|u| u.to_string()).unwrap_or_default();
    // SAFETY: property getter on the main thread.
    let loading = unsafe { p.web_view().isLoading() };
    if (url != CHAINS[c][want] || loading) && t0.elapsed() < Duration::from_secs(20) {
        return crate::later(25, move || wait_back(c, want, t0));
    }
    eprintln!("BF chain{c} back to page {}: {:.0} ms (loading {loading})", want + 1, t0.elapsed().as_secs_f64() * 1000.0);
    crate::later(3000, move || {
        say(c, &format!("after back to page {}", want + 1));
        if want > 0 {
            back(c, want - 1);
        } else {
            close(c);
        }
    });
}

fn close(c: usize) {
    let id = ctl().borrow().selected();
    if let Some(id) = id {
        let _ = ctl().borrow_mut().close(id);
    }
    crate::later(1500, move || chain(c + 1));
}

pub fn steps() -> Vec<Step> {
    vec![
        step("bf measure", "start", 200, || {
            if std::env::var("ONYX_BF_MEASURE").is_err() {
                DONE.set(true);
                return skip("ONYX_BF_MEASURE not set");
            }
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            say(99, "baseline");
            chain(0);
            pass("started")
        }),
        step("bf measure", "finished", 3000, || expect(DONE.get(), "done", "running")).retry(200),
    ]
}
