//! Exporting a document (an `NSAttributedString`) to Word, PDF, Markdown and plain text. Pure
//! functions: nothing here knows about the editor. `export_doc` adds the Save panel sheet.

use std::path::Path;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;

use crate::context::AppContext;

/// A paragraph attribute the editor may set on headings (an NSNumber, 1 to 6). Without it the
/// exporter falls back to the font size.
pub const HEADING_ATTR: &str = "OnyxHeading";
/// A paragraph attribute for a ticked checklist item (an NSNumber, 1).
pub const CHECKED_ATTR: &str = "OnyxChecked";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Docx,
    Pdf,
    Markdown,
    Text,
    Rtf,
    Html,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Docx => "docx",
            Format::Pdf => "pdf",
            Format::Markdown => "md",
            Format::Text => "txt",
            Format::Rtf => "rtf",
            Format::Html => "html",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    A4,
    Letter,
}

impl Page {
    /// Letter where the system uses imperial units (US, Canada, Liberia, Myanmar), A4 elsewhere.
    pub fn for_locale() -> Page {
        if NSLocale::currentLocale().usesMetricSystem() {
            Page::A4
        } else {
            Page::Letter
        }
    }

    /// Width and height in points.
    pub fn size(self) -> (f64, f64) {
        match self {
            Page::A4 => (595.0, 842.0),
            Page::Letter => (612.0, 792.0),
        }
    }
}

#[allow(dead_code, reason = "public API for the doc tools and the self-test")]
pub(crate) fn full(attr: &NSAttributedString) -> NSRange {
    NSRange::new(0, attr.length())
}

pub(crate) fn key(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

/// A Word file written by Onyx itself: AppKit's own writer drops links, tables and lists, so the
/// document's paragraphs are written as WordprocessingML here (headings, bold, italic, strike,
/// underline, code, sizes, links, bullet/numbered/check lists and tables).
pub fn to_docx(attr: &NSAttributedString) -> Result<Vec<u8>, String> {
    docx::write(&read_paragraphs(attr), Page::for_locale())
}

pub fn to_text(attr: &NSAttributedString) -> String {
    attr.string().to_string().replace('\u{FFFC}', "")
}

// MARK: - PDF

/// The page setup a doc prints with: header and footer text, page numbers, paper (points) and margin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decor {
    pub header: String,
    pub footer: String,
    pub numbers: bool,
    pub paper_pt: Option<(f64, f64)>,
    pub margin_pt: Option<f64>,
}

thread_local! {
    /// The setup of the doc being exported or printed (set by `Editor::export_copy`).
    static DECOR: std::cell::RefCell<Decor> = std::cell::RefCell::default();
}

pub fn set_decor(d: Decor) {
    DECOR.with(|x| *x.borrow_mut() = d);
}

fn decor() -> Decor {
    DECOR.with(|x| x.borrow().clone())
}

define_class!(
    /// The off-screen text view a doc is printed from: it draws the header, footer and page number
    /// of each page in the page border.
    // SAFETY: NSTextView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocPrintView"]
    #[ivars = Decor]
    pub struct PrintView;

    impl PrintView {
        #[unsafe(method(drawPageBorderWithSize:))]
        fn draw_border(&self, size: NSSize) {
            let d = self.ivars();
            let margin = d.margin_pt.unwrap_or(72.0);
            let page = NSPrintOperation::currentOperation(self.mtm()).map_or(1, |o| o.currentPage());
            let font = NSFont::systemFontOfSize(9.0);
            let grey = NSColor::colorWithSRGBRed_green_blue_alpha(0.37, 0.39, 0.41, 1.0);
            let attrs: Retained<NSDictionary<NSString, AnyObject>> = {
                let f: Retained<AnyObject> = Retained::into_super(font).into();
                let c: Retained<AnyObject> = Retained::into_super(grey).into();
                NSDictionary::from_retained_objects(&[&*NSString::from_str("NSFont"), &*NSString::from_str("NSColor")], &[f, c])
            };
            let draw = |text: &str, right: bool, y: f64| {
                if text.is_empty() {
                    return;
                }
                let s = NSString::from_str(text);
                // SAFETY: plain string measuring and drawing in the page border's context.
                unsafe {
                    let w: NSSize = msg_send![&*s, sizeWithAttributes: &*attrs];
                    let x = if right { size.width - margin - w.width } else { margin };
                    let _: () = msg_send![&*s, drawAtPoint: NSPoint::new(x, y), withAttributes: &*attrs];
                }
            };
            draw(&d.header, false, size.height - margin / 2.0 - 4.0);
            draw(&d.footer, false, margin / 2.0 - 4.0);
            if d.numbers {
                draw(&page.to_string(), true, margin / 2.0 - 4.0);
            }
        }
    }
);

