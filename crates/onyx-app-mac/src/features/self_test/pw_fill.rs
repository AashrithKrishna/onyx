//! Section "passwords fill": the page script reports forms without values, fill only touches
//! visible fields of the frame it is aimed at, refuses a wrong origin or nonce, a page's own
//! focus() never asks for the fill menu, and a submit reports its values once from the origin
//! WebKit gives. Only made-up values.

use std::cell::RefCell;
use std::rc::Rc;

use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use super::steps::{b, eval, got, open};
use super::*;
use crate::features::passwords::script::{
    Callbacks, FieldKind, FillOutcome, Frame, FormInfo, FormKind, Rect, SaveCandidate, fill, install,
};

const F: &str = "passwords fill";

#[derive(Default)]
struct Seen {
    /// (port, is_main, kinds) per forms message.
    forms: Vec<(i64, bool, Vec<FormKind>)>,
    menus: usize,
    /// Save candidates that carried an old password (none should).
    olds: usize,
    /// (port, username, password)
    saves: Vec<(i64, String, String)>,
    /// The frame of each forms message, newest last.
    frames: Vec<Frame>,
    out: Option<FillOutcome>,
}

thread_local! {
    static SEEN: RefCell<Seen> = RefCell::new(Seen::default());
    static KEEP: RefCell<Vec<onyx_engine_webkit::TweakScripts>> = const { RefCell::new(Vec::new()) };
}

struct Rec;
impl Callbacks for Rec {
    fn form_present(&self, _t: Uuid, f: &Frame, forms: &[FormInfo]) {
        SEEN.with(|s| {
            let mut s = s.borrow_mut();
            s.forms.push((f.origin.port, f.origin.is_main_frame, forms.iter().map(|x| x.kind).collect()));
            s.frames.push(f.clone());
        });
    }
    fn fill_menu_wanted(&self, _t: Uuid, _f: &Frame, _k: FieldKind, _r: Rect, _auto: bool) {
        SEEN.with(|s| s.borrow_mut().menus += 1);
    }
    fn save_candidate(&self, _t: Uuid, f: &Frame, c: SaveCandidate) {
        SEEN.with(|s| {
            let mut s = s.borrow_mut();
            s.olds += usize::from(c.old_password.is_some());
            s.saves.push((
                f.origin.port,
                c.username.expose_secret().to_owned(),
                c.password.expose_secret().to_owned(),
            ))
        });
    }
}

/// Starts a clean recording, installs the script on the shown page and reloads it.
fn arm() {
    SEEN.with(|s| *s.borrow_mut() = Seen::default());
    let page = b().shown_page().expect("page");
    let tab = super::steps::ctl().borrow().selected().expect("selected");
    let table = install(&page, tab, Rc::new(Rec));
    KEEP.with(|k| k.borrow_mut().push(table));
    eval("pw-reload", "location.reload(); 'ok'");
}

fn origin_of(port: i64) -> String {
    format!("http://127.0.0.1:{port}")
}

/// Fills the newest frame that reported a form, with the given expected origin and nonce.
fn try_fill(expected: Option<String>, nonce: Option<&str>, port: Option<i64>) {
    SEEN.with(|s| s.borrow_mut().out = None);
    let page = b().shown_page().expect("page");
    let frame = SEEN
        .with(|s| s.borrow().frames.iter().rev().find(|f| port.is_none_or(|p| f.origin.port == p)).cloned())
        .expect("a frame that reported a form");
    let expected = expected.unwrap_or_else(|| frame.origin_string());
    let nonce = nonce.map_or_else(|| frame.nonce.clone(), str::to_owned);
    fill(
        &page,
        &frame.info,
        &expected,
        &nonce,
        &SecretString::from("ash".to_owned()),
        &SecretString::from("pw-test-1".to_owned()),
        false,
        Box::new(|o| SEEN.with(|s| s.borrow_mut().out = Some(o))),
    );
}

fn outcome() -> String {
    SEEN.with(|s| s.borrow().out.as_ref().map_or("<none>".into(), |o| {
        format!("ok={} reason={:?} filled={:?}", o.ok, o.reason, o.filled)
    }))
}

