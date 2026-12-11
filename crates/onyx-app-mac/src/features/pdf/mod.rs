//! The PDF viewer: a PDF opens in PDFKit's own view inside the tab, with no web view and so no web
//! content process. PDFView draws only the pages on screen. A tab that is not shown drops its
//! document (it keeps the address, page and zoom) and loads it again when it is shown.
//!
//! How a tab becomes a PDF tab: a main-frame response of `application/pdf` is cancelled by the
//! engine and reported as `PageEvent::OpenPdf` (pages made by `page_created` ask for that); a
//! tab whose address is a local `.pdf` file never gets a web view at all. The viewer is the tab's
//! `page_content`. Back leaves it (the web page it came from is restored from its saved
//! history), Forward from that page comes back to it.
//!
//! Where the bytes live: a local file is read in place. A downloaded one is saved in
//! `PDFCache/` (removed at launch and quit) so waking is cheap; a private window keeps them in
//! memory only and writes nothing.

pub(crate) mod kit;
pub mod viewer;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2_app_kit::NSView;
use onyx_browser::Event;
use onyx_engine::PageEvent;
use onyx_engine_webkit::WebKitPage;
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::{Browser, find as window_find};
use crate::features::{Feature, WindowEvent};
use viewer::Viewer;

pub struct Pdf;

pub static FEATURE: Pdf = Pdf;

/// One PDF tab.
pub(crate) struct Tab {
    pub window: u64,
    pub url: Url,
    pub private: bool,
    /// Where the viewer was when it last went to sleep (or `0`), and its zoom (`None`: fit width).
    pub page: Cell<usize>,
    pub scale: Cell<Option<f64>>,
    pub two_page: Cell<bool>,
    /// The address the tab was at when the PDF took over, for Back.
    pub prev: RefCell<Option<Url>>,
    pub viewer: RefCell<Option<Rc<Viewer>>>,
}

thread_local! {
    static TABS: RefCell<HashMap<Uuid, Rc<Tab>>> = RefCell::default();
    /// Tabs coming back from a PDF with Back: a PDF response before their page has loaded is the
    /// restored history's last entry, and means one more step back.
    static SUPPRESS: RefCell<HashSet<Uuid>> = RefCell::default();
    /// The PDF a tab came back from with Back, for Forward.
    /// Tabs whose page, started at a known address after leaving a PDF, has not loaded yet.
    static RETURNED: RefCell<HashSet<Uuid>> = RefCell::default();
    static FORWARD: RefCell<HashMap<Uuid, Url>> = RefCell::default();
    static LEFT: RefCell<HashMap<Uuid, Url>> = RefCell::default();
}

pub(crate) fn tab(id: Uuid) -> Option<Rc<Tab>> {
    TABS.with(|t| t.borrow().get(&id).cloned())
}

/// Whether `id` is showing (or holding) a PDF.
pub fn is_pdf_tab(id: Uuid) -> bool {
    tab(id).is_some()
}

/// Whether the PDF tab belongs to a private window.
pub fn tab_is_private(id: Uuid) -> bool {
    tab(id).is_some_and(|t| t.private)
}

/// A local file with a `.pdf` name.
pub fn is_pdf_file(url: &Url) -> bool {
    url.scheme() == "file" && url.path().to_ascii_lowercase().ends_with(".pdf")
}

/// Opens a local PDF in a new tab of the main window; false for another kind of file.
pub fn open_file(path: &Path) -> bool {
    let Ok(url) = Url::from_file_path(path) else { return false };
    if !is_pdf_file(&url) {
        return false;
    }
    match crate::features::window::normal() {
        Some(b) => {
            b.open_tab(url);
            true
        }
        None => false,
    }
}

fn cache_dir(cx: &AppContext) -> PathBuf {
    cx.data_dir.join("PDFCache")
}

pub(crate) fn cache_file(cx: &AppContext, id: Uuid) -> PathBuf {
    cache_dir(cx).join(format!("{id}.pdf"))
}

/// The tab that is shown in `b` and is a PDF tab.
fn shown(b: &Browser) -> Option<(Uuid, Rc<Tab>)> {
    let id = b.shown()?;
    tab(id).map(|t| (id, t))
}