/// Runs the print panel (with its preview) for `attr`, with the header, footer and page numbers.
pub fn print_doc(attr: &NSAttributedString, window: Option<&NSWindow>) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let d = decor();
    let (view, info) = print_setup(mtm, attr, Page::for_locale(), &d);
    info.setJobDisposition(unsafe { NSPrintSpoolJob });
    let op = NSPrintOperation::printOperationWithView_printInfo(&view, &info);
    op.setShowsPrintPanel(true);
    match window {
        // SAFETY: the operation runs as a sheet and finishes on its own.
        Some(w) => unsafe { op.runOperationModalForWindow_delegate_didRunSelector_contextInfo(w, None, None, std::ptr::null_mut()) },
        None => {
            crate::features::window::assert_modal_ok("the print panel");
            op.runOperation();
        }
    }
}

/// The off-screen view of `attr`, laid out for the page, and the print info for it.
fn print_setup(mtm: MainThreadMarker, attr: &NSAttributedString, page: Page, d: &Decor) -> (Retained<PrintView>, Retained<NSPrintInfo>) {
    let (w, h) = d.paper_pt.unwrap_or_else(|| page.size());
    let margin = d.margin_pt.unwrap_or(72.0);
    let text_w = w - 2.0 * margin;
    let storage = NSTextStorage::new();
    storage.setAttributedString(attr);
    let layout = NSLayoutManager::new();
    storage.addLayoutManager(&layout);
    let container = NSTextContainer::initWithSize(NSTextContainer::alloc(), NSSize::new(text_w, 1.0e7));
    container.setWidthTracksTextView(true);
    layout.addTextContainer(&container);
    let this = PrintView::alloc(mtm).set_ivars(d.clone());
    // SAFETY: NSTextView's designated initialiser.
    let view: Retained<PrintView> = unsafe {
        msg_send![super(this), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(text_w, 100.0)), textContainer: &*container]
    };
    view.setVerticallyResizable(true);
    view.setHorizontallyResizable(false);
    view.setMinSize(NSSize::new(text_w, 0.0));
    view.setMaxSize(NSSize::new(text_w, 1.0e7));
    layout.ensureLayoutForTextContainer(&container);
    let used = layout.usedRectForTextContainer(&container);
    view.setFrameSize(NSSize::new(text_w, used.size.height.max(20.0) + 4.0));
    let info = NSPrintInfo::new();
    info.setPaperSize(NSSize::new(w, h));
    info.setTopMargin(margin);
    info.setBottomMargin(margin);
    info.setLeftMargin(margin);
    info.setRightMargin(margin);
    info.setHorizontalPagination(NSPrintingPaginationMode::Fit);
    info.setHorizontallyCentered(false);
    info.setVerticallyCentered(false);
    (view, info)
}

/// A paginated PDF: the text is laid out in an off-screen text view as wide as the page minus the
/// 1 inch margins and printed to a file by `NSPrintOperation` (no panel, no window).
pub fn to_pdf(attr: &NSAttributedString, page: Page) -> Result<Vec<u8>, String> {
    let mtm = MainThreadMarker::new().ok_or("PDF export runs on the main thread")?;
    let d = decor();
    let tmp = std::env::temp_dir().join(format!("onyx-export-{}.pdf", uuid::Uuid::new_v4()));
    let (view, info) = print_setup(mtm, attr, page, &d);
    // SAFETY: the print operation runs on the main thread with no panel; its job is a save to `tmp`.
    let ok = unsafe {
        info.setJobDisposition(NSPrintSaveJob);
        let url = NSURL::fileURLWithPath(&NSString::from_str(&tmp.to_string_lossy()));
        let dict = info.dictionary();
        let url_obj: &AnyObject = &url;
        dict.setObject_forKey(url_obj, ProtocolObject::from_ref(NSPrintJobSavingURL));
        let op = NSPrintOperation::printOperationWithView_printInfo(&view, &info);
        op.setShowsPrintPanel(false);
        op.setShowsProgressPanel(false);
        op.setCanSpawnSeparateThread(false);
        crate::features::window::assert_modal_ok("the PDF export");
        op.runOperation()
    };
    let bytes = std::fs::read(&tmp);
    let _ = std::fs::remove_file(&tmp);
    match (ok, bytes) {
        (true, Ok(b)) if b.starts_with(b"%PDF") => Ok(b),
        (true, Ok(_)) => Err("the print system wrote something that is not a PDF".into()),
        (true, Err(e)) => Err(format!("the PDF was not written: {e}")),
        (false, _) => Err("the print system could not make the PDF".into()),
    }
}

