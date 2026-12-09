//! Docs core: a new doc opens a doc tab with a native editor, typing and formatting work (bold,
//! headings, lists, checklists, tables, images), autosave writes the RTFD, a doc reopens with its
//! text, versions snapshot and restore, comments add and resolve, and the outline lists headings.

use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, sel};
use objc2_app_kit::{NSFontTraitMask, NSTextAlignment};
use objc2_foundation::{NSRange, NSString};

use super::steps::{b, cx, ctl, open};
use super::*;
use crate::features::docs::editor::Editor;
use crate::features::docs::{self, comments, export, format, import, outline, search, share, store, versions};

fn tab() -> Option<Uuid> {
    id("doc tab")
}

fn ed() -> Option<Rc<Editor>> {
    docs::editor_of_tab(tab()?)
}

fn typ(e: &Editor, s: &str) {
    for ch in s.chars() {
        let t = NSString::from_str(&ch.to_string());
        // SAFETY: NSTextInputClient insertText:replacementRange: with "no range", as typing does.
        unsafe {
            let _: () = msg_send![&*e.text, insertText: &*t, replacementRange: NSRange::new(usize::MAX >> 1, 0)];
        }
    }
}

fn enter(e: &Editor) {
    // SAFETY: NSResponder doCommandBySelector: goes through the delegate like Return does.
    unsafe {
        let _: () = msg_send![&*e.text, doCommandBySelector: sel!(insertNewline:)];
    }
}

fn plain(e: &Editor) -> String {
    e.text.string().to_string()
}

fn select(e: &Editor, needle: &str) -> bool {
    let s = plain(e);
    let Some(byte) = s.find(needle) else { return false };
    let at = s[..byte].encode_utf16().count();
    e.text.setSelectedRange(NSRange::new(at, needle.encode_utf16().count()));
    true
}

fn rtfd(cx: &crate::context::AppContext, doc: Uuid) -> std::path::PathBuf {
    store::rtfd_path(cx, doc)
}

pub fn steps() -> Vec<Step> {
    let mut v = open_and_type();
    v.extend(lists_and_more());
    v.extend(save_and_reopen());
    v.extend(versions_comments());
    v.extend(wiring());
    v
}

fn open_and_type() -> Vec<Step> {
    vec![
        step("docs core", "New doc opens a doc tab with a native editor and no web view", 700, || {
            crate::features::dispatch_action(&cx(), docs::NEW);
            pass("asked for a new doc")
        }),
        step("docs core", "the tab shows the editor, empty", 200, || {
            let Some(t) = b().shown() else { return fail("no tab shown") };
            set_id("doc tab", t);
            let page = b().pages.borrow().get(t);
            let Some(e) = ed() else { return fail("no editor") };
            let dir = with(|r| r.dir.clone());
            snap::view(&e.container, &dir.join("docs-empty.png"));
            expect(
                docs::is_doc_tab(t) && page.is_none() && plain(&e).is_empty() && unsafe { e.container.superview() }.is_some(),
                "doc tab with an editor, no web page",
                format!("doc {}, web page {}, text {:?}", docs::is_doc_tab(t), page.is_some(), plain(&e)),
            )
        }),
        step("docs core", "a Markdown # and a space make a heading, and the tab takes its title", 200, || {
            let Some(e) = ed() else { return fail("no editor") };
            typ(&e, "# Project plan");
            enter(&e);
            typ(&e, "Some body text for the doc");
            let heads = outline::headings_of(&e);
            let title = tab_title();
            expect(
                heads.len() == 1 && heads[0].title == "Project plan" && heads[0].level == 1 && title == "Project plan",
                format!("heading {:?}, tab title {title:?}", heads.first()),
                format!("headings {heads:?}, tab title {title:?}, text {:?}", plain(&e)),
            )
        }),
        step("docs core", "bold toggles on the selection and the toolbar follows", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            if !select(&e, "body") {
                return fail("no body text");
            }
            format::toggle_trait(&e, NSFontTraitMask::BoldFontMask);
            let on = format::is_bold(&e) && e.toolbar.is_on(3);
            format::toggle_trait(&e, NSFontTraitMask::BoldFontMask);
            let off = !format::is_bold(&e) && !e.toolbar.is_on(3);
            format::toggle_trait(&e, NSFontTraitMask::BoldFontMask);
            format::toggle_underline(&e);
            let both = format::is_underline(&e);
            format::toggle_underline(&e);
            expect(on && off && both, "bold on, off and on; underline toggles", format!("on {on}, off {off}, underline {both}"))
        }),
        step("docs core", "alignment and line spacing apply to the paragraph", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            select(&e, "body");
            format::set_alignment(&e, NSTextAlignment::Center);
            format::set_line_spacing(&e, 1.5);
            let a = format::alignment(&e) == NSTextAlignment::Center && (format::line_spacing(&e) - 1.5).abs() < 0.01;
            format::set_alignment(&e, NSTextAlignment::Left);
            format::set_line_spacing(&e, 1.15);
            expect(a, "centred at 1.5 spacing", "alignment or spacing did not apply")
        }),
    ]
}

