//! Keeps every Onyx window off the user's screen during `--self-test`.
//!
//! Before any window exists, the `NSWindow` methods that create or place one are replaced so that
//! each window is born transparent, parked far outside every screen, and stays there (frame and
//! origin setters, `center`, and the system's keep-it-on-screen constraint). A guard then checks
//! every 100 ms that no window of this process intersects a screen, and quits with exit code 3 if
//! one does. Views still render, so `cacheDisplayInRect` and web view snapshots still work.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_app_kit::{NSApplication, NSScreen};
use objc2_foundation::{NSPoint, NSRect, NSSize};

/// Where windows are parked: far outside any arrangement of screens.
const OFF: f64 = -30000.0;

/// A plain rectangle, for the intersection test.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Whether `window` overlaps any of `screens`.
pub fn intersects_any(window: Rect, screens: &[Rect]) -> bool {
    screens.iter().any(|s| {
        window.x < s.x + s.w
            && s.x < window.x + window.w
            && window.y < s.y + s.h
            && s.y < window.y + window.h
    })
}

fn parked(r: NSRect) -> NSRect {
    NSRect::new(NSPoint::new(OFF, OFF), r.size)
}

static SET_ALPHA: AtomicUsize = AtomicUsize::new(0);
static INIT: AtomicUsize = AtomicUsize::new(0);
static INIT_SCREEN: AtomicUsize = AtomicUsize::new(0);
static SET_FRAME: AtomicUsize = AtomicUsize::new(0);
static SET_FRAME_ANIM: AtomicUsize = AtomicUsize::new(0);
static SET_ORIGIN: AtomicUsize = AtomicUsize::new(0);
static SET_TOP_LEFT: AtomicUsize = AtomicUsize::new(0);
static ORDER_FRONT_KEY: AtomicUsize = AtomicUsize::new(0);
static ORDER_FRONT: AtomicUsize = AtomicUsize::new(0);
static ORDER_REGARDLESS: AtomicUsize = AtomicUsize::new(0);
static ORDER_WINDOW: AtomicUsize = AtomicUsize::new(0);

fn orig<T>(slot: &AtomicUsize) -> T {
    let p = slot.load(Ordering::SeqCst);
    // SAFETY: `slot` holds the original implementation of the same method, stored by `swap`,
    // and `T` is that method's function type.
    unsafe { std::mem::transmute_copy::<usize, T>(&p) }
}

type SetAlpha = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, f64);
type InitFn =
    unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSRect, usize, usize, bool) -> *mut AnyObject;
type InitScreenFn = unsafe extern "C-unwind" fn(
    *mut AnyObject,
    Sel,
    NSRect,
    usize,
    usize,
    bool,
    *mut AnyObject,
) -> *mut AnyObject;
type SetFrame = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSRect, bool);
type SetFrameAnim = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSRect, bool, bool);
type SetPoint = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSPoint);

unsafe extern "C-unwind" fn set_alpha(this: *mut AnyObject, cmd: Sel, _v: f64) {
    // SAFETY: calls the original setter with a fixed value.
    unsafe { orig::<SetAlpha>(&SET_ALPHA)(this, cmd, 0.0) }
}

unsafe extern "C-unwind" fn init(
    this: *mut AnyObject,
    cmd: Sel,
    r: NSRect,
    style: usize,
    backing: usize,
    defer: bool,
) -> *mut AnyObject {
    // SAFETY: the original designated initialiser, with a parked frame.
    let w = unsafe { orig::<InitFn>(&INIT)(this, cmd, parked(r), style, backing, defer) };
    if !w.is_null() {
        // SAFETY: `w` is the initialised window; our `setAlphaValue:` forces 0.
        let () = unsafe { msg_send![w, setAlphaValue: 0.0f64] };
    }
    w
}

unsafe extern "C-unwind" fn init_screen(
    this: *mut AnyObject,
    cmd: Sel,
    r: NSRect,
    style: usize,
    backing: usize,
    defer: bool,
    screen: *mut AnyObject,
) -> *mut AnyObject {
    // SAFETY: the original initialiser, with a parked frame.
    let w = unsafe {
        orig::<InitScreenFn>(&INIT_SCREEN)(this, cmd, parked(r), style, backing, defer, screen)
    };
    if !w.is_null() {
        // SAFETY: as in `init`.
        let () = unsafe { msg_send![w, setAlphaValue: 0.0f64] };
    }
    w
}

unsafe extern "C-unwind" fn set_frame(this: *mut AnyObject, cmd: Sel, r: NSRect, display: bool) {
    // SAFETY: the original setter, with a parked frame.
    unsafe { orig::<SetFrame>(&SET_FRAME)(this, cmd, parked(r), display) }
}

unsafe extern "C-unwind" fn set_frame_anim(
    this: *mut AnyObject,
    cmd: Sel,
    r: NSRect,
    display: bool,
    _animate: bool,
) {
    // SAFETY: the original setter, with a parked frame and no animation.
    unsafe { orig::<SetFrameAnim>(&SET_FRAME_ANIM)(this, cmd, parked(r), display, false) }
}

