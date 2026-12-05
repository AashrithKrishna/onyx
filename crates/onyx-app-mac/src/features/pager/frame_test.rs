//! `onyx --frame-test <out.json> [--swipes N]`: a hidden mode for `cargo xtask frames`.
//!
//! Makes three spaces, waits 2 s, then plays N trackpad swipes straight into the pager (no
//! system event is ever posted, so no other app can receive them), records every display-link
//! frame and what happened mid-swipe, writes the log and quits. It refuses to run unless
//! `ONYX_DATA_DIR` points away from the user's data. It is silent (web views muted, no beep),
//! never activates the app, and keeps its window at x = -30000 behind everything; 1.5 s in it
//! asks the window server (`CGWindowListCopyWindowInfo`) and stops if any window shows.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSEvent, NSEventPhase, NSScreen, NSScrollView};
use objc2_foundation::NSProcessInfo;
use onyx_core::pager::{Phase, ScrollInput};
use serde::Serialize;

use crate::context::AppContext;

/// A real 1 by 1 PNG, for the spaces' background image.
const ONE_PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0,
    0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c,
    0x63, 0x64, 0x60, 0xf8, 0x5f, 0x0f, 0, 2, 0x87, 1, 0x80, 0xeb, 0x47, 0xba, 0x92, 0, 0, 0, 0, 0x49,
    0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

const STEP_MS: u64 = 8;
const CHANGED: usize = 20;
const MOMENTUM: usize = 10;
/// Enough per event (20 events) to carry past half a page, so swipes change space.
const DX: f64 = 24.0;

define_class!(
    /// A scroll view that counts the `Ended` phases it is given, standing in the sidebar's own
    /// for the check that a swipe the pager takes over closes the scroll sequence it had begun.
    // SAFETY: NSScrollView may be subclassed; the class has no ivars or Drop.
    #[unsafe(super(NSScrollView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxProbeScrollView"]
    struct ProbeScroll;

    impl ProbeScroll {
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            if event.phase() == NSEventPhase::Ended {
                HANDOFF_ENDED.with(|c| c.set(c.get() + 1));
            }
        }
    }
);

thread_local! {
    static PROBE: RefCell<Option<Retained<ProbeScroll>>> = const { RefCell::new(None) };
    static HANDOFF_ENDED: Cell<u32> = const { Cell::new(0) };
    static HANDOFFS: Cell<u32> = const { Cell::new(0) };
}

/// The frame test's stand-in scroll view, which gets the synthetic `Ended` in place of the
/// sidebar's own while the test runs.
pub(super) fn probe_scroll() -> Option<Retained<NSScrollView>> {
    PROBE.with(|p| p.borrow().as_ref().map(|p| Retained::into_super(p.clone())))
}

/// The pager took over a swipe whose first events had gone to the page under it.
pub(super) fn on_handoff() {
    if state().is_some() {
        HANDOFFS.with(|c| c.set(c.get() + 1));
    }
}

#[derive(Serialize)]
struct CacheMiss {
    had_image_at_once: bool,
    has_image_after_worker: bool,
    main_decodes: usize,
    worker_decodes: usize,
}

#[derive(Default, Serialize)]
struct Counters {
    layouts_during_motion: u32,
    webviews_created_during_motion: u32,
    webviews_attached_during_motion: u32,
    decodes_during_motion: u32,
    /// Swipes that showed a neighbour space with nothing to draw for its page area or its
    /// sidebar (no saved picture and no stand-in).
    blank_neighbours: u32,
}

#[derive(Serialize)]
struct Frame {
    t: f64,
    phase: &'static str,
}

#[derive(Serialize)]
struct Regrab {
    presented: f64,
    first_tracked: f64,
    delta: f64,
}

