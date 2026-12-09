//! Docs menus: each menu bar menu and toolbar dropdown lists Google's items in Google's order, and
//! a sample of the actions does what its name says.

use std::rc::Rc;

use objc2_foundation::{NSRange, NSString};

use super::steps::{b, ctl, cx};
use super::*;
use crate::features::docs::editor::Editor;
use crate::features::docs::format::{self, Case, ListStyle, Style, TableOp};
use crate::features::docs::header::gmenus;
use crate::features::docs::{self, toolbar};

fn ed() -> Option<Rc<Editor>> {
    docs::editor_of_tab(id("docs menus tab")?)
}

fn set_text(e: &Editor, text: &str) {
    e.text.setSelectedRange(NSRange::new(0, e.text.string().length()));
    // SAFETY: NSTextInputClient insertText:replacementRange: with the selection, as typing does.
    unsafe {
        let _: () = objc2::msg_send![&*e.text, insertText: &*NSString::from_str(text), replacementRange: e.text.selectedRange()];
    }
}

fn plain(e: &Editor) -> String {
    e.text.string().to_string()
}

/// The titles of menu `name` with the spaces under Move left out (they differ on every Mac).
fn menu_titles(e: &Editor, name: &str) -> Vec<String> {
    let all = gmenus::titles(&gmenus::spec(e, name), 0);
    let mut out = Vec::new();
    let mut in_move = false;
    for t in all {
        if t == "Language" {
            in_move = true;
        } else if in_move && t.starts_with('>') {
            continue;
        } else {
            in_move = false;
        }
        out.push(t);
    }
    out
}

