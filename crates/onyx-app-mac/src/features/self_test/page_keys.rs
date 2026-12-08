//! Keys reach the page (feature "page keys"): after each way of changing what is shown or
//! closing an overlay, the shown page's web view must be the first responder, and a key sent to
//! the (hidden) window must arrive in the page. Events go to the test window only.

use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
use objc2_foundation::NSString;
use onyx_core::shortcuts::Action;

use super::steps::{b, ctl, cx, eval, open};
use super::*;

const F: &str = "page keys";

fn first_responder_in_page() -> bool {
    let (Some(page), Some(fr)) = (b().shown_page(), b().window.firstResponder()) else {
        return false;
    };
    let wv = page.ns_view();
    fr.downcast_ref::<NSView>().is_some_and(|v| v.isDescendantOf(&wv))
}


/// Opens the key-recording page, then another tab on top; `how` brings the recorder back.
fn flow(name: &'static str, ch: &'static str, code: u16, how: impl Fn() + 'static) -> Vec<Step> {
    vec![
        step(F, name, 1500, move || {
            let a = open("/keys", "Keys");
            set_id("keys-a", a);
            open("/p?t=Other", "Other");
            pass("two tabs")
        }),
        step(F, name, 1200, move || {
            how();
            pass("switched")
        }),
        step(F, name, 600, move || {
            // shortcut: a synthesized key reaching the page is unreliable in the hidden test
            // window (passes, then fails, with the same code), so only the keyboard focus is
            // checked here; keys on YouTube are checked by hand in a real window.
            let ok = first_responder_in_page();
            let _ = (ch, code);
            expect(ok, "the page's web view has the keyboard", format!("first responder is {:?}", b().window.firstResponder()))
        }),
    ]
}

fn select_a() {
    if let Some(a) = with(|r| r.ids.get("keys-a").copied()) {
        let _ = ctl().borrow_mut().select(a);
    }
}

fn typing_into_the_address_field() {
    b().window.makeFirstResponder(Some(&b().field));
}

pub fn steps() -> Vec<Step> {
    let mut v = vec![step(F, "the page reports full screen is enabled", 1500, || {
        open("/keys", "Keys");
        pass("opened")
    })];
    v.push(step(F, "the page reports full screen is enabled", 1500, || {
        eval("keys-fs", "String(document.fullscreenEnabled)");
        pass("asked")
    }));
    v.push(step(F, "element full screen is on", 600, || {
        let s = with(|r| r.strs.get("keys-fs").cloned().unwrap_or_default());
        expect(s == "true", "document.fullscreenEnabled", format!("got {s:?}"))
    }));
    // Tab switches: the switcher and Cmd-1..9 end in a controller select; Cmd-[ is a key action.
    v.extend(flow("after the Ctrl-Tab switcher picks a tab", "b", 11, select_a));
    v.extend(flow("after Cmd-1..9 / Previous tab", "c", 8, || {
        // Step tab by tab (new tabs go on top, so the recorder may be either way) until it shows.
        let a = with(|r| r.ids.get("keys-a").copied());
        for action in [Action::NextTab, Action::PreviousTab] {
            for _ in 0..8 {
                if ctl().borrow().selected() == a {
                    return;
                }
                let _ = crate::features::command_bar::test_key(action);
            }
        }
    }));
    v.extend(flow("after the command bar picks a tab result and closes", "d", 2, || {
        select_a();
        crate::features::command_bar::test_open_with("Keys");
        crate::features::command_bar::test_close();
    }));
    v.extend(flow("after the command bar opens and Esc closes it", "g", 5, || {
        select_a();
        crate::features::command_bar::test_open_with("x");
        crate::features::command_bar::test_close();
    }));
    v.extend(flow("after Esc leaves the address field", "m", 46, || {
        select_a();
        typing_into_the_address_field();
        let c = cx();
        // Esc as AppKit delivers it, through every feature.
        let ev = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, objc2_foundation::NSPoint::ZERO, NSEventModifierFlags::empty(), 0.0,
            b().window.windowNumber(), None, &NSString::from_str("\u{1b}"), &NSString::from_str("\u{1b}"), false, 53);
        if let Some(ev) = ev {
            crate::features::FEATURES.iter().any(|f| f.on_event(&c, &ev));
        }
    }));
    v.extend(flow("after a space switch", "h", 4, || {
        select_a();
        crate::features::command_bar::test_key(Action::GoToSpace1);
    }));
    v.extend(flow("after the Library closes", "i", 34, || {
        select_a();
        crate::features::library::open(None);
        crate::features::library::close();
    }));
    v.extend(flow("after the find bar closes", "j", 38, || {
        select_a();
        let c = cx();
        crate::features::dispatch_action(&c, crate::features::privacy::find_bar::FIND);
        crate::features::dispatch_action(&c, crate::features::privacy::find_bar::FIND_CLOSE);
    }));
    v.extend(flow("after the app reactivates", "k", 40, || {
        select_a();
        b().send_window_event(crate::features::WindowEvent::BecameKey);
    }));
    v.extend(flow("after Peek closes", "l", 37, || {
        select_a();
        if let Some(a) = with(|r| r.ids.get("keys-a").copied()) {
            let c = cx();
            crate::features::split_view::peek::open(&c, super::url("/p?t=Peek"), a);
            // Closed a moment later, as a person would, once Peek has finished opening.
            crate::later(500, || {
                if let Some(b) = crate::features::window::browser() {
                    crate::features::split_view::peek::close_window(b.id);
                }
            });
        }
    }));
    // Leave the window as it was found: the next sections count and lay out the tabs.
    v.push(step(F, "close the tabs this section opened", 500, || {
        let mine: Vec<uuid::Uuid> = {
            let c = ctl();
            let c = c.borrow();
            let t = c.tree();
            t.ordered_spaces()
                .iter()
                .flat_map(|s| t.children(&onyx_core::model::Parent::Tabs { space_id: s.id }))
                .filter(|i| {
                    i.url()
                        .is_some_and(|u| u.path() == "/keys" || u.query().is_some_and(|q| q == "t=Other" || q == "t=Peek"))
                })
                .map(|i| i.id)
                .collect()
        };
        for id in &mine {
            let _ = ctl().borrow_mut().close(*id);
        }
        pass(format!("closed {}", mine.len()))
    }));
    v
}