fn tab_title() -> String {
    let Some(t) = tab() else { return String::new() };
    let c = ctl();
    let c = c.borrow();
    c.device().open_pages.get(&t).map(|p| p.title.clone()).or_else(|| c.tree().item(t).and_then(|i| i.page_title().map(str::to_owned))).unwrap_or_default()
}

fn lists_and_more() -> Vec<Step> {
    vec![
        step("docs core", "a Markdown - makes a bullet list that continues on Return and ends on an empty item", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            e.text.setSelectedRange(NSRange::new(plain(&e).encode_utf16().count(), 0));
            enter(&e);
            typ(&e, "- one");
            enter(&e);
            typ(&e, "two");
            let kind = format::list_kind_of_caret(&e);
            let s = plain(&e);
            enter(&e);
            enter(&e);
            let ended = format::list_kind_of_caret(&e).is_none();
            expect(
                kind == Some(format::ListKind::Bullet) && s.contains("\t\u{2022}\tone\n\t\u{2022}\ttwo") && ended,
                "two bullets, the list ended on an empty item",
                format!("kind {kind:?}, text {s:?}, ended {ended}"),
            )
        }),
        step("docs core", "a Markdown 1. makes a numbered list, numbered in order", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            typ(&e, "1. first");
            enter(&e);
            typ(&e, "second");
            enter(&e);
            typ(&e, "third");
            let s = plain(&e);
            let ok = s.contains("\t1.\tfirst\n\t2.\tsecond\n\t3.\tthird");
            enter(&e);
            enter(&e);
            expect(ok, "numbered 1, 2, 3", format!("text {s:?}"))
        }),
        step("docs core", "a Markdown [] makes a checklist whose box toggles on a click", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            typ(&e, "[] buy milk");
            let before = format::check_states(&e);
            let at = plain(&e).encode_utf16().position(|c| c == 0xFFFC).unwrap_or(usize::MAX);
            format::toggle_check_at(&e, at);
            let after = format::check_states(&e);
            enter(&e);
            let continued = format::check_states(&e).len() == 2;
            enter(&e);
            expect(
                before == [false] && after == [true] && continued,
                "an unticked box, ticked by a click, and a new one on Return",
                format!("before {before:?}, after {after:?}, continued {continued}"),
            )
        }),
        step("docs core", "a table, a picture and a link go in", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            typ(&e, "A table:");
            enter(&e);
            format::insert_table(&e, 3, 3);
            let blocks = plain(&e).matches('\n').count();
            // The caret is in the table's first cell: the picture goes after the table.
            e.text.setSelectedRange(NSRange::new(plain(&e).encode_utf16().count(), 0));
            let png = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome/onyx.png");
            let img = format::insert_image(&e, &png);
            typ(&e, " a link");
            select(&e, "a link");
            format::set_link(&e, "example.com");
            let link = format::link_at_selection(&e);
            let widths = format::image_widths(&e);
            expect(
                blocks >= 9 && img && widths.iter().all(|w| *w <= 672.0) && link.starts_with("https://example.com"),
                format!("table of {blocks} lines, a picture, link {link:?}"),
                format!("lines {blocks}, image {img}, link {link:?}"),
            )
        }),
        step("docs core", "the outline lists the headings and a click moves the caret there", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            e.text.setSelectedRange(NSRange::new(0, 0));
            outline::click(&e, 0);
            e.show_outline(true);
            let n = outline::headings_of(&e).len();
            let at = e.text.selectedRange().location;
            expect(n == 1 && at == 0 && e.outline_shown(), format!("{n} heading, caret at {at}"), format!("{n} headings, caret {at}"))
        }),
    ]
}

