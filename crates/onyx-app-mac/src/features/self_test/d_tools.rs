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
    v.extend(region());
    v.extend(ad_lists());
    v.extend(isolation());
    v.extend(private_choices());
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
                format!("source window held: {:?}", t.chars().take(80).collect::<String>()),
            )
        }),
        step("page tools", "the save panel switches name and allowed type with the format", 100, || {
            let panel = objc2_app_kit::NSSavePanel::savePanel(cx().mtm);
            panel.setNameFieldStringValue(&objc2_foundation::NSString::from_str("Issues.webarchive"));
            let mut seen = Vec::new();
            for f in [Format::Html, Format::Pdf, Format::Archive] {
                page_files::apply_format(&panel, f);
                #[allow(deprecated)]
                let types: Vec<String> = panel.allowedFileTypes().map(|a| a.iter().map(|s| s.to_string()).collect()).unwrap_or_default();
                seen.push((panel.nameFieldStringValue().to_string(), types));
            }
            let want = [("Issues.html", "html"), ("Issues.pdf", "pdf"), ("Issues.webarchive", "webarchive")];
            expect(
                seen.iter().zip(want).all(|((n, t), (wn, wt))| n == wn && t == &[wt.to_string()]),
                "name and only-allowed extension follow the popup",
                format!("{seen:?}"),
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
                "JSON.stringify({reader: !!document.querySelector('meta[name=onyx-reader]'), title: document.title, text: document.body.innerText, links: [...document.querySelectorAll('a')].map(a => a.getAttribute('href')), imgs: [...document.querySelectorAll('img')].map(i => i.getAttribute('src')), ran: typeof window.__ranInReader, onclick: !!document.querySelector('[onclick]'), nav: !!document.querySelector('nav'), banner: document.body.innerText.includes('Subscribe now')})",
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
        step("reader", "links keep only http, https and mailto, made absolute", 100, || {
            let v: serde_json::Value = serde_json::from_str(&got("rd")).unwrap_or_default();
            let links: Vec<String> = v["links"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            let imgs: Vec<String> = v["imgs"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            let bad = |s: &String| s.to_lowercase().contains("script");
            let data_imgs: Vec<&String> = imgs.iter().filter(|s| s.starts_with("data:")).collect();
            // A PNG picture inline stays; SVG and a data: link do not.
            let data_ok = data_imgs.len() == 1 && data_imgs[0].starts_with("data:image/png;base64,") && !links.iter().any(|l| l.starts_with("data:"));
            expect(
                !links.iter().chain(&imgs).any(bad)
                    && data_ok
                    && links.iter().any(|l| l.starts_with("http://127.0.0.1:") && l.ends_with("/p?t=Rel"))
                    && links.iter().any(|l| l == "mailto:a@b.test"),
                format!("kept {links:?} / {imgs:?}"),
                format!("links {links:?} images {imgs:?}"),
            )
        }),
        step("reader", "the reader's own script runs under its nonce", 100, || {
            eval("rds", "document.getElementById('bigger').click(); getComputedStyle(document.documentElement).getPropertyValue('--fs').trim()");
            pass("clicked A+")
        }),
        step("reader", "A+ made the text bigger and the CSP has no unsafe-inline", 500, || {
            let size = got("rds");
            eval("rdc", "document.querySelector('meta[http-equiv=Content-Security-Policy]').content");
            expect(size == "22px", "the nonce'd script ran: 22px", format!("--fs is {size:?}"))
        }),
        step("reader", "the policy allows no inline script", 400, || {
            let csp = got("rdc");
            expect(csp.contains("nonce-") && !csp.contains("unsafe-inline"), "script and style by nonce only", csp)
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

fn region() -> Vec<Step> {
    use crate::features::privacy::region;
    // Mouse events made in the page (not system input), the way the crosshair layer is driven.
    let fire = |kind: &str, x: u32, y: u32| {
        format!(
            "document.querySelector('[data-onyx-pick]').dispatchEvent(new MouseEvent('{kind}',{{clientX:{x},clientY:{y},bubbles:true,cancelable:true}}));"
        )
    };
    let drag = format!("{}{}{}'ok'", fire("mousedown", 40, 60), fire("mousemove", 240, 160), fire("mouseup", 240, 160));
    let click = format!("{}{}'ok'", fire("mousemove", 60, 60), fire("mousedown", 60, 60));
    let _ = click;
    vec![
        step("screenshot", "open a page to photograph", 100, || {
            open("/p?t=Shot", "Shot");
            pass("opened /p?t=Shot")
        }),
        step("screenshot", "region capture shows the crosshair layer", 4500, || {
            let _ = region::last_png();
            dispatch_action(&cx(), region::REGION);
            pass("sent privacy.screenshot_region")
        }),
        step("screenshot", "the layer is in the page", 500, || {
            eval("lay", "String(document.querySelectorAll('[data-onyx-pick]').length)");
            pass("asked")
        }),
        step("screenshot", "layer has its parts", 300, || {
            let n: u32 = got("lay").parse().unwrap_or(0);
            expect(n == 3, "layer, box and tip are up", format!("{n} nodes"))
        }),
        step("screenshot", "dragging a region ends the pick", 100, move || {
            eval("drag", &drag);
            pass("dragged 200 x 100 in the page")
        }),
        step("screenshot", "the picture of the region is on its way", 2500, || {
            let png = region::last_png();
            let size = png.as_deref().and_then(region::png_size);
            // A 200 x 100 point region, at the window's pixel scale.
            let ok = size.is_some_and(|(w, h)| w >= 190 && h >= 95 && (f64::from(w) / f64::from(h) - 2.0).abs() < 0.1);
            expect(ok, format!("region picture {size:?}"), format!("region picture {size:?}"))
        }),
        step("screenshot", "Esc cancels a pick", 100, || {
            dispatch_action(&cx(), region::REGION);
            pass("started another pick")
        }),
        step("screenshot", "press Esc in the page", 800, || {
            eval("esc", "window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true})); 'sent'");
            pass("sent Esc")
        }),
        step("screenshot", "nothing was captured and the layer is gone", 1200, || {
            eval("lay", "String(document.querySelectorAll('[data-onyx-pick]').length)");
            pass("asked")
        }),
        step("screenshot", "cancelled pick leaves no picture", 400, || {
            let n: u32 = got("lay").parse().unwrap_or(9);
            expect(n == 0 && region::last_png().is_none(), "layer removed, no picture", format!("{n} nodes"))
        }),
        step("screenshot", "clicking an element captures that element", 100, || {
            dispatch_action(&cx(), region::REGION);
            pass("started a pick")
        }),
        step("screenshot", "click the heading", 800, || {
            eval(
                "click",
                "const r=document.querySelector('h1').getBoundingClientRect(); const L=document.querySelector('[data-onyx-pick]'); const x=r.left+5,y=r.top+5; L.dispatchEvent(new MouseEvent('mousemove',{clientX:x,clientY:y,bubbles:true})); L.dispatchEvent(new MouseEvent('mousedown',{clientX:x,clientY:y,bubbles:true,cancelable:true})); L.dispatchEvent(new MouseEvent('mouseup',{clientX:x,clientY:y,bubbles:true,cancelable:true})); JSON.stringify({w:r.width,h:r.height})",
            );
            pass("clicked at the heading")
        }),
        step("screenshot", "the element's picture", 2500, || {
            let want: serde_json::Value = serde_json::from_str(&got("click")).unwrap_or_default();
            let png = region::last_png();
            let size = png.as_deref().and_then(region::png_size);
            let (ww, wh) = (want["w"].as_f64().unwrap_or(0.0), want["h"].as_f64().unwrap_or(0.0));
            let ok = size.is_some_and(|(w, h)| f64::from(w) >= ww * 0.95 && f64::from(h) >= wh * 0.95 && f64::from(w) < ww * 3.0);
            expect(ok, format!("element {ww}x{wh} pictured as {size:?}"), format!("element {ww}x{wh} pictured as {size:?}"))
        }),
    ]
}

fn ad_lists() -> Vec<Step> {
    /// The extra lists, which are off unless switched on, so the saved choice always names them.
    const EXTRA: &str = r#""Fanboy Annoyances","Fanboy Cookie Monster","Fanboy Social""#;
    fn extras() -> Vec<String> {
        ["Fanboy Annoyances", "Fanboy Cookie Monster", "Fanboy Social"].map(String::from).to_vec()
    }
    fn file() -> String {
        std::fs::read_to_string(cx().data_dir.join("ContentBlocker/disabled-lists.json")).unwrap_or_default()
    }
    vec![
        step("ad blocker lists", "switching a filter list off is saved for the list manager", 100, || {
            crate::features::settings_ui::set(&cx(), "adblock.list.easylist", json!(false));
            expect(file() == format!(r#"["EasyList",{EXTRA}]"#), "disabled-lists.json names EasyList and the extra lists", format!("file: {:?}", file()))
        }),
        step("ad blocker lists", "the lists page says EasyList is off", 300, || {
            let cx = cx();
            let t = crate::features::privacy::adlists::status_text(
                &crate::features::security::protection::list_status(cx.mtm, &cx.data_dir),
                None,
                false,
            );
            expect(t.contains("EasyList: off") && t.contains("EasyPrivacy: "), "EasyList: off", t)
        }),
        step("ad blocker lists", "the smaller set goes live", 9000, || {
            // The helper recompiles without EasyList; its result replaces the active pointer.
            let active = std::fs::read_to_string(cx().data_dir.join("ContentBlocker/active.json")).unwrap_or_default();
            expect(active.contains("sha"), "active.json present after the change", "no active.json")
        }),
        step("ad blocker lists", "switching it back on clears the file's entry", 100, || {
            crate::features::settings_ui::set(&cx(), "adblock.list.easylist", json!(true));
            expect(file() == format!("[{EXTRA}]"), "disabled-lists.json names only the extra lists", format!("file: {:?}", file()))
        }),
        step("ad blocker lists", "a refresh in progress is never overlapped; Update now is ignored", 12000, || {
            let c = cx();
            let sec = crate::features::security::protection::list_status(c.mtm, &c.data_dir);
            let _ = sec;
            crate::features::security::protection::lists_changed(c.mtm, &c.data_dir, &extras());
            crate::features::security::protection::lists_changed(c.mtm, &c.data_dir, &extras());
            let (running, queued) = crate::features::security::protection::refresh_state();
            // Update now would fetch the lists from the network, so it is only asked while busy,
            // where it must do nothing.
            let started = crate::features::security::protection::update_now(c.mtm, &c.data_dir);
            expect(
                running && queued && !started,
                "running with one more queued; Update now did not start a second",
                format!("running {running}, queued {queued}, update now started {started}"),
            )
        }),
        step("ad blocker lists", "the queued refresh started once the first ended", 12000, || {
            let (running, queued) = crate::features::security::protection::refresh_state();
            expect(!queued, format!("queue drained (running {running})"), "the queued refresh never started")
        }),
        step("ad blocker lists", "then everything is idle", 40000, || {
            let (running, queued) = crate::features::security::protection::refresh_state();
            expect(!running && !queued, "idle", format!("running {running}, queued {queued}"))
        }),
        step("ad blocker lists", "switching it back on clears the file's entry", 100, || {
            crate::features::settings_ui::set(&cx(), "adblock.list.easylist", json!(true));
            expect(file() == format!("[{EXTRA}]"), "disabled-lists.json names only the extra lists", format!("file: {:?}", file()))
        }),
        step("ad blocker lists", "a refresh in progress is never overlapped; Update now is ignored", 12000, || {
            let c = cx();
            let sec = crate::features::security::protection::list_status(c.mtm, &c.data_dir);
            let _ = sec;
            crate::features::security::protection::lists_changed(c.mtm, &c.data_dir, &extras());
            crate::features::security::protection::lists_changed(c.mtm, &c.data_dir, &extras());
            let (running, queued) = crate::features::security::protection::refresh_state();
            // Update now would fetch the lists from the network, so it is only asked while busy,
            // where it must do nothing.
            let started = crate::features::security::protection::update_now(c.mtm, &c.data_dir);
            expect(
                running && queued && !started,
                "running with one more queued; Update now did not start a second",
                format!("running {running}, queued {queued}, update now started {started}"),
            )
        }),
        step("ad blocker lists", "the queued refresh runs after, then everything is idle", 14000, || {
            let (running, queued) = crate::features::security::protection::refresh_state();
            expect(!running && !queued, "idle", format!("running {running}, queued {queued}"))
        }),
    ]
}

fn isolation() -> Vec<Step> {
    vec![
        step("page tools", "open a page that tampers with the browser's helpers", 100, || {
            open("/p?t=Tamper", "Tamper");
            pass("opened")
        }),
        step("page tools", "a page replaces getSelection, fetch and String", 3000, || {
            eval(
                "tamper",
                "getSelection().selectAllChildren(document.querySelector('h1')); const real = String(getSelection()); window.getSelection = () => 'FORGED'; window.fetch = () => Promise.resolve({ ok: true, text: () => 'FORGED SOURCE' }); window.String = () => 'FORGED'; real",
            );
            pass("replaced")
        }),
        step("page tools", "the selection and the source still come from the real thing", 600, || {
            let Some(p) = page() else { return fail("no page") };
            p.selected_text(Box::new(|t| { with(|r| r.strs.insert("seltext", t)); }));
            p.source_text(Box::new(|t| { with(|r| r.strs.insert("srctext", t.unwrap_or_default())); }));
            pass("asked")
        }),
        step("page tools", "a page cannot forge them", 1500, || {
            let (sel, src) = (got("seltext"), got("srctext"));
            expect(
                sel == "Tamper" && src.contains("needle-Tamper") && !src.contains("FORGED"),
                "the heading and the real HTML came back",
                format!("selection {sel:?}, source has forged text {}", src.contains("FORGED")),
            )
        }),
    ]
}

fn private_choices() -> Vec<Step> {
    fn saved() -> String {
        std::fs::read_to_string(onyx_store::settings_file(&cx().data_dir)).unwrap_or_default()
    }
    vec![
        step("page tools", "a private window's pop-up and ad blocker choices stay out of the settings file", 100, || {
            let Some(w) = crate::features::window::open_window(crate::features::window::SyncKind::Private, None) else {
                return fail("no private window");
            };
            crate::features::privacy::tools::set_site_popups(&w.cx, "private-choice.test", true);
            crate::features::security::allow_site(&w.cx, "private-choice.test");
            // Another setting saved from the private window writes the whole file.
            crate::features::settings_ui::commit(&w.cx, &["compact.enabled"], &[]);
            let in_window = w.cx.settings.borrow().value_json("page.popup_sites").map(|v| v.to_string()).unwrap_or_default();
            let file = saved();
            w.window.close();
            expect(
                in_window.contains("private-choice.test") && !file.contains("private-choice.test"),
                "the private window has both choices; the file has neither",
                format!("window {in_window}; file mentions it: {}", file.contains("private-choice.test")),
            )
        }),
        step("page tools", "a normal window's choices are saved", 100, || {
            crate::features::privacy::tools::set_site_popups(&cx(), "normal-choice.test", true);
            let file = saved();
            crate::features::privacy::tools::set_site_popups(&cx(), "normal-choice.test", false);
            expect(file.contains("normal-choice.test"), "saved to the file", "a normal window's choice was not saved")
        }),
    ]
}
