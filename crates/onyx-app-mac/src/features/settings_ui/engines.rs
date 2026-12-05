//! The "Custom search engines" card on General: one row per engine (name, keyword, address with
//! %s), a Remove button for each and "Add search engine". Edits save as you leave a field.
//! Typing the keyword and Tab, or "keyword text", in the command bar then searches it.

use std::cell::RefCell;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility,
    NSButton, NSControl, NSLayoutAttribute, NSStackView, NSTextField, NSUserInterfaceLayoutOrientation,
    NSView,
};
use objc2_foundation::{NSEdgeInsets, NSString};
use onyx_history::UserEngine;
use serde_json::{Value, json};

use crate::context::{AppContext, Typography, context};
use crate::features::boosts::fn_target::FnTarget;

const KEY: &str = "search.custom_engines";
const PAD: f64 = 16.0;

thread_local! {
    static TARGET: RefCell<Option<Retained<FnTarget>>> = const { RefCell::new(None) };
    /// Each row's grey problem note, by row, so an edit updates it without a rebuild (which
    /// would take focus away from the field the user is tabbing through).
    static NOTES: RefCell<Vec<Retained<NSTextField>>> = const { RefCell::new(Vec::new()) };
}

fn target(mtm: MainThreadMarker) -> Retained<FnTarget> {
    TARGET.with(|t| t.borrow_mut().get_or_insert_with(|| FnTarget::new(mtm)).clone())
}

/// The saved engines as JSON objects (blank rows included), for editing.
fn rows(cx: &AppContext) -> Vec<Value> {
    cx.settings
        .borrow()
        .value_json(KEY)
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

fn field_of(row: &Value, name: &str) -> String {
    row.get(name).and_then(Value::as_str).unwrap_or("").to_string()
}

fn engine_of(row: &Value) -> UserEngine {
    UserEngine {
        name: field_of(row, "name"),
        keyword: field_of(row, "keyword"),
        url: field_of(row, "url"),
    }
}

/// What to tell the user about a row that isn't usable yet; empty for a usable one.
pub fn problem(row: &Value) -> &'static str {
    engine_of(row).check().err().unwrap_or("")
}

/// Rows after `edit` sets `field` of row `i` to `text` (trimmed). Out-of-range or unknown
/// fields change nothing.
pub fn edited(mut rows: Vec<Value>, i: usize, field: &str, text: &str) -> Vec<Value> {
    if ["name", "keyword", "url"].contains(&field)
        && let Some(obj) = rows.get_mut(i).and_then(Value::as_object_mut)
    {
        obj.insert(field.to_string(), Value::from(text.trim()));
    }
    rows
}

fn save(cx: &AppContext, rows: Vec<Value>) -> bool {
    super::set(cx, KEY, Value::Array(rows))
}

fn field(mtm: MainThreadMarker, text: &str, hint: &str, width: Option<f64>) -> Retained<NSTextField> {
    let f = NSTextField::textFieldWithString(&NSString::from_str(text), mtm);
    f.setPlaceholderString(Some(&NSString::from_str(hint)));
    f.setFont(Some(&Typography.font(13.0, false)));
    f.setAccessibilityLabel(Some(&NSString::from_str(hint)));
    if let Some(w) = width {
        f.widthAnchor().constraintEqualToConstant(w).setActive(true);
    }
    // Save when the user leaves the field, not only on Return.
    if let Some(cell) = f.cell() {
        cell.setSendsActionOnEndEditing(true);
    }
    f
}

/// A button with no target yet; `FnTarget::bind` gives it one.
fn push_button(mtm: MainThreadMarker, title: &str) -> Retained<NSButton> {
    // SAFETY: a nil target and action are allowed; the caller binds them next.
    unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) }
}

