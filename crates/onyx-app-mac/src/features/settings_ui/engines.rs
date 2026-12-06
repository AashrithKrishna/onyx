//! The "Custom search engines" card on General: one row per engine (name, keyword, address with
//! %s), a Remove button for each and "Add search engine". Edits save as you leave a field.
//! Typing the keyword and Tab, or "keyword text", in the command bar then searches it.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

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

/// What to tell the user about each row; empty for a usable one. A keyword or name an earlier
/// row already uses is a problem too.
pub fn problems(rows: &[Value]) -> Vec<&'static str> {
    let engines: Vec<UserEngine> = rows
        .iter()
        .map(|r| UserEngine {
            id: field_of(r, "id"),
            name: field_of(r, "name"),
            keyword: field_of(r, "keyword"),
            url: field_of(r, "url"),
        })
        .collect();
    UserEngine::problems(&engines)
}

/// A new, empty row with an id that stays the same through every later edit.
pub fn new_row() -> Value {
    json!({"id": uuid::Uuid::new_v4().simple().to_string()[..8], "name": "", "keyword": "", "url": ""})
}

/// The Search engine setting after row `removed` goes: a removed default goes back to Google,
/// so it never silently points at nothing.
pub fn default_after_removal(current: &str, removed: &Value) -> String {
    let id = UserEngine {
        id: field_of(removed, "id"),
        name: String::new(),
        keyword: field_of(removed, "keyword"),
        url: String::new(),
    }
    .setting_id();
    if current == id { "google".to_string() } else { current.to_string() }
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
    f.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    f.setAccessibilityLabel(Some(&NSString::from_str(hint)));
    super::style::style_field(&f);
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

fn row_view(cx: &AppContext, i: usize, row: &Value, note_text: &'static str) -> Retained<NSView> {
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
            let notes = problems(&updated);
            if save(&cx, updated) {
                super::window::refresh_engine_popup();
                NOTES.with(|n| {
                    for (l, note) in n.borrow().iter().zip(&notes) {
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
        let removed = (i < list.len()).then(|| list.remove(i));
        if let Some(removed) = removed {
            let current = cx
                .settings
                .borrow()
                .value_json("bar.search_engine")
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let next = default_after_removal(&current, &removed);
            if next != current {
                super::set(&cx, "bar.search_engine", Value::from(next));
            }
        }
        if save(&cx, list) {
            super::window::refresh_now();
        }
    });

    let first = NSStackView::new(mtm);
    first.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    first.setAlignment(NSLayoutAttribute::CenterY);
    first.setSpacing(8.0);
    for f in &fields {
        first.addArrangedSubview(&super::style::well(mtm, f));
    }
    first.addArrangedSubview(&remove);

    let note = super::window::secondary(mtm, note_text, Text::Caption);
    note.setHidden(note_text.is_empty());
    NOTES.with(|n| n.borrow_mut().push(note.clone()));

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    // No spacing of its own: the gap sits after the fields and goes with the note, so a row
    // whose note is hidden has none.
    stack.setSpacing(0.0);
    stack.setDetachesHiddenViews(true);
    stack.setEdgeInsets(NSEdgeInsets { top: 10.0, left: PAD, bottom: 10.0, right: PAD });
    stack.addArrangedSubview(&first);
    stack.setCustomSpacing_afterView(4.0, &first);
    stack.addArrangedSubview(&note);
    Retained::into_super(stack)
}

pub(super) fn card(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    target(mtm).reset();
    NOTES.with(|n| n.borrow_mut().clear());
    let list = rows(cx);
    let notes = problems(&list);
    let mut views: Vec<Retained<NSView>> = list
        .iter()
        .enumerate()
        .map(|(i, r)| row_view(cx, i, r, notes[i]))
        .collect();
    let add = push_button(mtm, "Add search engine");
    add.setAccessibilityLabel(Some(&NSString::from_str("Add search engine")));
    target(mtm).bind(&add, |_| {
        let Some(cx) = context() else { return };
        let mut list = rows(&cx);
        list.push(new_row());
        if save(&cx, list) {
            super::window::refresh_now();
        }
    });
    // The add button ends the card, left-aligned like the fields above it.
    let end = NSStackView::new(mtm);
    end.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    end.addArrangedSubview(&add);
    views.push(super::window::wide_row(mtm, &end, 10.0, 10.0));
    let help = if list.is_empty() {
        "No custom engines yet. Add one, then type its keyword and press Tab in the command bar."
    } else {
        "Type a keyword and press Tab, or the keyword, a space and your search."
    };
    // The title and help come first, as a section header; the card holds only the rows.
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(6.0);
    stack.addArrangedSubview(&super::window::section_header(mtm, "Custom search engines"));
    let note = super::window::secondary(mtm, help, super::window::HELP);
    stack.addArrangedSubview(&note);
    note.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    let c = super::window::card(mtm, &views);
    stack.addArrangedSubview(&c);
    stack.setCustomSpacing_afterView(8.0, &note);
    c.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    Retained::into_super(stack)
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
        let mut r = vec![new_row()];
        assert_eq!(problems(&r), ["Give the search engine a name."]);
        r = edited(r, 0, "name", "Wikipedia");
        r = edited(r, 0, "keyword", "w");
        assert_eq!(problems(&r), ["The address needs %s where the search goes."]);
        r = edited(r, 0, "url", "https://en.wikipedia.org/?search=%s");
        assert_eq!(problems(&r), [""]);
    }

    #[test]
    fn duplicate_rows_are_flagged_and_ids_are_stable_across_edits() {
        let mut r = vec![new_row(), new_row()];
        let id = r[0]["id"].clone();
        for (i, kw) in [(0, "w"), (1, "W")] {
            r = edited(r, i, "name", &format!("Engine {i}"));
            r = edited(r, i, "keyword", kw);
            r = edited(r, i, "url", "https://e.test/?q=%s");
        }
        assert_eq!(problems(&r), ["", "Another search engine already uses this keyword."]);
        r = edited(r, 0, "keyword", "wiki");
        assert_eq!(r[0]["id"], id, "an edit never changes the id");
        assert_eq!(problems(&r), ["", ""]);
    }

    #[test]
    fn removing_the_default_engine_resets_the_default_to_google() {
        let row = edited(vec![new_row()], 0, "keyword", "w").remove(0);
        let id = format!("custom:{}", row["id"].as_str().unwrap());
        assert_eq!(default_after_removal(&id, &row), "google");
        assert_eq!(default_after_removal("kagi", &row), "kagi");
    }
}
