//! Trackpad swipes on a page. WebKit's own back/forward swipe is switched on in
//! `caps::page_tools`; this file adds the swipe back to the opener tab for a page with no
//! history (WebKit's swipe needs a back item, so it never starts there), and removes WebKit's
//! swipe snapshot when a page that restores its own scroll position would leave it up.
//! Modelled on Nook's `PageSession+SwipeBack+macOS.swift`. The private callbacks that feed it
//! are registered in `private.rs`.

use std::cell::Cell;
use std::ptr::NonNull;

use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_app_kit::{
    NSEvent, NSEventPhase, NSEventSwipeTrackingOptions, NSUserInterfaceLayoutDirection,
};
use objc2_foundation::NSPoint;
use objc2_web_kit::WKWebView;

use crate::delegate::NavigationDelegate;

/// What a swipe back from a page with no history does: ask whether an opener exists, go to it.
pub(crate) struct OpenerSwipe {
    pub available: Box<dyn Fn() -> bool>,
    pub go: Box<dyn Fn()>,
}

/// Main-thread objects handed to a closure that only ever runs on the main queue.
struct MainOnly<T>(T);
// SAFETY: built and used on the main thread; `DispatchQueue::main` runs the closure there.
unsafe impl<T> Send for MainOnly<T> {}
impl<T> MainOnly<T> {
    // A method, so the closure captures the whole wrapper rather than its field.
    fn get(&self) -> &T {
        &self.0
    }
}

/// How long after a swipe ends the snapshot may stay before it is removed.
const SNAPSHOT_WAIT_MS: u64 = 300;

/// Whether a wheel event the page did not use starts the swipe to the opener tab: the first
/// event of a mostly sideways trackpad gesture, toward "back", on a page that cannot go back.
pub(crate) fn starts_opener_swipe(
    began: bool,
    precise: bool,
    dx: f64,
    dy: f64,
    can_go_back: bool,
    has_opener: bool,
    rtl: bool,
) -> bool {
    began
        && precise
        && dy.abs() < dx.abs() / 2.0
        && !can_go_back
        && has_opener
        && if rtl { dx < 0.0 } else { dx > 0.0 }
}

pub(crate) fn unhandled_wheel(delegate: &NavigationDelegate, view: &WKWebView, event: &NSEvent) {
    let Some(swipe) = delegate.opener_swipe() else {
        return;
    };
    if !NSEvent::isSwipeTrackingFromScrollEventsEnabled() {
        return;
    }
    let rtl = view.userInterfaceLayoutDirection() == NSUserInterfaceLayoutDirection::RightToLeft;
    // SAFETY: property getter on the main thread.
    let can_go_back = unsafe { view.canGoBack() };
    if !starts_opener_swipe(
        event.phase() == NSEventPhase::Began,
        event.hasPreciseScrollingDeltas(),
        event.scrollingDeltaX(),
        event.scrollingDeltaY(),
        can_go_back,
        (swipe.available)(),
        rtl,
    ) {
        return;
    }
    let view: Retained<WKWebView> = view.retain();
    let home = view.frame().origin;
    let width = view.frame().size.width;
    let cancelled = Cell::new(false);
    let block = RcBlock::new(
        move |amount: f64, phase: NSEventPhase, complete: Bool, _stop: NonNull<Bool>| {
            view.setFrameOrigin(NSPoint::new(home.x + amount * width, home.y));
            if phase == NSEventPhase::Cancelled {
                cancelled.set(true);
            }
            if complete.as_bool() {
                // Go first, so a finished swipe does not flash the page back into place.
                if !cancelled.get() {
                    (swipe.go)();
                }
                view.setFrameOrigin(home);
            }
        },
    );
    let (min, max) = if rtl { (-1.0, 0.0) } else { (0.0, 1.0) };
    event.trackSwipeEventWithOptions_dampenAmountThresholdMin_max_usingHandler(
        NSEventSwipeTrackingOptions::LockDirection
            | NSEventSwipeTrackingOptions::ClampGestureAmount,
        min,
        max,
        &block,
    );
}

pub(crate) fn began(delegate: &NavigationDelegate) {
    let n = delegate.gesture_count();
    n.set(n.get() + 1);
}

pub(crate) fn ended(delegate: &NavigationDelegate, view: &WKWebView) {
    let gesture = delegate.gesture_count().get();
    let view = view.retain();
    // The delegate is kept alive by the page; a dropped page just finds nothing to do.
    let delegate: Retained<NavigationDelegate> = delegate.retain();
    let when = DispatchTime::try_from(Duration::from_millis(SNAPSHOT_WAIT_MS))
        .unwrap_or(DispatchTime::NOW);
    let held = MainOnly((view, delegate));
    let _ = DispatchQueue::main().after(when, move || {
        let (view, delegate) = held.get();
        // SAFETY: property getter on the main thread.
        let loading = unsafe { view.isLoading() };
        if gesture == delegate.gesture_count().get()
            && !loading
            && crate::private::showing_gesture_snapshot(view)
        {
            crate::private::reset_gesture_state(view);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::starts_opener_swipe as s;

    #[test]
    fn opener_swipe_needs_a_sideways_first_event_toward_back_with_nothing_to_go_back_to() {
        assert!(s(true, true, 10.0, 1.0, false, true, false));
        // not the first event, a mouse wheel, mostly vertical, has history, no opener
        assert!(!s(false, true, 10.0, 1.0, false, true, false));
        assert!(!s(true, false, 10.0, 1.0, false, true, false));
        assert!(!s(true, true, 10.0, 6.0, false, true, false));
        assert!(!s(true, true, 10.0, 1.0, true, true, false));
        assert!(!s(true, true, 10.0, 1.0, false, false, false));
        // toward forward (left) does nothing; in a right-to-left layout it flips
        assert!(!s(true, true, -10.0, 1.0, false, true, false));
        assert!(s(true, true, -10.0, 1.0, false, true, true));
        assert!(!s(true, true, 10.0, 1.0, false, true, true));
    }
}
