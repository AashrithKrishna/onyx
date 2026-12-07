//! The viewer of one PDF tab: a toolbar (page, zoom, thumbnails, layout, find, highlight, note,
//! save, print, Preview) over PDFKit's `PDFView`, and the loading of the document.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSAutoresizingMaskOptions, NSBox, NSBoxType,
    NSButton, NSColor, NSImage, NSLayoutAttribute, NSSavePanel, NSSearchField, NSSecureTextField,
    NSStackView, NSTextField, NSTitlePosition, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{
    NSData, NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use onyx_core::fonts::{Text, Weight};
use url::Url;
use uuid::Uuid;

use super::kit::{self, Obj};
use super::{Tab, cache_file, tab};
use crate::context::AppContext;
use crate::features::window::Browser;

const BAR: f64 = 34.0;
const THUMBS: f64 = 140.0;

/// What a toolbar button does, by its tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Thumbnails = 1,
    ZoomOut,
    ZoomIn,
    FitWidth,
    Layout,
    Find,
    FindNext,
    FindPrevious,
    Highlight,
    Note,
    Save,
    Print,
    Preview,
}

impl Act {
    fn from_tag(t: isize) -> Option<Act> {
        use Act::*;
        [Thumbnails, ZoomOut, ZoomIn, FitWidth, Layout, Find, FindNext, FindPrevious, Highlight, Note, Save, Print, Preview]
            .into_iter()
            .find(|a| *a as isize == t)
    }
}

/// The zoom a step in or out lands on.
pub fn stepped(scale: f64, zoom_in: bool) -> f64 {
    let s = if zoom_in { scale * 1.25 } else { scale / 1.25 };
    (s * 100.0).round() / 100.0
}

/// A name for a saved PDF: the address's file name, or "Document.pdf".
pub fn file_name(url: &Url) -> String {
    let last = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
    let decoded = percent_encoding::percent_decode_str(last).decode_utf8_lossy().into_owned();
    let name = if decoded.is_empty() { "Document".to_owned() } else { decoded };
    if name.to_ascii_lowercase().ends_with(".pdf") { name } else { format!("{name}.pdf") }
}

/// The tab's id as two halves (an ivar cannot be 16-byte aligned).
struct TargetIvars {
    hi: Cell<u64>,
    lo: Cell<u64>,
}

impl TargetIvars {
    fn id(&self) -> Uuid {
        Uuid::from_u64_pair(self.hi.get(), self.lo.get())
    }
}

define_class!(
    /// Target of the toolbar's controls.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPdfTarget"]
    #[ivars = TargetIvars]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(pdfAct:))]
        fn pdf_act(&self, sender: Option<&NSButton>) {
            let tag = sender.map_or(0, |s| s.tag());
            let id = self.ivars().id();
            if let Some(act) = Act::from_tag(tag) {
                act_on(id, act);
            }
        }

        #[unsafe(method(pdfFind:))]
        fn pdf_find(&self, _sender: Option<&AnyObject>) {
            act_on(self.ivars().id(), Act::Find);
        }
    }
);

pub struct Viewer {
    pub container: Retained<NSView>,
    pdf_view: Obj,
    thumbs: Option<Retained<NSView>>,
    thumbs_on: Cell<bool>,
    page_label: Retained<NSTextField>,
    status: Retained<NSTextField>,
    find_field: Retained<NSSearchField>,
    _target: Retained<Target>,
    observer: RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
    matches: RefCell<Vec<Obj>>,
    match_at: Cell<usize>,
    last_query: RefCell<String>,
}

fn browser_of(t: &Tab) -> Option<Rc<Browser>> {
    crate::features::window::find(t.window)
}

/// The tab's viewer, built (and its document loading) when it has none.
pub(super) fn view_of(cx: &AppContext, id: Uuid, t: &Rc<Tab>) -> Rc<Viewer> {
    if let Some(v) = t.viewer.borrow().clone() {
        return v;
    }
    let v = build(cx, id, t);
    *t.viewer.borrow_mut() = Some(v.clone());
    load(id);
    v
}

/// Releases the viewer and its document (the page and zoom stay in the tab).
pub(super) fn teardown(t: &Tab) {
    let Some(v) = t.viewer.borrow_mut().take() else { return };
    if let Some(o) = v.observer.borrow_mut().take() {
        // SAFETY: removing the observer this viewer added.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(o.as_ref()) };
    }
    kit::set_document(&v.pdf_view, None);
    v.container.removeFromSuperview();
}

