//! Margin notes: select text, add a comment. A note is stored in the doc's metadata with the
//! character range it is anchored to (kept in step with edits); the text is highlighted and the
//! notes list on the right, where each can be resolved, reopened or deleted.

use std::cell::RefCell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2_app_kit::NSAccessibility as _;
use objc2::runtime::AnyObject;
use objc2::{msg_send, sel};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSButton, NSColor, NSScrollView, NSStackView, NSTextField, NSUserInterfaceLayoutOrientation};
use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize, NSString};
use onyx_core::fonts::{Text, Weight};

use super::format::layout_of_view;
use super::editor::{Canvas, Editor, Target};
use super::outline::{fit_panel, label, panel_scroll};
use super::store::{self, Comment};
use crate::context::AppContext;

const WIDTH: f64 = 280.0;

pub struct Panel {
    pub view: Retained<NSScrollView>,
    canvas: Retained<Canvas>,
    stack: Retained<NSStackView>,
    shown: RefCell<Vec<Comment>>,
}

impl Panel {
    pub fn build(cx: &AppContext, _target: &Target) -> Panel {
        let (view, canvas, stack) = panel_scroll(cx, WIDTH);
        view.setHidden(true);
        view.setAccessibilityLabel(Some(&NSString::from_str("Comments")));
        Panel { view, canvas, stack, shown: RefCell::new(Vec::new()) }
    }
}

/// The highlight under commented text.
fn highlight() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.86, 0.35, 0.45)
}

/// Re-draws the highlights and, when the notes changed, the list.
pub fn refresh(ed: &Editor) {
    let comments = ed.meta.borrow().comments.clone();
    // Highlights are temporary attributes: they show but are never saved in the file.
    if let Some(l) = layout_of_view(&ed.text) {
        let len = ed.text.string().length();
        let all = NSRange::new(0, len);
        let key = NSString::from_str("NSBackgroundColor");
        // SAFETY: temporary attributes on the layout manager.
        unsafe {
            let _: () = msg_send![&*l, removeTemporaryAttribute: &*key, forCharacterRange: all];
            for c in comments.iter().filter(|c| !c.resolved && c.start + c.len <= len) {
                let col: Retained<AnyObject> = Retained::into_super(highlight()).into();
                let _: () = msg_send![&*l, addTemporaryAttribute: &*key, value: &*col, forCharacterRange: NSRange::new(c.start, c.len)];
            }
        }
    }
    let p = &ed.comments;
    if *p.shown.borrow() == comments {
        return;
    }
    for v in p.stack.arrangedSubviews().iter() {
        p.stack.removeArrangedSubview(&v);
        v.removeFromSuperview();
    }
    let cx = &ed.cx;
    if comments.is_empty() {
        p.stack.addArrangedSubview(&label(cx, "Select text and choose Add comment to leave a note.", true, WIDTH - 24.0));
    }
    for (i, c) in comments.iter().enumerate() {
        add_card(cx, &ed.target, p, i, c);
    }
    *p.shown.borrow_mut() = comments;
    fit_panel(&p.canvas, &p.stack, WIDTH);
}

fn card_button(cx: &AppContext, target: &Target, title: &str, tag: isize) -> Retained<NSButton> {
    // SAFETY: `docComment:` is on `Target`, which the editor keeps alive.
    let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target as &AnyObject), Some(sel!(docComment:)), cx.mtm) };
    b.setBordered(false);
    b.setTag(tag);
    b.setFont(Some(&cx.typography.font(Text::Caption, Weight::Medium)));
    b.setContentTintColor(Some(&NSColor::controlAccentColor()));
    b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    b
}

