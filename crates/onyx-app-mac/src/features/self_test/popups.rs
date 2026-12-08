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
            let id = open("/popup-opener", "Opener");
            set_id("popup-opener", id);
            pass("opened")
        }),
        step(F, "window.open with a size (a sign-in pop-up)", 100, || {
            // The script has no real click to ride on: let this page open windows by itself
            // (after its load, which re-applies the pop-up blocker), then click.
            let opener = with(|r| r.ids.get("popup-opener").copied());
            if let Some(p) = opener.and_then(|id| b().pages.borrow().get(id)) {
                p.set_automatic_popups(true);
            }
            eval("popup-click", "(function c(){var e=document.getElementById('b'); if(e) e.click(); else setTimeout(c,100)})(); 'ok'");
            pass("clicked")
        }),
        step(F, "the sign-in page opens as a tab with an opener and talks back", 2500, || {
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
        }),
        step(F, "the opener tells it to close", 100, || {
            let opener = with(|r| r.ids.get("popup-opener").copied());
            if let Some(p) = opener.and_then(|id| b().pages.borrow().get(id)) {
                // SAFETY: a script run on the main thread.
                unsafe {
                    p.web_view().evaluateJavaScript_completionHandler(
                        &objc2_foundation::NSString::from_str("window.w.postMessage('bye','*'); 'ok'"),
                        None,
                    )
                };
            }
            pass("sent")
        }),
        step(F, "the sign-in tab closed itself and the opener is back", 1500, || {
            let opener = with(|r| r.ids.get("popup-opener").copied());
            let sel = ctl().borrow().selected();
            expect(sel == opener, "back on the opener", format!("selected {sel:?}"))
        }),
        step(F, "window.open without a size opens a tab whose opener works", 100, || {
            eval("popup-reset", "document.title='reset'; document.getElementById('b2').click(); 'ok'");
            pass("clicked")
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
        }),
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