/// The moment a swipe's strip landed: was the new space's theme already fully in place?
#[derive(Serialize)]
struct Landing {
    /// Seconds from the lift to the landing.
    settle_s: f64,
    /// The window's own backdrop holds the new space's theme and has drawn it.
    backdrop_ready: bool,
    /// The strip landed on another space (so its theme must be fully in).
    switched: bool,
    /// The landing space's theme has a background image, and the stand-in that faded in had it
    /// (otherwise the image pops in at landing).
    background_expected: bool,
    background_in_standin: bool,
    /// The cross-fading stand-in theme's opacity on screen at that moment (1 when it is the
    /// new theme in full).
    standin_alpha: f64,
}

#[derive(Default, Serialize)]
struct Log {
    max_fps: u32,
    low_power: bool,
    started: f64,
    frames: Vec<Frame>,
    counters: Counters,
    offsets: Vec<f64>,
    regrabs: Vec<Regrab>,
    landings: Vec<Landing>,
    /// Windows of this process the window server lists on screen (must be 0).
    visible_windows: u32,
    /// After the first window closed, the pager belongs to the window that remains (must be true).
    pager_in_remaining_window: bool,
    /// Swipes the pager took over after the page had seen their first events, and how many
    /// `Ended` phases the (stand-in) scroll view was then given: they must match.
    handoffs: u32,
    handoff_ended: u32,
    /// The background-cache miss check: the next space's stand-in had no image right after the
    /// cache was emptied, got it once the worker landed, and the main thread decoded nothing.
    cache_miss: Option<CacheMiss>,
    /// Pages made from scratch once the swipes had begun (each a 5 ms or longer stall), and the
    /// shortest time any had after a scroll event (a quick second swipe must never meet one:
    /// at least 300 ms).
    pages_made_after_swipes: u32,
    nearest_page_to_an_event_ms: Option<f64>,
    /// What each spare web view's process costs (`phys_footprint`, MB), measured at 1.9 s.
    spare_footprints_mb: Vec<f64>,
    /// The worst time of each piece of a switch's work, by name (ms).
    pieces: std::collections::BTreeMap<String, f64>,
    /// Main-thread time each switch made at lift took to build (sidebar, page, theme), ms.
    switch_work_ms: Vec<f64>,
}

/// What the motion started with: page count and shown tab, to see what changed mid-motion.
struct Baseline {
    pages: usize,
    shown: Option<uuid::Uuid>,
}

#[derive(Default)]
struct State {
    out: PathBuf,
    log: RefCell<Log>,
    baseline: RefCell<Option<Baseline>>,
    /// A re-grab's presented offset, waiting for its first tracked frame.
    regrab: Cell<Option<f64>>,
    /// The last finger delta, in strip points.
    delta: Cell<f64>,
    /// The swipes have begun (the first event was played).
    swiping: Cell<bool>,
    /// When the settle that is running began (display-link media time).
    lifted: Cell<f64>,
}

thread_local! {
    static STATE: RefCell<Option<std::rc::Rc<State>>> = const { RefCell::new(None) };
    static ENDED: Cell<bool> = const { Cell::new(false) };
}

fn state() -> Option<std::rc::Rc<State>> {
    STATE.with(|s| s.borrow().clone())
}

pub(super) fn active() -> bool {
    state().is_some()
}

// MARK: - What the pager reports

pub(super) fn on_regrab(presented: f64) {
    if let Some(s) = state() {
        s.regrab.set(Some(presented));
    }
}

pub(super) fn on_finger(dx: f64) {
    if let Some(s) = state() {
        s.delta.set(dx * onyx_core::pager::FINGER_SCALE);
    }
}

pub(super) fn on_track(shown: f64) {
    if let Some(s) = state() {
        s.log.borrow_mut().offsets.push(shown);
        if let Some(presented) = s.regrab.take() {
            s.log.borrow_mut().regrabs.push(Regrab {
                presented,
                first_tracked: shown,
                delta: s.delta.get(),
            });
        }
    }
}

