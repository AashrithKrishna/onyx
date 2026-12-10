//! "Open Word documents with": Google Docs (default) or Onyx Docs. Covers `.docx`/`.doc` links
//! on the web (`PageEvent::OpenWord`) and Word files opened from the Mac.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSString, NSURL};
use onyx_engine::PageView;
use onyx_settings::{Info, Key, Registry as Settings, Tab, Widget};
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;

static KEY: OnceLock<Key<String>> = OnceLock::new();

thread_local! {
    /// Addresses downloaded for Onyx Docs; the finished download opens as a doc.
    static PENDING: RefCell<HashSet<Url>> = RefCell::default();
    /// The last viewer address handed to a tab (what the self-test checks: whether Google answers is not ours).
    pub static LAST_VIEWER: RefCell<Option<Url>> = const { RefCell::new(None) };
}

pub fn register_settings(settings: &mut Settings) {
    let k = settings.register(
        "docs.open_word_with",
        "google".to_string(),
        "Open Word documents with",
        &["word", "docx", "doc", "google docs", "open with", "onyx docs"],
    );
    settings.describe(
        "docs.open_word_with",
        Info {
            tab: Tab::General,
            widget: Widget::Popup(&[("google", "Google Docs"), ("onyx", "Onyx Docs")]),
            help: "For Word links and Word files. Google Docs needs the file in your Drive.",
            applied: true,
        },
    );
    let _ = KEY.set(k);
}

/// Whether the person chose Onyx Docs (else Google Docs, the default).
fn onyx(cx: &AppContext) -> bool {
    KEY.get().is_some_and(|k| cx.settings.borrow().get(k) == "onyx")
}

/// Google's viewer address for a document at `url`.
pub fn viewer_url(url: &Url) -> Url {
    let mut v = Url::parse("https://docs.google.com/viewer").expect("a fixed address");
    v.query_pairs_mut().append_pair("url", url.as_str());
    v
}

/// A Word document link was followed in tab `tab`.
pub fn open_web(cx: &AppContext, tab: Uuid, url: &Url) {
    let Some(b) = crate::features::window::windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx)) else {
        return;
    };
    let (window, url) = (b.id, url.clone());
    let onyx = onyx(cx);
    // After the borrow of the pages is released: loading reports events.
    crate::later(0, move || {
        let Some(b) = crate::features::window::find(window) else { return };
        let Some(page) = b.pages.borrow().get(tab) else { return };
        if onyx {
            // Onyx Docs reads .docx only: an old .doc just downloads.
            if !url.path().to_ascii_lowercase().ends_with(".doc") {
                PENDING.with(|p| p.borrow_mut().insert(url.clone()));
            }
            page.download_url(&url);
        } else {
            let viewer = viewer_url(&url);
            LAST_VIEWER.with(|v| *v.borrow_mut() = Some(viewer.clone()));
            page.load(&viewer);
        }
    });
}

/// A finished download: opens it as a doc if it was started for Onyx Docs. True if it was.
pub fn finished(url: &Url, path: &Path) -> bool {
    PENDING.with(|p| p.borrow_mut().remove(url)) && super::import::open_path(path)
}

fn is_word(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "docx" | "doc"))
}

/// A file from Finder, a drop or a `file:` link. False when Onyx does not take it.
pub fn open_file(path: &Path) -> bool {
    let Some(cx) = crate::context::context() else { return false };
    if !is_word(path) || onyx(&cx) {
        // An old .doc that Onyx Docs can't read is left to the system's default app.
        return super::import::open_path(path);
    }
    // shortcut: Google opens a file only from the person's Drive, so Drive opens and the file is
    // shown in Finder to drag in. One click needs the Drive API (OAuth, drive.file scope): later.
    if let Some(b) = crate::features::window::normal() {
        if let Ok(u) = Url::parse("https://drive.google.com/drive/my-drive") {
            b.open_tab(u);
        }
        let file = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file]));
        b.toast("Drag it into Google Drive, then open it with Google Docs");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_url_encodes_the_address() {
        let u = Url::parse("https://a.test/my doc.docx?x=1&y=2").unwrap();
        let v = viewer_url(&u);
        assert!(v.as_str().starts_with("https://docs.google.com/viewer?url="));
        assert!(!v.as_str()["https://docs.google.com/viewer?url=".len()..].contains(['&', ' ', '/']));
        let back = v.query_pairs().find(|(k, _)| k == "url").unwrap().1;
        assert_eq!(back, u.as_str());
    }
}