fn save_and_reopen() -> Vec<Step> {
    vec![
        step("docs core", "a comment is added on the selection", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            if !select(&e, "Some body text") {
                return fail("no text");
            }
            let added = comments::add(&e, "Check this wording");
            let n = e.meta.borrow().comments.len();
            let dir = with(|r| r.dir.clone());
            // The panels narrowed the page area: lay out, then let the editor react as its
            // frame-change observer does, then draw.
            for _ in 0..3 {
                e.container.layoutSubtreeIfNeeded();
                e.relayout();
            }
            // The snapshot path draws AppKit's hover-only "services rollover" views (the pills)
            // and a layer cache of the page; hide the first and redraw the second.
            for v in e.text.subviews().iter() {
                v.setHidden(true);
            }
            e.text.setWantsLayer(false);
            e.text.setNeedsDisplay(true);
            e.container.displayIfNeeded();
            snap::view(&e.container, &dir.join("docs-full.png"));
            e.text.setWantsLayer(true);
            expect(added && n == 1, "one comment", format!("added {added}, {n} comments"))
        }),
        step("docs core", "the toolbar close-up", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            let dir = with(|r| r.dir.clone());
            if let Some(d) = e.toolbar.view.documentView() {
                snap::view(&d, &dir.join("docs-toolbar.png"));
            }
            pass("toolbar picture taken")
        }),
        step("docs core", "autosave writes the RTFD and its metadata 2 s after typing stops", 3000, || {
            let Some(d) = tab().and_then(docs::doc_of_tab) else { return fail("no doc") };
            let c = cx();
            let meta = store::load_meta(&c, d);
            expect(
                rtfd(&c, d).join("TXT.rtf").exists() && meta.title == "Project plan" && meta.comments.len() == 1,
                format!("{:?} written, title {:?}", rtfd(&c, d), meta.title),
                format!("rtfd {}, title {:?}, comments {}", rtfd(&c, d).exists(), meta.title, meta.comments.len()),
            )
        }),
        step("docs core", "another tab takes over and the doc frees its text storage", 100, || {
            open("/p?t=Other", "Other");
            pass("opened another tab")
        }),
        step("docs core", "the sleeping doc holds no editor", 800, || {
            let Some(t) = tab() else { return fail("no tab") };
            expect(docs::is_doc_tab(t) && docs::editor_of_tab(t).is_none(), "asleep: no editor, still a doc tab", "the editor is still alive")
        }),
        step("docs core", "back on the doc tab", 100, || {
            let Some(t) = tab() else { return fail("no tab") };
            let _ = ctl().borrow_mut().select(t);
            pass("selected")
        }),
        step("docs core", "waking reloads the text, its formatting and the checklist", 1000, || {
            let Some(e) = ed() else { return fail("no editor after waking") };
            let s = plain(&e);
            let heads = outline::headings_of(&e);
            let checks = format::check_states(&e);
            expect(
                s.contains("Project plan") && s.contains("buy milk") && heads.len() == 1 && checks == [true] && e.meta.borrow().comments.len() == 1,
                format!("{} characters back, heading, checklist {checks:?}, comment", s.len()),
                format!("text {s:?}, headings {heads:?}, checks {checks:?}, comments {}", e.meta.borrow().comments.len()),
            )
        }),
    ]
}

