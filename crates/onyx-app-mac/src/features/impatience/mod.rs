//! Impatience counters: signs that waking a tab made the owner wait (clicks while it comes back,
//! a manual reload soon after, leaving it within two seconds, how long wakes take). The policy
//! is `onyx_browser::impatience`; this module feeds it. Counters are aggregates kept in
//! `impatience.json` on this Mac, recorded only while `privacy.usage_trace` is on and never in
//! private windows; "Delete usage history" clears them. Settings › Privacy shows them read-only.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2_app_kit::{NSAccessibility, NSEvent, NSEventType, NSView};
use objc2_foundation::NSString;
use onyx_browser::Event;
use onyx_browser::impatience::{Counters, FILE, Impatience};
use onyx_engine::PageEvent;
use onyx_settings::Tab;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::Feature;
use crate::features::sleeper::now;
use crate::features::window::Browser;

pub struct ImpatienceFeature;
pub static FEATURE: ImpatienceFeature = ImpatienceFeature;

#[derive(Default)]
struct State {
    imp: Option<Impatience<Uuid>>,
    /// The tab selected before the current one (any window).
    current: Option<Uuid>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static CONTRIBUTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn recording(cx: &AppContext) -> bool {
    cx.controller.try_borrow().is_ok_and(|c| !c.is_private())
        && crate::features::usage_trace::enabled(cx)
}

/// Runs `f` on the counters (loaded from disk on first use); saves them when it returns true.
fn with(cx: &AppContext, f: impl FnOnce(&mut Impatience<Uuid>, &mut Option<Uuid>) -> bool) {
    STATE.with(|s| {
        let Ok(mut s) = s.try_borrow_mut() else { return };
        let s = &mut *s;
        let imp = s.imp.get_or_insert_with(|| {
            let bytes = std::fs::read(cx.data_dir.join(FILE)).unwrap_or_default();
            Impatience::new(Counters::from_bytes(&bytes))
        });
        if f(imp, &mut s.current) {
            let _ = onyx_store::atomic::write(&cx.data_dir.join(FILE), &imp.counters.to_bytes());
        }
    });
}

/// The counters so far (loaded if need be).
pub fn counters(cx: &AppContext) -> Counters {
    let mut out = Counters::default();
    with(cx, |i, _| {
        out = i.counters.clone();
        false
    });
    out
}

/// Starts from nothing in memory (the self-test; the file is left to `delete`).
pub fn reset_memory() {
    STATE.with(|s| *s.borrow_mut() = State::default());
}

/// "Delete usage history": the counters and their file go too.
pub fn delete(dir: &std::path::Path) {
    reset_memory();
    let _ = std::fs::remove_file(dir.join(FILE));
}

/// The owner reloaded the shown tab `tab` by hand.
pub fn reloaded(cx: &AppContext, tab: Uuid) {
    if !recording(cx) {
        return;
    }
    with(cx, |i, _| i.reloaded(now(), tab));
}

fn hosted(cx: &AppContext, tab: Uuid) -> bool {
    crate::features::FEATURES
        .iter()
        .any(|f| f.page_content(cx, tab).is_some())
}

fn value(title: &str, text: String, mtm: objc2::MainThreadMarker) -> Retained<NSView> {
    use crate::features::settings_ui::window as sw;
    let l = sw::label(mtm, &text, onyx_core::fonts::Text::Body);
    l.setAccessibilityLabel(Some(&NSString::from_str(&format!("{title}, {text}"))));
    Retained::into_super(Retained::into_super(l))
}

fn body(cx: &AppContext) -> Retained<NSView> {
    use crate::features::settings_ui::window as sw;
    let mtm = cx.mtm;
    let c = counters(cx);
    let ms = |q: f64| {
        if c.wake_ms.is_empty() {
            "none yet".to_string()
        } else {
            format!("{:.0} ms", c.wake_quantile(q))
        }
    };
    let rows = [
        ("Tabs woken", "Times you opened a tab that was asleep.", c.wakes.to_string()),
        ("Typical wake time", "From opening the tab until its page showed.", ms(0.5)),
        ("Slowest wakes", "Nine in ten wakes were faster than this.", ms(0.9)),
        ("Clicks while waking", "Clicks on the page before it came back.", c.clicks_during_wake.to_string()),
        ("Reloads after a wake", "Manual reloads within 10 seconds of a wake.", c.reloads_after_wake.to_string()),
        ("Left within 2 seconds", "Tabs you left before they came back.", c.quick_leaves.to_string()),
    ]
    .into_iter()
    .map(|(t, n, v)| {
        let v = value(t, v, mtm);
        sw::simple_row(mtm, t, n, &[&v])
    })
    .collect::<Vec<_>>();
    let mut rows = rows;
    if !crate::features::usage_trace::enabled(cx) {
        rows.insert(
            0,
            sw::simple_row(
                mtm,
                "Recording is off",
                "Turn on \u{201c}Learn from how I switch tabs\u{201d} above to count wakes. Nothing new is recorded now.",
                &[],
            ),
        );
    }
    sw::titled_card(mtm, "Waking tabs", &rows)
}

impl Feature for ImpatienceFeature {
    fn install(&self, _cx: &AppContext) {
        if !CONTRIBUTED.with(|c| c.replace(true)) {
            crate::features::settings_ui::contribute(Tab::Privacy, Box::new(body));
        }
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        let Event::SelectionChanged(Some(tab)) = event else { return };
        let tab = *tab;
        if !recording(cx) {
            with(cx, |_, cur| {
                *cur = None;
                false
            });
            return;
        }
        let Some(b) = crate::features::window::windows()
            .into_iter()
            .find(|b| std::ptr::eq(&*b.cx, cx))
        else {
            return;
        };
        // The page is still as it was before the switch: no page means the tab was asleep.
        let asleep = b.pages.try_borrow().is_ok_and(|p| p.get(tab).is_none()) && !hosted(cx, tab);
        let t = now();
        with(cx, |i, cur| {
            let prev = cur.replace(tab);
            let mut changed = false;
            if let Some(p) = prev.filter(|p| *p != tab) {
                changed |= i.left(t, p);
            }
            // The first selection of a session is the restored tab, not a wait the owner chose.
            if asleep && prev.is_some() && prev != Some(tab) {
                i.wake_started(t, tab);
                changed = true;
            }
            changed
        });
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        if !matches!(event, PageEvent::FirstPaint | PageEvent::LoadFinished) {
            return;
        }
        if !recording(cx) {
            return;
        }
        let t = now();
        with(cx, |i, _| i.wake_finished(t, tab).is_some());
    }

    fn on_event(&self, cx: &AppContext, event: &NSEvent) -> bool {
        if event.r#type() != NSEventType::LeftMouseDown {
            return false;
        }
        let Some(w) = event.window(cx.mtm) else { return false };
        let Some(b) = crate::features::window::windows()
            .into_iter()
            .find(|b| std::ptr::eq(&*b.window, &*w))
        else {
            return false;
        };
        if !recording(&b.cx) || !in_page_area(&b, event) {
            return false;
        }
        let t = now();
        with(&b.cx, |i, _| i.click(t));
        false
    }
}

/// Whether the click landed in the page area (where the picture of a waking tab sits).
fn in_page_area(b: &Browser, event: &NSEvent) -> bool {
    let p = b.cover.convertPoint_fromView(event.locationInWindow(), None);
    let s = b.cover.bounds().size;
    p.x >= 0.0 && p.y >= 0.0 && p.x <= s.width && p.y <= s.height
}
