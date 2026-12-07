//! A thin layer over PDFKit. No binding crate is linked, so every call is a checked message to an
//! `AnyObject`; each function names the PDFKit method it sends. PDFKit draws only the pages on
//! screen, so a document costs little more than its file.

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;
use objc2_foundation::{NSArray, NSData, NSPoint, NSRect, NSSize, NSString, NSURL, NSValue};

#[link(name = "PDFKit", kind = "framework")]
unsafe extern "C" {
    static PDFAnnotationSubtypeHighlight: &'static NSString;
    static PDFAnnotationSubtypeText: &'static NSString;
}

pub type Obj = Retained<AnyObject>;

fn class(name: &'static std::ffi::CStr) -> Option<&'static AnyClass> {
    AnyClass::get(name)
}

/// `PDFDocument initWithURL:`; `None` when the file is not a PDF.
pub fn document_from_url(url: &NSURL) -> Option<Obj> {
    let a: Allocated<AnyObject> = unsafe { msg_send![class(c"PDFDocument")?, alloc] };
    // SAFETY: PDFDocument's initialiser; nil when the file cannot be read.
    unsafe { msg_send![a, initWithURL: url] }
}

/// `PDFDocument initWithData:`.
pub fn document_from_data(data: &NSData) -> Option<Obj> {
    let a: Allocated<AnyObject> = unsafe { msg_send![class(c"PDFDocument")?, alloc] };
    // SAFETY: as above.
    unsafe { msg_send![a, initWithData: data] }
}

pub fn is_locked(doc: &AnyObject) -> bool {
    // SAFETY: PDFDocument `isLocked`.
    unsafe { msg_send![doc, isLocked] }
}

pub fn unlock(doc: &AnyObject, password: &str) -> bool {
    // SAFETY: PDFDocument `unlockWithPassword:`.
    unsafe { msg_send![doc, unlockWithPassword: &*NSString::from_str(password)] }
}

pub fn page_count(doc: &AnyObject) -> usize {
    // SAFETY: PDFDocument `pageCount`.
    unsafe { msg_send![doc, pageCount] }
}

/// The document's title attribute, if it has a non-empty one.
pub fn title(doc: &AnyObject) -> Option<String> {
    // SAFETY: PDFDocument `documentAttributes` is an NSDictionary or nil; "Title" is
    // PDFDocumentTitleAttribute's value.
    let attrs: Option<Retained<AnyObject>> = unsafe { msg_send![doc, documentAttributes] };
    let title: Option<Retained<NSString>> =
        unsafe { msg_send![&*attrs?, objectForKey: &*NSString::from_str("Title")] };
    title.map(|t| t.to_string()).filter(|t| !t.trim().is_empty())
}

pub fn write_to(doc: &AnyObject, url: &NSURL) -> bool {
    // SAFETY: PDFDocument `writeToURL:` (annotations included).
    unsafe { msg_send![doc, writeToURL: url] }
}

/// `PDFView initWithFrame:` set up to fit the width and scroll through pages.
pub fn new_view(frame: NSRect) -> Option<Obj> {
    let a: Allocated<AnyObject> = unsafe { msg_send![class(c"PDFView")?, alloc] };
    // SAFETY: PDFView's initialiser and plain property setters.
    let v: Obj = unsafe { msg_send![a, initWithFrame: frame] };
    unsafe {
        let () = msg_send![&*v, setAutoScales: true];
        let () = msg_send![&*v, setDisplaysPageBreaks: true];
        let () = msg_send![&*v, setDisplayMode: 1isize]; // single page continuous
    }
    Some(v)
}

pub fn set_document(view: &AnyObject, doc: Option<&AnyObject>) {
    // SAFETY: PDFView `setDocument:`; nil drops the document.
    unsafe {
        let () = msg_send![view, setDocument: doc];
    }
}

pub fn document(view: &AnyObject) -> Option<Obj> {
    // SAFETY: PDFView `document`.
    unsafe { msg_send![view, document] }
}

pub fn current_index(view: &AnyObject) -> usize {
    let Some(doc) = document(view) else { return 0 };
    // SAFETY: PDFView `currentPage`, PDFDocument `indexForPage:`.
    unsafe {
        let page: Option<Obj> = msg_send![view, currentPage];
        page.map_or(0, |p| msg_send![&*doc, indexForPage: &*p])
    }
}

pub fn go_to(view: &AnyObject, index: usize) {
    let Some(doc) = document(view) else { return };
    // SAFETY: PDFDocument `pageAtIndex:`, PDFView `goToPage:`.
    unsafe {
        let page: Option<Obj> = msg_send![&*doc, pageAtIndex: index];
        if let Some(p) = page {
            let () = msg_send![view, goToPage: &*p];
        }
    }
}

pub fn scale(view: &AnyObject) -> f64 {
    // SAFETY: PDFView `scaleFactor`.
    unsafe { msg_send![view, scaleFactor] }
}

pub fn auto_scales(view: &AnyObject) -> bool {
    // SAFETY: PDFView `autoScales`.
    unsafe { msg_send![view, autoScales] }
}

pub fn set_scale(view: &AnyObject, scale: f64) {
    // SAFETY: PDFView setters; a set scale turns fit-width off.
    unsafe {
        let () = msg_send![view, setAutoScales: false];
        let () = msg_send![view, setScaleFactor: scale.clamp(0.1, 8.0)];
    }
}

pub fn fit_width(view: &AnyObject) {
    // SAFETY: PDFView `setAutoScales:`.
    unsafe {
        let () = msg_send![view, setAutoScales: true];
    }
}

pub fn two_page(view: &AnyObject) -> bool {
    // SAFETY: PDFView `displayMode` (3 is two pages, continuous).
    let m: isize = unsafe { msg_send![view, displayMode] };
    m == 3
}

pub fn set_two_page(view: &AnyObject, on: bool) {
    // SAFETY: PDFView `setDisplayMode:`.
    unsafe {
        let () = msg_send![view, setDisplayMode: if on { 3isize } else { 1isize }];
    }
}

/// `PDFDocument findString:withOptions:` (case-insensitive): every match, in order.
pub fn find(doc: &AnyObject, query: &str) -> Vec<Obj> {
    // SAFETY: PDFDocument `findString:withOptions:` answers an NSArray of PDFSelection.
    let found: Option<Retained<NSArray<AnyObject>>> = unsafe {
        msg_send![doc, findString: &*NSString::from_str(query), withOptions: 1usize]
    };
    found.map(|a| a.iter().collect()).unwrap_or_default()
}

/// Shows `all` highlighted and goes to `current`.
pub fn show_matches(view: &AnyObject, all: &[Obj], current: Option<&AnyObject>) {
    let list = NSArray::from_retained_slice(all);
    // SAFETY: PDFView `setHighlightedSelections:`, `setCurrentSelection:`, `goToSelection:`.
    unsafe {
        let () = msg_send![view, setHighlightedSelections: if all.is_empty() { None } else { Some(&*list) }];
        let () = msg_send![view, setCurrentSelection: current];
        if let Some(c) = current {
            let () = msg_send![view, goToSelection: c];
        }
    }
}

pub fn current_selection(view: &AnyObject) -> Option<Obj> {
    // SAFETY: PDFView `currentSelection`.
    unsafe { msg_send![view, currentSelection] }
}

/// Adds a yellow highlight over each line of the current selection; how many were added.
pub fn highlight_selection(view: &AnyObject) -> usize {
    let Some(sel) = current_selection(view) else { return 0 };
    // SAFETY: PDFSelection `selectionsByLine`, `pages`, `boundsForPage:`; PDFAnnotation
    // `initWithBounds:forType:withProperties:`, `setColor:`, `setValue:forAnnotationKey:`;
    // PDFPage `addAnnotation:`.
    unsafe {
        let lines: Option<Retained<NSArray<AnyObject>>> = msg_send![&*sel, selectionsByLine];
        let Some(lines) = lines else { return 0 };
        let mut added = 0;
        for line in lines.iter() {
            let pages: Option<Retained<NSArray<AnyObject>>> = msg_send![&*line, pages];
            let Some(page) = pages.and_then(|p| p.firstObject()) else { continue };
            let bounds: NSRect = msg_send![&*line, boundsForPage: &*page];
            if bounds.size.width < 1.0 || bounds.size.height < 1.0 {
                continue;
            }
            let Some(note) = annotation(bounds, PDFAnnotationSubtypeHighlight) else { continue };
            let yellow = objc2_app_kit::NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.9, 0.2, 0.5);
            let () = msg_send![&*note, setColor: &*yellow];
            // The four corners of the quad, relative to the annotation's own bounds.
            let (w, h) = (bounds.size.width, bounds.size.height);
            let points: Vec<Retained<NSValue>> = [(0.0, h), (w, h), (0.0, 0.0), (w, 0.0)]
                .iter()
                .map(|&(x, y)| NSValue::valueWithPoint(NSPoint::new(x, y)))
                .collect();
            let quad = NSArray::from_retained_slice(&points);
            let _: bool = msg_send![&*note, setValue: &*quad, forAnnotationKey: &*NSString::from_str("/QuadPoints")];
            let () = msg_send![&*page, addAnnotation: &*note];
            added += 1;
        }
        added
    }
}

