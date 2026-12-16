//! `onyx --self-test <report.json>`: a hidden mode that drives the running app through each
//! feature's real entry points (sidebar commands, controller methods, menu items, settings,
//! page loads against a local server), asserts the resulting state, takes in-process pictures of
//! Onyx's own views, writes a JSON report and quits. No keyboard or mouse event is ever
//! synthesised or posted to the system, so it runs the same with the window off the visible
//! Space and cannot reach any other app. It refuses to run unless `ONYX_DATA_DIR` is set.

mod assistant;
mod d_tools;
mod docs_io;
mod docs_menus;
mod docs_tb;
mod docs_tbar;
mod docs_home;
mod mem;
mod other_macs;
mod docs;
mod docs_ed;
mod pdf;
mod word_open;
mod downloads_ui;
mod hide;
mod dupes_ux;
mod lighter;
mod lights;
mod local_files;
mod hover;
mod intent;
mod read_memory;
mod server;
mod snap;
mod steps;
mod steps2;
mod stream_a;
mod stream_c;
mod modal;
mod profile_ux;
mod popups;
mod pw_keys;
mod pw_page;
mod pw_fill;
mod pw_fix;
mod pw_savefill;
mod pw_sec2;
mod pw_direct;
mod pw_firefox;
mod pw_import;
mod pw_skeleton;
mod page_keys;
mod typing;
mod stream_r1;
mod r2_sidebar;
mod r2_system;
mod stream_e;
mod settings_search;
mod stream_b;
mod memory;
mod picture_first;
mod wake_measure;
mod active_restart;
mod bf_measure;
mod wake;
mod trim;
mod tab_state;
mod coordinator;
mod space_memory;
mod swipe;
mod tab_strip;
mod usage_trace;
mod impatience;
mod typography;
mod theme_editor;
mod themes_store;
mod ui;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use serde::Serialize;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::Feature;

/// True under `--self-test`: animations jump to their end state, because a window that is
/// never on screen gets no display refresh to drive them.
pub fn instant() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|a| a == "--self-test"))
}

pub use hide::install as hide_windows;

use std::sync::atomic::{AtomicU64, Ordering};

/// How many 20 ms looks found the app active, or a key window, during the run.
static SAW_ACTIVE: AtomicU64 = AtomicU64::new(0);
static SAW_KEY: AtomicU64 = AtomicU64::new(0);
static REAL_KEYS: AtomicU64 = AtomicU64::new(0);

/// (looks that found the app active, looks that found a key window, real key events dropped).
pub fn focus_counts() -> (u64, u64, u64) {
    (
        SAW_ACTIVE.load(Ordering::SeqCst),
        SAW_KEY.load(Ordering::SeqCst),
        REAL_KEYS.load(Ordering::SeqCst),
    )
}

/// Looks every 20 ms at whether this hidden instance is the active app or has a key window,
/// and says so (once per change) on stderr. A test instance must never be either.
fn watch_focus() {
    use objc2_app_kit::NSApplication;
    thread_local! { static LAST: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) }; }
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let active = app.isActive();
    let key = app.keyWindow();
    if active {
        SAW_ACTIVE.fetch_add(1, Ordering::SeqCst);
    }
    if key.is_some() {
        SAW_KEY.fetch_add(1, Ordering::SeqCst);
    }
    let now = (active, key.is_some());
    if LAST.get() != now {
        LAST.set(now);
        eprintln!(
            "self-test: FOCUS active={active} key_window={:?} policy={:?}",
            key.map(|w| w.title().to_string()),
            app.activationPolicy()
        );
    }
    let when = DispatchTime::try_from(Duration::from_millis(20)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, watch_focus);
}

pub struct SelfTest;

pub static FEATURE: SelfTest = SelfTest;

/// What a check found.
pub enum Outcome {
    Pass(String),
    Fail(String),
    Skip(String),
}

pub fn pass(s: impl Into<String>) -> Outcome {
    Outcome::Pass(s.into())
}
pub fn fail(s: impl Into<String>) -> Outcome {
    Outcome::Fail(s.into())
}
pub fn skip(s: impl Into<String>) -> Outcome {
    Outcome::Skip(s.into())
}
/// `Pass(ok)` when `cond`, else `Fail(bad)`.
pub fn expect(cond: bool, ok: impl Into<String>, bad: impl Into<String>) -> Outcome {
    if cond { pass(ok) } else { fail(bad) }
}