fn refused(reason: &str) -> Outcome {
    SEEN.with(|s| {
        let s = s.borrow();
        let o = s.out.as_ref();
        expect(
            o.is_some_and(|o| !o.ok && o.reason.as_deref() == Some(reason) && o.filled.is_empty()),
            format!("refused: {reason}"),
            format!("outcome {}", outcome()),
        )
    })
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "the login form page opens", 100, || {
            open("/login-form", "Sign in");
            pass("opened")
        }),
        step(F, "the script is installed and the page reloaded", 1500, || {
            arm();
            pass("armed")
        }),
        step(F, "the form is reported once, from the page's own origin, as a login with a username", 2000, || {
            let port = with(|r| r.port) as i64;
            SEEN.with(|s| {
                let s = s.borrow();
                expect(
                    s.forms.len() == 1 && s.forms[0] == (port, true, vec![FormKind::Login]) && s.saves.is_empty(),
                    "one login form",
                    format!("forms {:?}, saves {}", s.forms, s.saves.len()),
                )
            })
        }),
        step(F, "typing in the form sends no values (only a form report may change)", 100, || {
            eval("pw-type", "document.querySelector('[name=password]').value='typed-secret-9'; document.querySelector('[name=username]').value='typed-user-9'; 'ok'");
            pass("typed")
        }),
        step(F, "a page-triggered focus and a synthetic click do not ask for the fill menu", 100, || {
            eval("pw-focus", "const p=document.querySelector('[name=password]'), u=document.querySelector('[name=username]'); u.focus(); p.focus(); p.click(); u.click(); 'ok'");
            pass("focused")
        }),
        step(F, "no fill menu was requested and nothing was saved", 800, || {
            SEEN.with(|s| {
                let s = s.borrow();
                expect(s.menus == 0 && s.saves.is_empty(), "no menu, no save", format!("menus {}, saves {}", s.menus, s.saves.len()))
            })
        }),
        step(F, "reload to clear the typed values", 100, || {
            eval("pw-reload2", "location.reload(); 'ok'");
            pass("reloading")
        }),
        step(F, "a fill with the wrong nonce is sent", 1500, || {
            try_fill(None, Some("00000000000000000000000000000000"), None);
            pass("sent")
        }),
        step(F, "the wrong nonce is refused", 800, || refused("nonce")),
        step(F, "a fill with the wrong origin is sent", 100, || {
            try_fill(Some("http://127.0.0.1:1".into()), None, None);
            pass("sent")
        }),
        step(F, "the wrong origin is refused", 800, || refused("origin")),
        step(F, "the refused fills left the fields empty", 100, || {
            eval("pw-empty", "document.querySelector('[name=username]').value + '|' + document.querySelector('[name=password]').value");
            pass("asked")
        }),
        step(F, "both fields are empty", 600, || {
            let g = got("pw-empty");
            expect(g == "|", "empty", format!("got {g:?}"))
        }),
        step(F, "a fill with the right origin and nonce is sent", 100, || {
            try_fill(None, None, None);
            pass("sent")
        }),
        step(F, "it filled the username and password", 800, || {
            eval("pw-filled", "document.querySelector('[name=username]').value + '|' + document.querySelector('[name=password]').value");
            SEEN.with(|s| {
                let ok = s.borrow().out.as_ref().is_some_and(|o| o.ok && o.filled == ["user", "pass"]);
                expect(ok, "filled", format!("outcome {}", outcome()))
            })
        }),
        step(F, "the page sees the values", 600, || {
            let g = got("pw-filled");
            expect(g == "ash|pw-test-1", "ash|pw-test-1", format!("got {g:?}"))
        }),
        step(F, "submitting the form is a real click", 100, || {
            // A page-made click makes a "trusted" submit, so a save needs a person just before:
            // mark one in the frame's isolated world, then click.
            let page = b().shown_page().expect("page");
            if let Some(f) = SEEN.with(|s| s.borrow().frames.iter().rev().find(|f| f.origin.is_main_frame).cloned()) {
                super::pw_fix::touch(&page, &f.info);
            }
            eval("pw-submit", "document.querySelector('button').click(); 'ok'");
            pass("clicked")
        }),
        step(F, "the save candidate arrives once with the right origin, port included", 2000, || {
            let port = with(|r| r.port) as i64;
            SEEN.with(|s| {
                let s = s.borrow();
                expect(
                    s.olds == 0 && s.saves == vec![(port, "ash".to_owned(), "pw-test-1".to_owned())],
                    format!("one save from {}", origin_of(port)),
                    format!("saves {}: {:?}", s.saves.len(), s.saves.iter().map(|x| x.0).collect::<Vec<_>>()),
                )
            })
        }),
        step(F, "the hidden-trap page opens", 100, || {
            open("/hidden-trap", "Hidden trap");
            pass("opened")
        }),
        step(F, "the script is installed on it", 1500, || {
            arm();
            pass("armed")
        }),
        step(F, "its one visible form is reported", 2000, || {
            SEEN.with(|s| {
                let s = s.borrow();
                expect(
                    s.forms.last().is_some_and(|f| f.2 == [FormKind::Login]),
                    "one login form",
                    format!("forms {:?}", s.forms),
                )
            })
        }),
        step(F, "fill goes in", 100, || {
            try_fill(None, None, None);
            pass("sent")
        }),
        step(F, "the visible fields are filled and the three hidden password fields stay empty", 800, || {
            eval("pw-trap", "[...document.querySelectorAll('input')].map(e => e.name + '=' + e.value).join(',')");
            pass("asked")
        }),
        step(F, "only username and password have values", 600, || {
            let g = got("pw-trap");
            expect(
                g == "username=ash,password=pw-test-1,trap1=,trap2=,trap3=",
                "visible filled, hidden empty",
                format!("got {g:?}"),
            )
        }),
        step(F, "the cross-origin iframe page opens", 100, || {
            let port2 = with(|r| r.port2);
            open(&format!("/login-iframe?p={port2}"), "Framed sign in");
            pass("opened")
        }),
        step(F, "the script is installed on it", 1500, || {
            arm();
            pass("armed")
        }),
        step(F, "only the iframe reports a form, as a sub-frame of the second origin", 2500, || {
            let port2 = with(|r| r.port2) as i64;
            SEEN.with(|s| {
                let s = s.borrow();
                expect(
                    s.forms.len() == 1 && s.forms[0] == (port2, false, vec![FormKind::Login]),
                    "iframe form from port2",
                    format!("forms {:?}", s.forms),
                )
            })
        }),
        step(F, "a fill into the iframe that expects the top page's origin is sent", 100, || {
            let port = with(|r| r.port) as i64;
            try_fill(Some(origin_of(port)), None, None);
            pass("sent")
        }),
        step(F, "the iframe refuses it and stays empty", 800, || refused("origin")),
        step(F, "a fill into the iframe that expects its own origin is sent", 100, || {
            try_fill(None, None, None);
            pass("sent")
        }),
        step(F, "it is filled when the origin is its own", 800, || {
            SEEN.with(|s| {
                let ok = s.borrow().out.as_ref().is_some_and(|o| o.ok);
                expect(ok, "filled", format!("outcome {}", outcome()))
            })
        }),
    ]
}