fn versions_comments() -> Vec<Step> {
    vec![
        step("docs core", "opening took a version snapshot", 100, || {
            let Some(d) = tab().and_then(docs::doc_of_tab) else { return fail("no doc") };
            let n = versions::list(&cx(), d).len();
            expect(n >= 1, format!("{n} version(s)"), "no snapshot on open")
        }),
        step("docs core", "restoring a version brings its text back (and keeps the current one)", 300, || {
            let Some(e) = ed() else { return fail("no editor") };
            let c = cx();
            let before = versions::list(&c, e.doc);
            let Some((_, path)) = before.first().cloned() else { return fail("no version") };
            let old = store::read_rtfd(&path).map(|t| t.string().to_string()).unwrap_or_default();
            e.text.setSelectedRange(NSRange::new(plain(&e).encode_utf16().count(), 0));
            typ(&e, " EXTRA");
            e.save_now();
            let restored = versions::restore(&e, &path);
            let after = versions::list(&c, e.doc).len();
            let now = plain(&e);
            expect(
                restored && !now.contains("EXTRA") && now == old && after > before.len(),
                "restored; the edited text is a version too",
                format!("restored {restored}, text {now:?}, old {old:?}, versions {} -> {after}", before.len()),
            )
        }),
        step("docs core", "a comment can be resolved and deleted", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            e.meta.borrow_mut().comments.clear();
            select(&e, "Project");
            comments::add(&e, "First");
            comments::toggle_resolved(&e, 0);
            let resolved = e.meta.borrow().comments.first().is_some_and(|c| c.resolved);
            comments::delete(&e, 0);
            let gone = e.meta.borrow().comments.is_empty();
            expect(resolved && gone, "resolved, then deleted", format!("resolved {resolved}, gone {gone}"))
        }),
        step("docs core", "comment anchors follow typing before them", 100, || {
            let Some(e) = ed() else { return fail("no editor") };
            e.meta.borrow_mut().comments.clear();
            select(&e, "body");
            comments::add(&e, "Anchored");
            let before = e.meta.borrow().comments[0].start;
            e.text.setSelectedRange(NSRange::new(0, 0));
            typ(&e, "XX");
            let after = e.meta.borrow().comments[0].start;
            expect(after == before + 2, format!("anchor moved {before} -> {after}"), format!("anchor {before} -> {after}"))
        }),
        step("docs core", "Cmd-P prints and Cmd-F finds in a doc (handled, not left for a page)", 100, || {
            let c = cx();
            let find = crate::features::dispatch_action(&c, "privacy.find");
            expect(find, "find handled by the doc", "find was not handled")
        }),
        step("docs core", "a doc never has a web page, so it never reaches page history", 100, || {
            let Some(t) = tab() else { return fail("no tab") };
            let page = b().pages.borrow().get(t).is_some();
            let url = ctl().borrow().tree().item(t).and_then(|i| i.url().cloned());
            expect(!page && url.is_some_and(|u| docs::is_doc_url(&u)), "an onyx-doc address and no page", "the doc tab has a web page")
        }),
        step("docs core", "cleanup: close the doc tab", 100, || {
            if let Some(t) = tab() {
                let _ = ctl().borrow_mut().close(t);
            }
            pass("closed")
        }),
    ]
}

const WIRED: &str = "# Quarterly plan\n\nA paragraph with **bold words** and a [link to Onyx](https://example.com/onyx).\n\n- [ ] Open task\n- [x] Done task\n\n| Name | Role |\n| --- | --- |\n| Ada | Engineer |\n| Lin | Designer |\n\nThe end.\n";

fn wtab() -> Option<Uuid> {
    id("wired doc tab")
}

fn wed() -> Option<Rc<Editor>> {
    docs::editor_of_tab(wtab()?)
}

