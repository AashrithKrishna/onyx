//! The private tab-usage trace: on each tab selection and every 30 seconds for awake tabs,
//! `onyx_browser::usage_trace` appends a hashed record to `<data>/usage-trace.jsonl`. It stays
//! on this Mac, never records in private windows and is switched off by `privacy.usage_trace`.

use std::cell::RefCell;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSAccessibility, NSButton, NSView};
use objc2_foundation::NSString;
use onyx_browser::usage_trace::{TabState, UsageTrace};
use onyx_browser::Event;
use onyx_settings::{Info, Key, Registry as Settings, Tab, Widget};

use crate::context::AppContext;
use crate::features::Feature;

pub struct UsageTraceFeature;
pub static FEATURE: UsageTraceFeature = UsageTraceFeature;

const KEY: &str = "privacy.usage_trace";
/// Seconds between footprint samples of awake tabs.
const SAMPLE_SECS: u64 = 30;

static ENABLED: std::sync::OnceLock<Key<bool>> = std::sync::OnceLock::new();

thread_local! {
    static TRACE: RefCell<Option<UsageTrace>> = const { RefCell::new(None) };
    static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) };
    static CONTRIBUTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the switch is on; false when the settings are borrowed right now.
pub fn enabled(cx: &AppContext) -> bool {
    on(cx)
}

fn on(cx: &AppContext) -> bool {
    ENABLED
        .get()
        .is_some_and(|k| cx.settings.try_borrow().is_ok_and(|s| s.get(k)))
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn with_trace(cx: &AppContext, f: impl FnOnce(&mut UsageTrace)) {
    TRACE.with(|t| {
        let mut t = t.borrow_mut();
        f(t.get_or_insert_with(|| UsageTrace::open(&cx.data_dir)));
    });
}

/// Deletes the history (the Delete usage history button).
pub fn delete_history(cx: &AppContext) {
    delete_history_in(&cx.data_dir);
}

/// Deletes the history kept in `dir`, and starts a new salt (also from "Clear history").
pub fn delete_history_in(dir: &std::path::Path) {
    TRACE.with(|t| t.borrow_mut().get_or_insert_with(|| UsageTrace::open(dir)).delete());
    let _ = std::fs::remove_file(dir.join(onyx_browser::habits::FILE));
    crate::features::sleeper::reset_habits();
    crate::features::impatience::delete(dir);
}

/// A split pane or other tab that was shown while asleep: a tab fault with no selection.
pub fn record_fault(cx: &AppContext, tab: uuid::Uuid) {
    if cx.controller.borrow().is_private() || !on(cx) {
        return;
    }
    let space = cx.controller.borrow().tree().space_id_of(tab);
    if let Some(space) = space {
        let t = unix_now();
        with_trace(cx, |tr| tr.record_select(t, tab, space, TabState::Asleep));
    }
}

/// A hint warmed `tab` (never from private windows, only with the switch on).
pub fn record_warm(cx: &AppContext, tab: uuid::Uuid, kind: &str) {
    if cx.controller.try_borrow().map_or(true, |c| c.is_private()) || !on(cx) {
        return;
    }
    let t = unix_now();
    with_trace(cx, |tr| tr.record_warm(t, tab, kind));
}

/// How a warm ended.
pub fn record_outcome(cx: &AppContext, tab: uuid::Uuid, kind: &str, used: bool, head_ms: f64) {
    if cx.controller.try_borrow().map_or(true, |c| c.is_private()) || !on(cx) {
        return;
    }
    let t = unix_now();
    with_trace(cx, |tr| tr.record_outcome(t, tab, kind, used, head_ms));
}

/// The one footprint sampler: every awake tab's web process, in every window. The memory
/// coordinator always gets the numbers; the trace gets them only when the switch is on and
/// the window is not private, in one write. Skips a window whose state is borrowed (a modal
/// or menu is running).
fn sample() {
    crate::features::sleeper::sample_system_memory();
    let t = unix_now();
    for b in crate::features::window::windows() {
        let Ok(pids) = b.pages.try_borrow().map(|p| p.pids()) else { continue };
        let private = b.cx.controller.try_borrow().map_or(true, |c| c.is_private());
        let mut rows: Vec<(uuid::Uuid, f64)> = Vec::new();
        for (tab, pid) in pids {
            if let Some(bytes) = onyx_engine_webkit::memory::footprint(pid) {
                let mb = bytes as f64 / 1_048_576.0;
                crate::features::sleeper::footprint(tab, mb);
                rows.push((tab, mb));
            }
        }
        if !private && on(&b.cx) {
            with_trace(&b.cx, |tr| tr.record_mems(t, &rows));
        }
    }
}

fn arm() {
    let when = DispatchTime::try_from(Duration::from_secs(SAMPLE_SECS)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, || {
        sample();
        arm();
    });
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxUsageTraceTarget"]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(deleteHistory:))]
        fn delete_history_action(&self, _s: Option<&AnyObject>) {
            if let Some(cx) = crate::context::context() {
                delete_history(&cx);
                if let Some(b) = crate::features::window::browser() {
                    b.toast("Usage history deleted.");
                }
            }
        }
    }
);

