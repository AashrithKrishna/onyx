//! File → Import from another browser…: a sheet listing what is on this Mac (default first),
//! each ticked, with Import and Cancel. The result is a toast with counts only.
//! shortcut: the sheet shows no per-browser counts before importing (that needs a dry run
//! first); add them if people ask what each browser holds.

use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSControlStateValueOn, NSStackView,
    NSTextField, NSUserInterfaceLayoutOrientation,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_onboarding::msg::Outbound;
use onyx_onboarding::sources::Source;

use crate::context::AppContext;

use super::{flow, toast_text};

pub fn show_sheet(cx: &Rc<AppContext>) {
    let mtm = cx.mtm;
    let f = flow(cx);
    if f.is_running() {
        return;
    }
    let cards = f.cards();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Import from another browser"));
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(objc2_app_kit::NSLayoutAttribute::Leading);
    stack.setAccessibilityLabel(Some(&NSString::from_str("Browsers to import from")));
    let mut boxes: Vec<(String, Retained<NSButton>)> = Vec::new();
    for c in &cards {
        let mut title = c.name.clone();
        if c.is_default {
            title.push_str(" (your default browser)");
        } else if c.already_imported {
            title.push_str(" (imported before)");
        }
        // SAFETY: a checkbox with no target or action, on the main thread.
        let b = unsafe {
            NSButton::checkboxWithTitle_target_action(&NSString::from_str(&title), None, None, mtm)
        };
        b.setState(if c.already_imported { 0 } else { NSControlStateValueOn });
        b.setAccessibilityLabel(Some(&NSString::from_str(&format!("Import from {}", c.name))));
        stack.addArrangedSubview(&b);
        boxes.push((c.id.clone(), b));
    }
    let note = NSTextField::labelWithString(
        &NSString::from_str(if cards.is_empty() {
            "No other browsers found on this Mac."
        } else {
            "Passwords and logins stay where they are."
        }),
        mtm,
    );
    stack.addArrangedSubview(&note);
    let height = 24.0 * (cards.len() as f64 + 1.0);
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(320.0, height)));
    alert.setAccessoryView(Some(&stack));
    for title in ["Import", "Cancel"] {
        let b = alert.addButtonWithTitle(&NSString::from_str(title));
        b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    }
    if cards.is_empty() {
        alert.buttons().objectAtIndex(0).setEnabled(false);
    }
    let window = cx.window.clone();
    let cx = Rc::clone(cx);
    let handler = RcBlock::new(move |response: isize| {
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let selected: Vec<Source> = boxes
            .iter()
            .filter(|(_, b)| b.state() == NSControlStateValueOn)
            .filter_map(|(id, _)| Source::from_id(id))
            .collect();
        flow(&cx).start(
            selected,
            Rc::new(|m| {
                if let Outbound::ImportDone(v) = m
                    && let Some(b) = crate::features::window::normal()
                {
                    b.toast(&toast_text(&v.counts));
                }
            }),
        );
    });
    alert.beginSheetModalForWindow_completionHandler(&window, Some(&handler));
}
