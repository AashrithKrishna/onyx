//! The PDF viewer: a PDF opens natively in its tab (no web view), finds, zooms, sleeps and wakes
//! at its page, goes Back and Forward, writes nothing in a private window, saves its notes, and
//! costs far less memory than the same PDF in a web view.

use onyx_core::model::SidebarSection;
use onyx_engine::PageView;
use uuid::Uuid;

use super::steps::{b, cx, ctl, open};
use super::*;
use crate::features::pdf::{self, viewer};

fn pdf_tab() -> Option<Uuid> {
    id("pdf tab")
}

fn cache_files(cx: &crate::context::AppContext) -> Vec<String> {
    std::fs::read_dir(cx.data_dir.join("PDFCache"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

pub fn steps() -> Vec<Step> {
    let mut v = open_find_zoom();
    v.extend(sleep_wake());
    v.extend(back_forward());
    v.extend(private_and_local());
    v.extend(save_and_memory());
    v
}

fn open_find_zoom() -> Vec<Step> {
    vec![
        step("pdf", "a PDF from the network opens in the viewer, not a web view", 100, || {
            let t = open("/doc.pdf", "PDF");
            set_id("pdf tab", t);
            pass("opened /doc.pdf")
        }),
        step("pdf", "the tab holds a native viewer with all 5 pages and no web page", 3500, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            let page = b().pages.borrow().get(t);
            let probe = viewer::probe(t);
            expect(
                pdf::is_pdf_tab(t) && page.is_none() && probe.as_ref().is_some_and(|p| p.pages == 5 && p.label == "1 of 5" && p.fit_width),
                format!("{probe:?}, no web page"),
                format!("pdf tab {}, web page {}, {probe:?}", pdf::is_pdf_tab(t), page.is_some()),
            )
        }),
        step("pdf", "the tab's row and title show the document", 100, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            let title = {
                let controller = b().controller.clone();
                let c = controller.borrow();
                c.device().open_pages.get(&t).map(|p| p.title.clone()).or_else(|| c.tree().item(t).and_then(|i| i.page_title().map(str::to_owned))).unwrap_or_default()
            };
            expect(title.contains("doc"), format!("tab title {title:?}"), format!("tab title {title:?}"))
        }),
        step("pdf", "find counts every match and moves between them", 100, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            let all = viewer::search(t, "needle-pdf");
            let one = viewer::search(t, "page 4 line 0");
            let status = viewer::probe(t).map(|p| p.find_status).unwrap_or_default();
            expect(all >= 5 && one == 1 && status == "1 of 1", format!("{all} matches, then one: {status}"), format!("{all} matches, {one}, {status:?}"))
        }),
        step("pdf", "Cmd-F focuses the PDF's find field and Cmd-G goes to the next match", 100, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            viewer::search(t, "needle-pdf page 2");
            let handled = crate::features::dispatch_action(&cx(), "privacy.find") && crate::features::dispatch_action(&cx(), "privacy.find_next");
            let at = viewer::probe(t).map(|p| p.find_status).unwrap_or_default();
            expect(handled && at.contains(" of "), format!("find status {at:?}"), format!("handled {handled}, status {at:?}"))
        }),
        step("pdf", "zoom in, zoom out and fit width", 100, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            let fit = viewer::probe(t).map_or(0.0, |p| p.scale);
            crate::features::dispatch_action(&cx(), "privacy.zoom_in");
            let zoomed = viewer::probe(t).map_or(0.0, |p| p.scale);
            crate::features::dispatch_action(&cx(), "privacy.zoom_out");
            let back = viewer::probe(t).map_or(0.0, |p| p.scale);
            crate::features::dispatch_action(&cx(), "privacy.zoom_reset");
            let fit_again = viewer::probe(t).is_some_and(|p| p.fit_width);
            expect(
                zoomed > fit * 1.2 && (back - fit).abs() < 0.05 && fit_again,
                format!("fit {fit:.2}, in {zoomed:.2}, out {back:.2}, fit width again"),
                format!("fit {fit:.2}, in {zoomed:.2}, out {back:.2}, fit again {fit_again}"),
            )
        }),
        step("pdf", "two-page view toggles", 100, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            // The toolbar's own action, by tag 5 (layout).
            let before = viewer::probe(t).is_some_and(|p| p.two_page);
            viewer::act(t, viewer::Act::Layout);
            let after = viewer::probe(t).is_some_and(|p| p.two_page);
            viewer::act(t, viewer::Act::Layout);
            viewer::act(t, viewer::Act::Thumbnails);
            let thumbs = viewer::probe(t).is_some_and(|p| p.thumbnails);
            viewer::act(t, viewer::Act::Thumbnails);
            expect(!before && after && thumbs, "two pages on and off, thumbnails shown and hidden", format!("before {before}, after {after}, thumbnails {thumbs}"))
        }),
    ]
}

