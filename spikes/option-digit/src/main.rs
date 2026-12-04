//! Spike: does an NSApplication subclass see Option+digit in `sendEvent:` before the
//! web view turns it into a character (Option+2 = "™"), and can it swallow the event?
//!
//! Usage: spike-option-digit [--manual]   (--manual: press Option+2 yourself, twice)
#![allow(clippy::all, unused)]

use std::process::exit;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_core_graphics::{CGEvent, CGEventFlags, CGEventTapLocation};
use objc2_foundation::*;
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};

static SEEN: AtomicUsize = AtomicUsize::new(0);
static SWALLOW: AtomicBool = AtomicBool::new(false);

define_class!(
    #[unsafe(super(NSApplication))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSpikeApplication"]
    struct SpikeApp;

    impl SpikeApp {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if event.r#type() == NSEventType::KeyDown
                && event.keyCode() == 19
                && event.modifierFlags().contains(NSEventModifierFlags::Option)
            {
                SEEN.fetch_add(1, Ordering::SeqCst);
                println!("sendEvent: keyCode 19 + Option seen (swallow={})", SWALLOW.load(Ordering::SeqCst));
                if SWALLOW.load(Ordering::SeqCst) {
                    return;
                }
            }
            // SAFETY: forwards the same event to the superclass implementation.
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
        }
    }
);

struct MainOnly<T>(T);
// SAFETY: only ever touched from the main queue / main thread.
unsafe impl<T> Send for MainOnly<T> {}
impl<T> MainOnly<T> {
    fn get(self) -> T {
        self.0
    }
}

fn later(secs: f64, f: impl FnOnce() + 'static) {
    let w = MainOnly(f);
    DispatchQueue::main()
        .after(
            DispatchTime::try_from(Duration::from_secs_f64(secs)).unwrap(),
            move || (w.get())(),
        )
        .unwrap();
}

fn eval(web: &Retained<WKWebView>, js: &str, cb: impl Fn(String) + 'static) {
    let h = RcBlock::new(move |res: *mut AnyObject, e: *mut NSError| {
        // A failed evaluation must not look like an empty input.
        let s = if !e.is_null() {
            "<js error>".to_string()
        } else {
            unsafe { res.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        cb(s);
    });
    unsafe { web.evaluateJavaScript_completionHandler(&NSString::from_str(js), Some(&h)) };
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

fn press_option_2() {
    let down = CGEvent::new_keyboard_event(None, 19, true).unwrap();
    CGEvent::set_flags(Some(&down), CGEventFlags::MaskAlternate);
    CGEvent::post_to_pid(std::process::id() as i32, Some(&down));
    let up = CGEvent::new_keyboard_event(None, 19, false).unwrap();
    CGEvent::set_flags(Some(&up), CGEventFlags::MaskAlternate);
    CGEvent::post_to_pid(std::process::id() as i32, Some(&up));
}

fn main() {
    let manual = std::env::args().any(|a| a == "--manual");
    let mtm = MainThreadMarker::new().unwrap();
    // SAFETY: the subclass is registered by `class()` before the first sharedApplication call.
    let app: Retained<NSApplication> = unsafe { msg_send![SpikeApp::class(), sharedApplication] };
    println!("app class: {}", app.class().name().to_string_lossy());
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);

    if !manual && !unsafe { AXIsProcessTrusted() } {
        println!(
            "RESULT: FAIL not run: synthesising keys needs Accessibility permission for the terminal running this. Grant it in System Settings > Privacy & Security > Accessibility, or run with --manual and press Option+2 by hand."
        );
        exit(2);
    }

    let web = unsafe {
        WKWebView::initWithFrame_configuration(
            WKWebView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(600.0, 300.0)),
            &WKWebViewConfiguration::new(mtm),
        )
    };
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(600.0, 300.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setContentView(Some(&web));
    window.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    unsafe {
        web.loadHTMLString_baseURL(
            &NSString::from_str("<input id=i style='font-size:40px;width:90%'>"),
            None,
        )
    };

    let w2 = web.clone();
    later(2.0, move || {
        window.makeFirstResponder(Some(&w2));
        eval(
            &w2,
            "document.getElementById('i').focus(); document.activeElement.id",
            move |s| {
                println!(
                    "focused element: {s}; app active={}, key window={}",
                    NSApplication::sharedApplication(mtm).isActive(),
                    NSApplication::sharedApplication(mtm).keyWindow().is_some()
                )
            },
        );
        let w3 = w2.clone();
        // Phase 1: pass through, show that WebKit would insert the character.
        later(0.5, move || {
            println!(
                "phase 1: pass through{}",
                if manual { " (press Option+2 now)" } else { "" }
            );
            if !manual {
                press_option_2();
            }
            let w4 = w3.clone();
            later(if manual { 8.0 } else { 1.5 }, move || {
                let w5 = w4.clone();
                eval(&w4, "document.getElementById('i').value", move |v1| {
                    println!("phase 1 input value: {v1:?}");
                    let seen1 = SEEN.load(Ordering::SeqCst);
                    SWALLOW.store(true, Ordering::SeqCst);
                    let w6 = w5.clone();
                    eval(
                        &w5,
                        "document.getElementById('i').value=''; document.getElementById('i').focus(); 1",
                        move |_| {
                            println!(
                                "phase 2: swallow{}",
                                if manual { " (press Option+2 now)" } else { "" }
                            );
                            if !manual {
                                press_option_2();
                            }
                            let w7 = w6.clone();
                            let v1 = v1.clone();
                            later(if manual { 8.0 } else { 1.5 }, move || {
                                eval(&w7, "document.getElementById('i').value", move |v2| {
                                    let seen2 = SEEN.load(Ordering::SeqCst);
                                    println!("phase 2 input value: {v2:?}");
                                    // v1 must hold the character: it is the positive control that the input had focus.
                                    let pass = seen1 >= 1
                                        && seen2 > seen1
                                        && v1.contains('™')
                                        && v2.is_empty();
                                    println!(
                                        "RESULT: {} keyCode19+option seen {seen2}x; unswallowed input={v1:?}; swallowed input={v2:?}",
                                        if pass { "PASS" } else { "FAIL" }
                                    );
                                    exit(if pass { 0 } else { 1 });
                                });
                            });
                        },
                    );
                });
            });
        });
    });
    app.run();
}