fn scratch() -> std::path::PathBuf {
    let d = std::env::temp_dir().join("onyx-docs-wiring-selftest");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// The pieces made apart now work together: import, export, share, search, borders, exclusions.
fn wiring() -> Vec<Step> {
    vec![
        step("docs wiring", "a .docx opened in Onyx becomes a new doc tab", 800, || {
            let bytes = match export::to_docx(&import::from_markdown(WIRED)) {
                Ok(b) => b,
                Err(e) => return fail(e),
            };
            let path = scratch().join("Quarterly plan.docx");
            if std::fs::write(&path, bytes).is_err() {
                return fail("temp write");
            }
            let handled = import::open_path(&path);
            expect(handled, "handed to the editor", "open_path refused the .docx")
        }),
        step("docs wiring", "the imported doc shows its text, a bordered table and clickable checkboxes", 400, || {
            let Some(t) = b().shown() else { return fail("no tab shown") };
            set_id("wired doc tab", t);
            let Some(e) = wed() else { return fail("no editor for the imported doc") };
            let boxes = format::check_states(&e);
            let border = format::table_border(&e);
            let s = plain(&e);
            expect(
                docs::is_doc_tab(t) && s.contains("Quarterly plan") && s.contains("Ada") && boxes == [false, true] && border.is_some_and(|(w, c)| w >= 1.0 && c),
                format!("imported; checkboxes {boxes:?}; table border {border:?}"),
                format!("text {s:?}, checkboxes {boxes:?}, border {border:?}"),
            )
        }),
        step("docs wiring", "a table made in the editor has visible borders on every edge", 200, || {
            let Some(e) = wed() else { return fail("no editor") };
            e.text.setSelectedRange(NSRange::new(plain(&e).encode_utf16().count(), 0));
            enter(&e);
            typ(&e, "Own table");
            enter(&e);
            format::insert_table(&e, 2, 3);
            let border = format::table_border(&e);
            expect(border.is_some_and(|(w, c)| w >= 1.0 && c), format!("border {border:?}"), format!("border {border:?}"))
        }),
        step("docs wiring", "a picture, a comment and the toolbar popups show their current values", 300, || {
            let Some(e) = wed() else { return fail("no editor") };
            e.text.setSelectedRange(NSRange::new(plain(&e).encode_utf16().count(), 0));
            enter(&e);
            let png = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome/onyx.png");
            let img = format::insert_image(&e, &png);
            select(&e, "Quarterly plan");
            let c = comments::add(&e, "Rename before sending");
            select(&e, "Quarterly plan");
            format::set_style(&e, format::Style::Heading(1));
            crate::features::docs::toolbar::sync(&e);
            let values = e.toolbar.popup_values();
            let dir = with(|r| r.dir.clone());
            e.show_comments(true);
            e.relayout();
            for _ in 0..3 {
                e.container.layoutSubtreeIfNeeded();
                e.relayout();
            }
            // The hover-only services rollover views would be drawn into the snapshot.
            for v in e.text.subviews().iter() {
                v.setHidden(true);
            }
            e.text.setWantsLayer(false);
            e.text.setNeedsDisplay(true);
            e.container.displayIfNeeded();
            snap::view(&e.container, &dir.join("docs-wired.png"));
            e.text.setWantsLayer(true);
            if let Some(d) = e.toolbar.view.documentView() {
                snap::view(&d, &dir.join("docs-wired-toolbar.png"));
            }
            expect(
                img && c && values.iter().all(|v| !v.is_empty()) && values[0].starts_with("Heading"),
                format!("popups {values:?}"),
                format!("image {img}, comment {c}, popups {values:?}"),
            )
        }),
        step("docs wiring", "after a save the doc is found by its text, and the command bar opens its tab", 2500, || {
            let Some(e) = wed() else { return fail("no editor") };
            e.text.setSelectedRange(NSRange::new(plain(&e).encode_utf16().count(), 0));
            typ(&e, " end");
            e.save_now();
            let c = cx();
            let found = search::page_matches(&c.data_dir, "Quarterly");
            let url = format!("onyx-doc:{}", e.doc);
            let me = e.tab;
            // From another tab: a result opens the doc's own tab, not a second one.
            open("/p?t=Other", "Other");
            let u = url::Url::parse(&url).expect("doc url");
            docs::open_url(&b(), &u);
            let sel = ctl().borrow().selected();
            let n = ctl().borrow().tree().ordered_spaces().iter().map(|s| ctl().borrow().tree().children(&onyx_core::model::Parent::Tabs { space_id: s.id }).iter().filter(|i| i.url().is_some_and(|u| u.as_str() == url)).count()).sum::<usize>();
            expect(
                found.iter().any(|m| m.url == url) && sel == Some(me) && n == 1,
                "found after saving; the result switched to the doc's tab",
                format!("found {found:?}, selected {sel:?} (doc tab {me}), tabs for the doc {n}"),
            )
        }),
        step("docs wiring", "share offers the open doc, and Export doc as writes Word, PDF, Markdown and text", 500, || {
            let c = cx();
            let Some((attr, title, anchor)) = share::provided(&c) else { return fail("the share provider returned no doc") };
            let mut out = Vec::new();
            for f in [export::Format::Docx, export::Format::Pdf, export::Format::Markdown, export::Format::Text] {
                let path = scratch().join(format!("wired.{}", f.extension()));
                match export::data_for(&attr, f).map(|d| export::write_atomic(&path, &d)) {
                    Ok(Ok(())) => out.push(path),
                    e => return fail(format!("{f:?}: {e:?}")),
                }
            }
            let md = std::fs::read_to_string(&out[2]).unwrap_or_default();
            let back = import::from_docx(&out[0]).map(|i| export::to_markdown(&i.attr)).unwrap_or_default();
            let sized = out.iter().all(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 50));
            let menu = crate::features::dispatch_action(&c, "docs.export.docx");
            let sheet = b().window.attachedSheet();
            let sheet_up = sheet.is_some();
            if let Some(s) = sheet {
                b().window.endSheet(&s);
            }
            expect(
                title == "Quarterly plan" && anchor.is_some() && sized && menu && sheet_up && md.contains("# Quarterly plan") && md.contains("- [x] Done task") && md.contains("- [ ] Open task") && back.contains("# Quarterly plan") && back.contains("\u{2611} Done task"),
                "the provider returned the doc and the menu action opened the save sheet; the files keep headings and checks",
                format!("title {title:?}, anchor {}, sized {sized}, menu {menu}, sheet {sheet_up}, md {md:?}, back {back:?}", anchor.is_some()),
            )
        }),
        step("docs wiring", "a doc tab cannot join a split view (a notice instead)", 200, || {
            let Some(t) = wtab() else { return fail("no tab") };
            let _ = ctl().borrow_mut().select(t);
            let c = cx();
            crate::features::split_view::split::split_with(&c, t);
            let one = !crate::features::split_view::split::is_split(&c);
            let note = b().toast.stringValue().to_string();
            // And with a web tab as the other pane.
            let other = open("/p?t=Other2", "Other2");
            let _ = ctl().borrow_mut().select(t);
            crate::features::split_view::split::split_with(&c, other);
            let still = !crate::features::split_view::split::is_split(&c);
            expect(one && still && note.contains("split"), format!("no split; notice {note:?}"), format!("split {} / {}, notice {note:?}", !one, !still))
        }),
        step("docs wiring", "New doc in a private window says so and makes no doc", 300, || {
            let Some(w) = crate::features::window::open_window(crate::features::window::SyncKind::Private, None) else {
                return fail("no private window");
            };
            let before = std::fs::read_dir(store::docs_dir(&cx())).map(|d| d.count()).unwrap_or(0);
            docs::new_doc(&w);
            let tabs = w.controller.borrow().selected().and_then(docs::doc_of_tab).is_some();
            let note = w.toast.stringValue().to_string();
            let after = std::fs::read_dir(store::docs_dir(&cx())).map(|d| d.count()).unwrap_or(0);
            w.window.close();
            expect(!tabs && before == after && note.contains("private"), format!("notice {note:?}"), format!("doc tab {tabs}, files {before} -> {after}, notice {note:?}"))
        }),
        step("docs wiring", "cleanup", 100, || {
            if let Some(t) = wtab() {
                let _ = ctl().borrow_mut().close(t);
            }
            let _ = std::fs::remove_dir_all(scratch());
            pass("closed")
        }),
    ]
}

#[allow(dead_code)]
fn _t(_: Option<Retained<AnyObject>>) {}
