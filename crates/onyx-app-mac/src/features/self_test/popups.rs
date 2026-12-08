//! Checks for pop-up windows and `target=_blank` pages that keep `window.opener` (feature "popups").

use super::steps::{b, ctl, eval, got, open};
use super::*;
use crate::features::page_area::popup;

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
        step(F, "window.open with a size opens a small window", 100, || {
            // The script has no real click to ride on: let this page open windows by itself.
            let opener = with(|r| r.ids.get("popup-opener").copied());
            if let Some(p) = opener.and_then(|id| b().pages.borrow().get(id)) {
                p.set_automatic_popups(true);
            }
            eval("popup-click", "document.getElementById('b').click(); 'ok'");
            pass("clicked")
        }),
        step(F, "the window loads, has an opener and is small", 2500, || {
            let w = popup::windows();
            let Some((win, page)) = w.first() else {
                return fail("no popup window opened");
            };
            let size = win.frame().size;
            let title = child_title(page);
            let host = win.title().to_string();
            expect(
                title == "child opener=yes" && size.width < 700.0 && host == "127.0.0.1",
                format!("title {title:?}, {}x{}, window {host:?}", size.width, size.height),
                format!("title {title:?}, {}x{}, window {host:?}", size.width, size.height),
            )
        }),
        step(F, "the popup's message reaches the opener", 100, || {
            eval("popup-title", "document.title");
            pass("asked")
        }),
        step(F, "the opener received it", 300, || {
            let t = got("popup-title");
            expect(t == "got:hello", "got:hello", t)
        }),
        step(F, "a picture of the popup window", 200, || {
            let Some((win, _)) = popup::windows().into_iter().next() else {
                return fail("no popup window");
            };
            let dir = with(|r| r.dir.clone());
            if let Some(frame) = // SAFETY: a getter on a live view, on the main thread.
            win.contentView().and_then(|v| unsafe { v.superview() }) {
                snap::view(&frame, &dir.join("popup-window.png"));
            }
            pass("popup-window.png")
        }),
        step(F, "window.close from the page closes the popup", 100, || {
            eval("popup-bye", "window.w.postMessage('bye','*'); 'ok'");
            pass("sent")
        }),
        step(F, "the popup window is gone", 1500, || {
            let n = popup::windows().len();
            expect(n == 0, "closed", format!("{n} still open"))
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