unsafe extern "C-unwind" fn set_origin(this: *mut AnyObject, cmd: Sel, _p: NSPoint) {
    // SAFETY: the original setter, with a parked origin.
    unsafe { orig::<SetPoint>(&SET_ORIGIN)(this, cmd, NSPoint::new(OFF, OFF)) }
}

unsafe extern "C-unwind" fn set_top_left(this: *mut AnyObject, cmd: Sel, _p: NSPoint) {
    // SAFETY: the original setter, with a parked point.
    unsafe { orig::<SetPoint>(&SET_TOP_LEFT)(this, cmd, NSPoint::new(OFF, OFF)) }
}

/// Puts `this` back at the parking spot (AppKit may have moved it on screen while ordering it in).
unsafe fn repark(this: *mut AnyObject) {
    if this.is_null() {
        return;
    }
    // SAFETY: `frame` is a plain getter on a live window; the stored original setter then moves it.
    let f: NSRect = unsafe { msg_send![this, frame] };
    // SAFETY: the original `setFrame:display:`, called with the same selector it implements.
    unsafe { orig::<SetFrame>(&SET_FRAME)(this, sel!(setFrame:display:), parked(f), false) };
}

type OrderOne = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
type OrderNone = unsafe extern "C-unwind" fn(*mut AnyObject, Sel);
type OrderWindow = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, isize, isize);

unsafe extern "C-unwind" fn order_front_key(
    this: *mut AnyObject,
    cmd: Sel,
    sender: *mut AnyObject,
) {
    // The hidden instance must never become a key window (the system then hands it the
    // user's typing): order the window like `orderFront:`, without making it key.
    let _ = (cmd, &ORDER_FRONT_KEY);
    // SAFETY: the original `orderFront:`, then parked again.
    unsafe {
        orig::<OrderOne>(&ORDER_FRONT)(this, sel!(orderFront:), sender);
        repark(this);
    }
}

/// `makeKeyWindow` and `makeMainWindow`: nothing, for the same reason.
unsafe extern "C-unwind" fn no_key(_this: *mut AnyObject, _cmd: Sel) {}

unsafe extern "C-unwind" fn order_front(this: *mut AnyObject, cmd: Sel, sender: *mut AnyObject) {
    // SAFETY: the original, then parked again.
    unsafe {
        orig::<OrderOne>(&ORDER_FRONT)(this, cmd, sender);
        repark(this);
    }
}

unsafe extern "C-unwind" fn order_regardless(this: *mut AnyObject, cmd: Sel) {
    // SAFETY: the original, then parked again.
    unsafe {
        orig::<OrderNone>(&ORDER_REGARDLESS)(this, cmd);
        repark(this);
    }
}

unsafe extern "C-unwind" fn order_window(
    this: *mut AnyObject,
    cmd: Sel,
    mode: isize,
    other: isize,
) {
    // SAFETY: the original, then parked again.
    unsafe {
        orig::<OrderWindow>(&ORDER_WINDOW)(this, cmd, mode, other);
        repark(this);
    }
}

unsafe extern "C-unwind" fn constrain(
    _this: *mut AnyObject,
    _cmd: Sel,
    r: NSRect,
    _screen: *mut AnyObject,
) -> NSRect {
    r
}

unsafe extern "C-unwind" fn center(_this: *mut AnyObject, _cmd: Sel) {}

/// Replaces `sel` on NSWindow with `new`, remembering the original in `slot` when given.
fn swap(sel: Sel, new: Imp, slot: Option<&AtomicUsize>) {
    let Some(class) = AnyClass::get(c"NSWindow") else {
        return;
    };
    let Some(method) = class.instance_method(sel) else {
        return;
    };
    // SAFETY: `new` has the same argument and return types as the method it replaces.
    let old = unsafe { method.set_implementation(new) };
    if let Some(slot) = slot {
        slot.store(
            old as usize,
            Ordering::SeqCst,
        );
    }
}

