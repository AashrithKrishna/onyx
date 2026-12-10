//! Counts the web content processes Onyx keeps alive: 13 tabs over 2 spaces, then every hidden
//! tab put to sleep, then the tabs closed. Measured as the bench does: the processes the app is
//! responsible for, and each one's physical footprint.

use super::steps::{b, ctl, open};
use super::*;


/// The footprints (bytes) of the web content processes of this app's live pages and its spare
/// pages: exactly the processes the app is using, whatever else the Mac is running.
fn mine() -> Vec<u64> {
    let mut pids = Vec::new();
    for w in crate::features::window::windows() {
        let pages = w.pages.borrow();
        for id in pages.ids() {
            pids.extend(pages.get(id).and_then(|p| p.web_process_id()));
        }
        pids.extend(w.spare_process_ids());
    }
    pids.sort_unstable();
    pids.dedup();
    pids.into_iter().filter_map(onyx_engine_webkit::memory::footprint).collect()
}

/// How many released web processes WebKit is holding cached for the shown page's pool.
fn cached() -> Option<usize> {
    let b = b();
    let page = b.shown_page()?;
    onyx_engine_webkit::private::web_process_cache_size(page.web_view())
}

fn helpers() -> Vec<(String, u64)> {
    mine().into_iter().map(|b| ("WebContent".to_owned(), b)).collect()
}

fn mark_before() {}

/// "9 WebContent (410 MB), 1 Networking (30 MB), …" for the helpers now.
fn report() -> (usize, String) {
    let h = helpers();
    let mb = |b: u64| b as f64 / 1_048_576.0;
    let mut kinds: std::collections::BTreeMap<String, (usize, u64)> = Default::default();
    for (name, bytes) in &h {
        let kind = name.rsplit('.').next().unwrap_or(name).to_owned();
        let e = kinds.entry(kind).or_default();
        e.0 += 1;
        e.1 += bytes;
    }
    let web = kinds.iter().find(|(k, _)| k.contains("WebContent")).map_or(0, |(_, v)| v.0);
    let text: Vec<String> = kinds.iter().map(|(k, (n, b))| format!("{n} {k} ({:.0} MB)", mb(*b))).collect();
    (web, text.join(", "))
}

thread_local! {
    static OPENED: std::cell::RefCell<Vec<uuid::Uuid>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn opened(path: String, title: String) {
    let id = open(&path, &title);
    OPENED.with(|o| o.borrow_mut().push(id));
}

#[allow(dead_code)]
fn note(key: &'static str) -> Outcome {
    let (web, text) = report();
    eprintln!("self-test: mem {key}: {text}");
    with(|r| r.strs.insert(key, text.clone()));
    pass(format!("{web} web content processes: {text}"))
}

/// Everything the app costs: its own process and every helper, in MB, and the web content count.
fn total() -> (f64, usize, f64) {
    let me = onyx_engine_webkit::memory::footprint(std::process::id() as i32).unwrap_or(0);
    let h = helpers();
    let web: Vec<&(String, u64)> = h.iter().filter(|(n, _)| n.contains("WebContent")).collect();
    let all: u64 = me + h.iter().map(|(_, b)| b).sum::<u64>();
    let mb = |b: u64| b as f64 / 1_048_576.0;
    (mb(all), web.len(), mb(me))
}

fn totals(key: &'static str) -> Outcome {
    let (all, web, app) = total();
    let (_, text) = report();
    let cache = cached().map_or("?".to_owned(), |n| n.to_string());
    eprintln!("self-test: mem {key}: total {all:.0} MB, app {app:.0} MB, {web} live web content, {cache} cached; {text}");
    pass(format!("total {all:.0} MB, app {app:.0} MB, {web} live web content, {cache} cached; {text}"))
}

const MIX: [&str; 15] = [
    "/text?a", "/text?b", "/text?c", "/text?d", "/text?e", "/imgs?a", "/imgs?b", "/imgs?c", "/heavy?a",
    "/heavy?b", "/heavy?c", "/media", "/p?t=Plain1", "/p?t=Plain2", "/zoom",
];

pub fn steps() -> Vec<Step> {
    let mut v = vec![step("mem", "no sleeping while measuring awake tabs", 1500, || {
        // A huge budget: the coordinator sleeps nothing while measuring.
        crate::features::sleeper::force_budget(1.0e9, 3.0);
        mark_before();
        totals("baseline")
    })];
    for (i, path) in MIX.iter().enumerate() {
        if i == 8 {
            v.push(step("mem", "a second space", 700, || {
                let _ = ctl().borrow_mut().new_space("Second", "", "#336699", false);
                pass("created")
            }));
        }
        v.push(step("mem", "open a tab", 900, move || {
            opened((*path).to_owned(), format!("Tab {i}"));
            pass("opened")
        }));
    }
    v.push(step("mem", "15 awake tabs settle", 9000, || totals("15 awake tabs")));
    v.push(step("mem", "and again", 20000, || totals("15 awake tabs, 30 s later")));
    v.push(step("mem", "every hidden tab put to sleep", 100, || {
        b().sleep_others();
        let awake = b().pages.borrow().ids().len();
        pass(format!("{awake} live pages kept"))
    }));
    v.push(step("mem", "after sleeping, 5 s", 5000, || totals("5 s after sleeping")));
    v.push(step("mem", "after sleeping, 35 s", 30000, || totals("35 s after sleeping")));
    v.push(step("mem", "close the tabs", 100, || {
        let c = ctl();
        let tabs: Vec<_> = OPENED.with(|o| o.borrow().clone());
        for t in tabs {
            let _ = c.borrow_mut().close(t);
        }
        pass("closed")
    }));
    v.push(step("mem", "after closing, 5 s", 5000, || totals("5 s after closing")));
    v.push(step("mem", "after closing, 35 s", 30000, || totals("35 s after closing")));
    v
}
