//! "Save page as…" (a web archive, the page's HTML or a PDF) and "View page source" (a window
//! with the page's own bytes in a monospaced, searchable text view).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSPopUpButton, NSSavePanel, NSScrollView, NSTextView, NSWindow,
    NSWindowStyleMask,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSURL};
use onyx_engine::caps::PageCapture;
use onyx_privacy::titles::tidy_title;

use crate::features::window::Browser;

pub const SAVE_PAGE: &str = "privacy.save_page";
pub const VIEW_SOURCE: &str = "privacy.view_source";

/// What a saved page is stored as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Archive,
    Html,
    Pdf,
}

pub const FORMATS: [(Format, &str, &str); 3] = [
    (Format::Archive, "Web archive", "webarchive"),
    (Format::Html, "Page source (HTML)", "html"),
    (Format::Pdf, "PDF", "pdf"),
];

/// The page's source is cut at this many characters in the viewer.
const SOURCE_CAP: usize = 8 * 1024 * 1024;

fn ext_of(format: Format) -> &'static str {
    FORMATS.iter().find(|(f, ..)| *f == format).map_or("webarchive", |f| f.2)
}

/// A file name for the page: its tidy title or the host, safe for a file system, with the
/// extension of `format`.
pub fn file_name(title: &str, host: &str, format: Format) -> String {
    let t = tidy_title(title, host);
    let base: String = t.chars().map(|c| if matches!(c, '/' | ':' | '\\') { '-' } else { c }).collect();
    let base = base.trim().trim_start_matches('.');
    format!("{}.{}", if base.is_empty() { host } else { base }, ext_of(format))
}

/// `name` with the extension of `format` (replacing another of the three, or adding it).
pub fn with_extension(name: &str, format: Format) -> String {
    let ext = ext_of(format);
    let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let known = FORMATS.iter().any(|f| Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case(f.2)));
    let base = if known { stem } else { name };
    format!("{base}.{ext}")
}

struct FormatIvars {
    panel: RefCell<Option<Retained<NSSavePanel>>>,
}

define_class!(
    /// Target of the save panel's format popup: the panel itself switches to the chosen
    /// format's extension, so the overwrite question it asks is about the file that is written.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSaveFormatTarget"]
    #[ivars = FormatIvars]
    struct FormatTarget;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for FormatTarget {}

    impl FormatTarget {
        #[unsafe(method(formatChanged:))]
        fn format_changed(&self, sender: Option<&NSPopUpButton>) {
            let (Some(popup), Some(panel)) = (sender, self.ivars().panel.borrow().clone()) else { return };
            let idx = usize::try_from(popup.indexOfSelectedItem()).unwrap_or(0).min(FORMATS.len() - 1);
            apply_format(&panel, FORMATS[idx].0);
        }
    }
);

/// Makes `panel` save `format`: its extension is the only one allowed, and the name shown has it.
pub(crate) fn apply_format(panel: &NSSavePanel, format: Format) {
    let ext = NSString::from_str(ext_of(format));
    #[allow(deprecated, reason = "allowedFileTypes takes plain extensions; no UTType binding is linked")]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[ext])));
    panel.setAllowsOtherFileTypes(false);
    let name = with_extension(&panel.nameFieldStringValue().to_string(), format);
    panel.setNameFieldStringValue(&NSString::from_str(&name));
}

