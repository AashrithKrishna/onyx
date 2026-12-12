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
pub(super) fn set_accessibility(transparency: bool, contrast: bool, motion: bool) {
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
    v.extend(profile_choice());
    v.extend(settings_window());
    v.extend(language());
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
    tour_eval(&format!("(document.querySelector('{css}')||{{}}).textContent||''"))
}

/// The string a script returns in the welcome tour's page.
fn tour_eval(js: &str) -> Option<String> {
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
        let js = js.to_owned();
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

fn profile_choice() -> Vec<Step> {
    use crate::features::import_tour::welcome;
    vec![
        step("macs", "the tour's import scene offers a browser's profiles", 100, || {
            welcome::show(cx(), false);
            pass("tour shown")
        }),
        step("macs", "the import scene is opened", 3000, || {
            tour_eval("show(ORDER.indexOf('import'), 1, false); ''");
            pass("scene opened")
        }),
        step("macs", "the profile choice lists both profiles, the last used ticked", 800, || {
            // A hidden window runs no animation frames: settle the scene so the picture shows it.
            tour_eval("const st = document.createElement('style'); st.textContent = '*{transition:none!important;animation:none!important}.scene.on .rise,.scene.on h2,.scene.on .lede,.bcard{opacity:1!important;transform:none!important}'; document.head.appendChild(st); SC.forEach((s, k) => { s.classList.toggle('on', k === cur); s.inert = k !== cur; s.classList.remove('out'); }); ''");
            shot("tour-import-profiles");
            let panel = tour_text("#profilePanel").unwrap_or_default();
            let ticked = tour_eval("[...document.querySelectorAll('#profilePanel input')].map(i => i.checked).join()").unwrap_or_default();
            welcome::dismiss();
            expect(
                panel.contains("Chrome profiles") && panel.contains("Personal") && panel.contains("Work") && ticked == "false,true",
                format!("{panel:?} ticked {ticked}"),
                format!("panel {panel:?}, ticked {ticked}"),
            )
        }),
    ]
}

fn settings_window() -> Vec<Step> {
    vec![
        step("macs", "Settings open, light", 100, || {
            crate::features::settings_ui::set(&cx(), "ui.appearance", json!("light"));
            crate::features::dispatch_action(&cx(), "settings.open");
            pass("opened")
        }),
        step("macs", "Settings light picture", 1200, || {
            shot("macs-10-settings-light");
            crate::features::settings_ui::set(&cx(), "ui.appearance", json!("dark"));
            pass("taken")
        }),
        step("macs", "Settings dark picture, then with accessibility settings", 1000, || {
            shot("macs-11-settings-dark");
            set_accessibility(true, true, false);
            pass("taken")
        }),
        step("macs", "Settings dark with reduce transparency and increase contrast", 1000, || {
            shot("macs-12-settings-dark-a11y");
            set_accessibility(false, false, false);
            if let Some(w) = ui::window_titled("Settings") {
                w.close();
            }
            pass("taken")
        }),
    ]
}

fn language() -> Vec<Step> {
    vec![
        step("macs", "the Mac's language and region reach dates, the translate default and typed numbers", 200, || {
            let first = objc2_foundation::NSLocale::preferredLanguages().iter().next().map(|l| l.to_string()).unwrap_or_default();
            let when = crate::features::privacy::adlists::when(1_796_000_000);
            let target = crate::features::translate::system_language_name();
            let default = cx()
                .settings
                .borrow()
                .value_json("translate.target_language")
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let comma = crate::features::settings_ui::present::parse_number("1,5", 0.0, 2.0, false);
            eprintln!("self-test: macs language {first:?}: date {when:?}, translate into {target:?}, \"1,5\" is {comma:?}");
            expect(
                when.chars().any(|c| c.is_ascii_digit() || !c.is_ascii()) && target == default && comma == Ok(Some(1.5)),
                format!("{first}: {when} / {target}"),
                format!("language {first:?}: date {when:?}, translate target {target:?} vs setting {default:?}, comma number {comma:?}"),
            )
        }),
    ]
}