/// Remembers where the viewer is, before it is released.
pub(super) fn remember(t: &Tab) {
    let Some(v) = t.viewer.borrow().clone() else { return };
    if kit::document(&v.pdf_view).is_none() {
        return;
    }
    t.page.set(kit::current_index(&v.pdf_view));
    t.scale.set((!kit::auto_scales(&v.pdf_view)).then(|| kit::scale(&v.pdf_view)));
    t.two_page.set(kit::two_page(&v.pdf_view));
}

fn symbol_button(
    mtm: MainThreadMarker,
    target: &Target,
    symbol: &str,
    label: &str,
    act: Act,
) -> Retained<NSButton> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(symbol),
        Some(&NSString::from_str(label)),
    );
    // SAFETY: `Target` implements `pdfAct:` and the viewer keeps it alive.
    let b = unsafe {
        match &image {
            Some(i) => NSButton::buttonWithImage_target_action(i, Some(target as &AnyObject), Some(sel!(pdfAct:)), mtm),
            None => NSButton::buttonWithTitle_target_action(&NSString::from_str(label), Some(target as &AnyObject), Some(sel!(pdfAct:)), mtm),
        }
    };
    b.setBordered(false);
    b.setTag(act as isize);
    b.setToolTip(Some(&NSString::from_str(label)));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b
}

fn build(cx: &AppContext, id: Uuid, t: &Rc<Tab>) -> Rc<Viewer> {
    let mtm = cx.mtm;
    let frame = NSRect::new(NSPoint::ZERO, NSSize::new(900.0, 640.0));
    let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    let container = NSView::initWithFrame(NSView::alloc(mtm), frame);
    container.setAutoresizingMask(fill);

    let target = Target::alloc(mtm).set_ivars(TargetIvars { hi: Cell::new(id.as_u64_pair().0), lo: Cell::new(id.as_u64_pair().1) });
    // SAFETY: NSObject's designated initialiser.
    let target: Retained<Target> = unsafe { msg_send![super(target), init] };

    let body = NSRect::new(NSPoint::ZERO, NSSize::new(frame.size.width, frame.size.height - BAR));
    let pdf_view = kit::new_view(body).expect("PDFKit is part of macOS");
    let pdf_ns: Retained<NSView> = pdf_view.clone().downcast::<NSView>().expect("PDFView is an NSView");
    pdf_ns.setAutoresizingMask(fill);
    pdf_ns.setAccessibilityLabel(Some(&NSString::from_str("PDF document")));
    container.addSubview(&pdf_ns);

    let thumbs = kit::new_thumbnails(NSRect::new(NSPoint::ZERO, NSSize::new(THUMBS, body.size.height)), &pdf_view)
        .and_then(|t| t.downcast::<NSView>().ok());
    if let Some(th) = &thumbs {
        th.setAutoresizingMask(NSAutoresizingMaskOptions::ViewHeightSizable);
        th.setHidden(true);
        th.setAccessibilityLabel(Some(&NSString::from_str("Page thumbnails")));
        container.addSubview(th);
    }

    let font = |size| cx.typography.font(size, Weight::Regular);
    let page_label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    page_label.setFont(Some(&font(Text::Label)));
    page_label.setAccessibilityLabel(Some(&NSString::from_str("Page")));
    let status = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    status.setFont(Some(&font(Text::Label)));
    status.setTextColor(Some(&NSColor::secondaryLabelColor()));
    let find_field = NSSearchField::new(mtm);
    find_field.setPlaceholderString(Some(&NSString::from_str("Find in PDF")));
    find_field.setAccessibilityLabel(Some(&NSString::from_str("Find in PDF")));
    find_field.setFont(Some(&font(Text::Body)));
    // SAFETY: `Target` implements `pdfFind:`; the viewer keeps it alive.
    unsafe {
        find_field.setTarget(Some(&target as &AnyObject));
        find_field.setAction(Some(sel!(pdfFind:)));
    }

    let btn = |symbol, label, act| symbol_button(mtm, &target, symbol, label, act);
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    stack.setAlignment(NSLayoutAttribute::CenterY);
    stack.setSpacing(6.0);
    stack.setEdgeInsets(objc2_foundation::NSEdgeInsets { top: 0.0, left: 10.0, bottom: 0.0, right: 10.0 });
    let preview = btn("eye", "Open in Preview", Act::Preview);
    if t.private && t.url.scheme() != "file" {
        // A private window writes nothing to disk, and Preview needs a file.
        preview.setEnabled(false);
        preview.setToolTip(Some(&NSString::from_str("Open in Preview isn't available in a private window")));
    }
    for v in [
        &*btn("sidebar.left", "Show or hide thumbnails", Act::Thumbnails) as &NSView,
        &page_label,
        &*btn("minus.magnifyingglass", "Zoom out", Act::ZoomOut),
        &*btn("plus.magnifyingglass", "Zoom in", Act::ZoomIn),
        &*btn("arrow.left.and.right", "Fit width", Act::FitWidth),
        &*btn("rectangle.split.2x1", "One or two pages", Act::Layout),
        &find_field,
        &status,
        &*btn("highlighter", "Highlight the selected text", Act::Highlight),
        &*btn("note.text", "Add a note", Act::Note),
        &*btn("square.and.arrow.down", "Save", Act::Save),
        &*btn("printer", "Print", Act::Print),
        &*preview,
    ] {
        stack.addArrangedSubview(v);
    }
    find_field.widthAnchor().constraintEqualToConstant(170.0).setActive(true);
    let bar = NSBox::new(mtm);
    bar.setBoxType(NSBoxType::Custom);
    bar.setTitlePosition(NSTitlePosition::NoTitle);
    bar.setBorderWidth(0.0);
    bar.setFillColor(&NSColor::windowBackgroundColor());
    bar.setFrame(NSRect::new(NSPoint::new(0.0, frame.size.height - BAR), NSSize::new(frame.size.width, BAR)));
    bar.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin);
    stack.setFrame(NSRect::new(NSPoint::ZERO, bar.frame().size));
    stack.setAutoresizingMask(fill);
    bar.setContentView(Some(&stack));
    bar.setAccessibilityLabel(Some(&NSString::from_str("PDF toolbar")));
    container.addSubview(&bar);

    let viewer = Rc::new(Viewer {
        container,
        pdf_view: pdf_view.clone(),
        thumbs,
        thumbs_on: Cell::new(false),
        page_label,
        status,
        find_field,
        _target: target,
        observer: RefCell::default(),
        matches: RefCell::default(),
        match_at: Cell::new(0),
        last_query: RefCell::default(),
    });
    // The page label follows scrolling.
    let name = NSString::from_str("PDFViewPageChanged");
    let block = RcBlock::new(move |_n: NonNull<NSNotification>| {
        if let Some(v) = tab(id).and_then(|t| t.viewer.borrow().clone()) {
            v.update_page_label();
        }
    });
    // SAFETY: the observer is removed in `teardown`; the block runs on the main thread (queue nil).
    let token = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(&name),
            Some(&pdf_view as &AnyObject),
            None,
            &block,
        )
    };
    *viewer.observer.borrow_mut() = Some(token);
    viewer
}