pub fn save_page(b: &Rc<Browser>) {
    let Some(page) = b.shown_page() else { return };
    let url = b.current.borrow().clone();
    let Some(url) = url.filter(|u| matches!(u.scheme(), "http" | "https" | "file")) else {
        return b.toast("Open a web page first.");
    };
    let host = url.host_str().unwrap_or("page").to_owned();
    // SAFETY: property getter on the main thread.
    let title = unsafe { page.web_view().title() }.map(|t| t.to_string()).unwrap_or_default();
    let private = b.cx.controller.borrow().is_private();
    let mtm = b.cx.mtm;
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str(&file_name(&title, &host, Format::Archive)));
    let dir = super::capture::dir_for(private, "Documents");
    if let Some(s) = dir.to_str() {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(s))));
    }
    let popup = NSPopUpButton::initWithFrame_pullsDown(
        NSPopUpButton::alloc(mtm),
        NSRect::new(NSPoint::ZERO, NSSize::new(220.0, 26.0)),
        false,
    );
    for (_, title, _) in FORMATS {
        popup.addItemWithTitle(&NSString::from_str(title));
    }
    objc2_app_kit::NSAccessibility::setAccessibilityLabel(&*popup, Some(&NSString::from_str("Format")));
    let target = FormatTarget::alloc(mtm).set_ivars(FormatIvars { panel: RefCell::new(Some(panel.clone())) });
    // SAFETY: NSObject's designated initialiser.
    let target: Retained<FormatTarget> = unsafe { msg_send![super(target), init] };
    // SAFETY: `FormatTarget` implements `formatChanged:`; the completion handler below keeps it
    // alive for as long as the panel.
    unsafe {
        popup.setTarget(Some(&target));
        popup.setAction(Some(sel!(formatChanged:)));
    }
    apply_format(&panel, Format::Archive);
    panel.setAccessoryView(Some(&popup));
    let window = b.id;
    let shown = panel.clone();
    let handler = RcBlock::new(move |response: isize| {
        // The target is only held here, to live as long as the panel.
        let _ = &target;
        let (1, Some(url)) = (response, shown.URL()) else { return };
        let Some(path) = url.path().map(|p| PathBuf::from(p.to_string())) else { return };
        let idx = usize::try_from(popup.indexOfSelectedItem()).unwrap_or(0).min(FORMATS.len() - 1);
        let format = FORMATS[idx].0;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("page");
        let path = path.with_file_name(with_extension(name, format));
        write_page(window, format, path, private);
    });
    panel.beginSheetModalForWindow_completionHandler(&b.window, &handler);
}

/// Gets the page in `format` and writes it to `path`.
pub fn write_page(window: u64, format: Format, path: PathBuf, private: bool) {
    let Some(b) = crate::features::window::find(window) else { return };
    let Some(page) = b.shown_page() else { return };
    let done = move |bytes: Option<Vec<u8>>| {
        let Some(b) = crate::features::window::find(window) else { return };
        match bytes.map(|data| std::fs::write(&path, data).map(|()| path.clone())) {
            Some(Ok(p)) => super::capture::remember(private, &p),
            Some(Err(e)) => {
                eprintln!("onyx: couldn't save {}: {e}", path.display());
                b.toast(super::capture::SAVE_FAILED)
            }
            None => b.toast("Couldn't read this page."),
        }
    };
    match format {
        Format::Archive => page.web_archive(Box::new(done)),
        Format::Pdf => page.pdf(Box::new(done)),
        Format::Html => source_of(&page, Box::new(move |text| done(text.map(String::into_bytes)))),
    }
}

/// The page's HTML as the server sent it; the page as it is now when that can't be fetched.
fn source_of(page: &Rc<onyx_engine_webkit::WebKitPage>, done: Box<dyn FnOnce(Option<String>)>) {
    let again = page.clone();
    page.source_text(Box::new(move |text| match text {
        Some(t) => done(Some(t)),
        None => again.run_async_script(
            "return '<!doctype html>\\n' + document.documentElement.outerHTML;",
            Box::new(move |j| done(j.and_then(|j| serde_json::from_str::<String>(&j).ok()))),
        ),
    }));
}

thread_local! {
    static WINDOWS: RefCell<Vec<Retained<NSWindow>>> = const { RefCell::new(Vec::new()) };
}

