//! "Open Word documents with": a .docx link goes to Google's viewer or to Onyx Docs.

use onyx_engine::PageView;

use super::steps::{b, cx, open};
use super::*;
use crate::features::docs::{self, export, import};

fn set_mode(v: &str) {
    crate::features::settings_ui::set(&cx(), "docs.open_word_with", serde_json::Value::String(v.into()));
}

pub fn steps() -> Vec<Step> {
    vec![
        step("word open", "a .docx link opens Google's viewer in the same tab (Google mode)", 2500, || {
            let bytes = export::to_docx(&import::from_markdown("# Word test\n\nneedle-word")).unwrap_or_default();
            *server::WORD_DOCX.lock().unwrap() = bytes;
            set_mode("google");
            let t = open("/p?t=Start", "Start");
            set_id("word tab", t);
            pass("opened a plain page")
        }),
        step("word open", "the tab's address starts with the Google viewer", 3000, || {
            let Some(t) = id("word tab") else { return fail("no tab") };
            let Some(p) = b().pages.borrow().get(t) else { return fail("no page") };
            p.load(&url("/sample.docx"));
            pass("loading /sample.docx")
        }),
        step("word open", "viewer address", 4000, || {
            let Some(t) = id("word tab") else { return fail("no tab") };
            let now = b().pages.borrow().get(t).and_then(|p| p.current_url());
            let dl = docs::word::viewer_url(&url("/sample.docx"));
            let issued = docs::word::LAST_VIEWER.with(|v| v.borrow().as_ref() == Some(&dl));
            let reached = now.as_ref().is_some_and(|u| u.as_str().starts_with("https://docs.google.com/viewer?url="));
            // The app's part is issuing the viewer load; whether Google answers (offline, a captcha) is not the app's.
            if issued && !reached {
                eprintln!("self-test: word open: the viewer load was issued but Google was not reached from this network (tab at {now:?}); counted by the issued load");
            }
            expect(
                (reached || issued) && !docs::is_doc_tab(t),
                format!("tab address {now:?}, viewer {dl}"),
                format!("tab address {now:?}, viewer load issued {issued}"),
            )
        })
        .retry(3),
        step("word open", "Onyx mode: the .docx downloads and opens as a doc tab", 500, || {
            let dir = cx().data_dir.join("qa-downloads");
            let _ = std::fs::create_dir_all(&dir);
            crate::features::settings_ui::set(&cx(), "downloads.folder", serde_json::Value::String(dir.to_string_lossy().into_owned()));
            set_mode("onyx");
            let t = open("/p?t=Start2", "Start2");
            set_id("word tab2", t);
            pass("opened a plain page")
        }),
        step("word open", "load the .docx link", 3000, || {
            let Some(t) = id("word tab2") else { return fail("no tab") };
            let Some(p) = b().pages.borrow().get(t) else { return fail("no page") };
            p.load(&url("/sample.docx"));
            pass("loading /sample.docx")
        }),
        step("word open", "a doc tab is open with the file's text", 4000, || {
            let doc = b().shown().filter(|t| docs::is_doc_tab(*t));
            let text = doc.and_then(docs::editor_of_tab).map(|e| e.text.string().to_string()).unwrap_or_default();
            set_mode("google");
            expect(text.contains("needle-word"), "Onyx Docs shows the downloaded file", format!("shown doc tab {doc:?}, text {text:?}"))
        }),
        step("word open", "a Word file sent as a download stays a download in Google mode", 3000, || {
            set_mode("google");
            let Some(t) = id("word tab") else { return fail("no tab") };
            let Some(p) = b().pages.borrow().get(t) else { return fail("no page") };
            let _ = std::fs::remove_file(cx().data_dir.join("qa-downloads").join("qa-export.docx"));
            p.load(&url("/export.docx"));
            pass("loading /export.docx")
        }),
        step("word open", "the export landed in Downloads and no viewer opened", 4000, || {
            let file = cx().data_dir.join("qa-downloads").join("qa-export.docx");
            let now = id("word tab").and_then(|t| b().pages.borrow().get(t).and_then(|p| p.current_url()));
            let viewer = now.as_ref().is_some_and(|u| u.as_str().contains("docs.google.com/viewer") && u.as_str().contains("export.docx"));
            expect(file.exists() && !viewer, "saved qa-export.docx, tab not sent to the viewer", format!("file there {}, tab {now:?}", file.exists()))
        })
        .retry(3),
        step("word open", "the setting row in Settings", 500, || {
            crate::features::settings_ui::window::open_on(onyx_settings::Tab::General);
            // The whole General page, not just what fits in the window.
            if let Some(v) = crate::features::settings_ui::window::content_view().and_then(|v| tall(&v)) {
                let dir = with(|r| r.dir.clone());
                super::snap::view(&v, &dir.join("word-open-setting.png"));
            }
            pass("shot word-open-setting")
        }),
    ]
}

/// The document view of the widest scroll view under `v` (the page, not the sidebar).
fn tall(v: &objc2_app_kit::NSView) -> Option<objc2::rc::Retained<objc2_app_kit::NSView>> {
    let mut best = v.downcast_ref::<objc2_app_kit::NSScrollView>().and_then(|sv| sv.documentView());
    for c in v.subviews().iter() {
        if let Some(d) = tall(&c)
            && best.as_ref().is_none_or(|b| d.bounds().size.width > b.bounds().size.width)
        {
            best = Some(d);
        }
    }
    best
}
