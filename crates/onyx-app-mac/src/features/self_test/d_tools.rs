//! Stream D checks: page tools and privacy (swipe, pinch, spelling, pop-ups, find, reader,
//! page files, region screenshots, ad blocker lists). Each drives the real entry point.

use serde_json::json;

use super::steps::{b, cx, eval, got, open};
use super::*;
use crate::features::dispatch_action;

fn page() -> Option<std::rc::Rc<onyx_engine_webkit::WebKitPage>> {
    b().shown_page()
}

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(switches());
    v.extend(find());
    v.extend(files());
    v.extend(reader());
    v
}

fn switches() -> Vec<Step> {
    vec![
        step("page tools", "open a test page", 100, || {
            open("/p?t=Tools", "Tools");
            pass("opened /p?t=Tools")
        }),
        step("page tools", "swipe back and forward is on for the page", 2500, || {
            let Some(p) = page() else { return fail("no page") };
            // SAFETY: property getter on the main thread.
            let on = unsafe { p.web_view().allowsBackForwardNavigationGestures() };
            expect(on, "allowsBackForwardNavigationGestures is set", "WebKit's swipe is off")
        }),
        step("page tools", "swipe setting turns it off and on", 100, || {
            let Some(p) = page() else { return fail("no page") };
            crate::features::settings_ui::set(&cx(), "page.swipe_navigation", json!(false));
            // SAFETY: property getter on the main thread.
            let off = !unsafe { p.web_view().allowsBackForwardNavigationGestures() };
            crate::features::settings_ui::set(&cx(), "page.swipe_navigation", json!(true));
            // SAFETY: as above.
            let on = unsafe { p.web_view().allowsBackForwardNavigationGestures() };
            expect(off && on, "off with the setting off, on again after", format!("off={off} on={on}"))
        }),
        step("page tools", "the page keeps a sideways swipe; the sidebar keeps the space swipe", 100, || {
            // The pager only claims a gesture that starts over the sidebar (`SpacePager::contains`),
            // so a scroll event over the page is never swallowed by it.
            let Some(p) = page() else { return fail("no page") };
            let Some(view) = b().window.contentView() else { return fail("no window") };
            let inside_page = p.web_view().convertPoint_toView(
                objc2_foundation::NSPoint::new(40.0, 40.0),
                None,
            );
            let _ = view;
            let over_sidebar = crate::features::pager::over_sidebar(inside_page);
            expect(!over_sidebar, "a point inside the page is not the pager's", "the pager would take a swipe over the page")
        }),
        step("page tools", "pinch zoom is on and Actual size puts a pinch back", 100, || {
            let Some(p) = page() else { return fail("no page") };
            // SAFETY: property getter on the main thread.
            let on = unsafe { p.web_view().allowsMagnification() };
            // SAFETY: property setter on the main thread.
            unsafe { p.web_view().setMagnification(1.5) };
            let pinched = p.pinch();
            dispatch_action(&cx(), "privacy.zoom_reset");
            expect(
                on && (pinched - 1.5).abs() < 1e-6 && (p.pinch() - 1.0).abs() < 1e-6,
                "magnification 1.5 reset to 1.0 by Actual size",
                format!("allows={on} pinched={pinched} after={}", p.pinch()),
            )
        }),
        step("page tools", "pinch setting turns it off", 100, || {
            let Some(p) = page() else { return fail("no page") };
            crate::features::settings_ui::set(&cx(), "page.pinch_zoom", json!(false));
            // SAFETY: property getter on the main thread.
            let off = !unsafe { p.web_view().allowsMagnification() };
            crate::features::settings_ui::set(&cx(), "page.pinch_zoom", json!(true));
            // SAFETY: as above.
            let on = unsafe { p.web_view().allowsMagnification() };
            expect(off && on, "off then on", format!("off={off} on={on}"))
        }),
        step("page tools", "spell check setting off is applied", 100, || {
            let Some(p) = page() else { return fail("no page") };
            if p.spell_checking().is_none() {
                return skip("this macOS has no spell-check action on the web view");
            }
            crate::features::settings_ui::set(&cx(), "page.spell_check", json!(false));
            pass("set off")
        }),
        step("page tools", "spell check is off, then turned on", 400, || {
            let Some(p) = page() else { return fail("no page") };
            if p.spell_checking().is_none() {
                return skip("no spell-check action");
            }
            let off = p.spell_checking() == Some(false);
            crate::features::settings_ui::set(&cx(), "page.spell_check", json!(true));
            expect(off, "off after the setting went off", format!("still {:?}", p.spell_checking()))
        }),
        step("page tools", "spell check is on after the setting goes on", 400, || {
            let Some(p) = page() else { return fail("no page") };
            if p.spell_checking().is_none() {
                return skip("no spell-check action");
            }
            expect(p.spell_checking() == Some(true), "on again", format!("{:?}", p.spell_checking()))
        }),
        step("page tools", "pop-ups: blocked by default, allowed per site, reset", 100, || {
            let Some(p) = page() else { return fail("no page") };
            let blocked = !p.automatic_popups();
            crate::features::privacy::tools::set_site_popups(&cx(), "127.0.0.1", true);
            let allowed = p.automatic_popups();
            crate::features::privacy::tools::set_site_popups(&cx(), "127.0.0.1", false);
            let again = !p.automatic_popups();
            crate::features::settings_ui::set(&cx(), "page.block_popups", json!(false));
            let all = p.automatic_popups();
            crate::features::settings_ui::set(&cx(), "page.block_popups", json!(true));
            expect(
                blocked && allowed && again && all,
                "blocked, allowed for the site, blocked again, all allowed when the block is off",
                format!("blocked={blocked} allowed={allowed} again={again} all={all}"),
            )
        }),
    ]
}