fn sleep_wake() -> Vec<Step> {
    vec![
        step("pdf", "go to page 3 at 150%, then another tab takes over", 100, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            viewer::go_to(t, 2, Some(1.5));
            open("/p?t=Other", "Other");
            pass("moved on")
        }),
        step("pdf", "the hidden PDF tab has dropped its document", 800, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            expect(pdf::is_pdf_tab(t) && viewer::probe(t).is_none(), "no viewer while asleep, the tab is still a PDF tab", "the PDF tab still holds its viewer")
        }),
        step("pdf", "back on the tab", 100, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            let _ = ctl().borrow_mut().select(t);
            pass("selected")
        }),
        step("pdf", "waking restores the page and the zoom", 3000, || {
            let Some(t) = pdf_tab() else { return fail("no tab") };
            let p = viewer::probe(t);
            expect(
                p.as_ref().is_some_and(|p| p.pages == 5 && p.index == 2 && (p.scale - 1.5).abs() < 0.02 && !p.fit_width),
                format!("{p:?}"),
                format!("{p:?}"),
            )
        })
        .retry(4),
    ]
}

fn back_forward() -> Vec<Step> {
    vec![
        step("pdf", "a page, then a PDF in the same tab", 100, || {
            let t = open("/p?t=Prev", "Prev");
            set_id("nav tab", t);
            pass("opened")
        }),
        step("pdf", "load the PDF address in that page", 3000, || {
            let Some(p) = b().shown_page() else { return fail("no page") };
            p.load(&url("/doc.pdf"));
            pass("loading")
        }),
        step("pdf", "it became a PDF tab and the web page is gone", 3500, || {
            let Some(t) = id("nav tab") else { return fail("no tab") };
            expect(pdf::is_pdf_tab(t) && b().pages.borrow().get(t).is_none() && viewer::probe(t).is_some_and(|p| p.pages == 5), "PDF tab, no web page", "the tab did not become a PDF tab")
        }),
        step("pdf", "Back returns to the page it came from", 100, || {
            let Some(t) = id("nav tab") else { return fail("no tab") };
            let handled = pdf::back(&b());
            let _ = t;
            expect(handled, "Back left the PDF", "Back did not see a PDF tab")
        }),
        step("pdf", "the earlier web page is showing again", 3500, || {
            let Some(t) = id("nav tab") else { return fail("no tab") };
            let page = b().pages.borrow().get(t);
            let at = page.as_ref().and_then(|p| p.current_url()).map(|u| u.path().to_owned());
            expect(!pdf::is_pdf_tab(t) && at.as_deref() == Some("/p"), format!("back on {at:?}"), format!("pdf tab {}, page at {at:?}", pdf::is_pdf_tab(t)))
        }),
        step("pdf", "Forward goes to the PDF", 100, || {
            let handled = pdf::forward(&b());
            expect(handled, "Forward loads the PDF again", "Forward had nothing to go to")
        }),
        step("pdf", "the PDF is back in its viewer", 3500, || {
            let Some(t) = id("nav tab") else { return fail("no tab") };
            expect(pdf::is_pdf_tab(t) && viewer::probe(t).is_some_and(|p| p.pages == 5), "PDF tab again", "Forward did not come back to the PDF")
        }),
        step("pdf", "a typed address leaves the PDF for that page", 100, || {
            let Some(t) = id("nav tab") else { return fail("no tab") };
            let went = pdf::navigate_away(&b(), &url("/p?t=Typed"));
            let _ = t;
            expect(went, "the tab goes to the typed address", "navigate_away did not see a PDF tab")
        }),
        step("pdf", "that page loaded", 3000, || {
            let Some(t) = id("nav tab") else { return fail("no tab") };
            let page = b().pages.borrow().get(t);
            let q = page.and_then(|p| p.current_url()).and_then(|u| u.query().map(str::to_owned));
            expect(!pdf::is_pdf_tab(t) && q.as_deref() == Some("t=Typed"), format!("page {q:?}"), format!("pdf tab {}, query {q:?}", pdf::is_pdf_tab(t)))
        }),
    ]
}