/// Adds a note with `text` at the top left of the current selection (or of the page on screen).
pub fn add_note(view: &AnyObject, text: &str) -> bool {
    // SAFETY: as in `highlight_selection`, plus PDFAnnotation `setContents:` and PDFView
    // `currentPage`, `boundsForPage:` of the page.
    unsafe {
        let (page, at): (Option<Obj>, NSPoint) = match current_selection(view) {
            Some(sel) => {
                let pages: Option<Retained<NSArray<AnyObject>>> = msg_send![&*sel, pages];
                let page = pages.and_then(|p| p.firstObject());
                let b: NSRect = match &page {
                    Some(p) => msg_send![&*sel, boundsForPage: &**p],
                    None => NSRect::ZERO,
                };
                (page, NSPoint::new(b.origin.x, b.origin.y + b.size.height))
            }
            None => {
                let page: Option<Obj> = msg_send![view, currentPage];
                let b: NSRect = match &page {
                    Some(p) => msg_send![&**p, boundsForType: 0isize],
                    None => NSRect::ZERO,
                };
                (page, NSPoint::new(b.origin.x + 36.0, b.origin.y + b.size.height - 60.0))
            }
        };
        let Some(page) = page else { return false };
        let bounds = NSRect::new(at, NSSize::new(24.0, 24.0));
        let Some(note) = annotation(bounds, PDFAnnotationSubtypeText) else { return false };
        let () = msg_send![&*note, setContents: &*NSString::from_str(text)];
        let () = msg_send![&*page, addAnnotation: &*note];
        true
    }
}

