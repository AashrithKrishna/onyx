//! Section "passwords fixes": the page script reports the form's real submission target (a
//! `<base href>` injected into the page moves it) and a form submitted by the page's own
//! `requestSubmit()` with no person involved produces no save candidate. Made-up values only.

use std::cell::RefCell;
use std::rc::Rc;

use uuid::Uuid;

use super::steps::{b, eval, open};
use super::*;
use crate::features::passwords::script::{Callbacks, Frame, FormInfo, SaveCandidate, WORLD, install};

const F: &str = "passwords fixes";

#[derive(Default)]
struct Seen {
    /// The action of the newest forms message.
    action: Option<String>,
    msgs: usize,
    saves: usize,
}

thread_local! {
    static SEEN: RefCell<Seen> = RefCell::new(Seen::default());
    static KEEP: RefCell<Vec<onyx_engine_webkit::TweakScripts>> = const { RefCell::new(Vec::new()) };
}

struct Rec;
impl Callbacks for Rec {
    fn form_present(&self, _t: Uuid, _f: &Frame, forms: &[FormInfo]) {
        SEEN.with(|s| {
            let mut s = s.borrow_mut();
            s.action = forms.first().map(|f| f.action_host.clone());
            s.msgs += 1;
        });
    }
    fn save_candidate(&self, _t: Uuid, _f: &Frame, _c: SaveCandidate) {
        SEEN.with(|s| s.borrow_mut().saves += 1);
    }
}

/// Stands in for a person: marks "a real pointer or key event just happened" in `frame`'s
/// isolated world (the page cannot reach that world).
pub fn touch(page: &onyx_engine_webkit::WebKitPage, frame: &objc2_web_kit::WKFrameInfo) {
    page.call_async_js_in_frame(frame, WORLD, "globalThis.__onyxPw.lastUser = performance.now(); return 1;", &[], Box::new(|_| {}));
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "the login form page opens", 100, || {
            open("/login-form", "Sign in");
            pass("opened")
        }),
        step(F, "the script is installed and the page reloaded", 1500, || {
            SEEN.with(|s| *s.borrow_mut() = Seen::default());
            let page = b().shown_page().expect("page");
            let tab = super::steps::ctl().borrow().selected().expect("selected");
            let table = install(&page, tab, Rc::new(Rec));
            KEEP.with(|k| k.borrow_mut().push(table));
            eval("pwfix-reload", "location.reload(); 'ok'");
            pass("armed")
        }),
        step(F, "a form that posts to its own site reports no foreign action", 2000, || {
            SEEN.with(|s| {
                let a = s.borrow().action.clone();
                expect(a.as_deref() == Some(""), "empty action", format!("{a:?}"))
            })
        }),
        step(F, "an injected <base href> moves the action and is reported as another site", 100, || {
            eval("pwfix-base", "const e=document.createElement('base'); e.href='https://evil.test/'; document.head.appendChild(e); document.querySelector('form').action");
            pass("injected")
        }),
        step(F, "the form now reports the evil origin", 2000, || {
            SEEN.with(|s| {
                let a = s.borrow().action.clone();
                expect(a.as_deref() == Some("https://evil.test"), "https://evil.test", format!("{a:?} msgs {} main-world action {:?}", s.borrow().msgs, super::steps::got("pwfix-base")))
            })
        }),
        step(F, "a page-made requestSubmit() with no person involved", 100, || {
            eval(
                "pwfix-forge",
                "document.querySelector('base').remove(); document.querySelector('[name=username]').value='forged'; document.querySelector('[name=password]').value='pw-forged'; document.querySelector('form').requestSubmit(); 'ok'",
            );
            pass("submitted")
        }),
        step(F, "makes no save candidate", 1800, || {
            let n = SEEN.with(|s| s.borrow().saves);
            expect(n == 0, "no save", format!("{n} saves"))
        }),
    ]
}