/// The number of pages in PDF bytes (counts `/Type /Page` objects).
pub fn pdf_pages(pdf: &[u8]) -> usize {
    let pat = b"/Type /Page";
    pdf.windows(pat.len())
        .enumerate()
        .filter(|(i, w)| *w == pat && pdf.get(i + pat.len()) != Some(&b's'))
        .count()
}

// MARK: - Markdown

#[derive(Clone, PartialEq, Default)]
struct Fmt {
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    underline: bool,
    /// Point size, rounded to half points.
    size: f64,
    link: Option<String>,
}

fn attr_of(d: &NSDictionary<NSString, AnyObject>, name: &NSString) -> Option<Retained<AnyObject>> {
    d.objectForKey(name)
}

fn num(o: &AnyObject) -> f64 {
    // SAFETY: every value we read this way is an NSNumber (a font size, a style flag, a level).
    unsafe { msg_send![o, doubleValue] }
}

fn font_info(d: &NSDictionary<NSString, AnyObject>) -> (f64, bool, bool, bool) {
    // SAFETY: NSFontAttributeName values are NSFonts.
    let font = unsafe { attr_of(d, NSFontAttributeName) };
    let Some(f) = font else {
        return (0.0, false, false, false);
    };
    let font: &NSFont = unsafe { &*(Retained::as_ptr(&f) as *const NSFont) };
    let t = font.fontDescriptor().symbolicTraits();
    (
        font.pointSize(),
        t.contains(NSFontDescriptorSymbolicTraits::TraitBold),
        t.contains(NSFontDescriptorSymbolicTraits::TraitItalic),
        t.contains(NSFontDescriptorSymbolicTraits::TraitMonoSpace),
    )
}

fn link_of(d: &NSDictionary<NSString, AnyObject>) -> Option<String> {
    // SAFETY: link values are an NSURL or an NSString; `description` works on both.
    let l = unsafe { attr_of(d, NSLinkAttributeName)? };
    let s: Retained<NSString> = unsafe { msg_send![&*l, description] };
    Some(s.to_string())
}

fn style_of(d: &NSDictionary<NSString, AnyObject>) -> Option<Retained<NSParagraphStyle>> {
    // SAFETY: NSParagraphStyleAttributeName values are NSParagraphStyles.
    let p = unsafe { attr_of(d, NSParagraphStyleAttributeName)? };
    // SAFETY: as above; the retained object is re-typed, not copied.
    Some(unsafe { Retained::cast_unchecked(p) })
}

struct Run {
    text: String,
    fmt: Fmt,
}

struct Para {
    runs: Vec<Run>,
    size: f64,
    heading: u8,
    list_depth: usize,
    list_kind: ListKind,
    checked: bool,
    cell: Option<(usize, usize, usize)>, // table id, row, column
}

#[derive(Clone, Copy, PartialEq)]
enum ListKind {
    None,
    Bullet,
    Number,
    Check,
}

fn list_kind(format: &str) -> ListKind {
    if format.contains("check") {
        ListKind::Check
    } else if ["decimal", "alpha", "roman", "octal", "hex"]
        .iter()
        .any(|k| format.contains(k))
    {
        ListKind::Number
    } else {
        ListKind::Bullet
    }
}