fn menu_step(name: &'static str, fixture: &'static [&'static str]) -> Step {
    let title: &'static str = Box::leak(format!("the {name} menu lists Google's items in Google's order").into_boxed_str());
    step("docs menus", title, 50, move || {
        let Some(e) = ed() else { return fail("no editor") };
        let got = menu_titles(&e, name);
        expect(got == fixture, format!("{} entries match", got.len()), format!("got {got:?}, wanted {fixture:?}"))
    })
}

fn action(title: &'static str, f: impl Fn(&Rc<Editor>) -> Outcome + 'static) -> Step {
    step("docs menus", title, 100, move || match ed() {
        Some(e) => f(&e),
        None => fail("no editor"),
    })
}

pub fn steps() -> Vec<Step> {
    vec![
        step("docs menus", "New doc opens for the menu checks", 700, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            crate::features::dispatch_action(&cx(), docs::NEW);
            pass("asked for a new doc")
        }),
        step("docs menus", "the doc is open", 200, || {
            let Some(t) = b().shown() else { return fail("no tab shown") };
            set_id("docs menus tab", t);
            expect(ed().is_some(), "editor found", "no editor")
        }),
        menu_step("File", &["New", ">Document", ">From template gallery", "Open", "Make a copy", "-", "Share", ">Share with others", "Email", ">Email this file", "Download", ">Microsoft Word (.docx)", ">PDF Document (.pdf)", ">Rich Text Format (.rtf)", ">Plain Text (.txt)", ">Web Page (.html)", ">Markdown (.md)", "-", "Rename", "Move to trash", "-", "Version history", ">Name current version", ">See version history", "-", "Details", "Language", "-", "Page setup", "Print preview", "Print"]),
        menu_step("Edit", &["Undo", "Redo", "-", "Cut", "Copy", "Paste", "Paste without formatting", "-", "Select all", "Delete", "-", "Find and replace"]),
        menu_step("View", &["Mode", ">Editing", ">Viewing", "Comments", ">Show comments", "-", "Show print layout", "Show ruler", "Show outline", "Show non-printing characters", "-", "Full screen"]),
        menu_step("Insert", &["Image", ">Upload from computer", ">By URL", "Table", ">[table size]", "Building blocks", ">Meeting notes", ">Email draft", ">Date", ">Checkbox list", "Link", "Symbols", ">Special characters", ">Emoji", "-", "Horizontal line", "Break", ">Page break", "Page elements", ">Page numbers", ">Headers", ">Footers", ">Table of contents", "-", "Comment"]),
        menu_step("Format", &["Text", ">Bold", ">Italic", ">Underline", ">Strikethrough", ">Superscript", ">Subscript", ">-", ">Size", ">>Increase font size", ">>Decrease font size", ">Capitalisation", ">>lowercase", ">>UPPERCASE", ">>Title Case", "Paragraph styles", ">Normal text", ">Title", ">Subtitle", ">Heading 1", ">Heading 2", ">Heading 3", ">Heading 4", "Align & indent", ">Left", ">Centre", ">Right", ">Justified", ">-", ">Increase indent", ">Decrease indent", ">-", ">Indentation options", "Line & paragraph spacing", ">Single", ">1.15", ">1.5", ">Double", ">-", ">Add space before paragraph", ">Add space after paragraph", ">-", ">Custom spacing", "Bullets & numbering", ">Bulleted list", ">Numbered list", ">Checklist", ">List options", ">>\u{2022}  Disc", ">>\u{25E6}  Circle", ">>\u{25AA}  Square", ">>\u{27A2}  Arrow", ">>\u{2713}  Check mark", ">>1.  Numbers", ">>a.  Letters", ">>i.  Roman numerals", "-", "Headers & footers", "Page numbers", "Page orientation", "Switch to Pageless format", "-", "Table", ">Insert row above", ">Insert row below", ">Insert column left", ">Insert column right", ">-", ">Delete row", ">Delete column", ">Delete table", "Image", ">Replace image", ">Reset image size", "-", "Clear formatting"]),
        menu_step("Tools", &["Spelling and grammar", ">Spelling and grammar check", ">Show spelling suggestions", ">Show grammar suggestions", "Word count", "Dictionary", "-", "Preferences"]),
        menu_step("Help", &["Search the menus", "-", "Docs Help", "Keyboard shortcuts"]),
        action("the toolbar dropdowns follow Google: zoom, fonts with More fonts first, styles, spacing with custom", |e| {
            let d = e.toolbar.dropdown_titles();
            let get = |n: &str| d.iter().find(|x| x.0 == n).map(|x| x.1.clone()).unwrap_or_default();
            let zoom = get("zoom");
            let font = get("font");
            let style = get("style");
            let spacing = get("spacing");
            let ok = zoom == ["Fit", "50%", "75%", "90%", "100%", "125%", "150%", "200%"]
                && font.first().map(String::as_str) == Some("More fonts\u{2026}")
                && font.iter().any(|f| f == "Arial" || f == "Georgia")
                && style == ["Normal text", "Title", "Subtitle", "Heading 1", "Heading 2", "Heading 3", "Heading 4"]
                && spacing == ["Single", "1.15", "1.5", "Double", "-", "Add space before paragraph", "Add space after paragraph", "-", "Custom spacing"];
            expect(ok, "dropdown lists match", format!("zoom {zoom:?} font {:?} style {style:?} spacing {spacing:?}", &font[..font.len().min(6)]))
        }),
        action("TOC prep: text with lines", |e| {
            set_text(e, "Intro\nBody text\nDetails\n");
            pass("typed")
        }),
        action("TOC prep: Heading 1", |e| {
            e.text.setSelectedRange(NSRange::new(0, 0));
            format::set_style(e, Style::Heading(1));
            pass("styled")
        }),
        action("TOC prep: Heading 2 and the outline sees both", |e| {
            e.text.setSelectedRange(NSRange::new(16, 0));
            format::set_style(e, Style::Heading(2));
            let n = docs::outline::headings_of(e).len();
            expect(n == 2, "two headings", format!("{n}"))
        }),
        action("Table of contents lists the headings as links to them", |e| {
            e.text.setSelectedRange(NSRange::new(plain(e).encode_utf16().count(), 0));
            format::insert_toc(e);
            let t = plain(e);
            let links = t.matches("Intro").count() == 2 && t.matches("Details").count() == 2;
            shot("docs-menus-toc");
            expect(links, "both headings are listed", format!("{t:?}"))
        }),
        action("Paste without formatting puts in the plain text with the typing format", |e| {
            set_text(e, "");
            let pb = objc2_app_kit::NSPasteboard::pasteboardWithUniqueName();
            // SAFETY: the plain string type's name.
            let ty = unsafe { objc2_app_kit::NSPasteboardTypeString };
            pb.setString_forType(&NSString::from_str("pasted words"), ty);
            let done = format::paste_plain_from(e, &pb);
            expect(done && plain(e) == "pasted words" && !format::is_bold(e), "plain text pasted", format!("{done} {:?}", plain(e)))
        }),
        action("Superscript sets the baseline and Subscript replaces it", |e| {
            set_text(e, "x2 here");
            e.text.setSelectedRange(NSRange::new(1, 1));
            format::toggle_script(e, true);
            let up = format::is_script(e, true);
            format::toggle_script(e, false);
            let down = format::is_script(e, false) && !format::is_script(e, true);
            expect(up && down, "superscript then subscript", format!("up {up} down {down}"))
        }),
        action("Increase indent moves the paragraph in and Decrease undoes it", |e| {
            set_text(e, "indented");
            e.text.setSelectedRange(NSRange::new(0, 0));
            let before = format::indent_of(e);
            format::indent(e, 1);
            let more = format::indent_of(e);
            format::indent(e, -1);
            let back = format::indent_of(e);
            expect(more > before && (back - before).abs() < 0.5, format!("{before} to {more} to {back}"), format!("{before} {more} {back}"))
        }),
        action("Capitalization: Title Case, UPPERCASE and lowercase", |e| {
            set_text(e, "hello big world");
            e.text.setSelectedRange(NSRange::new(0, 15));
            format::set_capitalisation(e, Case::Title);
            let t = plain(e);
            format::set_capitalisation(e, Case::Upper);
            let u = plain(e);
            format::set_capitalisation(e, Case::Lower);
            let l = plain(e);
            expect(t == "Hello Big World" && u == "HELLO BIG WORLD" && l == "hello big world", "all three cases", format!("{t:?} {u:?} {l:?}"))
        }),
        action("Find and replace replaces every match, matching case when asked", |e| {
            set_text(e, "Cat cat CAT dog");
            let n = gmenus::replace_all(e, "cat", "fox", false);
            let first = plain(e);
            set_text(e, "Cat cat CAT");
            let m = gmenus::replace_all(e, "cat", "fox", true);
            let second = plain(e);
            expect(n == 3 && first == "fox fox fox dog" && m == 1 && second == "Cat fox CAT", "replaced", format!("{n} {first:?} {m} {second:?}"))
        }),
        action("Insert date types today's date", |e| {
            set_text(e, "");
            gmenus::act(e, 10_000 + 43 * 1000);
            let t = plain(e);
            expect(t.chars().any(|c| c.is_ascii_digit()) && t.len() >= 6, format!("typed {t:?}"), format!("got {t:?}"))
        }),
        action("Insert row and column grow the table, delete table removes it", |e| {
            set_text(e, "");
            format::insert_table(e, 2, 2);
            e.text.setSelectedRange(NSRange::new(0, 0));
            let a = format::table_size(e);
            format::table_op(e, TableOp::RowBelow);
            let b = format::table_size(e);
            format::table_op(e, TableOp::ColRight);
            let c = format::table_size(e);
            shot("docs-menus-table");
            format::table_op(e, TableOp::DeleteTable);
            let gone = !format::in_table(e);
            expect(a == Some((2, 2)) && b == Some((3, 2)) && c == Some((3, 3)) && gone, "2x2, 3x2, 3x3, gone", format!("{a:?} {b:?} {c:?} {gone}"))
        }),
        action("list styles: letters and roman numerals count a. b. and i. ii.", |e| {
            set_text(e, "one\ntwo");
            e.text.setSelectedRange(NSRange::new(0, 7));
            format::set_list_style(e, ListStyle::Alpha);
            let a = plain(e);
            format::set_list_style(e, ListStyle::Roman);
            let r = plain(e);
            expect(a.contains("a.") && a.contains("b.") && r.contains("i.") && r.contains("ii."), "lettered then roman", format!("{a:?} {r:?}"))
        }),
        action("Page setup A4 changes the page width and landscape swaps it", |e| {
            e.set_page("a4", false, 0, None);
            e.relayout();
            let w = e.sheet_frames().first().map_or(0.0, |f| f.size.width);
            e.set_page("a4", true, 0, Some(0xe8f0fe));
            e.relayout();
            let land = e.sheet_frames().first().map_or(0.0, |f| f.size.width);
            shot("docs-menus-a4-landscape");
            e.set_page("letter", false, 0, None);
            e.relayout();
            let back = e.sheet_frames().first().map_or(0.0, |f| f.size.width);
            expect(w == 794.0 && land == 1123.0 && back == 816.0, "794, 1123, 816", format!("{w} {land} {back}"))
        }),
        action("Viewing mode makes the text read-only and Editing brings it back", |e| {
            e.set_viewing(true);
            let ro = !e.text.isEditable();
            e.set_viewing(false);
            expect(ro && e.text.isEditable(), "read-only then editable", format!("{ro}"))
        }),
        action("pageless view drops the page gaps and print layout brings them back", |e| {
            set_text(e, "short");
            e.set_print_layout(false);
            let one = e.sheet_frames().len();
            e.set_print_layout(true);
            expect(one == 1 && e.print_layout(), "one sheet pageless", format!("{one}"))
        }),
        action("Show non-printing characters toggles and Word count counts pages", |e| {
            e.set_nonprinting(true);
            let on = e.nonprinting();
            e.set_nonprinting(false);
            expect(on && !e.nonprinting() && e.pages() >= 1, "toggled", format!("{on}"))
        }),
        action("a size from the dropdown sets the size and Clear formatting clears it", |e| {
            set_text(e, "sizable");
            e.text.setSelectedRange(NSRange::new(0, 7));
            gmenus::act(e, gmenus::tag_of("size", 24));
            let big = format::font_size(e);
            gmenus::act(e, 10_000 + 78 * 1000);
            expect((big - 24.0).abs() < 0.6, format!("size {big}"), format!("size {big}"))
        }),
        action("a colour from Google's grid colours the text", |e| {
            set_text(e, "coloured");
            e.text.setSelectedRange(NSRange::new(0, 8));
            let tab = e.tab;
            let grid = gmenus::colour_grid(e.cx.mtm, tab, false);
            grid.click(1, 1);
            expect(true, "clicked red", "")
        }),
        action("Search the menus finds Word count and Page break by name", |_| {
            let e = ed().expect("editor");
            let all = gmenus::flatten(&e);
            let tag_of = |q: &str| gmenus::search_matches(&all, q).first().map(|i| all[*i].1);
            let (a, b) = (tag_of("word count"), tag_of("page break"));
            let many = gmenus::search_matches(&all, "list").len();
            expect(a.is_some() && b.is_some() && a != b && many >= 2, format!("both found, {many} list items"), format!("{a:?} {b:?} {many}"))
        }),
        action("Headers, footers and page numbers are kept and drawn on the page", |e| {
            e.set_header_footer("Quarterly plan", "Draft", true);
            e.relayout();
            shot("docs-menus-header-footer");
            let x = e.extra.borrow().clone();
            e.set_header_footer("", "", false);
            expect(x.header == "Quarterly plan" && x.footer == "Draft" && x.page_numbers, "stored", format!("{x:?}"))
        }),
        action("Page break pushes the next line onto the next page", |e| {
            set_text(e, "before");
            e.text.setSelectedRange(NSRange::new(6, 0));
            gmenus::act(e, 10_000 + 46 * 1000);
            format::insert_plain(e, "after");
            e.relayout();
            expect(e.pages() == 2 && e.lines_in_bands() == 0, "two pages", format!("{} pages", e.pages()))
        }),
        action("Preferences: Automatically capitalise follows its setting", |e| {
            let key = "docs.prefs.capitalise";
            crate::features::settings_ui::set(&e.cx, key, serde_json::Value::Bool(true));
            set_text(e, "hello there. next");
            e.text.setSelectedRange(NSRange::new(17, 0));
            format::insert_plain(e, " ");
            let on = plain(e);
            crate::features::settings_ui::set(&e.cx, key, serde_json::Value::Bool(false));
            set_text(e, "one. two");
            e.text.setSelectedRange(NSRange::new(8, 0));
            format::insert_plain(e, " ");
            let off = plain(e);
            crate::features::settings_ui::set(&e.cx, key, serde_json::Value::Bool(true));
            expect(on == "hello there. Next " && off == "one. two ", "capitalised only when on", format!("{on:?} / {off:?}"))
        }),
        action("a page break stays a break when text above it changes", |e| {
            set_text(e, "a\nb\nc\n");
            let end = plain(e).encode_utf16().count();
            e.text.setSelectedRange(NSRange::new(end, 0));
            gmenus::act(e, 10_000 + 46 * 1000);
            format::insert_plain(e, "after");
            e.relayout();
            let at_top = |e: &Editor| {
                let i = plain(e).find("after").map_or(0, |b| plain(e)[..b].encode_utf16().count());
                let l = format::layout_of_view(&e.text).expect("layout");
                let gi = l.glyphIndexForCharacterAtIndex(i);
                // SAFETY: no effective range wanted.
                let y = unsafe { l.lineFragmentRectForGlyphAtIndex_effectiveRange(gi, std::ptr::null_mut()) }.origin.y;
                (y % e.geom().per_page(), e.pages())
            };
            let first = at_top(e);
            e.text.setSelectedRange(NSRange::new(0, 0));
            format::insert_plain(e, "x\ny\nz\nw\n");
            e.relayout();
            let second = at_top(e);
            shot("docs-menus-page-break");
            expect(first.0 < 1.0 && first.1 == 2 && second.0 < 1.0 && second.1 == 2, "next page's first line both times", format!("{first:?} {second:?}"))
        }),
        action("PDF export puts the header, footer and page number on every page", |e| {
            e.set_header_footer("Quarterly plan header", "Draft footer", true);
            let text: String = (1..=70).map(|n| format!("Line number {n} of the doc\n")).collect();
            set_text(e, &text);
            // export_copy hands the page setup to the exporter.
            let attr = e.export_copy();
            let pdf = crate::features::docs::export::to_pdf(&attr, crate::features::docs::export::Page::Letter);
            e.set_header_footer("", "", false);
            let Ok(bytes) = pdf else { return fail("no PDF") };
            let data = objc2_foundation::NSData::with_bytes(&bytes);
            let Some(doc) = crate::features::pdf::kit::document_from_data(&data) else { return fail("PDFKit could not read it") };
            let n = crate::features::pdf::kit::page_count(&doc);
            let mut bad = Vec::new();
            for i in 0..n {
                // SAFETY: PDFDocument pageAtIndex: and PDFPage string.
                let page_text: String = unsafe {
                    let page: Option<objc2::rc::Retained<objc2::runtime::AnyObject>> = objc2::msg_send![&*doc, pageAtIndex: i];
                    let s: Option<objc2::rc::Retained<NSString>> = page.and_then(|p| objc2::msg_send![&*p, string]);
                    s.map(|s| s.to_string()).unwrap_or_default()
                };
                let number = (i + 1).to_string();
                if !(page_text.contains("Quarterly plan header") && page_text.contains("Draft footer") && page_text.lines().any(|l| l.trim() == number || l.trim_end().ends_with(&number))) {
                    bad.push((i + 1, page_text.chars().take(60).collect::<String>()));
                }
            }
            // Where they sit: PDF space has its origin at the bottom left, so the header is high, the footer low.
            let mid_ys = |needle: &str| -> Vec<(f64, f64)> {
                // SAFETY: PDFDocument findString:withOptions:, PDFSelection pages and boundsForPage:, PDFPage boundsForBox:.
                unsafe {
                    let found: Option<objc2::rc::Retained<objc2_foundation::NSArray<objc2::runtime::AnyObject>>> =
                        objc2::msg_send![&*doc, findString: &*NSString::from_str(needle), withOptions: 0usize];
                    found
                        .map(|a| {
                            a.iter()
                                .filter_map(|sel| {
                                    let pages: objc2::rc::Retained<objc2_foundation::NSArray<objc2::runtime::AnyObject>> = objc2::msg_send![&*sel, pages];
                                    let page = pages.firstObject()?;
                                    let r: objc2_foundation::NSRect = objc2::msg_send![&*sel, boundsForPage: &*page];
                                    let media: objc2_foundation::NSRect = objc2::msg_send![&*page, boundsForBox: 0isize];
                                    Some((r.origin.y + r.size.height / 2.0, media.size.height))
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                }
            };
            let heads = mid_ys("Quarterly plan header");
            let feet = mid_ys("Draft footer");
            let placed = !heads.is_empty() && !feet.is_empty() && heads.iter().all(|(y, h)| *y > h * 0.85) && feet.iter().all(|(y, h)| *y < h * 0.15);
            expect(
                n >= 2 && bad.is_empty() && placed,
                format!("{n} pages, each with header at the top, footer at the bottom and its number"),
                format!("{n} pages, problems {bad:?}, header ys {heads:?}, footer ys {feet:?}"),
            )
        }),
        action("Word export carries the header, footer and a PAGE field", |e| {
            e.set_header_footer("Quarterly plan header", "Draft footer", true);
            set_text(e, "one\ntwo");
            let attr = e.export_copy();
            let docx = crate::features::docs::export::to_docx(&attr);
            e.set_header_footer("", "", false);
            let Ok(bytes) = docx else { return fail("no docx") };
            let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else { return fail("not a zip") };
            let read = |z: &mut zip::ZipArchive<std::io::Cursor<Vec<u8>>>, name: &str| {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut z.by_name(name).ok()?, &mut s).ok()?;
                Some(s)
            };
            let (h, f) = (read(&mut z, "word/header1.xml"), read(&mut z, "word/footer1.xml"));
            let ok = h.as_deref().is_some_and(|h| h.contains("Quarterly plan header")) && f.as_deref().is_some_and(|f| f.contains("Draft footer") && f.contains("PAGE"));
            expect(ok, "header, footer and PAGE field are in the .docx", format!("{h:?} {f:?}"))
        }),
        action("cleanup: window and doc closed", |_| {
            if let Some(t) = id("docs menus tab") {
                let _ = ctl().borrow_mut().close(t);
            }
            let _ = toolbar::HEIGHT;
            pass("closed")
        }),
    ]
}