fn find() -> Vec<Step> {
    vec![
        step("page tools", "Cmd-E finds the selected text", 100, || {
            eval("sel", "getSelection().selectAllChildren(document.querySelector('h1')); String(getSelection())");
            pass("selected the heading")
        }),
        step("page tools", "find bar opens with the selection", 500, || {
            let c = cx();
            dispatch_action(&c, "privacy.find_selection");
            pass("sent privacy.find_selection")
        }),
        step("page tools", "find bar holds the selected text", 700, || {
            let Some(ui) = crate::features::privacy::nav_ui(b().id) else { return fail("no find ui") };
            let q = ui.find.query();
            let open = ui.find.is_open();
            dispatch_action(&cx(), "privacy.find_close");
            expect(open && q == "Tools", "the bar is open with \"Tools\"", format!("open={open} query={q:?} (selected {:?})", got("sel")))
        }),
        step("page tools", "typing on the page opens find when the setting is on", 100, || {
            crate::features::settings_ui::set(&cx(), "page.find_as_you_type", json!(true));
            eval("kd", "document.body.dispatchEvent(new KeyboardEvent('keydown',{key:'z',bubbles:true,cancelable:true})); 'sent'");
            pass("dispatched a keydown in the page")
        }),
        step("page tools", "find as you type opened the bar with the key", 700, || {
            let Some(ui) = crate::features::privacy::nav_ui(b().id) else { return fail("no find ui") };
            let (open, q) = (ui.find.is_open(), ui.find.query());
            dispatch_action(&cx(), "privacy.find_close");
            expect(open && q == "z", "the bar opened with \"z\"", format!("open={open} query={q:?}"))
        }),
        step("page tools", "typing does nothing with the setting off", 100, || {
            crate::features::settings_ui::set(&cx(), "page.find_as_you_type", json!(false));
            eval("kd", "document.body.dispatchEvent(new KeyboardEvent('keydown',{key:'q',bubbles:true,cancelable:true})); 'sent'");
            pass("dispatched a keydown in the page")
        }),
        step("page tools", "find stays closed with find as you type off", 500, || {
            let Some(ui) = crate::features::privacy::nav_ui(b().id) else { return fail("no find ui") };
            expect(!ui.find.is_open(), "the bar stayed closed", "the bar opened with the setting off")
        }),
    ]
}

