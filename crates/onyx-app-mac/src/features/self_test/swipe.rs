//! Two-finger swipes over every part of the sidebar switch spaces.
//!
//! Each step builds a phased horizontal scroll (a CoreGraphics scroll event with its phase
//! fields, turned into an `NSEvent` located over a view) and hands it to
//! `NSApplication::sendEvent`, the way AppKit would deliver the trackpad's. Nothing is posted
//! to the system. Then it asserts that the space changed.

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{NSEvent, NSView};
use objc2_foundation::{NSPoint, NSRect};

use super::steps::{b, ctl};
use super::ui;
use super::*;

struct FakeIvars {
    window: Retained<objc2_app_kit::NSWindow>,
    at: NSPoint,
    phase: usize,
    dx: f64,
    dy: f64,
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
            self.ivars().dy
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
fn scroll_event(at: NSPoint, phase: usize, dx: f64, dy: f64) -> Option<Retained<NSEvent>> {
    let mtm = objc2::MainThreadMarker::new()?;
    let this = FakeScroll::alloc(mtm).set_ivars(FakeIvars { window: b().window.clone(), at, phase, dx, dy });
    // SAFETY: NSObject's `init` (NSEvent's own would refuse to be sent here).
    let this: Retained<FakeScroll> = unsafe { msg_send![super(this), init] };
    Some(Retained::into_super(this))
}

/// Sends a swipe (a began, twelve moves of `dx`, `dy` each, an ended) over `at` through every
/// feature's `on_event`, as `OnyxApplication::sendEvent` does first. Returns how many events
/// some feature took.
pub(super) fn send(at: NSPoint, dx: f64, dy: f64) -> Result<usize, String> {
    let cx = crate::context::context().ok_or("no context")?;
    let mut phases = vec![(1, 0.0, 0.0)];
    phases.extend((0..12).map(|_| (4, dx, dy)));
    phases.push((8, 0.0, 0.0));
    let mut taken = 0;
    for (phase, dx, dy) in phases {
        let event = scroll_event(at, phase, dx, dy).ok_or("couldn't build a scroll event")?;
        if crate::features::FEATURES.iter().any(|f| f.on_event(&cx, &event)) {
            taken += 1;
        }
    }
    Ok(taken)
}

/// The first space, current and settled, with the Library shut.
fn home() -> Result<(), String> {
    crate::features::pager::settle_now();
    crate::features::library::close();
    let c = ctl();
    let first = c.borrow().tree().ordered_spaces().first().map(|s| s.id).ok_or("no spaces")?;
    let _ = c.borrow_mut().switch_space(first);
    crate::features::pager::settle_now();
    Ok(())
}

/// The window point at the middle of the window, which the open Library covers.
fn window_middle() -> NSPoint {
    let r = b().window.contentView().map_or(NSRect::ZERO, |v| v.bounds());
    NSPoint::new(r.size.width / 2.0, r.size.height / 2.0)
}

fn library_steps() -> Vec<Step> {
    vec![
        step("library swipe", "a swipe from the first space opens the Library", 700, || {
            if let Err(e) = home() {
                return fail(e);
            }
            let Some(rows) = outline() else { return fail("no tab list") };
            match send(centre(&rows), 24.0, 0.0) {
                Ok(_) => expect(
                    crate::features::library::is_open(),
                    "the Library is open",
                    "the Library did not open",
                ),
                Err(e) => fail(e),
            }
        }),
        step("library swipe", "a vertical scroll over the open Library stays in its list", 300, || {
            if !crate::features::library::is_open() {
                return fail("the Library is not open");
            }
            let before = crate::features::library::replayed();
            match send(window_middle(), 0.0, -20.0) {
                Ok(_) => {
                    let replayed = crate::features::library::replayed() - before;
                    expect(
                        crate::features::library::is_open() && replayed > 0,
                        format!("still open; {replayed} held events went on to the list"),
                        format!("open: {}, replayed {replayed}", crate::features::library::is_open()),
                    )
                }
                Err(e) => fail(e),
            }
        }),
        step("library swipe", "a swipe right over the Library closes it and shows the first space", 700, || {
            if !crate::features::library::is_open() {
                return fail("the Library is not open");
            }
            let first = ctl().borrow().tree().ordered_spaces().first().map(|s| s.id);
            match send(window_middle(), -24.0, 0.0) {
                Ok(taken) => {
                    let current = ctl().borrow().current_space();
                    expect(
                        !crate::features::library::is_open() && Some(current) == first,
                        format!("shut ({taken} events taken), the first space shown"),
                        format!(
                            "open: {}, current {current:?}, first {first:?}",
                            crate::features::library::is_open()
                        ),
                    )
                }
                Err(e) => fail(e),
            }
        }),
        step("library swipe", "opening it again still works", 700, || {
            if let Err(e) = home() {
                return fail(e);
            }
            let Some(rows) = outline() else { return fail("no tab list") };
            match send(centre(&rows), 24.0, 0.0) {
                Ok(_) => expect(
                    crate::features::library::is_open(),
                    "open again",
                    "the Library did not open the second time",
                ),
                Err(e) => fail(e),
            }
        }),
        step("library swipe", "Back closes it", 300, || {
            crate::features::library::close();
            expect(!crate::features::library::is_open(), "closed", "still open")
        }),
    ]
}

/// The middle of `view`, in window coordinates.
pub(super) fn centre(view: &NSView) -> NSPoint {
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
        let event = scroll_event(at, phase, dx, 0.0).ok_or("couldn't build a scroll event")?;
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
    let mut v = vec![
        no_responsive_scrolling(),
        region("the tab rows", outline),
        region("the favourites grid", || Some(b().sidebar.favorites_view())),
        region("the header", || Some(b().sidebar.header_view())),
        region("the top row", || Some(b().sidebar.top_row().into_super())),
        region("the spaces strip", || Some(b().sidebar.bottom_row().into_super())),
        region("the New tab row", || {
            ui::find(&b().sidebar.view(), "new tab").and_then(|c| unsafe { c.superview() })
        }),
    ];
    v.extend(library_steps());
    v.extend(memory_steps());
    v
}

/// The pager holds no pictures while the app is in the background, and makes them again.
fn memory_steps() -> Vec<Step> {
    use objc2_foundation::NSNotificationCenter;
    let post = |name: &objc2_foundation::NSNotificationName| {
        // SAFETY: a notification with no object or user info.
        unsafe { NSNotificationCenter::defaultCenter().postNotificationName_object(name, None) };
    };
    vec![
        step("swipe memory", "going to the background drops the pager's pictures", 700, move || {
            if let Err(e) = home() {
                return fail(e);
            }
            crate::features::memory::purge();
            let n = crate::features::pager::held_pictures();
            expect(n == 0, "no pictures held", format!("{n} pictures still held"))
        }),
        step("swipe memory", "coming back makes them again", 700, move || {
            if ctl().borrow().tree().ordered_spaces().len() < 2 {
                return pass("one space: no neighbours");
            }
            // SAFETY: an immutable extern static.
            post(unsafe { objc2_app_kit::NSApplicationDidBecomeActiveNotification });
            expect(
                crate::features::pager::held_pictures() > 0,
                "pictures are back",
                "no pictures after the app came back",
            )
        })
        .retry(8),
    ]
}
