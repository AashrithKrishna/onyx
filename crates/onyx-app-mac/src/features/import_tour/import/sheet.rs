//! File → Import from another browser…: a sheet listing what is on this Mac (default first),
//! one row per browser, or per profile for a browser with several (the last used one ticked),
//! with Import and Cancel. The result is a summary sheet: what came over per browser and what
//! was left out and why.

use std::rc::Rc;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSColor, NSControlStateValueOn,
    NSStackView, NSTextField, NSUserInterfaceLayoutOrientation,
};
use objc2_foundation::{NSRect, NSSize, NSString};
use onyx_onboarding::msg::{BrowserCard, DoneView, Outbound};
use onyx_onboarding::service::ProfileChoice;
use onyx_onboarding::sources::Source;

use crate::context::AppContext;

use super::flow;

/// One checkbox: a whole source, or one profile of it.
pub struct Row {
    pub title: String,
    pub source: Source,
    pub profile: Option<String>,
    pub ticked: bool,
}

/// The rows for what was found. A browser with several profiles gets a row per profile, named
/// as the browser names it, with only the last used one ticked.
pub fn rows(cards: &[BrowserCard]) -> Vec<Row> {
    let mut out = Vec::new();
    for c in cards {
        let Some(source) = Source::from_id(&c.id) else {
            continue;
        };
        let mut tag = String::new();
        if c.is_default {
            tag.push_str(" (your default browser)");
        } else if c.already_imported {
            tag.push_str(" (imported before)");
        }
        if c.state == "needsFullDiskAccess" {
            tag.push_str(" (needs Full Disk Access)");
        }
        let profiles = &c.profiles;
        if profiles.len() > 1 {
            let last = profiles.iter().position(|p| p.last_used).unwrap_or(0);
            for (i, p) in profiles.iter().enumerate() {
                out.push(Row {
                    title: format!("{}: {}{}", c.name, p.name, if i == last { &tag } else { "" }),
                    source,
                    profile: Some(p.id.clone()),
                    ticked: i == last && !c.already_imported,
                });
            }
        } else {
            out.push(Row {
                title: format!("{}{tag}", c.name),
                source,
                profile: None,
                ticked: !c.already_imported,
            });
        }
    }
    out
}

/// The sources and profile choices behind the ticked rows. A source with a ticked whole-source
/// row is read whole.
pub fn selection(rows: &[Row], ticked: &[bool]) -> (Vec<Source>, ProfileChoice) {
    let mut sources: Vec<Source> = Vec::new();
    let mut choice = ProfileChoice::new();
    for (r, &on) in rows.iter().zip(ticked) {
        if !on {
            continue;
        }
        if !sources.contains(&r.source) {
            sources.push(r.source);
        }
        if let Some(p) = &r.profile {
            choice.entry(r.source).or_default().push(p.clone());
        }
    }
    (sources, choice)
}

const NOTE: &str = "Onyx reads bookmarks, history and open tabs, and never changes the other browser. Passwords are imported separately, from Passwords.";

fn note(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    l.setPreferredMaxLayoutWidth(340.0);
    l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    l
}

/// The choose-what-to-import alert, built but not shown, with its checkboxes in `rows` order.
pub fn build_sheet(mtm: MainThreadMarker, rows: &[Row]) -> (Retained<NSAlert>, Vec<Retained<NSButton>>) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Import from another browser"));
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(objc2_app_kit::NSLayoutAttribute::Leading);
    stack.setSpacing(6.0);
    stack.setAccessibilityLabel(Some(&NSString::from_str("Browsers to import from")));
    let mut boxes = Vec::new();
    for r in rows {
        // SAFETY: a checkbox with no target or action, on the main thread.
        let b = unsafe {
            NSButton::checkboxWithTitle_target_action(&NSString::from_str(&r.title), None, None, mtm)
        };
        b.setState(if r.ticked { NSControlStateValueOn } else { 0 });
        b.setAccessibilityLabel(Some(&NSString::from_str(&format!("Import from {}", r.title))));
        stack.addArrangedSubview(&b);
        boxes.push(b);
    }
    stack.addArrangedSubview(&note(
        if rows.is_empty() {
            "No other browsers found on this Mac."
        } else {
            NOTE
        },
        mtm,
    ));
    let fit = stack.fittingSize();
    stack.setFrame(NSRect::new(objc2_foundation::NSPoint::ZERO, NSSize::new(fit.width.max(340.0), fit.height)));
    alert.setAccessoryView(Some(&stack));
    for title in ["Import", "Cancel"] {
        let b = alert.addButtonWithTitle(&NSString::from_str(title));
        b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    }
    if rows.is_empty() {
        alert.buttons().objectAtIndex(0).setEnabled(false);
    }
    (alert, boxes)
}

/// The end-of-import alert: a heading and one line per thing that came over or was left out.
pub fn build_summary(mtm: MainThreadMarker, title: &str, lines: &[String]) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(&lines.join("\n\n")));
    let ok = alert.addButtonWithTitle(&NSString::from_str("OK"));
    ok.setAccessibilityLabel(Some(&NSString::from_str("Close the import summary")));
    alert
}

pub fn show_sheet(cx: &Rc<AppContext>) {
    let f = flow(cx);
    if f.is_running() {
        return;
    }
    // Profile lists are made off the main thread; the sheet opens when they are ready.
    let cx = Rc::clone(cx);
    f.load_cards(Box::new(move |cards| show_rows(&cx, rows(&cards))));
}

fn show_rows(cx: &Rc<AppContext>, rows: Vec<Row>) {
    let mtm = cx.mtm;
    if flow(cx).is_running() {
        return;
    }
    let (alert, boxes) = build_sheet(mtm, &rows);
    let window = cx.window.clone();
    let cx = Rc::clone(cx);
    let handler = RcBlock::new(move |response: isize| {
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let ticked: Vec<bool> = boxes
            .iter()
            .map(|b| b.state() == NSControlStateValueOn)
            .collect();
        let (sources, choice) = selection(&rows, &ticked);
        let cx2 = Rc::clone(&cx);
        flow(&cx).start_with(
            sources,
            choice,
            true,
            Rc::new(move |m| {
                if let Outbound::ImportDone(v) = m {
                    show_summary(&cx2, &v);
                }
            }),
        );
    });
    alert.beginSheetModalForWindow_completionHandler(&window, Some(&handler));
}

/// The summary sheet; closing it shows the Full Disk Access guide if Safari needs it.
fn show_summary(cx: &Rc<AppContext>, v: &DoneView) {
    let alert = build_summary(cx.mtm, &v.title, &v.lines);
    let cx = Rc::clone(cx);
    crate::features::window::sheet::alert(&alert, cx.mtm, move |_| flow(&cx).resume_guide());
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_importers::BrowserKind;

    fn row(source: Source, profile: Option<&str>, ticked: bool) -> Row {
        Row {
            title: String::new(),
            source,
            profile: profile.map(str::to_owned),
            ticked,
        }
    }

    #[test]
    fn ticked_profiles_become_a_choice_and_whole_browsers_stay_whole() {
        let chrome = Source::Browser(BrowserKind::Chrome);
        let arc = Source::Browser(BrowserKind::Arc);
        let rows = [
            row(chrome, Some("Default"), false),
            row(chrome, Some("Profile 1"), true),
            row(arc, None, true),
            row(Source::Nook, None, false),
        ];
        let (sources, choice) = selection(&rows, &[false, true, true, false]);
        assert_eq!(sources, [chrome, arc]);
        assert_eq!(choice.get(&chrome), Some(&vec!["Profile 1".to_owned()]));
        assert!(!choice.contains_key(&arc));
    }
}
