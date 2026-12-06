//! Checks that Onyx looks and works right on a Mac that is not the author's: appearance,
//! accessibility settings, a fresh data folder, window sizes and scale, the system language.
//! The system's own accessibility answers are replaced inside this process only.

use std::sync::atomic::{AtomicBool, Ordering};

use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::sel;
use serde_json::json;

use super::steps::{b, cx};
use super::*;

static REDUCE_TRANSPARENCY: AtomicBool = AtomicBool::new(false);
static INCREASE_CONTRAST: AtomicBool = AtomicBool::new(false);
static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

unsafe extern "C-unwind" fn reduce_transparency(_: *mut AnyObject, _: Sel) -> bool {
    REDUCE_TRANSPARENCY.load(Ordering::SeqCst)
}
unsafe extern "C-unwind" fn increase_contrast(_: *mut AnyObject, _: Sel) -> bool {
    INCREASE_CONTRAST.load(Ordering::SeqCst)
}
unsafe extern "C-unwind" fn reduce_motion(_: *mut AnyObject, _: Sel) -> bool {
    REDUCE_MOTION.load(Ordering::SeqCst)
}

/// Makes this process's NSWorkspace answer the three display-accessibility questions from the
/// flags above (once), so the checks can switch them without touching the system setting.
fn install_accessibility_overrides() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        type Getter = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> bool;
        for (s, f) in [
            (sel!(accessibilityDisplayShouldReduceTransparency), reduce_transparency as Getter),
            (sel!(accessibilityDisplayShouldIncreaseContrast), increase_contrast as Getter),
            (sel!(accessibilityDisplayShouldReduceMotion), reduce_motion as Getter),
        ] {
            if let Some(m) = objc2::class!(NSWorkspace).instance_method(s) {
                // SAFETY: the replacement has the getter's signature (object, selector -> BOOL).
                unsafe { m.set_implementation(std::mem::transmute::<Getter, Imp>(f)) };
            }
        }
    });
}

/// Turns the three accessibility settings on or off for this process and tells the app the
/// display settings changed, as the system does.
fn set_accessibility(transparency: bool, contrast: bool, motion: bool) {
    install_accessibility_overrides();
    REDUCE_TRANSPARENCY.store(transparency, Ordering::SeqCst);
    INCREASE_CONTRAST.store(contrast, Ordering::SeqCst);
    REDUCE_MOTION.store(motion, Ordering::SeqCst);
    let center = objc2_app_kit::NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: posting a named notification on the workspace's center, on the main thread.
    unsafe {
        center.postNotificationName_object(
            objc2_app_kit::NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
            None,
        );
    }
}

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(look());
    v.extend(sizes());
    v.extend(no_browsers());
    v
}

fn look() -> Vec<Step> {
    vec![
        step("macs", "fresh data folder, first look", 3000, || {
            shot("macs-01-fresh");
            pass("picture taken")
        }),
        step("macs", "tour closed", 300, || {
            crate::features::import_tour::welcome::dismiss();
            pass("dismissed")
        }),
        step("macs", "default window after the tour, system appearance", 1200, || {
            shot("macs-02-default");
            pass("picture taken")
        }),
        step("macs", "light", 100, || {
            crate::features::settings_ui::set(&cx(), "ui.appearance", json!("light"));
            pass("light")
        }),
        step("macs", "light picture", 800, || {
            shot("macs-03-light");
            pass("picture taken")
        }),
        step("macs", "dark", 100, || {
            crate::features::settings_ui::set(&cx(), "ui.appearance", json!("dark"));
            pass("dark")
        }),
        step("macs", "dark picture", 800, || {
            shot("macs-04-dark");
            pass("picture taken")
        }),
        step("macs", "dark with reduce transparency and increase contrast", 100, || {
            set_accessibility(true, true, true);
            pass("on")
        }),
        step("macs", "dark accessibility picture", 800, || {
            shot("macs-05-dark-a11y");
            pass("picture taken")
        }),
        step("macs", "light with reduce transparency and increase contrast", 100, || {
            crate::features::settings_ui::set(&cx(), "ui.appearance", json!("light"));
            pass("light")
        }),
        step("macs", "light accessibility picture", 800, || {
            shot("macs-06-light-a11y");
            let _ = b();
            set_accessibility(false, false, false);
            pass("picture taken")
        }),
    ]
}