fn files() -> Vec<Step> {
    use crate::features::privacy::page_files::{self, Format};
    fn out(name: &str) -> std::path::PathBuf {
        with(|r| r.dir.join(name))
    }
    fn text_of(w: &objc2_app_kit::NSWindow) -> String {
        fn walk(v: &objc2_app_kit::NSView) -> Option<String> {
            if let Some(t) = v.downcast_ref::<objc2_app_kit::NSTextView>() {
                return Some(t.string().to_string());
            }
            v.subviews().iter().find_map(|s| walk(&s))
        }
        w.contentView().and_then(|v| walk(&v)).unwrap_or_default()
    }
    vec![
        step("page tools", "open a page to save", 100, || {
            open("/p?t=Files", "Files");
            pass("opened /p?t=Files")
        }),
        step("page tools", "view page source opens a window with the page's HTML", 2500, || {
            dispatch_action(&cx(), page_files::VIEW_SOURCE);
            pass("sent privacy.view_source")
        }),
        step("page tools", "the source window shows the markup, not the rendered page", 1500, || {
            let Some(w) = ui::window_titled("Source of 127.0.0.1") else { return fail("no source window") };
            let t = text_of(&w);
            page_files::close_all();
            expect(
                t.contains("<!doctype html>") && t.contains("needle-Files") && t.contains("<script>"),
                format!("{} characters of HTML with the script tag", t.len()),
                format!("source window held: {:?}", &t.chars().take(80).collect::<String>()),
            )
        }),
        step("page tools", "save page as HTML, web archive and PDF", 100, || {
            let id = b().id;
            for (f, name) in [(Format::Html, "saved.html"), (Format::Archive, "saved.webarchive"), (Format::Pdf, "saved.pdf")] {
                let _ = std::fs::remove_file(out(name));
                page_files::write_page(id, f, out(name), true);
            }
            pass("asked for three files")
        }),
        step("page tools", "the three saved files have the right contents", 2500, || {
            let html = std::fs::read_to_string(out("saved.html")).unwrap_or_default();
            let archive = std::fs::read(out("saved.webarchive")).unwrap_or_default();
            let pdf = std::fs::read(out("saved.pdf")).unwrap_or_default();
            expect(
                html.contains("needle-Files") && html.contains("<script>") && archive.starts_with(b"bplist") && pdf.starts_with(b"%PDF"),
                format!("html {} bytes, archive {} bytes, pdf {} bytes", html.len(), archive.len(), pdf.len()),
                format!("html {} archive {} pdf {}", html.len(), archive.len(), pdf.len()),
            )
        }),
    ]
}

fn reader() -> Vec<Step> {
    vec![
        step("reader", "open an article page", 100, || {
            open("/article", "Article");
            pass("opened /article")
        }),
        step("reader", "reader view replaces the page with the article", 2500, || {
            dispatch_action(&cx(), "privacy.reader");
            pass("sent privacy.reader")
        }),
        step("reader", "the reader page holds the article and nothing else", 2500, || {
            eval(
                "rd",
                "JSON.stringify({reader: !!document.querySelector('meta[name=onyx-reader]'), title: document.title, text: document.body.innerText, ran: typeof window.__ranInReader, onclick: !!document.querySelector('[onclick]'), nav: !!document.querySelector('nav'), banner: document.body.innerText.includes('Subscribe now')})",
            );
            pass("asked the page")
        }),
        step("reader", "the article is clean", 500, || {
            shot("reader");
            let v: serde_json::Value = serde_json::from_str(&got("rd")).unwrap_or_default();
            let text = v["text"].as_str().unwrap_or("");
            expect(
                v["reader"] == true
                    && text.contains("Reading mode strips")
                    && text.contains("Exit reader")
                    && v["ran"] == "undefined"
                    && v["onclick"] == false
                    && v["nav"] == false
                    && v["banner"] == false,
                "reader page with the article text, no nav, banner, script or handlers",
                format!("{v}"),
            )
        }),
        step("reader", "reader view again returns to the page", 100, || {
            dispatch_action(&cx(), "privacy.reader");
            pass("sent privacy.reader")
        }),
        step("reader", "the original page is back", 3000, || {
            eval("rd", "JSON.stringify({reader: !!document.querySelector('meta[name=onyx-reader]'), banner: !!document.querySelector('.banner')})");
            pass("asked the page")
        }),
        step("reader", "page is shown again, not the reader", 500, || {
            let v: serde_json::Value = serde_json::from_str(&got("rd")).unwrap_or_default();
            expect(v["reader"] == false && v["banner"] == true, "the banner is back, no reader marker", format!("{v}"))
        }),
        step("reader", "a page with no article says so and stays put", 100, || {
            open("/p?t=Short", "Short");
            pass("opened a short page")
        }),
        step("reader", "reader view on a short page", 2500, || {
            dispatch_action(&cx(), "privacy.reader");
            pass("sent")
        }),
        step("reader", "short page is left alone", 2500, || {
            eval("rd", "JSON.stringify({reader: !!document.querySelector('meta[name=onyx-reader]')})");
            pass("asked")
        }),
        step("reader", "no reader page for a short page", 500, || {
            let v: serde_json::Value = serde_json::from_str(&got("rd")).unwrap_or_default();
            expect(v["reader"] == false, "unchanged", format!("{v}"))
        }),
    ]
}