fn read_paragraphs(attr: &NSAttributedString) -> Vec<Para> {
    let ns = attr.string();
    let len = attr.length();
    let mut out = Vec::new();
    let mut loc = 0;
    let mut tables: Vec<*const AnyObject> = Vec::new();
    while loc < len {
        let pr = ns.paragraphRangeForRange(NSRange::new(loc, 0));
        if pr.length == 0 {
            break;
        }
        let end = pr.location + pr.length;
        let mut p = Para {
            runs: vec![],
            size: 0.0,
            heading: 0,
            list_depth: 0,
            list_kind: ListKind::None,
            checked: false,
            cell: None,
        };
        let mut idx = pr.location;
        let mut first = true;
        while idx < end {
            let mut range = NSRange::new(0, 0);
            // SAFETY: `idx` is inside the string; `range` is a valid out pointer.
            let d = unsafe { attr.attributesAtIndex_effectiveRange(idx, &mut range) };
            let run_end = (range.location + range.length).min(end);
            let mut text = ns
                .substringWithRange(NSRange::new(idx, run_end - idx))
                .to_string();
            if first {
                first = false;
                let (size, ..) = font_info(&d);
                p.size = (size / super::format::PX * 2.0).round() / 2.0;
                // SAFETY: the heading and checked attributes are NSNumbers when present.
                {
                    p.heading = attr_of(&d, &key(HEADING_ATTR)).map_or(0, |n| num(&n) as u8);
                    p.checked = attr_of(&d, &key(CHECKED_ATTR)).is_some_and(|n| num(&n) > 0.0);
                }
                if let Some(style) = style_of(&d) {
                    // SAFETY: plain property reads on a paragraph style.
                    let lists = style.textLists();
                    p.list_depth = lists.len();
                    if let Some(l) = lists.lastObject() {
                        p.list_kind = list_kind(&l.markerFormat().to_string());
                    }
                    let blocks = style.textBlocks();
                    if let Some(b) = blocks.firstObject()
                        && b.isKindOfClass(NSTextTableBlock::class())
                    {
                        // SAFETY: just checked the class.
                        let tb: &NSTextTableBlock =
                            unsafe { &*(Retained::as_ptr(&b) as *const NSTextTableBlock) };
                        let t = tb.table();
                        let ptr = Retained::as_ptr(&t) as *const AnyObject;
                        let id = tables.iter().position(|x| *x == ptr).unwrap_or_else(|| {
                            tables.push(ptr);
                            tables.len() - 1
                        });
                        p.cell =
                            Some((id, tb.startingRow() as usize, tb.startingColumn() as usize));
                    }
                }
                // The list marker the text system writes in front of the text ("\t1.\t").
                if p.list_depth > 0
                    && text.starts_with('\t')
                    && let Some(i) = text[1..].find('\t')
                {
                    text = text[i + 2..].to_owned();
                }
            }
            let (fsize, bold, italic, code) = font_info(&d);
            // SAFETY: the underline style is an NSNumber.
            let underline = unsafe { attr_of(&d, NSUnderlineStyleAttributeName) }
                .is_some_and(|n| num(&n) > 0.0);
            // SAFETY: the strikethrough style is an NSNumber.
            let strike = unsafe { attr_of(&d, NSStrikethroughStyleAttributeName) }
                .is_some_and(|n| num(&n) > 0.0);
            let text = text.trim_end_matches(['\n', '\r', '\u{2029}']).to_owned();
            idx = run_end;
            if text.is_empty() {
                continue;
            }
            let fmt = Fmt {
                bold,
                italic,
                code,
                strike,
                underline,
                size: (fsize / super::format::PX * 2.0).round() / 2.0,
                link: link_of(&d),
            };
            match p.runs.last_mut() {
                Some(last) if last.fmt == fmt => last.text.push_str(&text),
                _ => p.runs.push(Run { text, fmt }),
            }
        }
        out.push(p);
        loc = end;
    }
    out
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '|' | '~') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

fn inline(runs: &[Run], plain_bold: bool) -> String {
    let mut out = String::new();
    for r in runs {
        let lead = r.text.len() - r.text.trim_start().len();
        let core = r.text.trim();
        if core.is_empty() {
            out.push_str(&r.text.replace('\u{FFFC}', ""));
            continue;
        }
        let mut s = if r.fmt.code {
            format!("`{}`", core)
        } else {
            escape(core)
        };
        s = s.replace('\u{FFFC}', "![](image)");
        if !r.fmt.code {
            if r.fmt.bold && !plain_bold {
                s = format!("**{s}**");
            }
            if r.fmt.italic {
                s = format!("*{s}*");
            }
            if r.fmt.strike {
                s = format!("~~{s}~~");
            }
        }
        if let Some(l) = &r.fmt.link {
            s = format!("[{s}]({l})");
        }
        out.push_str(&r.text[..lead]);
        out.push_str(&s);
        out.push_str(&r.text[lead + core.len()..]);
    }
    out
}

/// The body size is the one most characters use; headings are noticeably bigger.
fn body_size(paras: &[Para]) -> f64 {
    let mut sizes: Vec<(u32, usize)> = vec![];
    for p in paras.iter().filter(|p| p.cell.is_none()) {
        let n: usize = p.runs.iter().map(|r| r.text.chars().count()).sum();
        let k = (p.size * 10.0) as u32;
        match sizes.iter_mut().find(|s| s.0 == k) {
            Some(s) => s.1 += n,
            None => sizes.push((k, n)),
        }
    }
    sizes
        .iter()
        .max_by_key(|s| s.1)
        .map_or(0.0, |s| f64::from(s.0) / 10.0)
}

