//! Compact mode: the sidebar hides and slides back when the pointer reaches the window's edge,
//! or goes just past it (a global pointer monitor while it does), then hides once the pointer
//! has left for the keep time. Onyx has no separate toolbar (the sidebar holds navigation and
//! the address field), so only the sidebar hides.

mod tracker;

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_app_kit::{
    NSEvent, NSEventMask, NSEventType, NSTrackingArea, NSTrackingAreaOptions, NSWorkspace,
};
use objc2_foundation::NSRect;
use onyx_browser::Event;
use onyx_browser::compact::{
    CompactKeys, Edge, Geometry, Holds, Input, Output, Reveal, RevealConfig,
};
use onyx_core::shortcuts::Action;
use onyx_core::split::Rect;
use onyx_settings::Registry as Settings;

use crate::context::AppContext;
use crate::features::MenuItem;
use crate::features::window::{Browser, ChromeMode, find, for_context, persists, set_chrome};
use tracker::{Change, Coalescer, MonitorPlan};

/// Ignore the sidebar's own state this long after we move it (its animation).
const SETTLE_MS: f64 = 400.0;

struct State {
    reveal: Reveal,
    holds: Holds,
    plan: MonitorPlan,
    monitor: Option<Retained<AnyObject>>,
    coalesce: Coalescer,
    tracking: Option<Retained<NSTrackingArea>>,
    timer: u64,
    moved_at: f64,
}

thread_local! {
    static KEYS: OnceCell<CompactKeys> = const { OnceCell::new() };
    static STATES: RefCell<HashMap<u64, State>> = RefCell::default();
    static CLOCK: Instant = Instant::now();
}

fn now_ms() -> f64 {
    CLOCK.with(|c| c.elapsed().as_secs_f64() * 1000.0)
}

pub(crate) fn register_settings(settings: &mut Settings) {
    let keys = onyx_browser::compact::register(settings);
    KEYS.with(|k| {
        let _ = k.set(keys);
    });
}

fn get<T: serde::Serialize + serde::de::DeserializeOwned + Clone>(
    cx: &AppContext,
    f: impl Fn(&CompactKeys) -> &onyx_settings::Key<T>,
) -> Option<T> {
    KEYS.with(|k| k.get().map(|k| cx.settings.borrow().get(f(k))))
}

pub fn is_on(cx: &AppContext) -> bool {
    for_context(cx).is_some_and(|b| STATES.with(|s| s.borrow().contains_key(&b.id)))
}

fn animate(cx: &AppContext) -> bool {
    get(cx, |k| &k.animate).unwrap_or(true)
        && !crate::features::self_test::instant()
        && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

pub(crate) fn install(cx: &AppContext) {
    if get(cx, |k| &k.enabled) == Some(true) {
        turn_on(cx);
    }
}

pub(crate) fn menu_items() -> Vec<MenuItem> {
    let (key, modifiers) = super::menu_key(Action::ToggleCompact);
    vec![MenuItem {
        menu: "View",
        title: "Compact mode".to_string(),
        key,
        modifiers,
        action: "compact.toggle",
    }]
}

pub(crate) fn on_action(cx: &AppContext, action: &str) -> bool {
    if !matches!(action, "compact.toggle" | "toggle-compact-mode") {
        return false;
    }
    if is_on(cx) {
        turn_off(cx);
    } else {
        turn_on(cx);
    }
    true
}

/// Writes `compact.enabled` (a normal window's choice is the next launch's).
fn remember(cx: &AppContext, on: bool) {
    let Some(b) = for_context(cx).filter(|b| persists(b.kind)) else {
        return;
    };
    KEYS.with(|k| {
        if let Some(k) = k.get() {
            cx.settings.borrow_mut().set(&k.enabled, on);
        }
    });
    let path = onyx_store::settings_file(&b.cx.data_dir);
    let mut saved: serde_json::Map<String, serde_json::Value> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if let serde_json::Value::Object(now) = cx.settings.borrow().to_json() {
        saved.extend(now);
    }
    let bytes = serde_json::to_vec_pretty(&saved).unwrap_or_default();
    if let Err(e) = onyx_store::atomic::write(&path, &bytes) {
        eprintln!("onyx: couldn't save settings: {e}");
    }
}

fn turn_on(cx: &AppContext) {
    let (Some(b), Some(cfg)) = (
        for_context(cx),
        KEYS.with(|k| {
            k.get()
                .map(|k| RevealConfig::sidebar(k, &cx.settings.borrow()))
        }),
    ) else {
        return;
    };
    let Some(view) = cx.window.contentView() else {
        return;
    };
    // In-window pointer moves, only while compact mode is on; they reach `on_event`.
    // SAFETY: the content view owns the area and handles its events through NSResponder.
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect,
            Some(&view),
            None,
        )
    };
    view.addTrackingArea(&area);
    set_chrome(cx, ChromeMode::Hidden, animate(cx));
    STATES.with(|s| {
        s.borrow_mut().insert(
            b.id,
            State {
                reveal: Reveal::new(edge_of(&b), cfg),
                holds: Holds::default(),
                plan: MonitorPlan::default(),
                monitor: None,
                coalesce: Coalescer::default(),
                tracking: Some(area),
                timer: 0,
                moved_at: now_ms(),
            },
        )
    });
    remember(cx, true);
}