fn annotation(bounds: NSRect, subtype: &NSString) -> Option<Obj> {
    let a: Allocated<AnyObject> = unsafe { msg_send![class(c"PDFAnnotation")?, alloc] };
    // SAFETY: PDFAnnotation's initialiser with a bounds rectangle, a subtype and no properties.
    unsafe {
        msg_send![a, initWithBounds: bounds, forType: subtype, withProperties: Option::<&AnyObject>::None]
    }
}

/// `PDFView printWithInfo:autoRotate:pageScaling:` with the shared print settings.
pub fn print(view: &AnyObject) {
    let info = objc2_app_kit::NSPrintInfo::sharedPrintInfo();
    // SAFETY: PDFView `printWithInfo:autoRotate:pageScaling:` (2 shrinks a page that is too big).
    unsafe {
        let () = msg_send![view, printWithInfo: &*info, autoRotate: true, pageScaling: 2isize];
    }
}

/// `PDFThumbnailView` showing `view`'s document, one column.
pub fn new_thumbnails(frame: NSRect, view: &AnyObject) -> Option<Obj> {
    let a: Allocated<AnyObject> = unsafe { msg_send![class(c"PDFThumbnailView")?, alloc] };
    // SAFETY: PDFThumbnailView initialiser and setters.
    unsafe {
        let t: Obj = msg_send![a, initWithFrame: frame];
        let () = msg_send![&*t, setPDFView: view];
        let () = msg_send![&*t, setThumbnailSize: NSSize::new(96.0, 128.0)];
        let () = msg_send![&*t, setMaximumNumberOfColumns: 1usize];
        Some(t)
    }
}