/// A page's PDF response arrived: the tab becomes a PDF tab (in a turn of its own, since the
/// web page is released and must not be inside its own callback).
fn begin(window: u64, id: Uuid, url: Url) {
    let private = window_find(window).is_some_and(|b| b.controller.borrow().is_private());
    TABS.with(|t| {
        t.borrow_mut().insert(
            id,
            Rc::new(Tab {
                window,
                url,
                private,
                page: Cell::new(0),
                scale: Cell::new(None),
                two_page: Cell::new(false),
                prev: RefCell::new(None),
                viewer: RefCell::new(None),
            }),
        )
    });
    crate::later(0, move || {
        let Some(b) = window_find(window) else { return };
        // The page's history is saved, then the page (and its web content process) goes.
        let page = b.pages.borrow_mut().drop_closed(id);
        if let Some(p) = page {
            if let Some(t) = tab(id) {
                // The page's address already names the PDF (the navigation was cancelled, not
                // undone); the history's current entry is still where it came from.
                // SAFETY: property getters on the main thread.
                let item = unsafe { p.web_view().backForwardList().currentItem() }
                    .and_then(|i| unsafe { i.URL() }.absoluteString())
                    .and_then(|s| Url::parse(&s.to_string()).ok());
                *t.prev.borrow_mut() = item.filter(|u| *u != t.url);
            }
            p.ns_view().removeFromSuperview();
        }
        if b.controller.borrow().selected() == Some(id) {
            b.pages.borrow_mut().set_shown(Some(id));
            // The snapshot that covered the loading page has nothing left to wait for.
            b.cover_off(Some(id));
            b.refresh_content();
        }
    });
}

/// Back from a PDF tab: the web page it came from is restored (its history was saved when the
/// PDF took over), and Forward will come back to the PDF. True when this was a PDF tab.
pub fn back(b: &Browser) -> bool {
    let Some((id, t)) = shown(b) else { return false };
    LEFT.with(|l| l.borrow_mut().insert(id, t.url.clone()));
    let prev = t.prev.borrow().clone();
    leave(b, id, prev);
    true
}

/// A new address typed while a PDF is shown: the tab goes to it. True when it was a PDF tab.
pub fn navigate_away(b: &Browser, url: &Url) -> bool {
    let Some((id, _)) = shown(b) else { return false };
    leave(b, id, Some(url.clone()));
    true
}

/// Forward from the page a PDF was left for: comes back to the PDF.
pub fn forward(b: &Browser) -> bool {
    let Some(id) = b.shown() else { return false };
    let Some(page) = b.shown_page() else { return false };
    // SAFETY: property getter on the main thread.
    if unsafe { page.web_view().canGoForward() } {
        return false;
    }
    let Some(url) = FORWARD.with(|f| f.borrow().get(&id).cloned()) else { return false };
    use onyx_engine::PageView;
    page.load(&url);
    true
}

/// Ends PDF mode for `id` and puts a web page back: the saved history, or `target` when given.
fn leave(b: &Browser, id: Uuid, target: Option<Url>) {
    drop_tab(&b.cx, id);
    b.pages.borrow().finish_writes();
    match target {
        // A known address: the tab's page starts there (the saved history is not used).
        Some(u) => {
            let _ = b.controller.borrow_mut().set_page(id, u, "");
            b.pages.borrow().cache().remove(id);
            RETURNED.with(|r| r.borrow_mut().insert(id));
        }
        None => {
            // Only the saved history can say where it was; with none, a blank page.
            SUPPRESS.with(|s| s.borrow_mut().insert(id));
            if b.pages.borrow().cache().state(id).is_none()
                && let Ok(blank) = Url::parse("about:blank")
            {
                let _ = b.controller.borrow_mut().set_page(id, blank, "");
            }
        }
    }
    b.refresh_content();
}

/// Forgets a PDF tab: its viewer, its cache file.
fn drop_tab(cx: &AppContext, id: Uuid) {
    let t = TABS.with(|t| t.borrow_mut().remove(&id));
    if let Some(t) = t {
        viewer::teardown(&t);
        if !t.private {
            let _ = std::fs::remove_file(cache_file(cx, id));
        }
    }
}

/// Puts the viewer to sleep: the document is released, the page and zoom are kept.
fn sleep(id: Uuid) {
    if let Some(t) = tab(id) {
        viewer::remember(&t);
        viewer::teardown(&t);
    }
}

impl Feature for Pdf {
    fn install(&self, cx: &AppContext) {
        // Leftovers of a run that did not quit cleanly.
        static CLEANED: std::sync::Once = std::sync::Once::new();
        CLEANED.call_once(|| {
            let _ = std::fs::remove_dir_all(cache_dir(cx));
        });
    }