impl Viewer {
    fn update_page_label(&self) {
        let text = match kit::document(&self.pdf_view) {
            Some(d) => format!("{} of {}", kit::current_index(&self.pdf_view) + 1, kit::page_count(&d)),
            None => String::new(),
        };
        self.page_label.setStringValue(&NSString::from_str(&text));
    }

    fn set_thumbnails(&self, on: bool) {
        let Some(th) = &self.thumbs else { return };
        self.thumbs_on.set(on);
        th.setHidden(!on);
        let (w, h) = (self.container.bounds().size.width, self.container.bounds().size.height - BAR);
        let left = if on { THUMBS } else { 0.0 };
        if let Ok(v) = self.pdf_view.clone().downcast::<NSView>() {
            v.setFrame(NSRect::new(NSPoint::new(left, 0.0), NSSize::new(w - left, h)));
        }
    }

}

/// What a viewer shows now, for the self-test.
#[derive(Debug, PartialEq)]
pub struct Probe {
    pub pages: usize,
    pub label: String,
    pub scale: f64,
    pub index: usize,
    pub fit_width: bool,
    pub thumbnails: bool,
    pub two_page: bool,
    pub find_status: String,
}

/// The viewer of `id`, or `None` while it is asleep (or the tab is not a PDF tab).
pub fn probe(id: Uuid) -> Option<Probe> {
    let v = tab(id)?.viewer.borrow().clone()?;
    let doc = kit::document(&v.pdf_view);
    Some(Probe {
        pages: doc.as_ref().map_or(0, |d| kit::page_count(d)),
        label: v.page_label.stringValue().to_string(),
        scale: kit::scale(&v.pdf_view),
        index: kit::current_index(&v.pdf_view),
        fit_width: kit::auto_scales(&v.pdf_view),
        thumbnails: v.thumbs_on.get(),
        two_page: kit::two_page(&v.pdf_view),
        find_status: v.status.stringValue().to_string(),
    })
}