fn heading_level(p: &Para, base: f64) -> u8 {
    if p.heading > 0 {
        p.heading.min(6)
    } else if base > 0.0 && (p.size - base).abs() >= 0.5 && super::format::heading_level(p.size * super::format::PX) > 0 {
        // Exactly one of Google's heading sizes (20, 16, 14, 12 pt).
        super::format::heading_level(p.size * super::format::PX)
    } else if base > 0.0 && p.size >= base * 1.6 {
        1
    } else if base > 0.0 && p.size >= base * 1.3 {
        2
    } else if base > 0.0
        && p.size >= base * 1.12
        && p.runs.iter().all(|r| r.fmt.bold)
        && !p.runs.is_empty()
    {
        3
    } else {
        0
    }
}

pub fn to_markdown(attr: &NSAttributedString) -> String {
    let paras = read_paragraphs(attr);
    let base = body_size(&paras);
    let mut out = String::new();
    let mut counters: Vec<usize> = vec![];
    let mut kinds: Vec<ListKind> = vec![];
    let mut table: Option<(usize, Vec<Vec<String>>)> = None;
    let flush = |out: &mut String, t: &mut Option<(usize, Vec<Vec<String>>)>| {
        if let Some((_, rows)) = t.take() {
            let cols = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
            if !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            for (i, r) in rows.iter().enumerate() {
                let cells: Vec<String> = (0..cols)
                    .map(|c| r.get(c).cloned().unwrap_or_default())
                    .collect();
                out.push_str(&format!("| {} |\n", cells.join(" | ")));
                if i == 0 {
                    out.push_str(&format!("|{}\n", " --- |".repeat(cols)));
                }
            }
            out.push('\n');
        }
    };
    for p in &paras {
        if let Some((tid, row, col)) = p.cell {
            if table.as_ref().is_some_and(|t| t.0 != tid) {
                flush(&mut out, &mut table);
            }
            let t = table.get_or_insert((tid, vec![]));
            while t.1.len() <= row {
                t.1.push(vec![]);
            }
            while t.1[row].len() <= col {
                t.1[row].push(String::new());
            }
            let cell = &mut t.1[row][col];
            if !cell.is_empty() {
                cell.push(' ');
            }
            cell.push_str(&inline(&p.runs, row == 0).replace('\n', " "));
            continue;
        }
        flush(&mut out, &mut table);
        let body = inline(&p.runs, p.heading > 0);
        if p.list_depth > 0 {
            counters.truncate(p.list_depth);
            kinds.truncate(p.list_depth);
            while counters.len() < p.list_depth {
                counters.push(0);
                kinds.push(p.list_kind);
            }
            // A different kind of list at the same level starts again from 1.
            if kinds[p.list_depth - 1] != p.list_kind {
                kinds[p.list_depth - 1] = p.list_kind;
                counters[p.list_depth - 1] = 0;
            }
            counters[p.list_depth - 1] += 1;
            let marker = match p.list_kind {
                ListKind::Number => format!("{}.", counters[p.list_depth - 1]),
                ListKind::Check => format!("- [{}]", if p.checked { "x" } else { " " }),
                _ => "-".into(),
            };
            out.push_str(&format!(
                "{}{marker} {body}\n",
                "  ".repeat(p.list_depth - 1)
            ));
            continue;
        }
        if !counters.is_empty() {
            counters.clear();
            out.push('\n');
        }
        let level = heading_level(p, base);
        if body.trim().is_empty() {
            out.push('\n');
        } else if level > 0 {
            out.push_str(&format!(
                "{} {}\n\n",
                "#".repeat(level as usize),
                inline(&p.runs, true)
            ));
        } else {
            out.push_str(&format!("{body}\n\n"));
        }
    }
    flush(&mut out, &mut table);
    let mut s = out.trim_end().to_owned();
    while s.contains("\n\n\n") {
        s = s.replace("\n\n\n", "\n\n");
    }
    s.push('\n');
    s
}

// MARK: - Save panel

pub fn data_for(attr: &NSAttributedString, format: Format) -> Result<Vec<u8>, String> {
    match format {
        Format::Docx => to_docx(attr),
        Format::Pdf => to_pdf(attr, Page::for_locale()),
        Format::Markdown => Ok(to_markdown(attr).into_bytes()),
        Format::Text => Ok(to_text(attr).into_bytes()),
        Format::Rtf => styled_data(attr, "NSRTF"),
        Format::Html => styled_data(attr, "NSHTML"),
    }
}