fn add_card(cx: &AppContext, target: &Target, p: &Panel, i: usize, c: &Comment) {
    let quote: String = c.quote.chars().take(60).collect();
    let q = label(cx, &format!("\u{201c}{quote}\u{201d}"), true, WIDTH - 24.0);
    let t = label(cx, &c.text, false, WIDTH - 24.0);
    if c.resolved {
        t.setTextColor(Some(&NSColor::tertiaryLabelColor()));
    }
    let row = NSStackView::new(cx.mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setSpacing(10.0);
    let tag = i as isize * 3;
    row.addArrangedSubview(&card_button(cx, target, "Go to", tag));
    row.addArrangedSubview(&card_button(cx, target, if c.resolved { "Reopen" } else { "Resolve" }, tag + 1));
    row.addArrangedSubview(&card_button(cx, target, "Delete", tag + 2));
    let line = objc2_app_kit::NSBox::new(cx.mtm);
    line.setBoxType(objc2_app_kit::NSBoxType::Separator);
    line.setTranslatesAutoresizingMaskIntoConstraints(false);
    line.widthAnchor().constraintEqualToConstant(WIDTH - 24.0).setActive(true);
    for v in [&*q as &objc2_app_kit::NSView, &*t, &*row, &*line] {
        p.stack.addArrangedSubview(v);
    }
    p.stack.setCustomSpacing_afterView(8.0, &row);
    p.stack.setCustomSpacing_afterView(10.0, &line);
}

/// Adds a note on the selected text. False when nothing is selected.
pub fn add(ed: &Rc<Editor>, text: &str) -> bool {
    let r = ed.text.selectedRange();
    let text = text.trim();
    if r.length == 0 || text.is_empty() {
        return false;
    }
    let quote = ed.text.string().substringWithRange(r).to_string();
    ed.meta.borrow_mut().comments.push(Comment {
        id: uuid::Uuid::new_v4().to_string(),
        start: r.location,
        len: r.length,
        text: text.to_owned(),
        quote,
        resolved: false,
        created: store::now_ms(),
    });
    ed.show_comments(true);
    ed.edited();
    true
}

/// The comment sheet: the note's text.
pub fn add_sheet(ed: &Rc<Editor>) {
    let cx = ed.cx.clone();
    if ed.text.selectedRange().length == 0 {
        if let Some(b) = crate::features::window::find(ed.window) {
            b.toast("Select some text to comment on.");
        }
        return;
    }
    let field = NSTextField::textFieldWithString(&NSString::from_str(""), cx.mtm);
    field.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(300.0, 24.0)));
    field.setPlaceholderString(Some(&NSString::from_str("Comment")));
    field.setAccessibilityLabel(Some(&NSString::from_str("Comment text")));
    let alert = NSAlert::new(cx.mtm);
    alert.setMessageText(&NSString::from_str("Add a comment"));
    alert.setAccessoryView(Some(&field));
    for t in ["Comment", "Cancel"] {
        let b = alert.addButtonWithTitle(&NSString::from_str(t));
        b.setAccessibilityLabel(Some(&NSString::from_str(t)));
    }
    alert.window().setInitialFirstResponder(Some(&field));
    let tab = ed.tab;
    let read = field.clone();
    let done = move |r: isize| {
        if r == NSAlertFirstButtonReturn
            && let Some(e) = super::editor_of(tab)
        {
            add(&e, &read.stringValue().to_string());
        }
    };
    match crate::features::window::for_context(&cx) {
        Some(b) => crate::features::window::sheet::alert_on(&alert, &b.window, done),
        None => crate::features::window::sheet::alert(&alert, cx.mtm, done),
    }
}

/// A card's button: tag = index * 3 + (0 go to, 1 resolve or reopen, 2 delete).
pub fn click(ed: &Rc<Editor>, tag: isize) {
    let (i, what) = ((tag / 3) as usize, tag % 3);
    let c = ed.meta.borrow().comments.get(i).cloned();
    let Some(c) = c else { return };
    match what {
        0 => super::outline::go_to(ed, c.start),
        1 => {
            toggle_resolved(ed, i);
        }
        _ => {
            delete(ed, i);
        }
    }
}

pub fn toggle_resolved(ed: &Rc<Editor>, i: usize) {
    if let Some(c) = ed.meta.borrow_mut().comments.get_mut(i) {
        c.resolved = !c.resolved;
    }
    ed.edited();
}

pub fn delete(ed: &Rc<Editor>, i: usize) {
    let mut m = ed.meta.borrow_mut();
    if i < m.comments.len() {
        m.comments.remove(i);
    }
    drop(m);
    ed.edited();
}
