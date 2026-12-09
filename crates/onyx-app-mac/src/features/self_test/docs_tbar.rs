//! Docs tbar: the toolbar's controls are Google Docs' in Google's order, and Paint format, indent,
//! clear formatting, the size presets, Viewing mode and the menu search all work.

use std::rc::Rc;

use objc2_foundation::{NSRange, NSSize, NSString};

use super::steps::{b, ctl, cx};
use super::*;
use crate::features::docs::toolbar::{self as tb};
use crate::features::docs::{self, editor::Editor, format};

const TAB: &str = "docs tbar tab";

fn ed() -> Option<Rc<Editor>> {
    docs::editor_of_tab(id(TAB)?)
}

/// Google's toolbar, left to right.
const ORDER: [&str; 29] = [
    "Search the menus",
    "Undo",
    "Redo",
    "Print",
    "Spell check",
    "Paint format",
    "Zoom",
    "Paragraph style",
    "Font",
    "Decrease font size",
    "Font size",
    "Increase font size",
    "Bold",
    "Italic",
    "Underline",
    "Text colour",
    "Highlight colour",
    "Insert link",
    "Add comment",
    "Insert image",
    "Align",
    "Line & paragraph spacing",
    "Checklist",
    "Bulleted list",
    "Numbered list",
    "Decrease indent",
    "Increase indent",
    "Clear formatting",
    "Editing mode",
];

fn type_text(e: &Editor, s: &str) {
    let text = NSString::from_str(s);
    // SAFETY: NSTextInputClient insertText:replacementRange: with "no range", as typing does.
    unsafe {
        let _: () = objc2::msg_send![&*e.text, insertText: &*text, replacementRange: NSRange::new(usize::MAX >> 1, 0)];
    }
}

fn select(e: &Editor, loc: usize, len: usize) {
    e.text.setSelectedRange(NSRange::new(loc, len));
    tb::sync(e);
}

pub fn steps() -> Vec<Step> {
    vec![
        step("docs tbar", "New doc opens", 700, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            crate::features::dispatch_action(&cx(), docs::NEW);
            pass("asked for a new doc")
        }),
        step("docs tbar", "the toolbar lists Google's controls in Google's order (a 1900 wide window, so none fold)", 500, || {
            let Some(t) = b().shown() else { return fail("no tab shown") };
            set_id(TAB, t);
            let Some(e) = ed() else { return fail("no editor") };
            type_text(&e, "Alpha beta gamma");
            let br = b();
            // At 1440 the sidebar leaves ~1000 pt for the bar, so the last groups fold; 1900 shows all.
            br.window.setContentSize(NSSize::new(1900.0, 900.0));
            for _ in 0..3 {
                if let Some(v) = br.window.contentView() {
                    v.layoutSubtreeIfNeeded();
                }
                e.container.layoutSubtreeIfNeeded();
                e.relayout();
            }
            let got = e.toolbar.order();
            let want: Vec<String> = ORDER.iter().map(|s| (*s).to_owned()).collect();
            shot("docs-tbar-1900-light");
            br.window.setContentSize(NSSize::new(1440.0, 900.0));
            e.container.layoutSubtreeIfNeeded();
            shot("docs-tbar-1440-light");
            expect(got == want, format!("{} controls in order", got.len()), format!("got {got:?}"))
        }),
        step("docs tbar", "1000 wide folds the end into the more menu and nothing clips", 300, || {
            let Some(e) = ed() else { return fail("no editor") };
            let br = b();
            br.window.setContentSize(NSSize::new(1000.0, 700.0));
            for _ in 0..3 {
                if let Some(v) = br.window.contentView() {
                    v.layoutSubtreeIfNeeded();
                }
                e.container.layoutSubtreeIfNeeded();
                e.relayout();
            }
            shot("docs-tbar-1000-light");
            match e.toolbar.audit() {
                Ok(a) => pass(a),
                Err(w) => fail(w),
            }
        }),
        step("docs tbar", "back to 1440 for the rest", 200, || {
            let Some(e) = ed() else { return fail("no editor") };
            b().window.setContentSize(NSSize::new(1440.0, 900.0));
            e.container.layoutSubtreeIfNeeded();
            pass("1440")
        }),
        step("docs tbar", "paint format copies bold to the next selection", 200, || {
            let Some(e) = ed() else { return fail("no editor") };
            select(&e, 0, 5);
            tb::act(&e, tb::BOLD);
            select(&e, 0, 5);
            tb::act(&e, tb::PAINT);
            let armed = e.toolbar.paint_armed();
            select(&e, 6, 4);
            let painted = format::is_bold(&e);
            select(&e, 16, 0);
            let done = !e.toolbar.paint_armed();
            expect(armed && painted && done, "painted the next selection, then ended", format!("armed {armed} painted {painted} ended {done}"))
        }),
        step("docs tbar", "paint format: a second press switches it off", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            select(&e, 0, 5);
            tb::act(&e, tb::PAINT);
            let on = e.toolbar.paint_armed();
            std::thread::sleep(std::time::Duration::from_millis(500));
            tb::act(&e, tb::PAINT);
            expect(on && !e.toolbar.paint_armed(), "off again", "still on")
        }),
        step("docs tbar", "increase indent moves the paragraph in, decrease puts it back", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            select(&e, 2, 0);
            let at = |e: &Editor| format::paragraph_style_at(e).map_or(0.0, |p| p.firstLineHeadIndent());
            tb::act(&e, tb::INDENT_MORE);
            let more = at(&e);
            tb::act(&e, tb::INDENT_LESS);
            let back = at(&e);
            expect(more > 40.0 && back < 1.0, format!("indent {more} then {back}"), format!("indent {more} then {back}"))
        }),
        step("docs tbar", "a size preset sets the size", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            select(&e, 0, 16);
            crate::features::docs::header::gmenus::act(&e, crate::features::docs::header::gmenus::tag_of("size", 24));
            let s = format::font_size(&e);
            expect((s - 24.0).abs() < 0.1, "24", format!("{s}"))
        }),
        step("docs tbar", "clear formatting removes bold, underline and the size", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            select(&e, 0, 16);
            tb::act(&e, tb::UNDERLINE);
            tb::act(&e, tb::CLEAR);
            select(&e, 0, 16);
            let ok = !format::is_bold(&e) && !format::is_underline(&e) && (format::font_size(&e) - 11.0).abs() < 0.1;
            expect(ok, "plain 11 pt text", format!("bold {} underline {} size {}", format::is_bold(&e), format::is_underline(&e), format::font_size(&e)))
        }),
        step("docs tbar", "the menu search runs Heading 1", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            select(&e, 2, 0);
            let Some((name, tag)) = tb::search("Heading 1").first().cloned() else { return fail("no result") };
            tb::act(&e, tag);
            let style = format::style_of_selection(&e);
            expect(name == "Heading 1" && style == format::Style::Heading(1), "Heading 1 applied", format!("{name}: {style:?}"))
        }),
        step("docs tbar", "viewing mode makes the text read-only, editing mode lets it type again", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            tb::act(&e, tb::MODE_VIEW);
            let ro = !e.text.isEditable() && e.toolbar.viewing();
            tb::act(&e, tb::MODE_EDIT);
            expect(ro && e.text.isEditable(), "read-only, then editable", format!("read-only {ro}, editable {}", e.text.isEditable()))
        }),
        step("docs tbar", "cleanup: window back to 1280x800, doc closed", 100, || {
            b().window.setContentSize(NSSize::new(1280.0, 800.0));
            if let Some(t) = id(TAB) {
                let _ = ctl().borrow_mut().close(t);
            }
            pass("restored")
        }),
    ]
}