fn edge_of(b: &Browser) -> Edge {
    match b.sidebar_edge() {
        onyx_core::layout::Edge::Left => Edge::Left,
        onyx_core::layout::Edge::Right => Edge::Right,
    }
}

/// The sidebar changed sides: the reveal machine now watches the other window edge.
pub(crate) fn edge_changed(cx: &AppContext) {
    let Some(b) = for_context(cx) else { return };
    let Some(cfg) = KEYS.with(|k| k.get().map(|k| RevealConfig::sidebar(k, &cx.settings.borrow())))
    else {
        return;
    };
    STATES.with(|s| {
        if let Some(st) = s.borrow_mut().get_mut(&b.id) {
            let edge = edge_of(&b);
            if st.reveal.edge() != edge {
                st.reveal = Reveal::new(edge, cfg);
            }
        }
    });
}

fn turn_off(cx: &AppContext) {
    let Some(b) = for_context(cx) else {
        return;
    };
    if let Some(mut st) = STATES.with(|s| s.borrow_mut().remove(&b.id)) {
        if let (Some(area), Some(view)) = (st.tracking.take(), cx.window.contentView()) {
            view.removeTrackingArea(&area);
        }
        remove_monitor(&mut st);
    }
    set_chrome(cx, ChromeMode::Docked, animate(cx));
    remember(cx, false);
}

fn remove_monitor(st: &mut State) {
    if let Some(m) = st.monitor.take() {
        // SAFETY: `m` is the object `addGlobalMonitor…` returned, removed once.
        unsafe { NSEvent::removeMonitor(&m) };
    }
}

fn to_rect(r: NSRect) -> Rect {
    Rect::new(r.origin.x, r.origin.y, r.size.width, r.size.height)
}

fn geometry(b: &Browser, shown: bool) -> Geometry {
    let window = b.window.frame();
    let screen = b.window.screen().map_or(window, |s| s.frame());
    let revealed = shown.then(|| {
        let v = b.sidebar.view();
        b.window
            .convertRectToScreen(v.convertRect_toView(v.bounds(), None))
    });
    Geometry {
        window: to_rect(window),
        screen: to_rect(screen),
        revealed: revealed.map(to_rect),
    }
}