/// A settle began (the fingers lifted).
pub(super) fn on_lift() {
    if let Some(s) = state() {
        s.lifted.set(objc2_quartz_core::CACurrentMediaTime());
    }
}

/// The strip landed, just before the live sidebar comes back.
pub(super) fn on_landing(cx: &AppContext) {
    let (Some(s), Some(b)) = (state(), crate::features::window::normal()) else {
        return;
    };
    let expected = {
        let c = cx.controller.borrow();
        c.tree()
            .space(c.current_space())
            .map(onyx_browser::tint::space_theme)
    };
    let backdrop_ready = b.backdrop.theme() == expected && !b.backdrop.needsDisplay();
    s.log.borrow_mut().landings.push(Landing {
        settle_s: objc2_quartz_core::CACurrentMediaTime() - s.lifted.get(),
        backdrop_ready,
        switched: super::fades::is_landing_elsewhere(),
        background_expected: cx
            .controller
            .borrow()
            .tree()
            .space(cx.controller.borrow().current_space())
            .is_some_and(|s| s.theme.as_ref().is_some_and(|t| t.overrides.background.is_some())),
        background_in_standin: super::fades::landing_standin_has_background().unwrap_or(false),
        standin_alpha: super::fades::standin_alpha(),
    });
}

/// A page was made `since` ms after the pager's last scroll event, taking `ms`.
pub(super) fn on_page_made(since: f64, ms: f64) {
    if let Some(s) = state()
        && s.swiping.get()
        && ms > 5.0
    {
        let mut log = s.log.borrow_mut();
        log.pages_made_after_swipes += 1;
        log.nearest_page_to_an_event_ms = Some(log.nearest_page_to_an_event_ms.map_or(since, |n| n.min(since)));
    }
}

/// One piece of a switch's work took `ms`.
pub(super) fn on_piece(name: &str, ms: f64) {
    if let Some(s) = state() {
        let mut log = s.log.borrow_mut();
        let worst = log.pieces.entry(name.to_owned()).or_insert(0.0);
        *worst = worst.max(ms);
    }
}

/// The window spent `ms` of main-thread time building a switch made at lift.
pub(super) fn on_switch_work(ms: f64) {
    if let Some(s) = state() {
        s.log.borrow_mut().switch_work_ms.push(ms);
    }
}

/// A neighbour was shown with no picture and no stand-in.
pub(super) fn on_blank() {
    if let Some(s) = state() {
        s.log.borrow_mut().counters.blank_neighbours += 1;
    }
}

pub(super) fn on_decode() {
    if let Some(s) = state()
        && super::is_moving()
    {
        s.log.borrow_mut().counters.decodes_during_motion += 1;
    }
}

// MARK: - The display link

/// Ticks at `period` seconds from `started`, skipping the ticks a stall swallowed, until the
/// run ends.
fn schedule_tick(started: f64, period: f64) {
    let now = objc2_quartz_core::CACurrentMediaTime();
    let next = ((now - started) / period).floor() + 1.0;
    let delay = (started + next * period - now).max(0.0);
    let when = DispatchTime::try_from(Duration::from_secs_f64(delay)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || {
        if state().is_none() || ENDED.with(Cell::get) {
            return;
        }
        tick(objc2_quartz_core::CACurrentMediaTime());
        schedule_tick(started, period);
    });
}

