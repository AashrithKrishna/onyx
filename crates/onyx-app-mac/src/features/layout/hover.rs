//! `layout.expand_tabs` = "hover": in the collapsed-sidebar layout the sidebar slides back in
//! while the pointer rests at its window edge, and hides again once the pointer leaves it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::AnyThread;
use objc2_app_kit::{NSEvent, NSEventType, NSTrackingArea, NSTrackingAreaOptions};
use objc2_foundation::NSRect;
use onyx_core::layout::{Edge, LayoutMode};

use crate::context::AppContext;
use crate::features::window::{ChromeMode, Browser, find, for_context, set_chrome};

/// How close to the window's edge the pointer must be to wake the sidebar, in points.
const EDGE: f64 = 6.0;
/// How long the pointer may be away before the sidebar hides again.
const AWAY_MS: u64 = 450;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Nothing,
    Show,
    Keep,
    Hide,
}

/// What a pointer at window x `x` (of a window `width` wide) means for a sidebar `side_w` wide
/// on `edge`, given whether hover has it open now.
pub(crate) fn decide(open: bool, edge: Edge, x: f64, width: f64, side_w: f64) -> Decision {
    let near = match edge {
        Edge::Left => x <= EDGE,
        Edge::Right => x >= width - EDGE,
    };
    if !open {
        return if near { Decision::Show } else { Decision::Nothing };
    }
    let inside = match edge {
        Edge::Left => x <= side_w,
        Edge::Right => x >= width - side_w,
    };
    if inside || near { Decision::Keep } else { Decision::Hide }
}

thread_local! {
    /// Windows whose sidebar hover has open, and the newest hide timer of each.
    static OPEN: RefCell<HashMap<u64, bool>> = RefCell::default();
    static TIMER: Cell<u64> = const { Cell::new(0) };
}

fn enabled(b: &Browser) -> bool {
    let s = b.cx.settings.borrow();
    s.value_json("layout.expand_tabs").and_then(|v| v.as_str().map(str::to_owned)).as_deref() == Some("hover")
        && super::super::layout::mode_of(&s) == LayoutMode::CollapsedSidebar
        && !crate::features::split_view::compact::is_on(&b.cx)
}

pub(crate) fn is_open(window: u64) -> bool {
    OPEN.with(|o| o.borrow().get(&window).copied().unwrap_or(false))
}

fn animate() -> bool {
    !crate::features::self_test::instant()
        && !objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Feeds the machine a pointer at window coordinate `x`. (The tracking area's events come
/// here; so does the self-test, without any system event.)
pub(crate) fn pointer(window: u64, x: f64) {
    let Some(b) = find(window) else { return };
    let open = is_open(window);
    if !enabled(&b) {
        if open {
            close(&b);
        }
        return;
    }
    let width = b.window.frame().size.width;
    let edge = b.sidebar_edge();
    match decide(open, edge, x, width, b.sidebar_width().max(1.0)) {
        Decision::Show => {
            OPEN.with(|o| o.borrow_mut().insert(window, true));
            TIMER.set(TIMER.get() + 1);
            set_chrome(&b.cx, ChromeMode::Overlay, animate());
        }
        Decision::Keep => TIMER.set(TIMER.get() + 1),
        Decision::Hide => arm(window),
        Decision::Nothing => {}
    }
}

fn close(b: &Browser) {
    OPEN.with(|o| o.borrow_mut().insert(b.id, false));
    set_chrome(&b.cx, ChromeMode::Hidden, animate());
}

fn arm(window: u64) {
    let generation = TIMER.get() + 1;
    TIMER.set(generation);
    let when = DispatchTime::try_from(Duration::from_millis(AWAY_MS)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || {
        if TIMER.get() != generation || !is_open(window) {
            return;
        }
        let Some(b) = find(window) else { return };
        // The address field being edited keeps the sidebar out.
        if b.field.currentEditor().is_some() {
            return;
        }
        let x = b.window.mouseLocationOutsideOfEventStream().x;
        let width = b.window.frame().size.width;
        if decide(true, b.sidebar_edge(), x, width, b.sidebar_width().max(1.0)) == Decision::Hide {
            close(&b);
        }
    });
}

/// A tracking area on the window so pointer moves reach `on_event`.
pub(crate) fn install(cx: &AppContext) {
    let (Some(_), Some(view)) = (for_context(cx), cx.window.contentView()) else { return };
    // SAFETY: the content view owns the area and handles its events through NSResponder.
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveInKeyWindow
                | NSTrackingAreaOptions::InVisibleRect,
            Some(&view),
            None,
        )
    };
    view.addTrackingArea(&area);
}

/// Pointer moves in a window (never swallowed).
pub(crate) fn on_event(cx: &AppContext, event: &NSEvent) -> bool {
    if !matches!(
        event.r#type(),
        NSEventType::MouseMoved | NSEventType::MouseEntered | NSEventType::MouseExited
    ) {
        return false;
    }
    if let Some(b) = for_context(cx)
        && event.windowNumber() == b.window.windowNumber()
    {
        pointer(b.id, event.locationInWindow().x);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_at_the_edge_wakes_the_sidebar_then_leaving_hides_it() {
        assert_eq!(decide(false, Edge::Left, 3.0, 1000.0, 260.0), Decision::Show);
        assert_eq!(decide(false, Edge::Left, 400.0, 1000.0, 260.0), Decision::Nothing);
        assert_eq!(decide(true, Edge::Left, 200.0, 1000.0, 260.0), Decision::Keep);
        assert_eq!(decide(true, Edge::Left, 500.0, 1000.0, 260.0), Decision::Hide);
        assert_eq!(decide(false, Edge::Right, 997.0, 1000.0, 260.0), Decision::Show);
        assert_eq!(decide(true, Edge::Right, 800.0, 1000.0, 260.0), Decision::Keep);
        assert_eq!(decide(true, Edge::Right, 300.0, 1000.0, 260.0), Decision::Hide);
    }
}