/// Feeds the window's reveal machine and acts on its answer.
fn feed(window: u64, input: Input) {
    let Some(b) = find(window) else {
        return;
    };
    let t = now_ms();
    let out = STATES.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.get_mut(&window)?;
        // Holds: the address field being edited, and the sidebar shown by Show/hide sidebar.
        let collapsed = b.side.isCollapsed();
        let settled = t - st.moved_at > SETTLE_MS;
        let holds = Holds {
            editing: b.field.currentEditor().is_some(),
            pinned: if settled {
                !collapsed && (st.holds.pinned || !st.reveal.is_shown())
            } else {
                st.holds.pinned
            },
            ..st.holds
        };
        let geo = geometry(&b, st.reveal.is_shown());
        let mut out = Output::Nothing;
        if holds != st.holds {
            st.holds = holds;
            out = st.reveal.handle(&Input::Holds(holds), &geo);
        }
        if out == Output::Nothing {
            out = st.reveal.handle(&input, &geo);
        }
        if let Some(change) = st.plan.feed(true, out) {
            match change {
                Change::Install => st.monitor = global_monitor(window),
                Change::Remove => remove_monitor(st),
            }
        }
        if out != Output::Nothing {
            st.moved_at = t;
        }
        Some((out, st.reveal.deadline(), st.holds.pinned))
    });
    let Some((out, deadline, pinned)) = out else {
        return;
    };
    match out {
        // A pinned sidebar is the user's: it is already docked.
        Output::Show { .. } if !pinned => set_chrome(&b.cx, ChromeMode::Overlay, animate(&b.cx)),
        Output::Hide => set_chrome(&b.cx, ChromeMode::Hidden, animate(&b.cx)),
        _ => {}
    }
    if let Some(at) = deadline {
        arm(window, at);
    }
}

/// One timer at the machine's deadline; a newer one supersedes it.
fn arm(window: u64, at: f64) {
    let Some(generation) = STATES.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.get_mut(&window)?;
        st.timer += 1;
        Some(st.timer)
    }) else {
        return;
    };
    let wait = Duration::from_secs_f64(((at - now_ms()) / 1000.0).max(0.0));
    let when = DispatchTime::try_from(wait).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || {
        let current = STATES.with(|s| s.borrow().get(&window).map(|st| st.timer));
        if current == Some(generation) {
            feed(window, Input::Tick { t: now_ms() });
        }
    });
}

/// Pointer moves outside Onyx, while the pointer is past the window's edge. Needs no
/// Accessibility permission.
fn global_monitor(window: u64) -> Option<Retained<AnyObject>> {
    let block = RcBlock::new(move |_event: NonNull<NSEvent>| {
        let schedule = STATES.with(|s| {
            s.borrow_mut()
                .get_mut(&window)
                .is_some_and(|st| st.coalesce.request())
        });
        if schedule {
            DispatchQueue::main().exec_async(move || {
                STATES.with(|s| {
                    if let Some(st) = s.borrow_mut().get_mut(&window) {
                        st.coalesce.ran();
                    }
                });
                pointer(window);
            });
        }
    });
    NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
        NSEventMask::MouseMoved
            | NSEventMask::LeftMouseDragged
            | NSEventMask::RightMouseDragged
            | NSEventMask::OtherMouseDragged,
        &block,
    )
}

fn pointer(window: u64) {
    let p = NSEvent::mouseLocation();
    feed(
        window,
        Input::Pointer {
            x: p.x,
            y: p.y,
            t: now_ms(),
        },
    );
}

/// Pointer moves inside Onyx (the tracking area makes them). Never swallowed.
pub(crate) fn on_event(cx: &AppContext, event: &NSEvent) -> bool {
    if !matches!(
        event.r#type(),
        NSEventType::MouseMoved
            | NSEventType::MouseExited
            | NSEventType::MouseEntered
            | NSEventType::LeftMouseDragged
    ) {
        return false;
    }
    if let Some(b) = for_context(cx)
        && STATES.with(|s| s.borrow().contains_key(&b.id))
    {
        pointer(b.id);
    }
    false
}

/// Shows the sidebar for the flash time (a space switch), unless a split is on screen.
pub fn flash(cx: &AppContext) {
    if get(cx, |k| &k.flash) != Some(true) || super::split::is_split(cx) {
        return;
    }
    if let Some(b) = for_context(cx) {
        feed(b.id, Input::Flash { t: now_ms() });
    }
}

pub(crate) fn on_controller_event(cx: &AppContext, event: &Event) {
    if matches!(event, Event::SpaceChanged(_)) && is_on(cx) {
        flash(cx);
    }
}