/// Types `query` in the find field and searches; the number of matches.
pub fn search(id: Uuid, query: &str) -> usize {
    let Some(t) = tab(id) else { return 0 };
    let (Some(v), Some(b)) = (t.viewer.borrow().clone(), browser_of(&t)) else { return 0 };
    v.find_field.setStringValue(&NSString::from_str(query));
    find(&v, &b, false);
    v.matches.borrow().len()
}

/// Highlights the current selection; how many lines.
pub fn highlight(id: Uuid) -> usize {
    tab(id)
        .and_then(|t| t.viewer.borrow().clone())
        .map_or(0, |v| kit::highlight_selection(&v.pdf_view))
}

/// Goes to page `index` (from 0) and sets the zoom.
pub fn go_to(id: Uuid, index: usize, scale: Option<f64>) {
    if let Some(v) = tab(id).and_then(|t| t.viewer.borrow().clone()) {
        kit::go_to(&v.pdf_view, index);
        if let Some(s) = scale {
            kit::set_scale(&v.pdf_view, s);
        }
    }
}

/// Starts loading the document of tab `id` into its viewer.
fn load(id: Uuid) {
    let Some(t) = tab(id) else { return };
    let Some(b) = browser_of(&t) else { return };
    let url = t.url.clone();
    if url.scheme() == "file" {
        match url.to_file_path() {
            Ok(path) => return finish(id, open_path(&path), None),
            Err(()) => return finish(id, None, Some("This file can't be opened.".into())),
        }
    }
    let cached = cache_file(&b.cx, id);
    if !t.private && cached.exists() {
        return finish(id, open_path(&cached), None);
    }
    let store = crate::features::spaces::store_for(&b, id);
    let private = t.private;
    let window = t.window;
    onyx_engine_webkit::caps::fetch::fetch_document(
        &store,
        &url,
        private,
        Box::new(move |result| {
            let Some(b) = crate::features::window::find(window) else { return };
            match result {
                Err(why) => finish(id, None, Some(why)),
                Ok(bytes) if private => {
                    let data = NSData::with_bytes(&bytes);
                    finish(id, kit::document_from_data(&data), None);
                }
                Ok(bytes) => {
                    let path = cache_file(&b.cx, id);
                    let saved = path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
                        && std::fs::write(&path, &bytes).is_ok();
                    drop(bytes);
                    if saved {
                        finish(id, open_path(&path), None);
                    } else {
                        finish(id, None, Some("Couldn't keep the PDF on disk.".into()));
                    }
                }
            }
        }),
    );
}

fn open_path(path: &std::path::Path) -> Option<Obj> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
    kit::document_from_url(&url)
}

/// The document is ready (or `why` it is not): puts it in the viewer.
fn finish(id: Uuid, doc: Option<Obj>, why: Option<String>) {
    let Some(t) = tab(id) else { return };
    let Some(v) = t.viewer.borrow().clone() else { return };
    let Some(b) = browser_of(&t) else { return };
    let Some(doc) = doc else {
        let text = why.unwrap_or_else(|| "This isn't a PDF Onyx can read.".into());
        v.status.setStringValue(&NSString::from_str(&text));
        b.toast(&format!("Couldn't open the PDF: {text}"));
        return;
    };
    if kit::is_locked(&doc) {
        return ask_password(id, doc);
    }
    show(id, &t, &v, &b, &doc);
}

fn show(id: Uuid, t: &Rc<Tab>, v: &Rc<Viewer>, b: &Browser, doc: &Obj) {
    kit::set_document(&v.pdf_view, Some(doc));
    kit::set_two_page(&v.pdf_view, t.two_page.get());
    match t.scale.get() {
        Some(s) => kit::set_scale(&v.pdf_view, s),
        None => kit::fit_width(&v.pdf_view),
    }
    if t.page.get() > 0 {
        kit::go_to(&v.pdf_view, t.page.get());
    }
    v.update_page_label();
    // The tab shows the document's own name.
    let title = kit::title(doc).unwrap_or_else(|| super::viewer::file_name(&t.url));
    let _ = b.controller.borrow_mut().set_page(id, t.url.clone(), &title);
    if b.shown() == Some(id) {
        b.window.setTitle(&NSString::from_str(&title));
        *b.current.borrow_mut() = Some(t.url.clone());
        b.show_display();
        b.back.setEnabled(true);
        b.forward.setEnabled(false);
    }
}