fn resize(w: f64, h: f64) {
    b().window.setContentSize(objc2_foundation::NSSize::new(w, h));
}

fn sizes() -> Vec<Step> {
    vec![
        step("macs", "small window 1024x640", 100, || {
            crate::features::settings_ui::set(&cx(), "ui.appearance", json!("dark"));
            resize(1024.0, 640.0);
            pass("resized")
        }),
        step("macs", "small window picture", 900, || {
            shot("macs-07-1024x640");
            resize(560.0, 380.0);
            pass("picture taken")
        }),
        step("macs", "tiny window picture", 900, || {
            shot("macs-08-560x380");
            resize(3000.0, 1900.0);
            pass("picture taken")
        }),
        step("macs", "very large window picture", 900, || {
            shot("macs-09-3000x1900");
            resize(1280.0, 800.0);
            pass("picture taken")
        }),
    ]
}

/// The text of the first element matching `css` in the welcome tour's page.
fn tour_text(css: &str) -> Option<String> {
    use objc2_app_kit::NSView;
    fn find(v: &NSView, out: &mut Vec<objc2::rc::Retained<objc2_web_kit::WKWebView>>) {
        if let Some(w) = v.downcast_ref::<objc2_web_kit::WKWebView>() {
            out.push(objc2::Message::retain(w));
        }
        for s in v.subviews().iter() {
            find(&s, out);
        }
    }
    let mut views = Vec::new();
    let root = b().window.contentView()?;
    find(&root, &mut views);
    for w in views {
        let js = format!("(document.querySelector('{css}')||{{}}).textContent||''");
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None::<String>));
        let s2 = slot.clone();
        let block = block2::RcBlock::new(move |r: *mut objc2::runtime::AnyObject, _e: *mut objc2_foundation::NSError| {
            // SAFETY: WebKit passes the script's result object or nil.
            *s2.borrow_mut() = unsafe { r.as_ref() }.and_then(|o| o.downcast_ref::<objc2_foundation::NSString>()).map(|s| s.to_string());
        });
        // SAFETY: the block lives until WebKit calls it on the main thread.
        unsafe { w.evaluateJavaScript_completionHandler(&objc2_foundation::NSString::from_str(&js), Some(&block)) };
        // The answer arrives on a later turn of the run loop: spin it briefly.
        for _ in 0..50 {
            if slot.borrow().is_some() {
                break;
            }
            objc2_foundation::NSRunLoop::currentRunLoop().runUntilDate(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.02));
        }
        if let Some(t) = slot.borrow().clone().filter(|t| !t.is_empty()) {
            return Some(t);
        }
    }
    None
}

fn no_browsers() -> Vec<Step> {
    use crate::features::import_tour::welcome;
    vec![
        step("macs", "the tour again, on a Mac with no other browser", 100, || {
            welcome::show(cx(), true);
            pass("tour shown")
        }),
        step("macs", "an empty browser list changes the import scene's text", 2500, || {
            welcome::post(&onyx_onboarding::msg::Outbound::Browsers { browsers: vec![] });
            pass("sent an empty list")
        }),
        step("macs", "the import scene does not claim it found browsers", 800, || {
            let lede = tour_text("#scene-import .lede").unwrap_or_default();
            let button = tour_text("#importBtn").unwrap_or_default();
            welcome::dismiss();
            expect(
                !lede.contains("We found") && lede.contains("no other browser") && button == "Nothing to import",
                format!("{lede:?} / {button:?}"),
                format!("lede {lede:?}, button {button:?}"),
            )
        }),
    ]
}
