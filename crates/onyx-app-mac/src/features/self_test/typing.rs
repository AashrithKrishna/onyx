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

/// Everything a person can do to a page, sent to everything a page can be made of: with the
/// settings Onyx ships, nothing Onyx adds may cancel any of it. Names what was cancelled.
const CANCELLED: &str = r##"(() => {
  const host = document.createElement('div');
  host.innerHTML = '<div id=d>text</div><a id=a href="#x">link</a><button id=b type=button>b</button><input id=i><input id=s type=search><input id=p type=password><textarea id=t></textarea><select id=l><option>1</option></select><div id=c contenteditable>edit</div><canvas id=v></canvas><video id=m></video>';
  document.body.append(host);
  const at = { body: document.body, html: document.documentElement };
  for (const e of host.querySelectorAll('[id]')) at[e.tagName.toLowerCase() + '#' + e.id] = e;
  for (const mode of ['open', 'closed']) {
    const h = document.createElement('x-' + mode);
    host.append(h);
    const r = h.attachShadow({ mode });
    r.innerHTML = '<input><textarea></textarea><div contenteditable>edit</div><button type=button>b</button>';
    for (const e of r.children) at[mode + ' shadow ' + e.tagName.toLowerCase()] = e;
  }
  const o = { bubbles: true, cancelable: true, composed: true };
  const keys = ['a', 'Z', '5', '/', "'", ' ', 'Enter', 'Tab', 'Backspace', 'ArrowDown', 'Escape', 'é'];
  const out = [];
  for (const [name, e] of Object.entries(at)) {
    try { e.focus({ preventScroll: true }); } catch (_) {}
    const go = (what, ev) => { if (!e.dispatchEvent(ev)) out.push(what + ' on ' + name); };
    for (const key of keys)
      for (const t of ['keydown', 'keypress', 'keyup']) go(t + ' ' + key, new KeyboardEvent(t, { ...o, key }));
    for (const m of ['metaKey', 'ctrlKey', 'altKey', 'shiftKey']) go('keydown b+' + m, new KeyboardEvent('keydown', { ...o, key: 'b', [m]: true }));
    go('beforeinput', new InputEvent('beforeinput', { ...o, data: 'a', inputType: 'insertText' }));
    for (const t of ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'mousemove', 'mouseover', 'dblclick', 'contextmenu', 'auxclick'])
      go(t, new MouseEvent(t, { ...o, view: window }));
    if (e.tagName !== 'A') go('click', new MouseEvent('click', { ...o, view: window }));
    go('wheel', new WheelEvent('wheel', { ...o, deltaY: 10 }));
    for (const t of ['copy', 'cut', 'paste']) go(t, new ClipboardEvent(t, o));
    for (const t of ['dragstart', 'dragover', 'drop']) go(t, new DragEvent(t, o));
    for (const t of ['touchstart', 'touchmove', 'selectstart', 'submit']) go(t, new Event(t, o));
  }
  host.remove();
  return out.length ? out.slice(0, 12).join('; ') + ' (' + out.length + ')' : 'none of ' + Object.keys(at).length;
})()"##;

pub fn steps() -> Vec<Step> {
    let mut v = vec![step(F, "no welcome tour in the way", 100, || {
        if crate::features::import_tour::welcome::is_showing() {
            crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
        }
        pass("clear")
    })];
    v.extend([
        step(F, "a page for every kind of input", 900, || {
            set_id("typing", open("/typing", "Typing"));
            pass("opened")
        }),
        step(F, "it has loaded", 300, || {
            let ready = got("ty") == "complete";
            eval("ty", "document.readyState");
            expect(ready, "loaded", "still loading")
        })
        .retry(15),
        step(F, "ask which input Onyx cancels", 800, || {
            eval("ty", CANCELLED);
            pass("sent")
        }),
        step(F, "Onyx cancels no key, click, scroll, paste or drag on a page", 300, || {
            let said = got("ty");
            if let Some(id) = with(|r| r.ids.get("typing").copied()) {
                let _ = ctl().borrow_mut().close(id);
            }
            expect(said.starts_with("none of"), said.clone(), format!("cancelled: {said}"))
        }),
    ]);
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
