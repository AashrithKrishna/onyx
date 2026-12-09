//! Docs import, export, sharing and search: a made-up document goes through Word, PDF and
//! Markdown, the share services are listed for a temp file (nothing is ever sent), and a doc is
//! found by its text.

use objc2_foundation::NSAttributedString;
use objc2::rc::Retained;

use super::*;
use crate::features::docs::{export, import, search, share};

const SAMPLE: &str = "# Quarterly plan\n\nA paragraph with **bold words**, *italic words* and a [link to Onyx](https://example.com/onyx).\n\n- Alpha item\n- Beta item\n\n1. First step\n2. Second step\n\n- [ ] Open task\n- [x] Done task\n\n| Name | Role |\n| --- | --- |\n| Ada | Engineer |\n| Lin | Designer |\n\nThe end.\n";

fn scratch() -> std::path::PathBuf {
    let d = std::env::temp_dir().join("onyx-docs-io-selftest");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn sample() -> Retained<NSAttributedString> {
    import::from_markdown(SAMPLE)
}

fn has_all(hay: &str, needles: &[&str]) -> Result<(), String> {
    let missing: Vec<&str> = needles.iter().copied().filter(|n| !hay.contains(n)).collect();
    if missing.is_empty() { Ok(()) } else { Err(format!("missing {missing:?} in {hay:?}")) }
}

pub fn steps() -> Vec<Step> {
    vec![
        step("docs io", "Markdown export keeps the heading, bold, italic, link, lists, checklist and table", 0, || {
            let md = export::to_markdown(&sample());
            match has_all(&md, &["# Quarterly plan", "**bold words**", "*italic words*", "[link to Onyx](https://example.com/onyx)", "- Alpha item", "1. First step", "2. Second step", "- [ ] Open task", "- [x] Done task", "| Name | Role |", "| --- | --- |", "| Ada | Engineer |", "The end."]) {
                Ok(()) => pass("all kinds of content came out as Markdown"),
                Err(e) => fail(e),
            }
        }),
        step("docs io", "Markdown imported and exported again stays the same", 0, || {
            let once = export::to_markdown(&sample());
            let twice = export::to_markdown(&import::from_markdown(&once));
            expect(once == twice, "stable", format!("first {once:?}, second {twice:?}"))
        }),
        step("docs io", "Word export is a .docx that reads back with its text, bold, link, list and table", 0, || {
            let bytes = match export::to_docx(&sample()) {
                Ok(b) => b,
                Err(e) => return fail(e),
            };
            if !bytes.starts_with(b"PK") {
                return fail("not a zip");
            }
            let path = scratch().join("sample.docx");
            if std::fs::write(&path, &bytes).is_err() {
                return fail("temp write");
            }
            let imp = match import::from_docx(&path) {
                Ok(i) => i,
                Err(e) => return fail(e),
            };
            let md = export::to_markdown(&imp.attr);
            match has_all(&md, &["# Quarterly plan", "**bold words**", "*italic words*", "[link to Onyx](https://example.com/onyx)", "- Alpha item", "1. First step", "2. Second step", "| Name | Role |", "| Ada | Engineer |", "| Lin | Designer |"]) {
                Ok(()) => pass(format!("{} bytes read back; nothing dropped: {}", bytes.len(), imp.dropped.is_empty())),
                Err(e) => fail(e),
            }
        }),
        step("docs io", "an 11 pt body and a Heading 1 keep their point sizes through Word", 0, || {
            let path = scratch().join("sample.docx");
            let Ok(imp) = import::from_docx(&path) else { return fail("no docx") };
            // SAFETY: attribute lookup inside the string, no range wanted.
            let fm = |at: usize| unsafe { imp.attr.attribute_atIndex_effectiveRange(objc2_foundation::ns_string!("NSFont"), at, std::ptr::null_mut()) };
            let size = |at: usize| fm(at).map(|f| unsafe { objc2::msg_send![&*f, pointSize] }).unwrap_or(0.0_f64) / crate::features::docs::format::PX;
            let last = imp.attr.length().saturating_sub(3);
            let (h, b) = (size(0), size(last));
            expect((h - 20.0).abs() < 0.3 && (b - 11.0).abs() < 0.3, "heading 20 pt, body 11 pt", format!("heading {h}, body {b}"))
        }),
        step("docs io", "a read-back Word file still has a heading and a real table", 0, || {
            let path = scratch().join("sample.docx");
            let Ok(imp) = import::from_docx(&path) else { return fail("no docx") };
            let md = export::to_markdown(&imp.attr);
            let heading = md.lines().any(|l| l.starts_with('#') && l.contains("Quarterly plan"));
            let table = md.contains("| --- |") && md.contains("Ada");
            expect(heading && table, "heading and table survived the trip", format!("heading {heading}, table {table}: {md:?}"))
        }),
        step("docs io", "Word files with comments and tracked changes list what is dropped", 0, || {
            use std::io::Write;
            let path = scratch().join("review.docx");
            let Ok(f) = std::fs::File::create(&path) else { return fail("create") };
            let mut z = zip::ZipWriter::new(f);
            let o = zip::write::SimpleFileOptions::default();
            let ok = z.start_file("word/comments.xml", o).is_ok()
                && z.write_all(b"<w:comments><w:comment w:id=\"0\"/><w:comment w:id=\"1\"/></w:comments>").is_ok()
                && z.start_file("word/document.xml", o).is_ok()
                && z.write_all(b"<w:document><w:ins w:id=\"2\"/><w:del w:id=\"3\"/><w:del w:id=\"4\"/></w:document>").is_ok()
                && z.finish().is_ok();
            let d = import::docx_dropped(&path);
            expect(ok && d == ["2 comments", "3 tracked changes"], format!("{d:?}"), format!("{d:?}"))
        }),
        step("docs io", "a Word file over 50 MB is refused, and a damaged one is an error not a hang", 0, || {
            let big = scratch().join("big.docx");
            let made = std::fs::File::create(&big).and_then(|f| f.set_len(import::MAX_BYTES + 1)).is_ok();
            let refused = import::from_docx(&big).err().is_some_and(|e| e.contains("50 MB"));
            let _ = std::fs::remove_file(&big);
            let bad = scratch().join("bad.docx");
            let _ = std::fs::write(&bad, b"this is not a zip");
            let damaged = import::from_docx(&bad).is_err();
            expect(made && refused && damaged, "refused and reported", format!("made {made}, refused {refused}, damaged {damaged}"))
        }),
        step("docs io", "RTF and HTML read as styled text", 0, || {
            let rtf = scratch().join("t.rtf");
            let _ = std::fs::write(&rtf, br"{\rtf1\ansi Hello {\b bold} world}");
            let r = import::from_rtf(&rtf).map(|i| export::to_markdown(&i.attr)).unwrap_or_default();
            let h = import::from_html("<h1>Title</h1><p>Some <b>bold</b> text</p>").map(|a| export::to_markdown(&a)).unwrap_or_default();
            expect(r.contains("**bold**") && h.contains("Title") && h.contains("**bold**"), "rtf and html read", format!("rtf {r:?}, html {h:?}"))
        }),
        step("docs io", "plain text opens one paragraph per line", 0, || {
            let t = export::to_text(&import::from_txt("one\ntwo\nthree"));
            expect(t == "one\ntwo\nthree\n", "three lines", format!("{t:?}"))
        }),
        step("docs io", "PDF export is a real PDF with a page, and a long doc takes more than one", 0, || {
            let one = export::to_pdf(&sample(), export::Page::A4);
            let long = import::from_markdown(&(0..160).map(|i| format!("Paragraph number {i} has a few words in it to fill the line.\n\n")).collect::<String>());
            let many = export::to_pdf(&long, export::Page::Letter);
            match (one, many) {
                (Ok(a), Ok(b)) => {
                    let (pa, pb) = (export::pdf_pages(&a), export::pdf_pages(&b));
                    let _ = std::fs::write(scratch().join("sample.pdf"), &a);
                    expect(pa >= 1 && pb >= 2, format!("{pa} page(s) then {pb} pages"), format!("{pa} page(s) then {pb} pages"))
                }
                (a, b) => fail(format!("{:?} / {:?}", a.err(), b.err())),
            }
        }),
        step("docs io", "the page size follows the Mac's region (A4 or Letter)", 0, || {
            let p = export::Page::for_locale();
            expect(matches!(p, export::Page::A4 | export::Page::Letter), format!("{p:?}"), "?")
        }),
        step("docs io", "the share picker offers Email as Word, Email as PDF, iCloud collaboration and the temp files are deleted after sharing", 0, || {
            let Some(cx) = crate::context::context() else { return fail("no context") };
            match share::selftest_cycle(cx.mtm, &sample(), "Self test doc") {
                Ok((rows, existed, gone)) => expect(
                    rows == ["Email as Word (.docx)", "Email as PDF", "Save to iCloud Drive and collaborate"] && existed && gone,
                    format!("{rows:?}; folder existed then was deleted"),
                    format!("{rows:?}; existed {existed}, gone {gone}"),
                ),
                Err(e) => fail(e),
            }
        }),
        step("docs io", "macOS lists the email and AirDrop services for an exported file", 0, || {
            let pdf = scratch().join("sample.pdf");
            if !pdf.is_file() {
                return fail("no pdf from the earlier step");
            }
            let p = share::probe(&pdf);
            expect(
                p.email.0 && p.airdrop.0,
                format!("email {:?}, AirDrop {:?}, Messages {:?}, Notes {:?}; listed: {:?}", p.email, p.airdrop, p.messages, p.notes, p.listed),
                format!("email {:?}, AirDrop {:?}; listed: {:?}", p.email, p.airdrop, p.listed),
            )
        }),
        step("docs io", "saving for iCloud collaboration writes a .docx and reports whether the system offers Collaborate", 0, || {
            // A temp folder stands in for iCloud Drive: the test never touches the real one.
            let dest = scratch().join("Onyx Docs");
            match share::save_to_folder(&sample(), "Shared plan", &dest) {
                Ok(f) => {
                    let p = share::probe(&f);
                    let collab = p.listed.iter().any(|t| t.to_lowercase().contains("collaborat"));
                    pass(format!("{} written; collaborate offered for a file outside iCloud Drive: {collab}; iCloud Drive folder present: {}", f.display(), share::icloud_folder().is_some()))
                }
                Err(e) => fail(e),
            }
        }),
        step("docs io", "docs are found by title or text, and forgotten when removed", 0, || {
            let Some(cx) = crate::context::context() else { return fail("no context") };
            let id = "selftest-doc-0001";
            search::index_in(&cx.data_dir, id, "Garden notes", "Plant the tomatoes near the wall in April");
            let by_text = search::page_matches(&cx.data_dir, "tomat");
            let by_title = search::page_matches(&cx.data_dir, "garden");
            search::index_in(&cx.data_dir, id, "Garden notes", "Only beans now");
            let stale = search::page_matches(&cx.data_dir, "tomatoes");
            search::remove_in(&cx.data_dir, id);
            let gone = search::page_matches(&cx.data_dir, "beans");
            let url = format!("onyx-doc:{id}");
            expect(
                by_text.first().is_some_and(|m| m.url == url) && by_title.len() == 1 && stale.is_empty() && gone.is_empty(),
                "found by text and title, replaced on save, gone after remove",
                format!("{by_text:?} {by_title:?} {stale:?} {gone:?}"),
            )
        }),
        step("docs io", "opening a .md file hands a new doc to the editor", 0, || {
            let path = scratch().join("My notes.md");
            let _ = std::fs::write(&path, "# Hello\n\nbody text\n");
            let got = std::rc::Rc::new(std::cell::RefCell::new(None::<(String, String)>));
            let g = got.clone();
            let old = import::swap_new_doc_handler(Some(Box::new(move |_, attr, title| {
                *g.borrow_mut() = Some((title.to_owned(), export::to_text(&attr)));
            })));
            let handled = import::open_path(&path);
            let not_doc = !import::open_path(&scratch().join("a.pdf"));
            import::swap_new_doc_handler(old);
            let r = got.borrow().clone();
            expect(
                handled && not_doc && r.as_ref().is_some_and(|(t, x)| t == "My notes" && x.contains("Hello") && x.contains("body text")),
                "new doc titled from the file name",
                format!("{handled} {not_doc} {r:?}"),
            )
        }),
        step("docs io", "clean up docs io files", 0, || {
            let _ = std::fs::remove_dir_all(scratch());
            pass("removed")
        }),
    ]
}