/// The text as Apple's Rich Text ("NSRTF") or web page ("NSHTML") data.
fn styled_data(attr: &NSAttributedString, kind: &str) -> Result<Vec<u8>, String> {
    let key = NSString::from_str("DocumentType");
    let val = NSString::from_str(kind);
    let dict: Retained<NSDictionary<NSString, NSString>> = NSDictionary::from_slices(&[&*key], &[&*val]);
    // SAFETY: NSAttributedString's dataFromRange:documentAttributes:error:.
    let data: Result<Retained<objc2_foundation::NSData>, Retained<objc2_foundation::NSError>> =
        unsafe { objc2::msg_send![attr, dataFromRange: full(attr), documentAttributes: &*dict, error: _] };
    data.map(|d| d.to_vec()).map_err(|e| e.localizedDescription().to_string())
}

/// Writes through a temporary file next to the target, then renames, so a failed export never
/// leaves half a file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!(
        "{}.onyx-tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// "Export as ...": a Save sheet on the window; the file is written when the user confirms.
pub fn export_doc(cx: &AppContext, attr: &NSAttributedString, title: &str, format: Format) {
    let panel = NSSavePanel::savePanel(cx.mtm);
    let name: String = title
        .chars()
        .map(|c| if matches!(c, '/' | ':') { '-' } else { c })
        .collect();
    let name = if name.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        name
    };
    panel.setNameFieldStringValue(&NSString::from_str(&format!(
        "{name}.{}",
        format.extension()
    )));
    panel.setCanCreateDirectories(true);
    let Ok(bytes) = data_for(attr, format) else {
        crate::features::window::sheet::notice(cx.mtm, "Onyx could not make that file.", None);
        return;
    };
    let mtm = cx.mtm;
    let panel2 = panel.clone();
    let handler = block2::RcBlock::new(move |response: NSModalResponse| {
        if response != NSModalResponseOK {
            return;
        }
        let Some(path) = panel2.URL().and_then(|u| u.path()).map(|p| p.to_string()) else {
            return;
        };
        if let Err(e) = write_atomic(Path::new(&path), &bytes) {
            crate::features::window::sheet::notice(
                mtm,
                &format!("Onyx could not save the file: {e}"),
                None,
            );
        }
    });
    panel.beginSheetModalForWindow_completionHandler(&cx.window, &handler);
}

mod docx {
    use super::*;
    use std::io::Write;

