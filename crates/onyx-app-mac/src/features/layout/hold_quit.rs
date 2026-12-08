//! `window.hold_to_quit`: Cmd-Q only quits while it is held down for a moment (Chrome's "Hold
//! Cmd-Q to quit"), so a slip of the finger does not close the browser. The usual quit warning
//! (`session.ask_before_quit`) still applies once the hold completes.

use std::cell::Cell;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};

use crate::context::AppContext;

/// How long Cmd-Q is held before Onyx quits.
const HOLD_MS: u64 = 1000;

thread_local! {
    static HELD: Cell<u64> = const { Cell::new(0) };
}

fn is_q(event: &NSEvent) -> bool {
    event
        .charactersIgnoringModifiers()
        .is_some_and(|c| c.to_string().eq_ignore_ascii_case("q"))
}

/// True when the event was Cmd-Q and Onyx took it over.
pub(crate) fn on_event(cx: &AppContext, event: &NSEvent) -> bool {
    let ty = event.r#type();
    if !matches!(ty, NSEventType::KeyDown | NSEventType::KeyUp) || !is_q(event) {
        return false;
    }
    let on = cx.settings.borrow().value_json("window.hold_to_quit").and_then(|v| v.as_bool()) == Some(true);
    if !on {
        return false;
    }
    if ty == NSEventType::KeyUp {
        // Released: the hold is over (the key-up carries no modifiers once Cmd goes first).
        HELD.set(HELD.get() + 1);
        return false;
    }
    let flags = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
    if flags != NSEventModifierFlags::Command {
        return false;
    }
    if event.isARepeat() {
        return true;
    }
    let generation = HELD.get() + 1;
    HELD.set(generation);
    if let Some(b) = crate::features::window::for_context(cx) {
        b.toast("Hold \u{2318}Q to quit");
    }
    let when = DispatchTime::try_from(Duration::from_millis(HOLD_MS)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || {
        // Any key-up since (or a newer press) moved the counter on.
        if HELD.get() == generation
            && let Some(mtm) = objc2::MainThreadMarker::new()
        {
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    });
    true
}