/// A password-protected PDF: asks for the password in a sheet.
fn ask_password(id: Uuid, doc: Obj) {
    let Some(t) = tab(id) else { return };
    let Some(b) = browser_of(&t) else { return };
    let mtm = b.cx.mtm;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("This PDF needs a password"));
    alert.addButtonWithTitle(&NSString::from_str("Open"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let field = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(240.0, 24.0)));
    field.setAccessibilityLabel(Some(&NSString::from_str("Password")));
    alert.setAccessoryView(Some(&field));
    crate::features::window::sheet::alert(&alert, mtm, move |response| {
        if response != NSAlertFirstButtonReturn {
            return;
        }
        if kit::unlock(&doc, &field.stringValue().to_string()) {
            finish(id, Some(doc), None);
        } else if let Some(t) = tab(id)
            && let Some(b) = browser_of(&t)
        {
            b.toast("That password didn't open the PDF.");
            ask_password(id, doc);
        }
    });
}

/// A toolbar button or menu item.
pub fn act(id: Uuid, act: Act) {
    act_on(id, act);
}

fn act_on(id: Uuid, act: Act) {
    let Some(t) = tab(id) else { return };
    let Some(v) = t.viewer.borrow().clone() else { return };
    let Some(b) = browser_of(&t) else { return };
    let view = &v.pdf_view;
    match act {
        Act::Thumbnails => v.set_thumbnails(!v.thumbs_on.get()),
        Act::ZoomIn | Act::ZoomOut => kit::set_scale(view, stepped(kit::scale(view), act == Act::ZoomIn)),
        Act::FitWidth => kit::fit_width(view),
        Act::Layout => kit::set_two_page(view, !kit::two_page(view)),
        Act::Find => find(&v, &b, false),
        Act::FindNext => find(&v, &b, false),
        Act::FindPrevious => find(&v, &b, true),
        Act::Highlight => {
            if kit::highlight_selection(view) == 0 {
                b.toast("Select some text to highlight first.");
            }
        }
        Act::Note => ask_note(id),
        Act::Save => save(id),
        Act::Print => kit::print(view),
        Act::Preview => preview(&t, &b, id),
    }
}

/// Searches for the field's text (a new search from the first match), or steps to the next or
/// previous match of the last one.
fn find(v: &Viewer, b: &Browser, backwards: bool) {
    let query = v.find_field.stringValue().to_string();
    let Some(doc) = kit::document(&v.pdf_view) else { return };
    let new = *v.last_query.borrow() != query;
    if new {
        *v.last_query.borrow_mut() = query.clone();
        *v.matches.borrow_mut() = if query.is_empty() { Vec::new() } else { kit::find(&doc, &query) };
        v.match_at.set(0);
    } else if !v.matches.borrow().is_empty() {
        let n = v.matches.borrow().len();
        v.match_at.set(if backwards { (v.match_at.get() + n - 1) % n } else { (v.match_at.get() + 1) % n });
    }
    let matches = v.matches.borrow();
    kit::show_matches(&v.pdf_view, &matches, matches.get(v.match_at.get()).map(|m| &**m));
    let text = match (query.is_empty(), matches.len()) {
        (true, _) => String::new(),
        (false, 0) => "No matches".to_owned(),
        (false, n) => format!("{} of {n}", v.match_at.get() + 1),
    };
    v.status.setStringValue(&NSString::from_str(&text));
    if !text.is_empty() {
        let _ = b;
    }
}

fn ask_note(id: Uuid) {
    let Some(t) = tab(id) else { return };
    let Some(b) = browser_of(&t) else { return };
    let mtm = b.cx.mtm;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Add a note"));
    alert.setInformativeText(&NSString::from_str("The note goes at the selected text, or at the top of this page."));
    alert.addButtonWithTitle(&NSString::from_str("Add"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(280.0, 24.0)));
    field.setAccessibilityLabel(Some(&NSString::from_str("Note")));
    alert.setAccessoryView(Some(&field));
    crate::features::window::sheet::alert(&alert, mtm, move |response| {
        let text = field.stringValue().to_string();
        if response != NSAlertFirstButtonReturn || text.trim().is_empty() {
            return;
        }
        if let Some(v) = tab(id).and_then(|t| t.viewer.borrow().clone()) {
            kit::add_note(&v.pdf_view, &text);
        }
    });
}