/// One frame: its time, what the pager is doing, and what changed while it moved.
fn tick(t: f64) {
    let (Some(s), Some(p), Some(b)) = (state(), super::pager(), crate::features::window::normal())
    else {
        return;
    };
    let phase = if p.gesture.borrow().is_dragging() {
        "track"
    } else if p.is_settling() {
        "settle"
    } else {
        "idle"
    };
    let mut log = s.log.borrow_mut();
    log.frames.push(Frame { t, phase });
    let pages = b.pages.borrow().ids().len();
    let shown = b.shown();
    if !p.is_moving() {
        *s.baseline.borrow_mut() = Some(Baseline { pages, shown });
        return;
    }
    // A space switched at lift reloads the live sidebar under the strip while it settles.
    if p.live_needs_layout() && !p.is_committing() {
        log.counters.layouts_during_motion += 1;
    }
    if let Some(base) = &mut *s.baseline.borrow_mut() {
        // The space switches at lift, so its page is made and attached during the settle
        // spring (which runs on the render server); only the fingers-down phase must be free
        // of it.
        let tracking = phase == "track" && !p.is_committing();
        if pages > base.pages {
            log.counters.webviews_created_during_motion += u32::from(tracking);
            base.pages = pages;
        }
        if shown != base.shown {
            log.counters.webviews_attached_during_motion += u32::from(tracking);
            base.shown = shown;
        }
    }
}

// MARK: - The run

/// `--frame-test <out> [--swipes N]` from the command line, if given.
fn args() -> Option<(PathBuf, usize)> {
    let args: Vec<String> = std::env::args().collect();
    let i = args.iter().position(|a| a == "--frame-test")?;
    let out = PathBuf::from(args.get(i + 1)?);
    let swipes = args
        .iter()
        .position(|a| a == "--swipes")
        .and_then(|j| args.get(j + 1)?.parse().ok())
        .unwrap_or(20);
    Some((out, swipes))
}

/// How many of this process's windows the window server lists on screen *and* placed where a
/// display shows them (none may be: the test must never show anything). Asked of CoreGraphics,
/// not of AppKit.
fn windows_on_screen(mtm: objc2::MainThreadMarker) -> usize {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
    unsafe extern "C" {
        // kCGWindowListOptionOnScreenOnly = 1; kCGNullWindowID = 0.
        fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *mut NSArray<AnyObject>;
    }
    // SAFETY: a CoreFoundation "Copy" call returning an owned, toll-free bridged array (or null).
    let list = unsafe { Retained::from_raw(CGWindowListCopyWindowInfo(1, 0)) };
    let Some(list) = list else {
        return 0;
    };
    // Displays in CoreGraphics' space (origin top left of the main display).
    let screens = NSScreen::screens(mtm);
    let top = screens.firstObject().map_or(0.0, |s| s.frame().size.height);
    let displays: Vec<(f64, f64, f64, f64)> = screens
        .iter()
        .map(|s| {
            let f = s.frame();
            (f.origin.x, top - f.origin.y - f.size.height, f.size.width, f.size.height)
        })
        .collect();
    let pid = i64::from(std::process::id());
    let number = |d: &NSDictionary<NSString, AnyObject>, key: &str| -> Option<f64> {
        d.objectForKey(&NSString::from_str(key))?
            .downcast_ref::<NSNumber>()
            .map(|n| n.doubleValue())
    };
    list.iter()
        .filter_map(|w| {
            let d = w.downcast_ref::<NSDictionary>()?;
            // SAFETY: the window server's dictionaries are keyed by strings.
            let d: &NSDictionary<NSString, AnyObject> = unsafe { d.cast_unchecked() };
            (number(d, "kCGWindowOwnerPID")? as i64 == pid).then(|| {
                let b = d.objectForKey(&NSString::from_str("kCGWindowBounds"))?;
                let b = b.downcast_ref::<NSDictionary>()?;
                // SAFETY: as above.
                let b: &NSDictionary<NSString, AnyObject> = unsafe { b.cast_unchecked() };
                Some((number(b, "X")?, number(b, "Y")?, number(b, "Width")?, number(b, "Height")?))
            })
        })
        .flatten()
        .filter(|&(x, y, w, h)| {
            displays
                .iter()
                .any(|&(dx, dy, dw, dh)| x < dx + dw && x + w > dx && y < dy + dh && y + h > dy)
        })
        .count()
}

fn after(ms: u64, f: impl FnOnce() + Send + 'static) {
    let when = DispatchTime::try_from(Duration::from_millis(ms)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, f);
}