/// Call once, before the first window is made.
pub fn install() {
    macro_rules! imp {
        ($f:expr, $t:ty) => {
            // SAFETY: the function has the signature of the method it will replace.
            unsafe { std::mem::transmute::<$t, Imp>($f) }
        };
    }
    swap(
        sel!(setAlphaValue:),
        imp!(set_alpha as SetAlpha, SetAlpha),
        Some(&SET_ALPHA),
    );
    swap(
        sel!(initWithContentRect:styleMask:backing:defer:),
        imp!(init as InitFn, InitFn),
        Some(&INIT),
    );
    swap(
        sel!(initWithContentRect:styleMask:backing:defer:screen:),
        imp!(init_screen as InitScreenFn, InitScreenFn),
        Some(&INIT_SCREEN),
    );
    swap(
        sel!(setFrame:display:),
        imp!(set_frame as SetFrame, SetFrame),
        Some(&SET_FRAME),
    );
    swap(
        sel!(setFrame:display:animate:),
        imp!(set_frame_anim as SetFrameAnim, SetFrameAnim),
        Some(&SET_FRAME_ANIM),
    );
    swap(
        sel!(setFrameOrigin:),
        imp!(set_origin as SetPoint, SetPoint),
        Some(&SET_ORIGIN),
    );
    swap(
        sel!(setFrameTopLeftPoint:),
        imp!(set_top_left as SetPoint, SetPoint),
        Some(&SET_TOP_LEFT),
    );
    type Constrain =
        unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSRect, *mut AnyObject) -> NSRect;
    swap(
        sel!(constrainFrameRect:toScreen:),
        imp!(constrain as Constrain, Constrain),
        None,
    );
    swap(
        sel!(makeKeyAndOrderFront:),
        imp!(order_front_key as OrderOne, OrderOne),
        Some(&ORDER_FRONT_KEY),
    );
    swap(
        sel!(orderFront:),
        imp!(order_front as OrderOne, OrderOne),
        Some(&ORDER_FRONT),
    );
    swap(
        sel!(orderFrontRegardless),
        imp!(order_regardless as OrderNone, OrderNone),
        Some(&ORDER_REGARDLESS),
    );
    swap(
        sel!(orderWindow:relativeTo:),
        imp!(order_window as OrderWindow, OrderWindow),
        Some(&ORDER_WINDOW),
    );
    type NoKey = unsafe extern "C-unwind" fn(*mut AnyObject, Sel);
    swap(sel!(makeKeyWindow), imp!(no_key as NoKey, NoKey), None);
    swap(sel!(makeMainWindow), imp!(no_key as NoKey, NoKey), None);
    type Center = unsafe extern "C-unwind" fn(*mut AnyObject, Sel);
    swap(sel!(center), imp!(center as Center, Center), None);
    guard();
}

/// Every 100 ms: if any window of this process overlaps a screen, say which and exit 3.
fn guard() {
    let when = DispatchTime::try_from(Duration::from_millis(100)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, || {
        check();
        guard();
    });
}

fn check() {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let screens: Vec<Rect> = NSScreen::screens(mtm)
        .iter()
        .map(|s| {
            let f = s.frame();
            Rect {
                x: f.origin.x,
                y: f.origin.y,
                w: f.size.width,
                h: f.size.height,
            }
        })
        .collect();
    for w in NSApplication::sharedApplication(mtm).windows().iter() {
        let f = w.frame();
        let r = Rect {
            x: f.origin.x,
            y: f.origin.y,
            w: f.size.width,
            h: f.size.height,
        };
        if intersects_any(r, &screens) {
            // AppKit puts a window it never showed (a restored or new one, a print panel) at its
            // own default spot. If the window server does not show it, nothing is on screen: put
            // it back. A window it does show there is the failure this guard exists for.
            if !w
                .occlusionState()
                .contains(objc2_app_kit::NSWindowOcclusionState::Visible)
            {
                // SAFETY: reparking a live window with the original frame setter.
                unsafe { repark(objc2::rc::Retained::as_ptr(&w) as *mut AnyObject) };
                continue;
            }
            eprintln!(
                "self-test: window {:?} ({}) intersects a screen at {:?}; aborting",
                w.title().to_string(),
                w.windowNumber(),
                f
            );
            std::process::exit(3);
        }
    }
}

#[allow(dead_code)]
fn _size(_: NSSize) {}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1470.0,
        h: 956.0,
    };

    #[test]
    fn a_window_on_a_screen_intersects_it() {
        assert!(intersects_any(
            Rect {
                x: 95.0,
                y: 48.0,
                w: 1280.0,
                h: 800.0
            },
            &[SCREEN]
        ));
        // A sliver across the edge counts too.
        assert!(intersects_any(
            Rect {
                x: -1279.0,
                y: 10.0,
                w: 1280.0,
                h: 10.0
            },
            &[SCREEN]
        ));
    }

    #[test]
    fn a_parked_window_intersects_nothing() {
        let parked = Rect {
            x: OFF,
            y: OFF,
            w: 1280.0,
            h: 800.0,
        };
        assert!(!intersects_any(
            parked,
            &[
                SCREEN,
                Rect {
                    x: 1470.0,
                    y: 0.0,
                    w: 1920.0,
                    h: 1080.0
                }
            ]
        ));
        // Touching an edge is not overlapping.
        assert!(!intersects_any(
            Rect {
                x: -100.0,
                y: 0.0,
                w: 100.0,
                h: 100.0
            },
            &[SCREEN]
        ));
    }

    #[test]
    fn the_parking_spot_is_outside_any_realistic_arrangement() {
        // Even an 8K screen 20000 points to the left of the origin is clear of it.
        let far_left = Rect {
            x: -20000.0,
            y: -20000.0,
            w: 7680.0,
            h: 4320.0,
        };
        assert!(!intersects_any(
            Rect {
                x: OFF,
                y: OFF,
                w: 1280.0,
                h: 800.0
            },
            &[far_left]
        ));
    }
}