/// Writes `id`'s document, annotations included, to `path`.
pub fn write_to(id: Uuid, path: &std::path::Path) -> bool {
    let Some(v) = tab(id).and_then(|t| t.viewer.borrow().clone()) else { return false };
    let (Some(doc), Some(s)) = (kit::document(&v.pdf_view), path.to_str()) else { return false };
    kit::write_to(&doc, &NSURL::fileURLWithPath(&NSString::from_str(s)))
}

fn save(id: Uuid) {
    let Some(t) = tab(id) else { return };
    let Some(b) = browser_of(&t) else { return };
    let mtm = b.cx.mtm;
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str(&file_name(&t.url)));
    let dir = crate::features::privacy::capture::dir_for(t.private, "Documents");
    if let Some(s) = dir.to_str() {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(s))));
    }
    let shown = panel.clone();
    let private = t.private;
    crate::features::window::sheet::panel(&panel, mtm, move |chose| {
        let Some(path) = chose.then(|| shown.URL()).flatten().and_then(|u| u.path()).map(|p| std::path::PathBuf::from(p.to_string())) else {
            return;
        };
        let Some(b) = tab(id).and_then(|t| browser_of(&t)) else { return };
        if write_to(id, &path) {
            crate::features::privacy::capture::remember(private, &path);
            b.toast("Saved the PDF.");
        } else {
            b.toast("Couldn't save the PDF.");
        }
    });
}

/// The file the document is in (the local file itself, or the cached copy), if there is one.
fn file_of(t: &Tab, b: &Browser, id: Uuid) -> Option<std::path::PathBuf> {
    if t.url.scheme() == "file" {
        return t.url.to_file_path().ok();
    }
    let p = cache_file(&b.cx, id);
    p.exists().then_some(p)
}

fn preview(t: &Tab, b: &Browser, id: Uuid) {
    let Some(path) = file_of(t, b, id) else {
        return b.toast("Open in Preview isn't available for this PDF.");
    };
    // A copy with the notes made here goes along: save over the cached copy first (a local file
    // is the person's own and is left as it is).
    if t.url.scheme() != "file" {
        write_to(id, &path);
    }
    let _ = std::process::Command::new("/usr/bin/open").arg("-a").arg("Preview").arg(&path).spawn();
}

/// Menu items that mean something to a PDF: find, zoom, print, save.
pub fn menu_action(b: &Browser, id: Uuid, action: &str) -> bool {
    use crate::features::privacy::{capture, find_bar, page_files, zoom_popup};
    let Some(v) = tab(id).and_then(|t| t.viewer.borrow().clone()) else { return false };
    let act = match action {
        find_bar::FIND => {
            b.window.makeFirstResponder(Some(&v.find_field));
            // SAFETY: selectText on the main thread; the sender is unused.
            unsafe { v.find_field.selectText(None) };
            return true;
        }
        find_bar::FIND_NEXT => Act::FindNext,
        find_bar::FIND_PREVIOUS => Act::FindPrevious,
        find_bar::FIND_CLOSE => return false,
        zoom_popup::ZOOM_IN => Act::ZoomIn,
        zoom_popup::ZOOM_OUT => Act::ZoomOut,
        zoom_popup::ZOOM_RESET => Act::FitWidth,
        capture::PRINT => Act::Print,
        page_files::SAVE_PAGE => Act::Save,
        _ => return false,
    };
    act_on(id, act);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_by_a_quarter_and_rounds_to_a_percent() {
        assert_eq!(stepped(1.0, true), 1.25);
        assert_eq!(stepped(1.0, false), 0.8);
        assert_eq!(stepped(1.25, false), 1.0);
    }

    #[test]
    fn the_saved_name_comes_from_the_address() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert_eq!(file_name(&u("https://x.test/papers/My%20Paper.pdf")), "My Paper.pdf");
        assert_eq!(file_name(&u("https://x.test/download?id=3")), "download.pdf");
        assert_eq!(file_name(&u("https://x.test/")), "Document.pdf");
    }

    #[test]
    fn tags_round_trip() {
        for t in 1..=13 {
            assert_eq!(Act::from_tag(t).map(|a| a as isize), Some(t));
        }
        assert_eq!(Act::from_tag(0), None);
    }
}