pub struct Step {
    pub feature: &'static str,
    pub check: &'static str,
    pub wait_ms: u64,
    pub run: Box<dyn Fn() -> Outcome>,
    /// How many more times a failing run waits `wait_ms` and tries again before it counts. For
    /// results that land on another thread, whose time depends on the machine's load.
    pub retries: u32,
}

impl Step {
    /// Lets a failing run try again up to `n` more times, each after `wait_ms`.
    pub fn retry(mut self, n: u32) -> Step {
        self.retries = n;
        self
    }
}

pub fn step(
    feature: &'static str,
    check: &'static str,
    wait_ms: u64,
    run: impl Fn() -> Outcome + 'static,
) -> Step {
    Step {
        feature,
        check,
        wait_ms,
        run: Box::new(run),
        retries: 0,
    }
}

#[derive(Serialize)]
struct Record {
    feature: &'static str,
    check: &'static str,
    result: &'static str,
    detail: String,
    screenshot: Option<String>,
}

pub struct Run {
    pub out: PathBuf,
    pub dir: PathBuf,
    pub port: u16,
    /// A second listener: another origin on the same machine.
    pub port2: u16,
    pub hits: server::Hits,
    queue: VecDeque<Step>,
    results: Vec<Record>,
    /// Ids and values steps hand to later steps.
    pub ids: HashMap<&'static str, Uuid>,
    pub strs: HashMap<&'static str, String>,
    shot: Option<String>,
    pub t0: Option<std::time::Instant>,
}

thread_local! {
    static PANIC: RefCell<String> = const { RefCell::new(String::new()) };
    static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
}

/// Runs `f` on the run state.
pub fn with<R>(f: impl FnOnce(&mut Run) -> R) -> R {
    RUN.with(|r| f(r.borrow_mut().as_mut().expect("self-test run")))
}

pub fn id(name: &'static str) -> Option<Uuid> {
    with(|r| r.ids.get(name).copied())
}
pub fn set_id(name: &'static str, v: Uuid) {
    with(|r| r.ids.insert(name, v));
}
pub fn url(path: &str) -> url::Url {
    let port = with(|r| r.port);
    url::Url::parse(&format!("http://127.0.0.1:{port}{path}")).expect("local url")
}
pub fn hits_for(prefix: &str) -> Vec<server::Hit> {
    let hits = with(|r| r.hits.clone());
    let all = hits.lock().unwrap().clone();
    all.into_iter()
        .filter(|h| h.path.starts_with(prefix))
        .collect()
}
pub fn clear_hits() {
    let hits = with(|r| r.hits.clone());
    hits.lock().unwrap().clear();
}

/// A picture of one view (an alert's content, built but never shown) named `name`.
pub fn shot_view(name: &str, v: &objc2_app_kit::NSView) {
    let dir = with(|r| r.dir.clone());
    // No window gives the view a colour scheme, so draw it as the light appearance.
    let aqua = objc2_app_kit::NSAppearance::appearanceNamed(unsafe { objc2_app_kit::NSAppearanceNameAqua });
    objc2_app_kit::NSAppearanceCustomization::setAppearance(v, aqua.as_deref());
    snap::view(v, &dir.join(format!("{name}.png")));
}

