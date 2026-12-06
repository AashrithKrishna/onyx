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