fn private_and_local() -> Vec<Step> {
    vec![
        step("pdf", "a PDF in a private window", 100, || {
            let Some(w) = crate::features::window::open_window(crate::features::window::SyncKind::Private, None) else {
                return fail("no private window");
            };
            let before = cache_files(&cx());
            with(|r| r.strs.insert("pdf cache before", before.join(",")));
            let _ = w.controller.borrow_mut().new_tab(url("/doc.pdf"), "Private PDF", SidebarSection::Tabs);
            let t = w.controller.borrow().selected();
            if let Some(t) = t {
                set_id("private pdf", t);
            }
            pass("opened in a private window")
        }),
        step("pdf", "it is a viewer with the document and wrote no file", 4000, || {
            let Some(t) = id("private pdf") else { return fail("no tab") };
            let after = cache_files(&cx()).join(",");
            let before = with(|r| r.strs.get("pdf cache before").cloned().unwrap_or_default());
            let probe = viewer::probe(t);
            let private = pdf::tab_is_private(t);
            for w in crate::features::window::windows() {
                if w.controller.borrow().is_private() {
                    w.window.close();
                }
            }
            expect(
                private && probe.as_ref().is_some_and(|p| p.pages == 5) && after.split(',').all(|f| f.is_empty() || before.split(',').any(|b| b == f)),
                format!("private viewer with {} pages; PDFCache unchanged ({after:?})", probe.as_ref().map_or(0, |p| p.pages)),
                format!("private {private}, {probe:?}, cache {before:?} -> {after:?}"),
            )
        }),
        step("pdf", "a local file opens with no web view", 100, || {
            let path = with(|r| r.dir.join("local.pdf"));
            let _ = std::fs::write(&path, super::server::sample_pdf(5, 1));
            let Ok(u) = url::Url::from_file_path(&path) else { return fail("no file url") };
            let _ = ctl().borrow_mut().new_tab(u, "", SidebarSection::Tabs);
            let t = ctl().borrow().selected();
            if let Some(t) = t {
                set_id("local pdf", t);
            }
            pass("opened a local file")
        }),
        step("pdf", "the local PDF is in the viewer and never had a web page", 2500, || {
            let Some(t) = id("local pdf") else { return fail("no tab") };
            let page = b().pages.borrow().get(t);
            let probe = viewer::probe(t);
            expect(
                page.is_none() && probe.as_ref().is_some_and(|p| p.pages == 5),
                format!("{probe:?}, no web page"),
                format!("web page {}, {probe:?}", page.is_some()),
            )
        }),
    ]
}