/// Takes pictures of the front window (and its shown page) named `name`; the next result
/// records the path.
pub fn shot(name: &str) {
    let Some(cx) = crate::context::context() else {
        return;
    };
    let dir = with(|r| r.dir.clone());
    let png = dir.join(format!("{name}.png"));
    if let Some(b) = crate::features::window::browser() {
        let view = b.window.contentView();
        if let Some(v) = view {
            snap::view(&v, &png);
        }
        if let Some(p) = b.shown_page() {
            snap::page(&p, dir.join(format!("{name}-page.jpg")));
        }
        // Any other web view in the window (the welcome tour's page).
        if let Some(v) = b.window.contentView() {
            let mut n = 0;
            fn walk(
                v: &objc2_app_kit::NSView,
                dir: &std::path::Path,
                name: &str,
                n: &mut u32,
                shown: Option<*const objc2_web_kit::WKWebView>,
            ) {
                if let Some(w) = v.downcast_ref::<objc2_web_kit::WKWebView>()
                    && shown != Some(w as *const _)
                {
                    *n += 1;
                    snap::webview(w, dir.join(format!("{name}-web{n}.png")));
                }
                for sub in v.subviews().iter() {
                    walk(&sub, dir, name, n, shown);
                }
            }
            let shown = b.shown_page().map(|p| p.web_view() as *const _);
            walk(&v, &dir, name, &mut n, shown);
        }
    } else {
        snap::view(&cx.content, &png);
    }
    // Every other window of this process (panels, popovers, Settings), by number.
    for w in ui::windows() {
        let main = crate::features::window::windows()
            .iter()
            .any(|b| std::ptr::eq(&*b.window, &*w));
        if main || !w.isVisible() {
            continue;
        }
        if let Some(v) = w.contentView() {
            snap::view(&v, &dir.join(format!("{name}-w{}.png", w.windowNumber())));
        }
    }
    with(|r| r.shot = Some(png.to_string_lossy().into_owned()));
}

fn next() {
    let Some(wait) = with(|r| r.queue.front().map(|s| s.wait_ms)) else {
        finish();
        return;
    };
    let when = DispatchTime::try_from(Duration::from_millis(wait)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, || {
        ui::mute_all_web_views();
        let Some(mut step) = with(|r| r.queue.pop_front()) else {
            return;
        };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (step.run)()))
            .unwrap_or_else(|_| {
                fail(format!(
                    "the check panicked: {}",
                    PANIC.with(|p| p.borrow().clone())
                ))
            });
        // A failure with tries left goes back to the front of the queue, to run again later.
        if matches!(outcome, Outcome::Fail(_)) && step.retries > 0 {
            step.retries -= 1;
            with(|r| r.queue.push_front(step));
            next();
            return;
        }
        let (result, detail) = match outcome {
            Outcome::Pass(d) => ("pass", d),
            Outcome::Fail(d) => ("fail", d),
            Outcome::Skip(d) => ("skip", d),
        };
        eprintln!(
            "self-test: {} / {}: {result} {detail}",
            step.feature, step.check
        );
        with(|r| {
            let screenshot = r.shot.take();
            r.results.push(Record {
                feature: step.feature,
                check: step.check,
                result,
                detail,
                screenshot,
            });
        });
        next();
    });
}