fn row_view(cx: &AppContext, i: usize, row: &Value) -> Retained<NSView> {
    let mtm = cx.mtm;
    let t = target(mtm);
    let mut fields = Vec::new();
    for (name, hint, width) in [
        ("name", "Name", Some(150.0)),
        ("keyword", "Keyword", Some(90.0)),
        ("url", "Address with %s, such as https://example.com/?q=%s", None),
    ] {
        let f = field(mtm, &field_of(row, name), hint, width);
        t.bind(&f, move |c: &NSControl| {
            let Some(cx) = context() else { return };
            let text = c.stringValue().to_string();
            let updated = edited(rows(&cx), i, name, &text);
            let note = updated.get(i).map(problem).unwrap_or("");
            if save(&cx, updated) {
                super::window::refresh_engine_popup();
                NOTES.with(|n| {
                    if let Some(l) = n.borrow().get(i) {
                        l.setStringValue(&NSString::from_str(note));
                        l.setHidden(note.is_empty());
                    }
                });
            }
        });
        fields.push(f);
    }
    let remove = push_button(mtm, "Remove");
    remove.setAccessibilityLabel(Some(&NSString::from_str(&format!("Remove search engine {}", i + 1))));
    t.bind(&remove, move |_| {
        let Some(cx) = context() else { return };
        let mut list = rows(&cx);
        if i < list.len() {
            list.remove(i);
        }
        if save(&cx, list) {
            super::window::refresh_now();
        }
    });

    let first = NSStackView::new(mtm);
    first.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    first.setAlignment(NSLayoutAttribute::CenterY);
    first.setSpacing(8.0);
    first.addArrangedSubview(&fields[0]);
    first.addArrangedSubview(&fields[1]);
    first.addArrangedSubview(&fields[2]);
    first.addArrangedSubview(&remove);

    let note = super::window::secondary(mtm, problem(row), 11.0);
    note.setHidden(problem(row).is_empty());
    NOTES.with(|n| n.borrow_mut().push(note.clone()));

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(4.0);
    stack.setEdgeInsets(NSEdgeInsets { top: 10.0, left: PAD, bottom: 10.0, right: PAD });
    stack.addArrangedSubview(&first);
    stack.addArrangedSubview(&note);
    Retained::into_super(stack)
}

pub(super) fn card(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    target(mtm).reset();
    NOTES.with(|n| n.borrow_mut().clear());
    let list = rows(cx);
    let mut views: Vec<Retained<NSView>> =
        list.iter().enumerate().map(|(i, r)| row_view(cx, i, r)).collect();
    let add = push_button(mtm, "Add search engine");
    add.setAccessibilityLabel(Some(&NSString::from_str("Add search engine")));
    target(mtm).bind(&add, |_| {
        let Some(cx) = context() else { return };
        let mut list = rows(&cx);
        list.push(json!({"name": "", "keyword": "", "url": ""}));
        if save(&cx, list) {
            super::window::refresh_now();
        }
    });
    let note = if list.is_empty() {
        "No custom engines yet. Add one, then type its keyword and press Tab in the command bar."
    } else {
        "Type a keyword and press Tab, or the keyword, a space and your search."
    };
    views.push(super::window::simple_row(mtm, "Add a search engine", note, &[&add]));
    super::window::titled_card(mtm, "Custom search engines", &views)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_trim_and_ignore_unknown_rows_and_fields() {
        let rows = vec![json!({"name": "", "keyword": "", "url": ""})];
        let r = edited(rows, 0, "keyword", "  w ");
        assert_eq!(r[0]["keyword"], "w");
        let r = edited(r.clone(), 5, "name", "x");
        assert_eq!(r.len(), 1);
        let r = edited(r, 0, "bogus", "x");
        assert!(r[0].get("bogus").is_none());
    }

    #[test]
    fn a_row_says_what_is_missing_until_it_is_usable() {
        let mut r = vec![json!({"name": "", "keyword": "", "url": ""})];
        assert_eq!(problem(&r[0]), "Give the search engine a name.");
        r = edited(r, 0, "name", "Wikipedia");
        r = edited(r, 0, "keyword", "w");
        assert_eq!(problem(&r[0]), "The address needs %s where the search goes.");
        r = edited(r, 0, "url", "https://en.wikipedia.org/?search=%s");
        assert_eq!(problem(&r[0]), "");
    }
}