fn save_and_memory() -> Vec<Step> {
    vec![
        step("pdf", "highlight a match and save with the annotation", 100, || {
            let Some(t) = id("local pdf") else { return fail("no tab") };
            viewer::search(t, "needle-pdf page 2 line 0");
            let lines = viewer::highlight(t);
            let out = with(|r| r.dir.join("saved.pdf"));
            let _ = std::fs::remove_file(&out);
            let wrote = viewer::write_to(t, &out);
            let bytes = std::fs::read(&out).unwrap_or_default();
            let has = bytes.windows(10).any(|w| w == b"/Highlight");
            expect(lines >= 1 && wrote && bytes.starts_with(b"%PDF") && has, format!("{lines} line highlighted, saved {} bytes with the highlight", bytes.len()), format!("lines {lines}, wrote {wrote}, {} bytes, highlight in file {has}", bytes.len()))
        }),
        step("pdf", "memory: a PDF tab against the same PDF in a web view (start)", 100, || {
            let me = std::process::id() as i32;
            let base = onyx_engine_webkit::memory::footprint(me).unwrap_or(0);
            with(|r| r.strs.insert("mem base", base.to_string()));
            // Close the other PDF tabs so only the one measured is open.
            let t = open("/big.pdf", "Big PDF");
            set_id("big pdf", t);
            pass("opened a 150-page PDF in a tab")
        }),
        step("pdf", "memory: the PDF tab", 5000, || {
            let me = std::process::id() as i32;
            let base: u64 = with(|r| r.strs.get("mem base").and_then(|s| s.parse().ok()).unwrap_or(0));
            let now = onyx_engine_webkit::memory::footprint(me).unwrap_or(0);
            let pages = id("big pdf").and_then(viewer::probe).map_or(0, |p| p.pages);
            with(|r| r.strs.insert("mem pdf", now.saturating_sub(base).to_string()));
            // The same document in a web view of its own (no hand-over), measured by its process.
            let page = onyx_engine_webkit::WebKitPage::new(objc2::MainThreadMarker::new().expect("main thread"));
            page.load(&url("/big.pdf"));
            // On screen, as a tab's page would be, so it draws what a viewer draws.
            let view = page.ns_view();
            view.setFrame(cx().content.bounds());
            cx().content.addSubview(&view);
            let held = std::rc::Rc::new(page);
            WEB.with(|w| *w.borrow_mut() = Some(held));
            expect(pages == 150, format!("{pages} pages in the viewer"), format!("the big PDF has {pages} pages in the viewer"))
        }),
        step("pdf", "memory: the same PDF in a web view costs more", 6000, || {
            let me = std::process::id() as i32;
            let base: u64 = with(|r| r.strs.get("mem base").and_then(|s| s.parse().ok()).unwrap_or(0));
            let pdf_cost: u64 = with(|r| r.strs.get("mem pdf").and_then(|s| s.parse().ok()).unwrap_or(0));
            let page = WEB.with(|w| w.borrow_mut().take());
            let web_process = page.as_ref().and_then(|p| p.web_process_id()).and_then(onyx_engine_webkit::memory::footprint).unwrap_or(0);
            let web_app = onyx_engine_webkit::memory::footprint(me).unwrap_or(0).saturating_sub(base).saturating_sub(pdf_cost);
            let web_cost = web_process + web_app;
            let mb = |b: u64| format!("{:.1} MB", b as f64 / 1_048_576.0);
            if let Some(p) = &page {
                p.ns_view().removeFromSuperview();
            }
            drop(page);
            expect(
                pdf_cost < web_cost && web_process > 0,
                format!("PDF tab {} (no web content process), web view {} ({} in its process)", mb(pdf_cost), mb(web_cost), mb(web_process)),
                format!("PDF tab {}, web view {} ({} process)", mb(pdf_cost), mb(web_cost), mb(web_process)),
            )
        }),
        step("pdf", "Onyx is listed as a PDF viewer", 100, || {
            let plist = include_str!("../../../resources/Info.plist");
            expect(plist.contains("com.adobe.pdf") && plist.contains("PDF document"), "Info.plist has the PDF document type", "no PDF document type in Info.plist")
        }),
    ]
}

thread_local! {
    static WEB: std::cell::RefCell<Option<std::rc::Rc<onyx_engine_webkit::WebKitPage>>> = const { std::cell::RefCell::new(None) };
}
