//! Spike: one WKWebExtensionController attached to two web views with different
//! WKWebsiteDataStore(forIdentifier:) stores. Does the content script run in both, see
//! each store's own cookie, and is chrome.storage shared between them?
#![allow(clippy::all, unused)]

use std::process::exit;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;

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
    let h = RcBlock::new(move |res: *mut AnyObject, _e: *mut NSError| {
        let s = unsafe { res.as_ref() }
            .and_then(|o| o.downcast_ref::<NSString>())
            .map(|s| s.to_string())
            .unwrap_or_default();
        cb(s);
    });
    unsafe { web.evaluateJavaScript_completionHandler(&NSString::from_str(js), Some(&h)) };
}

fn make_view(
    mtm: MainThreadMarker,
    controller: &WKWebExtensionController,
    store_id: &str,
    x: f64,
) -> (Retained<WKWebView>, Retained<NSWindow>) {
    unsafe {
        let uuid =
            NSUUID::initWithUUIDString(NSUUID::alloc(), &NSString::from_str(store_id)).unwrap();
        let config = WKWebViewConfiguration::new(mtm);
        config.setWebsiteDataStore(&WKWebsiteDataStore::dataStoreForIdentifier(&uuid, mtm));
        config.setWebExtensionController(Some(controller));
        let web = WKWebView::initWithFrame_configuration(
            mtm.alloc(),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 300.0)),
            &config,
        );
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            NSRect::new(NSPoint::new(x, 200.0), NSSize::new(400.0, 300.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window.setContentView(Some(&web));
        window.orderFront(None);
        (web, window)
    }
}

fn load(web: &WKWebView) {
    let url = NSURL::URLWithString(&NSString::from_str("https://example.com/")).unwrap();
    unsafe { web.loadRequest(&NSURLRequest::requestWithURL(&url)) };
}

const READ: &str = "document.documentElement.dataset.onyxSpike || 'none'";

fn fail(msg: &str) -> ! {
    println!("RESULT: FAIL {msg}");
    exit(1);
}

fn main() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let dir = format!("{}/ext", env!("CARGO_MANIFEST_DIR"));
    let ext_url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&dir), true);
    let done = RcBlock::new(move |ext: *mut WKWebExtension, err: *mut NSError| {
        let Some(ext) = (unsafe { Retained::retain(ext) }) else {
            let e = unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string());
            fail(&format!("extension did not load: {e:?}"));
        };
        unsafe {
            let ctx = WKWebExtensionContext::initForExtension(mtm.alloc(), &ext);
            // Grant the host permission the manifest asks for; without it no content script runs.
            ctx.setPermissionStatus_forMatchPattern(
                WKWebExtensionContextPermissionStatus::GrantedExplicitly,
                &WKWebExtensionMatchPattern::allURLsMatchPattern(mtm),
            );
            for p in ext.requestedPermissions().iter() {
                ctx.setPermissionStatus_forPermission(
                    WKWebExtensionContextPermissionStatus::GrantedExplicitly,
                    &p,
                );
            }
            let controller = WKWebExtensionController::init(mtm.alloc());
            if let Err(e) = controller.loadExtensionContext_error(&ctx) {
                fail(&format!(
                    "loadExtensionContext: {}",
                    e.localizedDescription()
                ));
            }
            let (wa, win_a) = make_view(
                mtm,
                &controller,
                "11111111-1111-1111-1111-111111111111",
                100.0,
            );
            let (wb, win_b) = make_view(
                mtm,
                &controller,
                "22222222-2222-2222-2222-222222222222",
                540.0,
            );
            load(&wa);
            load(&wb);
            let keep = (controller, ctx, ext.clone(), win_a, win_b);
            later(6.0, move || {
                let _keep = &keep;
                // Each store gets a different cookie, then A reloads alone, then B.
                eval(&wa, "document.cookie='store=A; path=/'; 1", |_| {});
                eval(&wb, "document.cookie='store=B; path=/'; 1", |_| {});
                let (wa2, wb2) = (wa.clone(), wb.clone());
                later(1.0, move || {
                    unsafe { wa2.reload() };
                    let (wa3, wb3) = (wa2.clone(), wb2.clone());
                    later(4.0, move || {
                        eval(&wa3, READ, move |a| {
                            println!("A saw: {a}");
                            unsafe { wb3.reload() };
                            let wb4 = wb3.clone();
                            let a = a.clone();
                            later(4.0, move || {
                                eval(&wb4, READ, move |b| {
                                    println!("B saw: {b}");
                                    let ran = a != "none"
                                        && b != "none"
                                        && a.contains("\"err\":null")
                                        && b.contains("\"err\":null");
                                    let own = a.contains("\"cookie\":\"store=A\"")
                                        && b.contains("\"cookie\":\"store=B\"");
                                    // B's `prev` holds A's marker only if chrome.storage is shared.
                                    let shared = b.contains("\"prev\":\"store=A");
                                    println!(
                                        "RESULT: {} script_ran_in_both={ran} each_sees_own_cookie={own} chrome.storage_shared_across_stores={shared}",
                                        if ran && own { "PASS" } else { "FAIL" }
                                    );
                                    exit(if ran && own { 0 } else { 1 });
                                });
                            });
                        });
                    });
                });
            });
        }
    });
    unsafe { WKWebExtension::extensionWithResourceBaseURL_completionHandler(&ext_url, &done, mtm) };
    // Keep the completion block alive for the whole run.
    std::mem::forget(done);
    app.run();
}
