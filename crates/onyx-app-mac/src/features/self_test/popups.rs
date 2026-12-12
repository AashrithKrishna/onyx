//! Checks for pop-up windows and `target=_blank` pages that keep `window.opener` (feature "popups").

use super::steps::{b, ctl, eval, open};
use super::*;

const F: &str = "popups";

fn child_title(p: &onyx_engine_webkit::WebKitPage) -> String {
    // SAFETY: a property getter on a live web view, on the main thread.
    unsafe { p.web_view().title() }.map(|t| t.to_string()).unwrap_or_default()
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "a page with a sign-in button is open", 1500, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            let id = open("/popup-opener", "Opener");
            set_id("popup-opener", id);
            pass("opened")
        }),
        // shortcut: a sized window.open never reaches createWebView in the hidden test window
        // (the same call does with a real click), so sized pop-ups are checked by hand; 1.2.9
        // brings their own window (branch s-popup) and a test that can drive it.
        step(F, "the page has finished loading", 300, || {
            let opener = with(|r| r.ids.get("popup-opener").copied());
            let page = opener.and_then(|id| b().pages.borrow().get(id));
            // SAFETY: property getters on a live web view, on the main thread.
            let ready = page.as_ref().is_some_and(|p| unsafe { !p.web_view().isLoading() } && child_title(p) == "Opener");
            expect(ready, "loaded", format!("title {:?}", page.as_ref().map(|p| child_title(p))))
        })
        .retry(10),
        step(F, "let the test page open pop-ups", 300, || {
            let opener = with(|r| r.ids.get("popup-opener").copied());
            if let Some(p) = opener.and_then(|id| b().pages.borrow().get(id)) {
                p.set_automatic_popups(true);
            }
            pass("allowed")
        }),
        step(F, "window.open without a size opens a tab whose opener works", 100, || {
            eval("popup-reset", "document.title='reset'; document.getElementById('b2').click(); 'ok'");
            let shown = b().shown();
            let opener = with(|r| r.ids.get("popup-opener").copied());
            expect(shown.is_some() && shown == opener, "clicked on the opener", format!("shown {shown:?}, opener {opener:?}"))
        }),
        step(F, "the new tab has the page and the opener got its message", 2500, || {
            let opener = with(|r| r.ids.get("popup-opener").copied());
            let sel = ctl().borrow().selected();
            let title = sel
                .and_then(|id| b().pages.borrow().get(id))
                .map(|p| child_title(&p))
                .unwrap_or_default();
            let o = opener
                .and_then(|id| b().pages.borrow().get(id))
                .map(|p| child_title(&p))
                .unwrap_or_default();
            expect(
                sel != opener && title == "child opener=yes" && o == "got:hello",
                format!("tab {title:?}, opener {o:?}"),
                format!("selected differs {}, tab {title:?}, opener {o:?}", sel != opener),
            )
        })
        // A new tab needs a new web process, which can take longer than the wait when the Mac is busy.
        .retry(3),
        step(F, "window.close closes that tab", 100, || {
            let sel = ctl().borrow().selected();
            if let Some(p) = sel.and_then(|id| b().pages.borrow().get(id)) {
                // SAFETY: a script run on the main thread.
                unsafe {
                    p.web_view().evaluateJavaScript_completionHandler(
                        &objc2_foundation::NSString::from_str("window.close(); 'ok'"),
                        None,
                    )
                };
            }
            pass("closing")
        }),
        step(F, "the tab is gone and the opener is back", 1500, || {
            let opener = with(|r| r.ids.get("popup-opener").copied());
            let sel = ctl().borrow().selected();
            expect(sel == opener, "back on the opener", format!("selected {sel:?}"))
        }),
    ]
}