pub fn view_source(b: &Rc<Browser>) {
    let Some(page) = b.shown_page() else { return };
    let url = b.current.borrow().clone();
    let Some(url) = url.filter(|u| matches!(u.scheme(), "http" | "https" | "file")) else {
        return b.toast("Open a web page first.");
    };
    let host = url.host_str().unwrap_or("page").to_owned();
    let id = b.id;
    source_of(
        &page,
        Box::new(move |text| {
            let Some(b) = crate::features::window::find(id) else { return };
            match text {
                Some(t) => show_window(b.cx.mtm, &format!("Source of {host}"), &t),
                None => b.toast("Couldn't read this page's source."),
            }
        }),
    );
}

/// A typed `view-source:https://…`: fetches the address with the window's cookies and shows it
/// in the source window. True when `url` was such an address (so the caller must not load it).
pub fn view_source_of(b: &Browser, url: &url::Url) -> bool {
    let Some(inner) = url.as_str().strip_prefix("view-source:").and_then(|u| url::Url::parse(u).ok()) else {
        return false;
    };
    let id = b.id;
    let store = crate::features::spaces::store_for(b, b.shown().unwrap_or_default());
    let host = inner.host_str().unwrap_or("page").to_owned();
    onyx_engine_webkit::caps::fetch::fetch_document(
        &store,
        &inner,
        matches!(b.kind, crate::features::window::WindowKind::Private(_)),
        Box::new(move |r| {
            let Some(b) = crate::features::window::find(id) else { return };
            match r {
                Ok(bytes) => show_window(b.cx.mtm, &format!("Source of {host}"), &String::from_utf8_lossy(&bytes)),
                Err(_) => b.toast("Couldn't read that page's source."),
            }
        }),
    );
    true
}

fn show_window(mtm: MainThreadMarker, title: &str, text: &str) {
    let text: String = text.chars().take(SOURCE_CAP).collect();
    let frame = NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(820.0, 620.0));
    // SAFETY: a window built and used on the main thread; it is kept alive in WINDOWS.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable | NSWindowStyleMask::Miniaturizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the window is ours and stays in WINDOWS after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    crate::features::window::skip_snapshot(&window);
    window.setTitle(&NSString::from_str(title));
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(true);
    let view = NSTextView::initWithFrame(NSTextView::alloc(mtm), NSRect::new(NSPoint::ZERO, frame.size));
    view.setEditable(false);
    view.setSelectable(true);
    view.setRichText(false);
    view.setUsesFindBar(true);
    view.setFont(Some(&crate::context::Typography.code(onyx_core::fonts::Text::Label)));
    view.setString(&NSString::from_str(&text));
    objc2_app_kit::NSAccessibility::setAccessibilityLabel(&*view, Some(&NSString::from_str("Page source")));
    scroll.setDocumentView(Some(&view));
    window.setContentView(Some(&scroll));
    window.makeKeyAndOrderFront(None);
    WINDOWS.with(|w| w.borrow_mut().push(window));
}

/// Closes the source windows (the self-test clears them).
#[allow(dead_code, reason = "the self-test closes what it opened")]
pub fn close_all() {
    WINDOWS.with(|w| {
        for win in w.borrow_mut().drain(..) {
            win.close();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_title_and_the_format() {
        assert_eq!(file_name("Issues - GitHub", "github.com", Format::Archive), "Issues.webarchive");
        assert_eq!(file_name("a/b:c", "x.test", Format::Html), "a-b-c.html");
        assert_eq!(file_name("", "x.test", Format::Pdf), "x.test.pdf");
    }

    #[test]
    fn the_chosen_format_fixes_the_extension() {
        assert_eq!(with_extension("Issues.webarchive", Format::Html), "Issues.html");
        assert_eq!(with_extension("Issues.PDF", Format::Archive), "Issues.webarchive");
        assert_eq!(with_extension("v1.2 notes", Format::Html), "v1.2 notes.html");
        assert_eq!(with_extension("page", Format::Pdf), "page.pdf");
    }
}