fn finish() {
    if let Some(secs) = std::env::var("ONYX_SELFTEST_HOLD_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        std::thread::sleep(Duration::from_secs(secs));
    }
    let (out, json) = with(|r| {
        (
            r.out.clone(),
            serde_json::to_string_pretty(&r.results).unwrap_or_default(),
        )
    });
    if let Err(e) = std::fs::write(&out, json) {
        eprintln!("onyx: couldn't write the self-test report: {e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn start(out: PathBuf) {
    std::panic::set_hook(Box::new(|info| {
        let text = info.to_string();
        eprintln!("self-test panic: {text}");
        PANIC.with(|p| *p.borrow_mut() = text.chars().take(300).collect());
    }));
    // The import checks read a fixture home (never the user's browsers' data).
    let home = out
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("fixture-home");
    let chrome = home.join("Library/Application Support/Google/Chrome/Default");
    let _ = std::fs::create_dir_all(&chrome);
    let _ = std::fs::write(
        chrome.join("Bookmarks"),
        r#"{"roots":{"bookmark_bar":{"type":"folder","name":"Bookmarks bar","children":[{"type":"url","name":"Example","url":"https://example.com/"},{"type":"folder","name":"Reading","children":[{"type":"url","name":"Wiki","url":"https://en.wikipedia.org/wiki/Rust"}]}]},"other":{"type":"folder","name":"Other bookmarks","children":[]},"synced":{"type":"folder","name":"Mobile bookmarks","children":[]}}}"#,
    );
    // A second profile, so the import sheet offers a choice (Work is the one last used).
    let work = home.join("Library/Application Support/Google/Chrome/Profile 1");
    let _ = std::fs::create_dir_all(&work);
    let _ = std::fs::write(work.join("Preferences"), "{}");
    let _ = std::fs::write(
        home.join("Library/Application Support/Google/Chrome/Local State"),
        r#"{"profile":{"last_used":"Profile 1","info_cache":{"Default":{"name":"Personal"},"Profile 1":{"name":"Work"}}}}"#,
    );
    let _ = std::fs::write(chrome.join("Login Data"), "SECRET-PASSWORD-DB");
    let _ = std::fs::write(chrome.join("Cookies"), "SECRET-COOKIE-DB");
    // SAFETY: set once at the start, before any other thread reads the environment.
    unsafe { std::env::set_var("ONYX_IMPORT_HOME", &home) };
    let Some((port, port2, hits)) = server::start() else {
        eprintln!("onyx: self-test couldn't start its web server");
        std::process::exit(1);
    };
    let dir = out
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut all = steps::all();
    // `ONYX_SELFTEST_ONLY=themes,spaces` runs just those features (to chase one failure).
    if let Ok(only) = std::env::var("ONYX_SELFTEST_ONLY") {
        let keep: Vec<&str> = only.split(',').collect();
        all.retain(|s| keep.contains(&s.feature));
    }
    // `ONYX_SELFTEST_UPTO=stream-a` runs everything up to that feature's last step (to chase a
    // failure that only shows after earlier sections).
    if let Ok(upto) = std::env::var("ONYX_SELFTEST_UPTO")
        && let Some(end) = all.iter().rposition(|s| s.feature == upto)
    {
        all.truncate(end + 1);
    }
    let queue: VecDeque<Step> = all.into();
    RUN.with(|r| {
        *r.borrow_mut() = Some(Run {
            out,
            dir,
            port,
            port2,
            hits,
            queue,
            results: Vec::new(),
            ids: HashMap::new(),
            strs: HashMap::new(),
            shot: None,
            t0: None,
        });
    });
    next();
}

impl Feature for SelfTest {
    /// The run's own checks never post key events, so any real one is somebody else's typing
    /// that reached this hidden app. It must not land in a field under test: log it and drop it.
    fn on_event(&self, _cx: &AppContext, event: &objc2_app_kit::NSEvent) -> bool {
        use objc2_app_kit::NSEventType;
        if !instant() || !matches!(event.r#type(), NSEventType::KeyDown | NSEventType::KeyUp) {
            return false;
        }
        // A synthesised event (the checks' own, via `on_event`) has timestamp 0.
        if event.timestamp() > 0.0 {
            REAL_KEYS.fetch_add(1, Ordering::SeqCst);
            eprintln!(
                "self-test: dropped a real key event {:?} (code {})",
                event.characters().map(|c| c.to_string()),
                event.keyCode()
            );
            return true;
        }
        false
    }

    fn configure_page(
        &self,
        _b: &crate::features::window::Browser,
        _tab: Uuid,
        config: &objc2_web_kit::WKWebViewConfiguration,
    ) {
        if instant() {
            // Nothing may start sound without a click; the test has no click to give.
            // SAFETY: a configuration setter, before the web view exists.
            unsafe {
                config.setMediaTypesRequiringUserActionForPlayback(
                    objc2_web_kit::WKAudiovisualMediaTypes::All,
                )
            };
        }
    }

    fn page_created(&self, _cx: &AppContext, _tab: Uuid, page: &onyx_engine_webkit::WebKitPage) {
        if instant() {
            onyx_engine_webkit::private::set_audio_muted(page.web_view(), true);
        }
    }

    fn install(&self, _cx: &AppContext) {
        // Every window runs `install`; only the first starts the run.
        static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let args: Vec<String> = std::env::args().collect();
        let Some(i) = args.iter().position(|a| a == "--self-test") else {
            return;
        };
        if !crate::data_dir_overridden() {
            eprintln!("--self-test needs ONYX_DATA_DIR set");
            std::process::exit(2);
        }
        let Some(out) = args.get(i + 1).map(PathBuf::from) else {
            eprintln!("usage: onyx --self-test <report.json>");
            std::process::exit(2);
        };
        if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        watch_focus();
        let when = DispatchTime::try_from(Duration::from_secs(2)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || start(out));
    }
}