    fn page_created(&self, _cx: &AppContext, _tab: Uuid, page: &WebKitPage) {
        page.set_pdf_handoff(true);
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        match event {
            PageEvent::OpenPdf { url } => {
                // Back restored a history whose last entry is this PDF: one step further back is
                // the page it came from.
                if SUPPRESS.with(|s| s.borrow().contains(&tab)) {
                    use onyx_engine::PageView;
                    let window = crate::features::window::windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx)).map(|b| b.id);
                    // After the borrow of the pages is released: going back reports events.
                    if let Some(window) = window {
                        crate::later(0, move || {
                            let page = window_find(window).and_then(|b| b.pages.borrow().get(tab));
                            let Some(p) = page else { return };
                            // SAFETY: property getter on the main thread.
                            if unsafe { p.web_view().canGoBack() } {
                                p.go_back();
                            } else if let Ok(blank) = Url::parse("about:blank") {
                                p.load(&blank);
                            }
                        });
                    }
                    return;
                }
                if let Some(b) = crate::features::window::windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx)) {
                    begin(b.id, tab, url.clone());
                }
            }
            PageEvent::LoadFinished => {
                // The page that replaced a PDF has loaded: Forward may return to the one it came
                // from.
                let back = SUPPRESS.with(|s| s.borrow_mut().remove(&tab));
                if (RETURNED.with(|r| r.borrow_mut().remove(&tab)) || back)
                    && let Some(u) = LEFT.with(|l| l.borrow_mut().remove(&tab))
                {
                    FORWARD.with(|f| f.borrow_mut().insert(tab, u));
                }
            }
            PageEvent::UrlChanged(_) if !SUPPRESS.with(|s| s.borrow().contains(&tab)) => {
                // Any other address ends the forward list.
                FORWARD.with(|f| f.borrow_mut().remove(&tab));
            }
            _ => {}
        }
    }

    fn page_content(&self, cx: &AppContext, id: Uuid) -> Option<Retained<NSView>> {
        let b = crate::features::window::windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx))?;
        let t = match tab(id) {
            Some(t) if t.window == b.id => t,
            Some(_) => return None,
            None => {
                // A local PDF opens without ever making a web view.
                let url = cx.controller.borrow().tree().item(id).and_then(|i| i.url().cloned())?;
                if !is_pdf_file(&url) || b.pages.borrow().get(id).is_some() {
                    return None;
                }
                begin_local(&b, id, url)
            }
        };
        let view = viewer::view_of(cx, id, &t).container.clone();
        // A PDF tab can go back (to the page it came from) and has nothing to go forward to; the
        // title is the document's name until its own title is read.
        if b.shown() == Some(id) || b.controller.borrow().selected() == Some(id) {
            b.back.setEnabled(true);
            b.forward.setEnabled(false);
            let title = b.controller.borrow().device().open_pages.get(&id).map(|p| p.title.clone()).filter(|t| !t.is_empty());
            let title = title.unwrap_or_else(|| viewer::file_name(&t.url));
            b.window.setTitle(&objc2_foundation::NSString::from_str(&title));
        }
        Some(view)
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        match event {
            Event::SelectionChanged(selected) => {
                let window = crate::features::window::windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx)).map(|b| b.id);
                let asleep: Vec<Uuid> = TABS.with(|t| {
                    t.borrow()
                        .iter()
                        .filter(|(id, t)| Some(t.window) == window && Some(**id) != *selected && t.viewer.borrow().is_some())
                        .map(|(id, _)| *id)
                        .collect()
                });
                for id in asleep {
                    sleep(id);
                }
            }
            Event::TreeChanged => {
                let gone: Vec<Uuid> = TABS.with(|t| {
                    t.borrow().keys().copied().filter(|id| cx.controller.borrow().tree().item(*id).is_none()).collect()
                });
                for id in gone {
                    drop_tab(cx, id);
                }
            }
            _ => {}
        }
    }

    fn on_window_event(&self, cx: &AppContext, event: WindowEvent) {
        if event != WindowEvent::WillClose {
            return;
        }
        let Some(b) = crate::features::window::windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx)) else { return };
        // The last normal window stays in the list when closed and shows again, with its PDFs.
        use crate::features::window::{persists, windows};
        if persists(b.kind) && !windows().iter().any(|w| persists(w.kind) && !std::ptr::eq(&**w, &*b)) {
            return;
        }
        let mine: Vec<Uuid> = TABS.with(|t| t.borrow().iter().filter(|(_, t)| t.window == b.id).map(|(id, _)| *id).collect());
        for id in mine {
            drop_tab(cx, id);
        }
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        let Some(b) = crate::features::window::windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx)) else { return false };
        let Some((id, _)) = shown(&b) else { return false };
        viewer::menu_action(&b, id, action)
    }

    fn on_quit(&self, cx: &AppContext) {
        let _ = std::fs::remove_dir_all(cache_dir(cx));
    }
}

/// Makes `id` a PDF tab for a local file, with the window showing it.
fn begin_local(b: &Browser, id: Uuid, url: Url) -> Rc<Tab> {
    let t = Rc::new(Tab {
        window: b.id,
        url,
        private: b.controller.borrow().is_private(),
        page: Cell::new(0),
        scale: Cell::new(None),
        two_page: Cell::new(false),
        prev: RefCell::new(None),
        viewer: RefCell::new(None),
    });
    TABS.with(|m| m.borrow_mut().insert(id, t.clone()));
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_pdf_files_open_without_a_web_view() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(is_pdf_file(&u("file:///Users/x/Papers/A%20b.PDF")));
        assert!(!is_pdf_file(&u("file:///Users/x/a.html")));
        assert!(!is_pdf_file(&u("https://example.com/a.pdf")));
    }
}