pub(super) fn start(cx: &AppContext) {
    // The pager moving to another window (its own closed) installs again; the run has begun.
    if state().is_some() {
        return;
    }
    let Some((out, swipes)) = args() else {
        return;
    };
    if !crate::data_dir_overridden() {
        eprintln!("onyx: --frame-test only runs with ONYX_DATA_DIR set, away from your own data");
        std::process::exit(2);
    }
    let mtm = cx.mtm;
    // Three spaces with a tab each.
    {
        let mut c = cx.controller.borrow_mut();
        while c.tree().ordered_spaces().len() < 3 {
            let n = c.tree().ordered_spaces().len();
            let _ = c.new_space(&format!("Frame test {n}"), "dot", "#4A6FA5", false);
        }
        let spaces: Vec<_> = c.tree().ordered_spaces().iter().map(|s| s.id).collect();
        for (i, id) in spaces.iter().enumerate() {
            let _ = c.switch_space(*id);
            if c.selected().is_none() {
                let url = url::Url::parse(&format!("https://example.test/{i}")).expect("valid URL");
                let _ = c.new_tab(url, "", onyx_core::model::SidebarSection::Tabs);
            }
        }
        // The second and third spaces have a background image in their theme (the stand-ins of
        // the swipes between them must carry it).
        if let Ok(name) = crate::features::themes::background::store(&cx.data_dir, ONE_PIXEL_PNG) {
            for id in &spaces[1..] {
                let mut theme = c
                    .tree()
                    .space(*id)
                    .map(onyx_browser::tint::space_theme)
                    .unwrap_or_default();
                theme.overrides.background = Some(onyx_core::theme::overrides::Background {
                    image: name.clone(),
                    fit: onyx_core::theme::overrides::Fit::Cover,
                    blur: 0.0,
                    dim: 0.0,
                });
                let _ = c.set_space_theme(*id, Some(theme));
            }
        }
        let _ = c.switch_space(spaces[0]);
    }
    let max_fps = NSScreen::mainScreen(mtm).map_or(60, |s| s.maximumFramesPerSecond() as u32);
    let low_power = NSProcessInfo::processInfo().isLowPowerModeEnabled();
    let s = State {
        out,
        ..Default::default()
    };
    {
        let mut log = s.log.borrow_mut();
        log.max_fps = max_fps;
        log.low_power = low_power;
    }
    STATE.with(|slot| *slot.borrow_mut() = Some(std::rc::Rc::new(s)));

    // The window is off every screen, where no display link fires: frames are ticks of a
    // timer at the display's rate on the main run loop, which a busy main thread delays just
    // as it would delay a frame.
    let started = objc2_quartz_core::CACurrentMediaTime();
    if let Some(st) = state() {
        st.log.borrow_mut().started = started;
    }
    // At least 120 ticks a second: a timer's own jitter then cannot make a frame look 1.5 frames
    // late; only a main thread that is really busy can leave a 25 ms gap.
    schedule_tick(started, 1.0 / f64::from(max_fps.max(120)));

    // Plan the events: (ms from start, phase, momentum, dx).
    let mut plan: Vec<(u64, i64, i64, f64)> = Vec::new();
    let mut t = 2000;
    for i in 0..swipes {
        let dir = if i % 2 == 0 { -DX } else { DX };
        plan.push((t, 1, 0, dir));
        for _ in 0..CHANGED {
            t += STEP_MS;
            plan.push((t, 2, 0, dir));
        }
        t += STEP_MS;
        plan.push((t, 4, 0, 0.0));
        let release = t;
        for m in 0..MOMENTUM {
            t += STEP_MS;
            let phase = match m {
                0 => 1,
                m if m == MOMENTUM - 1 => 3,
                _ => 2,
            };
            plan.push((t, 0, phase, dir * 0.5));
        }
        // Some swipes begin again while the last one's switch is still being built: 100 ms and
        // 30 ms after the release, and straight away (8 ms).
        t = match i % 4 {
            1 => release + 8,
            2 => release + 30,
            3 => release + 100,
            _ => t + 600,
        };
    }
    // The stand-in scroll view the synthetic `Ended` is checked on.
    // SAFETY: NSScrollView's `init`, on the main thread.
    let probe: Retained<ProbeScroll> = unsafe { msg_send![ProbeScroll::alloc(mtm), init] };
    PROBE.with(|p| *p.borrow_mut() = Some(probe));
    // A swipe that opens with a move too small to tell its axis (the page sees it), then turns
    // sideways: the pager takes it over and must close the page's scroll sequence.
    plan.push((t + 700, 1, 0, 0.0));
    plan.push((t + 708, 2, 0, -1.0));
    plan.push((t + 716, 2, 0, -8.0));
    plan.push((t + 724, 4, 0, 0.0));
    t += 1000;
    // Land in a space with no page and no spare, then swipe again 120 ms after the lift into the
    // next such space: nothing may be made while the second swipe is near (at least 300 ms
    // since an event), and its frames stay clean. The first swipe lands on the second space,
    // the next goes on to the third.
    after(t, || {
        let Some(b) = crate::features::window::normal() else {
            return;
        };
        let (first, tabs) = {
            let c = b.controller.borrow();
            let order: Vec<_> = c.tree().ordered_spaces().iter().map(|s| s.id).collect();
            let selected = &c.device().windows[0].selected_item_by_space;
            (
                order.first().copied(),
                order.iter().skip(1).take(2).filter_map(|s| selected.get(s).copied()).collect::<Vec<_>>(),
            )
        };
        if let Some(first) = first {
            let _ = b.controller.borrow_mut().switch_space(first);
        }
        for tab in tabs {
            let page = b.pages.borrow_mut().discard(tab);
            if let Some(page) = page {
                page.ns_view().removeFromSuperview();
            }
        }
        b.spares.borrow_mut().clear();
    });
    let first = t + 300;
    for (began, ended) in [(first, first + 8 * 21), (first + 8 * 21 + 120, first + 8 * 21 + 120 + 8 * 21)] {
        plan.push((began, 1, 0, -DX));
        for k in 1..=20 {
            plan.push((began + 8 * k, 2, 0, -DX));
        }
        plan.push((ended, 4, 0, 0.0));
    }
    t = first + 8 * 21 * 2 + 120 + 1500;
    // The background cache is emptied and the stand-ins asked again (`cached_or_warm` misses,
    // a worker decodes): the next space's stand-in must get its image when the worker lands,
    // and the main thread must decode nothing.
    after(1100, || {
        use crate::features::themes::background::{DECODES, MAIN_DECODES, clear_cache};
        use std::sync::atomic::Ordering;
        let Some(cx) = crate::context::context() else {
            return;
        };
        let (main0, all0) = (MAIN_DECODES.load(Ordering::Relaxed), DECODES.load(Ordering::Relaxed));
        clear_cache();
        super::fades::repaint_neighbours(&cx);
        let had_image_at_once = super::fades::standin_backgrounds()[1];
        // 700 ms for the worker to land, even on a busy machine, and still before the swipes.
        after(700, move || {
            if let Some(s) = state() {
                s.log.borrow_mut().cache_miss = Some(CacheMiss {
                    had_image_at_once,
                    has_image_after_worker: super::fades::standin_backgrounds()[1],
                    main_decodes: MAIN_DECODES.load(Ordering::Relaxed) - main0,
                    worker_decodes: DECODES.load(Ordering::Relaxed) - all0,
                });
            }
        });
    });
    // What an empty spare web view costs: its web content process's physical footprint.
    after(1900, || {
        let Some(b) = crate::features::window::normal() else {
            return;
        };
        let mb: Vec<f64> = b.spare_process_ids().into_iter().filter_map(footprint_mb).collect();
        if let Some(s) = state() {
            s.log.borrow_mut().spare_footprints_mb = mb;
        }
    });
    // A second window opens and the first closes before the swipes: the pager must move to the
    // second (`on_window_event`), and the swipes below then run in it. (A hidden window never
    // becomes key, which is what makes the second one the app's context; the test says so.)
    after(900, || {
        let Some(first) = crate::features::window::normal() else {
            return;
        };
        let first_id = first.id;
        let Some(second) = crate::features::shell::open_window(crate::features::window::SyncKind::Synced, None)
        else {
            return;
        };
        let second_id = second.id;
        after(300, move || {
            if let Some(b) = crate::features::window::find(second_id) {
                crate::context::set_context(b.cx.clone());
            }
            if let Some(b) = crate::features::window::find(first_id) {
                b.window.close();
            }
        });
    });
    // Before the first swipe: nothing of ours may be on screen. If something is, stop at once.
    after(1500, || {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return;
        };
        let n = windows_on_screen(mtm);
        if let Some(s) = state() {
            s.log.borrow_mut().visible_windows = n as u32;
        }
        if n > 0 {
            eprintln!("onyx: --frame-test has {n} window(s) on screen; stopping");
            std::process::exit(3);
        }
    });
    for (ms, phase, momentum, dx) in plan {
        after(ms, move || post(phase, momentum, dx));
    }
    after(t + 1000, finish);
}

