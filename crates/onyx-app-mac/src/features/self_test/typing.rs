//! Typing reaches a page's text box, wherever the page built it: real key events sent to the
//! hidden window's page, into a plain box and into boxes inside open and closed shadow trees
//! (chat widgets), with "find as you type" off and on. Events go to the test window only.

use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_foundation::{NSPoint, NSString};
use serde_json::json;

use super::steps::{b, ctl, cx, eval, got, open};
use super::*;

const F: &str = "typing";

/// One key, down and up, to the shown page's view.
pub(super) fn key(ch: &str, code: u16) {
    let Some(page) = b().shown_page() else { return };
    let v = page.ns_view();
    b().window.makeFirstResponder(Some(&v));
    for ty in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let ev = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            ty, NSPoint::ZERO, NSEventModifierFlags::empty(), 0.0, b().window.windowNumber(), None,
            &NSString::from_str(ch), &NSString::from_str(ch), false, code);
        if let Some(ev) = ev {
            b().window.sendEvent(&ev);
        }
    }
}

fn find_open() -> bool {
    crate::features::privacy::nav_ui(b().id).is_some_and(|ui| ui.find.is_open())
}

/// A fresh page, "hi" typed into `which`: it is in the box, find stayed shut, and the tab counts
/// as having unsent typing (so it is never put to sleep with it).
fn into(which: &'static str, setting: bool) -> Vec<Step> {
    let name = move |s: &str| -> &'static str {
        Box::leak(format!("{s} ({which} box, find as you type {})", if setting { "on" } else { "off" }).into_boxed_str())
    };
    vec![
        step(F, name("open a page"), 900, move || {
            crate::features::settings_ui::set(&cx(), "page.find_as_you_type", json!(setting));
            set_id("typing", open("/typing", "Typing"));
            pass("opened")
        }),
        step(F, name("the box is ready"), 300, move || {
            let ready = got("ty") == "yes";
            eval("ty", &format!("if(document.readyState==='complete'&&window.boxes){{boxes.{which}.focus();'yes'}}else 'no'"));
            expect(ready, "focused", "still loading")
        })
        .retry(15),
        step(F, name("type h, i"), 500, || {
            key("h", 4);
            key("i", 34);
            eval("ty", "'-'");
            pass("sent")
        }),
        step(F, name("the box has what was typed"), 300, move || {
            let v = got("ty");
            eval("ty", &format!("boxes.{which}.value"));
            let id = with(|r| r.ids.get("typing").copied());
            let unsent = id.is_some_and(|id| !b().pages.borrow().sleepable_if_hidden(id));
            expect(
                v == "hi" && !find_open() && unsent,
                "\"hi\", find shut, kept awake",
                format!("box {v:?}, find open {}, kept awake {unsent}", find_open()),
            )
        })
        .retry(6),
        step(F, name("close it"), 100, || {
            if let Some(id) = with(|r| r.ids.get("typing").copied()) {
                let _ = ctl().borrow_mut().close(id);
            }
            pass("closed")
        }),
    ]
}

pub fn steps() -> Vec<Step> {
    let mut v = vec![step(F, "no welcome tour in the way", 100, || {
        if crate::features::import_tour::welcome::is_showing() {
            crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
        }
        pass("clear")
    })];
    for setting in [false, true] {
        for which in ["plain", "open", "closed"] {
            v.extend(into(which, setting));
        }
    }
    v.push(step(F, "put the setting back", 100, || {
        crate::features::settings_ui::set(&cx(), "page.find_as_you_type", json!(false));
        pass("off")
    }));
    v
}