    fn esc(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    struct Ctx {
        links: Vec<String>,
        body_half_points: f64,
        nums: Vec<u8>, // per w:num (from 3): 0 = bullet 1 = numbered
    }

    fn run(r: &Run, c: &mut Ctx, heading: bool) -> String {
        let f = &r.fmt;
        let mut pr = String::new();
        if let Some(l) = &f.link {
            if !c.links.contains(l) {
                c.links.push(l.clone());
            }
            pr.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
        }
        if f.code {
            pr.push_str("<w:rFonts w:ascii=\"Menlo\" w:hAnsi=\"Menlo\" w:cs=\"Menlo\"/>");
        }
        if f.bold {
            pr.push_str("<w:b/>");
        }
        if f.italic {
            pr.push_str("<w:i/>");
        }
        if f.strike {
            pr.push_str("<w:strike/>");
        }
        if !heading && f.size > 0.0 && (f.size * 2.0 - c.body_half_points).abs() >= 1.0 {
            pr.push_str(&format!(
                "<w:sz w:val=\"{0}\"/><w:szCs w:val=\"{0}\"/>",
                (f.size * 2.0).round() as u32
            ));
        }
        if f.underline {
            pr.push_str("<w:u w:val=\"single\"/>");
        }
        let mut body = String::new();
        let text = r.text.replace('\u{FFFC}', "[image]");
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                body.push_str("<w:br/>");
            }
            for (j, part) in line.split('\t').enumerate() {
                if j > 0 {
                    body.push_str("<w:tab/>");
                }
                if !part.is_empty() {
                    body.push_str(&format!("<w:t xml:space=\"preserve\">{}</w:t>", esc(part)));
                }
            }
        }
        let r_xml = format!(
            "<w:r>{}{body}</w:r>",
            if pr.is_empty() {
                String::new()
            } else {
                format!("<w:rPr>{pr}</w:rPr>")
            }
        );
        match &f.link {
            Some(l) => format!(
                "<w:hyperlink r:id=\"rIdL{}\">{r_xml}</w:hyperlink>",
                c.links.iter().position(|x| x == l).unwrap_or(0)
            ),
            None => r_xml,
        }
    }

    fn para(p: &Para, c: &mut Ctx, level: u8, num: Option<usize>) -> String {
        let mut ppr = String::new();
        if level > 0 {
            ppr.push_str(&format!("<w:pStyle w:val=\"Heading{}\"/>", level.min(6)));
        }
        if let Some(n) = num {
            ppr.push_str(&format!(
                "<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{n}\"/></w:numPr>",
                p.list_depth.saturating_sub(1).min(8)
            ));
        } else if p.list_kind == ListKind::Check {
            ppr.push_str(&format!(
                "<w:ind w:left=\"{}\" w:hanging=\"360\"/>",
                720 * p.list_depth.max(1)
            ));
        }
        let mut x = format!(
            "<w:p>{}",
            if ppr.is_empty() {
                String::new()
            } else {
                format!("<w:pPr>{ppr}</w:pPr>")
            }
        );
        if p.list_kind == ListKind::Check {
            x.push_str(if p.checked {
                "<w:r><w:t xml:space=\"preserve\">\u{2611} </w:t></w:r>"
            } else {
                "<w:r><w:t xml:space=\"preserve\">\u{2610} </w:t></w:r>"
            });
        }
        for r in &p.runs {
            x.push_str(&run(r, c, level > 0));
        }
        x.push_str("</w:p>");
        x
    }

    fn table(rows: &[Vec<Vec<&Para>>], c: &mut Ctx) -> String {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let w = 9000 / cols;
        let b = |n: &str| {
            format!("<w:{n} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"999999\"/>")
        };
        let mut x = format!(
            "<w:tbl><w:tblPr><w:tblW w:w=\"0\" w:type=\"auto\"/><w:tblBorders>{}{}{}{}{}{}</w:tblBorders><w:tblCellMar><w:left w:w=\"100\" w:type=\"dxa\"/><w:right w:w=\"100\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr><w:tblGrid>{}</w:tblGrid>",
            b("top"),
            b("left"),
            b("bottom"),
            b("right"),
            b("insideH"),
            b("insideV"),
            format!("<w:gridCol w:w=\"{w}\"/>").repeat(cols)
        );
        for row in rows {
            x.push_str("<w:tr>");
            for ci in 0..cols {
                x.push_str(&format!(
                    "<w:tc><w:tcPr><w:tcW w:w=\"{w}\" w:type=\"dxa\"/></w:tcPr>"
                ));
                match row.get(ci).filter(|v| !v.is_empty()) {
                    Some(ps) => ps.iter().for_each(|p| x.push_str(&para(p, c, 0, None))),
                    None => x.push_str("<w:p/>"),
                }
                x.push_str("</w:tc>");
            }
            x.push_str("</w:tr>");
        }
        x.push_str("</w:tbl>");
        x
    }

    pub fn write(paras: &[Para], page: Page) -> Result<Vec<u8>, String> {
        let base = body_size(paras);
        let mut c = Ctx {
            links: vec![],
            body_half_points: if base > 0.0 { base * 2.0 } else { 22.0 },
            nums: vec![],
        };
        let mut body = String::new();
        let mut i = 0;
        let mut open_list: Option<(ListKind, usize)> = None; // (kind, w:num)
        while i < paras.len() {
            let p = &paras[i];
            if p.cell.is_some() {
                // Gather the whole table (consecutive paragraphs of one table).
                let tid = p.cell.map(|c| c.0);
                let mut rows: Vec<Vec<Vec<&Para>>> = vec![];
                while i < paras.len() && paras[i].cell.map(|c| c.0) == tid && tid.is_some() {
                    let (_, r, col) = paras[i].cell.unwrap_or_default();
                    while rows.len() <= r {
                        rows.push(vec![]);
                    }
                    while rows[r].len() <= col {
                        rows[r].push(vec![]);
                    }
                    rows[r][col].push(&paras[i]);
                    i += 1;
                }
                body.push_str(&table(&rows, &mut c));
                if i >= paras.len() {
                    body.push_str("<w:p/>"); // Word wants a paragraph after a final table
                }
                open_list = None;
                continue;
            }
            i += 1;
            let level = heading_level(p, base);
            let num = if p.list_depth > 0 && p.list_kind != ListKind::Check {
                let numbered = u8::from(p.list_kind == ListKind::Number);
                match open_list {
                    Some((k, n)) if k == p.list_kind => Some(n),
                    _ => {
                        c.nums.push(numbered);
                        let n = c.nums.len() + 2;
                        open_list = Some((p.list_kind, n));
                        Some(n)
                    }
                }
            } else {
                if p.list_depth == 0 {
                    open_list = None;
                }
                None
            };
            body.push_str(&para(p, &mut c, level, num));
        }
        let d = super::decor();
        let (w, h) = match d.paper_pt {
            Some((pw, ph)) => ((pw * 20.0).round() as u32, (ph * 20.0).round() as u32),
            None => match page {
                Page::A4 => (11906, 16838),
                Page::Letter => (12240, 15840),
            },
        };
        let margin = d.margin_pt.map_or(1440, |m| (m * 20.0).round() as u32);
        let has_header = !d.header.is_empty();
        let has_footer = !d.footer.is_empty() || d.numbers;
        let ns = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
        let hdr_ref = if has_header { "<w:headerReference w:type=\"default\" r:id=\"rIdH\"/>" } else { "" };
        let ftr_ref = if has_footer { "<w:footerReference w:type=\"default\" r:id=\"rIdF\"/>" } else { "" };
        let document = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:document {ns}><w:body>{body}<w:sectPr>{hdr_ref}{ftr_ref}<w:pgSz w:w=\"{w}\" w:h=\"{h}\"/><w:pgMar w:top=\"{margin}\" w:right=\"{margin}\" w:bottom=\"{margin}\" w:left=\"{margin}\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"
        );
        let mut rels = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rIdS\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/><Relationship Id=\"rIdN\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/>",
        );
        for (i, l) in c.links.iter().enumerate() {
            rels.push_str(&format!("<Relationship Id=\"rIdL{i}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>", esc(l)));
        }
        if has_header {
            rels.push_str("<Relationship Id=\"rIdH\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/header\" Target=\"header1.xml\"/>");
        }
        if has_footer {
            rels.push_str("<Relationship Id=\"rIdF\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer\" Target=\"footer1.xml\"/>");
        }
        rels.push_str("</Relationships>");
        let text_para = |t: &str| format!("<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>", esc(t));
        let header_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:hdr {ns}>{}</w:hdr>", text_para(&d.header));
        let page_field = "<w:p><w:pPr><w:jc w:val=\"right\"/></w:pPr><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>";
        let footer_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:ftr {ns}>{}{}</w:ftr>",
            if d.footer.is_empty() { String::new() } else { text_para(&d.footer) },
            if d.numbers { page_field } else { "" }
        );
        let mut heads = String::new();
        for (n, half_points) in [(1, 40), (2, 32), (3, 28), (4, 24), (5, 22), (6, 22)] {
            heads.push_str(&format!("<w:style w:type=\"paragraph\" w:styleId=\"Heading{n}\"><w:name w:val=\"heading {n}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"240\" w:after=\"80\"/><w:outlineLvl w:val=\"{}\"/></w:pPr><w:rPr><w:sz w:val=\"{}\"/><w:szCs w:val=\"{}\"/></w:rPr></w:style>", n - 1, half_points, half_points));
        }
        let styles = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:styles {ns}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\" w:cs=\"Arial\"/><w:sz w:val=\"{}\"/><w:szCs w:val=\"{}\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"0\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>{heads}<w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr></w:style></w:styles>",
            c.body_half_points as u32, c.body_half_points as u32
        );
        let level = |kind: u8, l: usize| {
            let (fmt, text) = if kind == 0 {
                ("bullet", "\u{2022}".to_owned())
            } else {
                ("decimal", format!("%{}.", l + 1))
            };
            format!(
                "<w:lvl w:ilvl=\"{l}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
                720 * (l + 1)
            )
        };
        let mut numbering = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:numbering {ns}>"
        );
        for (id, kind) in [(1, 0u8), (2, 1u8)] {
            numbering.push_str(&format!("<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{}</w:abstractNum>", (0..9).map(|l| level(kind, l)).collect::<String>()));
        }
        for (i, kind) in c.nums.iter().enumerate() {
            numbering.push_str(&format!("<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{}\"/><w:lvlOverride w:ilvl=\"0\"><w:startOverride w:val=\"1\"/></w:lvlOverride></w:num>", i + 3, if *kind == 0 { 1 } else { 2 }));
        }
        numbering.push_str("</w:numbering>");
        let content_types = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/><Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/><Override PartName=\"/word/header1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml\"/><Override PartName=\"/word/footer1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml\"/></Types>";
        let root_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>";
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        let mut parts: Vec<(&str, &String)> = vec![("word/document.xml", &document), ("word/styles.xml", &styles), ("word/numbering.xml", &numbering), ("word/_rels/document.xml.rels", &rels)];
        if has_header {
            parts.push(("word/header1.xml", &header_xml));
        }
        if has_footer {
            parts.push(("word/footer1.xml", &footer_xml));
        }
        let fixed: [(&str, &str); 2] = [("[Content_Types].xml", content_types), ("_rels/.rels", root_rels)];
        for (name, data) in fixed.into_iter().chain(parts.into_iter().map(|(n, d)| (n, d.as_str()))) {
            z.start_file(name, o).map_err(|e| e.to_string())?;
            z.write_all(data.as_bytes()).map_err(|e| e.to_string())?;
        }
        Ok(z.finish().map_err(|e| e.to_string())?.into_inner())
    }
}