/// Plays one trackpad scroll event into the pager. It goes straight to the gesture (the same
/// code `on_event` runs once an event is the pager's), so the window it would land on never
/// needs to be on screen.
fn post(phase: i64, momentum: i64, dx: f64) {
    let (Some(cx), Some(p)) = (crate::context::context(), super::pager()) else {
        return;
    };
    if let Some(s) = state() {
        s.swiping.set(true);
    }
    // CoreGraphics' scroll phases: 1 began, 2 changed, 4 ended; momentum 1 begin, 2 continue, 3 end.
    let scroll = |p: i64| match p {
        1 => Phase::Began,
        2 => Phase::Changed,
        4 => Phase::Ended,
        8 => Phase::Cancelled,
        _ => Phase::None,
    };
    let momentum = match momentum {
        1 => Phase::Began,
        2 => Phase::Changed,
        3 => Phase::Ended,
        _ => Phase::None,
    };
    let input = ScrollInput {
        phase: scroll(phase),
        momentum,
        dx,
        dy: 0.0,
        precise: true,
        time: NSProcessInfo::processInfo().systemUptime(),
    };
    super::run_gesture(&cx, &p, input);
}


fn finish() {
    let Some(s) = state() else { return };
    ENDED.with(|e| e.set(true));
    {
        let mut log = s.log.borrow_mut();
        log.pager_in_remaining_window = crate::features::window::normal()
            .is_some_and(|b| super::owned_by(&b.cx));
        log.handoffs = HANDOFFS.with(Cell::get);
        log.handoff_ended = HANDOFF_ENDED.with(Cell::get);
    }
    let json = serde_json::to_string_pretty(&*s.log.borrow()).unwrap_or_default();
    if let Err(e) = std::fs::write(&s.out, json) {
        eprintln!("onyx: couldn't write the frame log: {e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// `phys_footprint` of process `pid` in MB (what Activity Monitor calls its memory).
fn footprint_mb(pid: i32) -> Option<f64> {
    // `proc_pid_rusage` with RUSAGE_INFO_V2; the footprint is the 8th u64 after the 16-byte UUID.
    let mut buffer = [0u64; 64];
    // SAFETY: the buffer is larger than a `rusage_info_v2`; the call fills it or fails.
    let status = unsafe { libc::proc_pid_rusage(pid, 2, buffer.as_mut_ptr().cast()) };
    (status == 0).then(|| buffer[2 + 7] as f64 / 1_048_576.0)
}
