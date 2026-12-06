//! Two-finger swipes over every part of the sidebar switch spaces.
//!
//! Each step builds a phased horizontal scroll (a CoreGraphics scroll event with its phase
//! fields, turned into an `NSEvent` located over a view) and hands it to
//! `NSApplication::sendEvent`, the way AppKit would deliver the trackpad's. Nothing is posted
//! to the system. Then it asserts that the space changed.

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{NSEvent, NSView};
use objc2_foundation::NSPoint;

use super::steps::{b, ctl};
use super::ui;
use super::*;

struct FakeIvars {
    window: Retained<objc2_app_kit::NSWindow>,
    at: NSPoint,
    phase: usize,
    dx: f64,
}

define_class!(
    /// A trackpad scroll event for the self-test: an `NSEvent` that answers like one over a
    /// window point. A real one made from a CoreGraphics event cannot be given a window while
    /// the test's window is off every screen (it comes back with none), so this answers for
    /// itself. It is only ever shown to the features' `on_event` hooks, never to AppKit.
    // SAFETY: NSEvent may be subclassed here; only the getters the features read are
    // overridden, and the instance never reaches AppKit.
    #[unsafe(super(NSEvent))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxFakeScrollEvent"]
    #[ivars = FakeIvars]
    struct FakeScroll;

    impl FakeScroll {
        #[unsafe(method(type))]
        fn kind(&self) -> usize {
            22 // NSEventTypeScrollWheel
        }
        #[unsafe(method(timestamp))]
        fn time(&self) -> f64 {
            objc2_foundation::NSProcessInfo::processInfo().systemUptime()
        }
        #[unsafe(method_id(window))]
        fn win(&self) -> Option<Retained<objc2_app_kit::NSWindow>> {
            Some(self.ivars().window.clone())
        }
        #[unsafe(method(locationInWindow))]
        fn location(&self) -> NSPoint {
            self.ivars().at
        }
        #[unsafe(method(hasPreciseScrollingDeltas))]
        fn precise(&self) -> bool {
            true
        }
        #[unsafe(method(scrollingDeltaX))]
        fn delta_x(&self) -> f64 {
            self.ivars().dx
        }
        #[unsafe(method(scrollingDeltaY))]
        fn delta_y(&self) -> f64 {
            0.0
        }
        #[unsafe(method(phase))]
        fn phase(&self) -> usize {
            self.ivars().phase
        }
        #[unsafe(method(momentumPhase))]
        fn momentum(&self) -> usize {
            0
        }
    }
);

/// A scroll event over window point `at`, with `phase` (1 began, 4 changed, 8 ended: AppKit's
/// `NSEventPhase` bits).
fn scroll_event(at: NSPoint, phase: usize, dx: f64) -> Option<Retained<NSEvent>> {
    let mtm = objc2::MainThreadMarker::new()?;
    let this = FakeScroll::alloc(mtm).set_ivars(FakeIvars { window: b().window.clone(), at, phase, dx });
    // SAFETY: NSObject's `init` (NSEvent's own would refuse to be sent here).
    let this: Retained<FakeScroll> = unsafe { msg_send![super(this), init] };
    Some(Retained::into_super(this))
}

/// The middle of `view`, in window coordinates.
fn centre(view: &NSView) -> NSPoint {
    let r = view.bounds();
    view.convertPoint_toView(NSPoint::new(r.size.width / 2.0, r.size.height / 2.0), None)
}

/// Sends a swipe over `at` (a began, twelve moves, an ended) and says whether the space changed
/// and what the first event looked like to AppKit.
fn swipe_over(at: NSPoint) -> Result<bool, String> {
    // The last swipe's spring never lands in a window that is not on screen: end it.
    crate::features::pager::settle_now();
    let c = ctl();
    let first = c.borrow().tree().ordered_spaces().first().map(|s| s.id).ok_or("no spaces")?;
    let _ = c.borrow_mut().switch_space(first);
    crate::features::pager::settle_now();
    let before = c.borrow().current_space();
    let cx = crate::context::context().ok_or("no context")?;
    let mut phases = vec![(1, -12.0)];
    phases.extend((0..12).map(|_| (4, -24.0)));
    phases.push((8, 0.0));
    for (i, (phase, dx)) in phases.into_iter().enumerate() {
        let event = scroll_event(at, phase, dx).ok_or("couldn't build a scroll event")?;
        // What `OnyxApplication::sendEvent` does first: offer it to every feature.
        let taken = crate::features::FEATURES.iter().position(|f| f.on_event(&cx, &event));
        if i == 0 && taken.is_none() {
            return Err(format!("no feature took the first event at {at:?}"));
        }
    }
    Ok(c.borrow().current_space() != before)
}

fn region(name: &'static str, find: fn() -> Option<Retained<NSView>>) -> Step {
    step("swipe", name, 700, move || {
        let Some(view) = find() else {
            return fail("no such view");
        };
        if view.isHiddenOrHasHiddenAncestor() {
            return fail("the view is hidden");
        }
        let at = centre(&view);
        match swipe_over(at) {
            Ok(true) => pass(format!("a swipe over {name} (at {at:?}) switched the space")),
            Ok(false) => fail(format!("a swipe over {name} (at {at:?}) did not switch the space")),
            Err(e) => fail(e),
        }
    })
}

pub(super) fn outline() -> Option<Retained<NSView>> {
    fn walk(v: &NSView) -> Option<Retained<NSView>> {
        if v.downcast_ref::<objc2_app_kit::NSOutlineView>().is_some() {
            return Some(v.retain());
        }
        v.subviews().iter().find_map(|s| walk(&s))
    }
    walk(&b().sidebar.view())
}

/// Every scroll view in the sidebar refuses responsive scrolling, so AppKit cannot latch a
/// swipe onto one and skip the pager's `sendEvent` hook.
fn no_responsive_scrolling() -> Step {
    step("swipe", "the sidebar's scroll views refuse responsive scrolling", 0, || {
        fn walk(v: &NSView, bad: &mut Vec<String>, seen: &mut usize) {
            if let Some(s) = v.downcast_ref::<objc2_app_kit::NSScrollView>() {
                *seen += 1;
                let class = objc2::runtime::AnyObject::class(s.as_ref());
                // SAFETY: a class method of NSScrollView that takes nothing and returns BOOL.
                let responsive: objc2::runtime::Bool =
                    unsafe { msg_send![class, isCompatibleWithResponsiveScrolling] };
                if responsive.as_bool() {
                    bad.push(format!("{:?}", s.class()));
                }
            }
            for sub in v.subviews().iter() {
                walk(&sub, bad, seen);
            }
        }
        let (mut bad, mut seen) = (Vec::new(), 0);
        walk(&b().sidebar.view(), &mut bad, &mut seen);
        if seen == 0 {
            fail("no scroll view in the sidebar")
        } else if bad.is_empty() {
            pass(format!("{seen} scroll views, none responsive"))
        } else {
            fail(format!("still responsive: {bad:?}"))
        }
    })
}

pub fn steps() -> Vec<Step> {
    vec![
        no_responsive_scrolling(),
        region("the tab rows", outline),
        region("the favourites grid", || Some(b().sidebar.favorites_view())),
        region("the header", || Some(b().sidebar.header_view())),
        region("the top row", || Some(b().sidebar.top_row().into_super())),
        region("the spaces strip", || Some(b().sidebar.bottom_row().into_super())),
        region("the New tab row", || {
            ui::find(&b().sidebar.view(), "new tab").and_then(|c| unsafe { c.superview() })
        }),
    ]
}