fn body(cx: &AppContext) -> Retained<NSView> {
    use crate::features::settings_ui::window as sw;
    let mtm: MainThreadMarker = cx.mtm;
    let target: Retained<Target> = {
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![Target::alloc(mtm), init] }
    };
    // SAFETY: `Target` implements `deleteHistory:` and is kept in TARGET for the session.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str("Delete usage history"),
            Some(&*target as &AnyObject),
            Some(sel!(deleteHistory:)),
            mtm,
        )
    };
    button.setAccessibilityLabel(Some(&NSString::from_str("Delete the tab usage history")));
    TARGET.with(|t| *t.borrow_mut() = Some(target));
    let row = sw::simple_row(
        mtm,
        "Delete what was recorded",
        "Kept only on this Mac, as hashed ids with no addresses or titles. Never recorded in private windows.",
        &[&button],
    );
    sw::titled_card(mtm, "Tab usage history", &[row])
}

impl Feature for UsageTraceFeature {
    fn register_settings(&self, r: &mut Settings) {
        let k = r.register(
            KEY,
            true,
            "Learn from how I switch tabs (stays on this Mac)",
            &["usage", "trace", "history", "tabs", "learn", "switch", "predict"],
        );
        r.describe(
            KEY,
            Info {
                tab: Tab::Privacy,
                widget: Widget::Switch,
                help: "Keeps a small local record of when you switch tabs and how much memory they use, so Onyx can learn which tabs to keep ready. It holds no addresses or titles, never leaves this Mac and skips private windows.",
                applied: true,
            },
        );
        let _ = ENABLED.set(k);
    }

    fn install(&self, _cx: &AppContext) {
        if !CONTRIBUTED.with(|c| c.replace(true)) {
            crate::features::settings_ui::contribute(Tab::Privacy, Box::new(body));
            arm();
        }
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        // Switching it off deletes what was recorded.
        if action == "settings.changed:privacy.usage_trace" && !on(cx) {
            delete_history(cx);
        }
        false
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        let Event::SelectionChanged(Some(tab)) = event else { return };
        if cx.controller.borrow().is_private() || !on(cx) {
            return;
        }
        let Some(b) = crate::features::window::windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx)) else { return };
        let space = cx.controller.borrow().tree().space_id_of(*tab);
        let Some(space) = space else { return };
        // The page is still as it was before the switch: live pages are frozen while hidden.
        let state = match b.pages.borrow().get(*tab) {
            None => TabState::Asleep,
            Some(p) if p.media().audio || p.media().capture => TabState::Awake,
            Some(_) => TabState::Frozen,
        };
        let t = unix_now();
        with_trace(cx, |tr| tr.record_select(t, *tab, space, state));
    }
}
