//! Opening Word, Markdown, RTF, HTML and text files as attributed strings. Pure functions plus
//! `open_path`, which File > Open and drag-and-drop call to make a new doc.

use std::cell::RefCell;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker, Message};
use objc2_app_kit::*;
use objc2_foundation::*;

use super::export::{CHECKED_ATTR, HEADING_ATTR, key};
use super::format;
use crate::context::AppContext;

/// Files bigger than this are refused (a Word file this large would stall the app).
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
const DOCX_TIMEOUT: Duration = Duration::from_secs(30);

pub const EXTENSIONS: &[&str] = &["docx", "md", "markdown", "rtf"];

pub struct Imported {
    pub attr: Retained<NSAttributedString>,
    /// What the file held that a doc cannot keep (comments, tracked changes).
    pub dropped: Vec<String>,
}

struct SendBox<T>(T);
// SAFETY: the box carries an immutable NSAttributedString from the reader thread to the main
// thread, where the reader thread never touches it again.
unsafe impl<T> Send for SendBox<T> {}

fn check_size(path: &Path) -> Result<(), String> {
    let len = std::fs::metadata(path)
        .map_err(|e| format!("Onyx could not read that file: {e}"))?
        .len();
    if len > MAX_BYTES {
        Err("That file is over 50 MB, which is too big to open as a doc.".into())
    } else {
        Ok(())
    }
}

fn options(doc_type: &NSString) -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: the option key is an NSString constant and the value an NSString document type.
    unsafe {
        let v: &AnyObject = doc_type;
        NSDictionary::from_slices(&[NSDocumentTypeDocumentOption], &[v])
    }
}

fn read_typed(bytes: &[u8], doc_type: &NSString) -> Result<Retained<NSAttributedString>, String> {
    let data = NSData::with_bytes(bytes);
    // SAFETY: options is a dictionary of NSString to NSString.
    unsafe {
        NSAttributedString::initWithData_options_documentAttributes_error(
            NSAttributedString::alloc(),
            &data,
            &options(doc_type),
            None,
        )
    }
    .map_err(|e| e.localizedDescription().to_string())
}

/// Comments, tracked changes and images inside a .docx, which a doc cannot keep.
pub fn docx_dropped(path: &Path) -> Vec<String> {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return vec![];
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return vec![];
    };
    let mut read = |name: &str| {
        let mut s = String::new();
        zip.by_name(name)
            .ok()
            .and_then(|mut f| f.by_ref().take(MAX_BYTES).read_to_string(&mut s).ok())
            .map(|_| s)
    };
    let mut out = vec![];
    if let Some(c) = read("word/comments.xml") {
        let n = c.matches("<w:comment ").count();
        if n > 0 {
            out.push(format!("{n} comment{}", if n == 1 { "" } else { "s" }));
        }
    }
    if let Some(d) = read("word/document.xml") {
        let n = d.matches("<w:ins ").count() + d.matches("<w:del ").count();
        if n > 0 {
            out.push(format!(
                "{n} tracked change{}",
                if n == 1 { "" } else { "s" }
            ));
        }
        let n = d.matches("<w:drawing").count() + d.matches("<w:pict").count();
        if n > 0 {
            out.push(format!("{n} image{}", if n == 1 { "" } else { "s" }));
        }
    }
    out
}

/// Reads a .docx. The file is parsed on a worker thread (the wait is capped at 30 seconds, so a
/// damaged file cannot hang Onyx), then the text is built on the main thread. Onyx reads headings,
/// bold, italic, underline, strike, sizes, links, bullet and numbered lists and tables itself
/// (AppKit's reader drops links and heading styles); a file it cannot parse goes to AppKit's reader.
/// Refuses files over 50 MB.
pub fn from_docx(path: &Path) -> Result<Imported, String> {
    check_size(path)?;
    let (tx, rx) = mpsc::channel();
    let p = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(docx_read::parse(&p).map(SendBox));
    });
    let blocks = match rx.recv_timeout(DOCX_TIMEOUT) {
        Ok(r) => r,
        Err(_) => return Err("Opening that Word file took too long, so Onyx stopped.".into()),
    };
    let dropped = docx_dropped(path);
    if let Ok(SendBox(blocks)) = blocks
        && !blocks.is_empty()
    {
        let mut b = Builder::new();
        for block in &blocks {
            match block {
                docx_read::Block::Para(st, runs) => b.para(runs, st),
                docx_read::Block::Table(rows) => b.table(rows),
            }
        }
        return Ok(Imported {
            attr: b.finish(),
            dropped,
        });
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    // SAFETY: a plain constant.
    let attr = read_typed(&bytes, unsafe { NSOfficeOpenXMLTextDocumentType })
        .map_err(|e| format!("Onyx could not open that Word file: {e}"))?;
    Ok(Imported { attr, dropped })
}

pub fn from_rtf(path: &Path) -> Result<Imported, String> {
    check_size(path)?;
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    // SAFETY: plain constant.
    Ok(Imported {
        attr: read_typed(&b, unsafe { NSRTFTextDocumentType })?,
        dropped: vec![],
    })
}

/// HTML must be read on the main thread (the reader uses WebKit).
pub fn from_html(html: &str) -> Result<Retained<NSAttributedString>, String> {
    // SAFETY: plain constant.
    read_typed(html.as_bytes(), unsafe { NSHTMLTextDocumentType })
}

pub fn from_txt(text: &str) -> Retained<NSAttributedString> {
    let mut b = Builder::new();
    for line in text.lines() {
        b.para(&[(line.to_owned(), Fmt::default())], &Style::body());
    }
    b.finish()
}

// MARK: - Markdown

#[derive(Clone, PartialEq, Default)]
pub struct Fmt {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub underline: bool,
    /// A size set on the text itself (points, already scaled to the doc's body size).
    pub size: Option<f64>,
    pub link: Option<String>,
}

#[derive(Clone)]
pub(super) struct Style {
    pub heading: u8,
    pub list_depth: usize,
    pub list_format: &'static str,
    pub marker: String,
    pub checked: bool,
    pub quote: bool,
    pub mono: bool,
    pub size: f64,
    pub bold: bool,
}

impl Style {
    pub fn body() -> Self {
        Style {
            size: BODY,
            bold: false,
            heading: 0,
            list_depth: 0,
            list_format: "",
            marker: String::new(),
            checked: false,
            quote: false,
            mono: false,
        }
    }
}

pub(super) const BODY: f64 = format::BODY_SIZE;
/// Heading sizes of H1 to H6: the editor's own (`format::Style`), so the outline and the style
/// popup know imported headings.
pub(super) const HEADING_SIZES: [f64; 6] = [20.0 * format::PX, 16.0 * format::PX, 14.0 * format::PX, 12.0 * format::PX, 11.0 * format::PX, 11.0 * format::PX];

struct Builder {
    out: Retained<NSMutableAttributedString>,
}

impl Builder {
    fn new() -> Self {
        Builder {
            out: NSMutableAttributedString::new(),
        }
    }

    fn finish(self) -> Retained<NSAttributedString> {
        self.out.into_super()
    }

    fn font(size: f64, bold: bool, italic: bool, mono: bool) -> Retained<NSFont> {
        let mut f = if mono {
            NSFont::monospacedSystemFontOfSize_weight(size, 0.0)
        } else {
            format::body_font(size)
        };
        let fm = NSFontManager::sharedFontManager(MainThreadMarker::new().expect("main thread"));
        if bold {
            f = fm.convertFont_toHaveTrait(&f, NSFontTraitMask::BoldFontMask);
        }
        if italic {
            f = fm.convertFont_toHaveTrait(&f, NSFontTraitMask::ItalicFontMask);
        }
        f
    }

    fn paragraph_style(
        st: &Style,
        block: Option<&NSTextBlock>,
    ) -> Retained<NSMutableParagraphStyle> {
        let p = NSMutableParagraphStyle::new();
        p.setParagraphSpacing(if st.list_depth > 0 || block.is_some() {
            2.0
        } else {
            st.size * 0.5
        });
        if st.list_depth > 0 {
            let l = NSTextList::initWithMarkerFormat_options(
                NSTextList::alloc(),
                &NSString::from_str(st.list_format),
                0,
            );
            let lists: Vec<Retained<NSTextList>> = (0..st.list_depth).map(|_| l.clone()).collect();
            p.setTextLists(&NSArray::from_retained_slice(&lists));
            let d = st.list_depth as f64;
            p.setFirstLineHeadIndent(24.0 * (d - 1.0));
            p.setHeadIndent(24.0 * d);
        } else if st.quote {
            p.setFirstLineHeadIndent(16.0);
            p.setHeadIndent(16.0);
        }
        if let Some(b) = block {
            // SAFETY: NSTextTableBlock is an NSTextBlock.
            let blocks = NSArray::from_retained_slice(&[b.retain()]);
            p.setTextBlocks(&blocks);
        }
        p
    }

    /// One paragraph of styled runs, ended by a newline.
    fn para(&mut self, runs: &[(String, Fmt)], st: &Style) {
        self.para_in(runs, st, None);
    }

    fn para_in(&mut self, runs: &[(String, Fmt)], st: &Style, block: Option<&NSTextBlock>) {
        let ps = Self::paragraph_style(st, block);
        let mut first = true;
        let mut all: Vec<(String, Fmt)> = vec![];
        if st.list_depth > 0 {
            all.push((format!("\t{}\t", st.marker), Fmt::default()));
        }
        all.extend(runs.iter().cloned());
        all.push(("\n".into(), Fmt::default()));
        for (text, f) in &all {
            let mono = f.code || st.mono;
            let font = Self::font(f.size.unwrap_or(st.size), st.bold || f.bold, f.italic, mono);
            let mut keys: Vec<Retained<NSString>> = vec![];
            let mut vals: Vec<Retained<AnyObject>> = vec![];
            // SAFETY: attribute names are NSString constants; each value is the object type
            // AppKit documents for it.
            unsafe {
                keys.push(NSFontAttributeName.retain());
                vals.push(Retained::cast_unchecked(font));
                keys.push(NSParagraphStyleAttributeName.retain());
                vals.push(Retained::cast_unchecked(ps.clone()));
                if let Some(l) = &f.link
                    && let Some(url) = NSURL::URLWithString(&NSString::from_str(l))
                {
                    keys.push(NSLinkAttributeName.retain());
                    vals.push(Retained::cast_unchecked(url));
                }
                if f.strike {
                    keys.push(NSStrikethroughStyleAttributeName.retain());
                    vals.push(Retained::cast_unchecked(NSNumber::new_i32(1)));
                }
                if f.underline || f.link.is_some() {
                    keys.push(NSUnderlineStyleAttributeName.retain());
                    vals.push(Retained::cast_unchecked(NSNumber::new_i32(1)));
                }
                if f.link.is_some() {
                    keys.push(NSForegroundColorAttributeName.retain());
                    vals.push(Retained::cast_unchecked(NSColor::linkColor()));
                }
                if first {
                    if st.heading > 0 {
                        keys.push(key(HEADING_ATTR));
                        vals.push(Retained::cast_unchecked(NSNumber::new_i32(i32::from(
                            st.heading,
                        ))));
                    }
                    if st.checked {
                        keys.push(key(CHECKED_ATTR));
                        vals.push(Retained::cast_unchecked(NSNumber::new_i32(1)));
                    }
                }
            }
            first = false;
            let kr: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
            let vr: Vec<&AnyObject> = vals.iter().map(|v| &**v).collect();
            let dict: Retained<NSDictionary<NSString, AnyObject>> =
                NSDictionary::from_slices(&kr, &vr);
            // SAFETY: the dictionary keys are attribute names.
            let piece = unsafe {
                NSAttributedString::initWithString_attributes(
                    NSAttributedString::alloc(),
                    &NSString::from_str(text),
                    Some(&dict),
                )
            };
            self.out.appendAttributedString(&piece);
        }
    }

    fn table(&mut self, rows: &[Vec<Vec<(String, Fmt)>>]) {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(1);
        let table = NSTextTable::new();
        table.setNumberOfColumns(cols);
        let border = NSColor::separatorColor();
        for (r, row) in rows.iter().enumerate() {
            for c in 0..cols {
                let block =
                    NSTextTableBlock::initWithTable_startingRow_rowSpan_startingColumn_columnSpan(
                        NSTextTableBlock::alloc(),
                        &table,
                        r as isize,
                        1,
                        c as isize,
                        1,
                    );
                block.setWidth_type_forLayer(
                    1.0,
                    NSTextBlockValueType::AbsoluteValueType,
                    NSTextBlockLayer::Border,
                );
                block.setWidth_type_forLayer(
                    4.0,
                    NSTextBlockValueType::AbsoluteValueType,
                    NSTextBlockLayer::Padding,
                );
                block.setBorderColor(Some(&border));
                let mut st = Style::body();
                st.bold = r == 0;
                let empty = vec![];
                let cell = row.get(c).unwrap_or(&empty);
                self.para_in(cell, &st, Some(&block));
            }
        }
        // A normal paragraph after the table, so typing can continue below it.
        self.para(&[], &Style::body());
    }
}

#[allow(dead_code, reason = "public API for the doc tools and the self-test")]
/// Builds a table of plain-text cells (the first row is the header). The editor and the tests
/// use it too.
pub fn table_string(rows: &[Vec<&str>]) -> Retained<NSAttributedString> {
    let mut b = Builder::new();
    let rows: Vec<Vec<Vec<(String, Fmt)>>> = rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| vec![((*c).to_owned(), Fmt::default())])
                .collect()
        })
        .collect();
    b.table(&rows);
    b.finish()
}

fn inline_runs(s: &str, base: &Fmt, out: &mut Vec<(String, Fmt)>) {
    let chars: Vec<char> = s.chars().collect();
    let mut f = base.clone();
    let mut buf = String::new();
    let mut i = 0;
    let flush = |buf: &mut String, f: &Fmt, out: &mut Vec<(String, Fmt)>| {
        if !buf.is_empty() {
            out.push((std::mem::take(buf), f.clone()));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\\' if next.is_some_and(|n| n.is_ascii_punctuation()) => {
                buf.push(next.unwrap_or('\\'));
                i += 2;
            }
            '*' if next == Some('*') => {
                flush(&mut buf, &f, out);
                f.bold = !f.bold;
                i += 2;
            }
            '~' if next == Some('~') => {
                flush(&mut buf, &f, out);
                f.strike = !f.strike;
                i += 2;
            }
            '*' | '_'
                if c == '*'
                    || chars
                        .get(i.wrapping_sub(1))
                        .is_none_or(|p| !p.is_alphanumeric())
                    || f.italic =>
            {
                flush(&mut buf, &f, out);
                f.italic = !f.italic;
                i += 1;
            }
            '`' => {
                if let Some(end) = chars[i + 1..].iter().position(|&x| x == '`') {
                    flush(&mut buf, &f, out);
                    let code: String = chars[i + 1..i + 1 + end].iter().collect();
                    out.push((
                        code,
                        Fmt {
                            code: true,
                            ..f.clone()
                        },
                    ));
                    i += end + 2;
                } else {
                    buf.push(c);
                    i += 1;
                }
            }
            '!' if next == Some('[') => {
                // An image has no home in the text yet: keep its description as a link to it.
                i += 1;
            }
            '[' => {
                let rest: String = chars[i..].iter().collect();
                if let Some((text, url, used)) = parse_link(&rest) {
                    flush(&mut buf, &f, out);
                    inline_runs(
                        &text,
                        &Fmt {
                            link: Some(url),
                            ..f.clone()
                        },
                        out,
                    );
                    i += rest[..used].chars().count();
                } else {
                    buf.push(c);
                    i += 1;
                }
            }
            _ => {
                buf.push(c);
                i += 1;
            }
        }
    }
    flush(&mut buf, &f, out);
}

/// `[text](url)` at the start of `s`: (text, url, bytes used).
fn parse_link(s: &str) -> Option<(String, String, usize)> {
    let close = s.find("](")?;
    let end = s[close..].find(')')? + close;
    Some((
        s[1..close].to_owned(),
        s[close + 2..end].to_owned(),
        end + 1,
    ))
}

fn split_row(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    let mut cells = vec![String::new()];
    let mut esc = false;
    for c in t.chars() {
        if esc {
            if c != '|'
                && let Some(s) = cells.last_mut()
            {
                s.push('\\');
            }
            if let Some(s) = cells.last_mut() {
                s.push(c);
            }
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == '|' {
            cells.push(String::new());
        } else {
            if let Some(s) = cells.last_mut() {
                s.push(c);
            }
        }
    }
    cells.into_iter().map(|c| c.trim().to_owned()).collect()
}

fn is_separator(line: &str) -> bool {
    let t = line.trim();
    t.contains('-') && t.contains('|') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

pub fn from_markdown(md: &str) -> Retained<NSAttributedString> {
    let mut b = Builder::new();
    let lines: Vec<&str> = md.lines().collect();
    let mut i = 0;
    let runs = |s: &str| {
        let mut v = vec![];
        inline_runs(s, &Fmt::default(), &mut v);
        v
    };
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim_start();
        if t.starts_with("```") {
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                let mut st = Style::body();
                st.mono = true;
                b.para(&[(lines[i].to_owned(), Fmt::default())], &st);
                i += 1;
            }
            i += 1;
            continue;
        }
        if t.starts_with('|') && lines.get(i + 1).is_some_and(|l| is_separator(l)) {
            let mut rows = vec![split_row(line)];
            i += 2;
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                rows.push(split_row(lines[i]));
                i += 1;
            }
            let rows: Vec<Vec<Vec<(String, Fmt)>>> = rows
                .iter()
                .map(|r| r.iter().map(|c| runs(c)).collect())
                .collect();
            b.table(&rows);
            continue;
        }
        i += 1;
        if t.is_empty() {
            continue;
        }
        let hashes = t.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            let mut st = Style::body();
            st.heading = hashes as u8;
            st.size = HEADING_SIZES[hashes - 1];
            st.bold = hashes > 4;
            let mut v = vec![];
            inline_runs(t[hashes + 1..].trim(), &Fmt::default(), &mut v);
            b.para(&v, &st);
            continue;
        }
        let indent = line.len() - t.len();
        let depth = indent / 2 + 1;
        let mut list = |marker: String, format: &'static str, checked: bool, text: &str| {
            let mut st = Style::body();
            st.list_depth = depth;
            st.list_format = format;
            st.marker = marker;
            st.checked = checked;
            b.para(&runs(text), &st);
        };
        if let Some(rest) = t
            .strip_prefix("- [ ] ")
            .or_else(|| t.strip_prefix("* [ ] "))
        {
            list("\u{2610}".into(), "{check}", false, rest);
        } else if let Some(rest) = t
            .strip_prefix("- [x] ")
            .or_else(|| t.strip_prefix("- [X] "))
            .or_else(|| t.strip_prefix("* [x] "))
        {
            list("\u{2611}".into(), "{check}", true, rest);
        } else if let Some(rest) = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .or_else(|| t.strip_prefix("+ "))
        {
            list("\u{2022}".into(), "{disc}", false, rest);
        } else if let Some((n, rest)) = t
            .split_once(". ")
            .filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        {
            list(format!("{n}."), "{decimal}.", false, rest);
        } else if let Some(rest) = t.strip_prefix("> ") {
            let mut st = Style::body();
            st.quote = true;
            b.para(&runs(rest), &st);
        } else {
            b.para(&runs(t), &Style::body());
        }
    }
    b.finish()
}

// MARK: - Opening files

pub type NewDoc = Box<dyn Fn(&AppContext, Retained<NSAttributedString>, &str)>;

thread_local! {
    static NEW_DOC: RefCell<Option<NewDoc>> = const { RefCell::new(None) };
}

/// The editor registers how a new doc is made from imported text. The master wires it to
/// `crate::features::docs::store::new_doc_from(cx, attr, title)` when the editor is merged.
pub fn set_new_doc_handler(f: impl Fn(&AppContext, Retained<NSAttributedString>, &str) + 'static) {
    NEW_DOC.with(|n| *n.borrow_mut() = Some(Box::new(f)));
}

/// Replaces the handler and returns the old one (the self-test puts the real one back).
pub fn swap_new_doc_handler(f: Option<NewDoc>) -> Option<NewDoc> {
    NEW_DOC.with(|n| std::mem::replace(&mut *n.borrow_mut(), f))
}

/// Whether `path` is a file Onyx imports as a doc.
pub fn is_doc_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn load(path: &Path) -> Result<Imported, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "docx" => from_docx(path),
        "rtf" => from_rtf(path),
        _ => {
            check_size(path)?;
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("Onyx could not read that file: {e}"))?;
            Ok(Imported {
                attr: from_markdown(&text),
                dropped: vec![],
            })
        }
    }
}

/// File > Open and drag-and-drop: imports the file into a new doc. False when it is not a file
/// Onyx imports; failures are shown as a toast.
pub fn open_path(path: &Path) -> bool {
    if !is_doc_file(path) {
        return false;
    }
    let Some(cx) = crate::context::context() else {
        return false;
    };
    let toast = |m: &str| {
        if let Some(b) = crate::features::window::normal() {
            b.toast(m);
        }
    };
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_owned();
    match load(path) {
        Ok(imp) => {
            let made = NEW_DOC.with(|n| match n.borrow().as_ref() {
                Some(f) => {
                    f(&cx, imp.attr, &title);
                    true
                }
                None => false,
            });
            if !made {
                toast("Docs are not available in this build.");
            } else if !imp.dropped.is_empty() {
                toast(&format!(
                    "Opened as a doc. Onyx left out {} from the Word file.",
                    imp.dropped.join(" and ")
                ));
            }
        }
        Err(e) => toast(&e),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(s: &str) -> Vec<(String, bool, bool, bool, Option<String>)> {
        let mut v = vec![];
        inline_runs(s, &Fmt::default(), &mut v);
        v.into_iter()
            .map(|(t, f)| (t, f.bold, f.italic, f.code, f.link))
            .collect()
    }

    #[test]
    fn inline_markdown() {
        let r = flat("a **b** *c* `d` [e](https://x.test/) snake_case 2\\*3");
        assert!(r.contains(&("b".into(), true, false, false, None)));
        assert!(r.contains(&("c".into(), false, true, false, None)));
        assert!(r.contains(&("d".into(), false, false, true, None)));
        assert!(
            r.iter()
                .any(|x| x.0 == "e" && x.4.as_deref() == Some("https://x.test/"))
        );
        assert!(r.iter().any(|x| x.0.contains("snake_case") && !x.2));
        assert!(r.iter().any(|x| x.0.contains("2*3")));
    }

    #[test]
    fn table_rows() {
        assert_eq!(split_row("| a | b\\|c |"), vec!["a", "b|c"]);
        assert!(is_separator("| --- | :-: |"));
        assert!(!is_separator("| a | b |"));
        assert!(is_doc_file(Path::new("x.DOCX")) && !is_doc_file(Path::new("x.pdf")));
    }
}

/// The .docx parser: Word's XML into plain blocks (no AppKit, so it can run on a worker thread).
mod docx_read {
    use std::collections::HashMap;
    use std::io::Read;
    use std::path::Path;

    use quick_xml::Reader;
    use quick_xml::XmlVersion;
    use quick_xml::events::{BytesStart, Event};

    use super::{Fmt, MAX_BYTES, Style};

    pub type Runs = Vec<(String, Fmt)>;

    pub enum Block {
        Para(Style, Runs),
        Table(Vec<Vec<Runs>>),
    }

    fn part(z: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<Vec<u8>> {
        let mut v = vec![];
        z.by_name(name)
            .ok()?
            .take(MAX_BYTES)
            .read_to_end(&mut v)
            .ok()?;
        Some(v)
    }

    fn attr(e: &BytesStart, key: &str) -> Option<String> {
        e.attributes()
            .flatten()
            .find(|a| a.key.as_ref().rsplit(':').next() == key.rsplit(':').next())
            .and_then(|a| {
                a.normalized_value(XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
    }

    fn local(e: &BytesStart) -> String {
        let n = e.name();
        let n = n.as_ref();
        n.rsplit(':').next().unwrap_or(n).to_owned()
    }

    fn on(e: &BytesStart) -> bool {
        !matches!(
            attr(e, "w:val").as_deref(),
            Some("0" | "false" | "none" | "off")
        )
    }

    /// numId -> (level -> is numbered), from numbering.xml.
    fn numbering(xml: &[u8]) -> HashMap<(String, usize), bool> {
        let mut abstract_levels: HashMap<(String, usize), bool> = HashMap::new();
        let mut num_to_abs: HashMap<String, String> = HashMap::new();
        let (mut cur_abs, mut cur_num, mut cur_lvl) = (String::new(), String::new(), 0usize);
        let mut r = Reader::from_reader(xml);
        let mut buf = vec![];
        while let Ok(ev) = r.read_event_into(&mut buf) {
            match ev {
                Event::Start(ref e) | Event::Empty(ref e) => match local(e).as_str() {
                    "abstractNum" => cur_abs = attr(e, "w:abstractNumId").unwrap_or_default(),
                    "num" => cur_num = attr(e, "w:numId").unwrap_or_default(),
                    "lvl" => cur_lvl = attr(e, "w:ilvl").and_then(|v| v.parse().ok()).unwrap_or(0),
                    "numFmt" => {
                        abstract_levels.insert(
                            (cur_abs.clone(), cur_lvl),
                            attr(e, "w:val").as_deref() != Some("bullet"),
                        );
                    }
                    "abstractNumId" if !cur_num.is_empty() => {
                        num_to_abs.insert(cur_num.clone(), attr(e, "w:val").unwrap_or_default());
                    }
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        let mut out = HashMap::new();
        for (num, abs) in num_to_abs {
            for l in 0..9 {
                if let Some(n) = abstract_levels.get(&(abs.clone(), l)) {
                    out.insert((num.clone(), l), *n);
                }
            }
        }
        out
    }

    fn rels(xml: &[u8]) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let mut r = Reader::from_reader(xml);
        let mut buf = vec![];
        while let Ok(ev) = r.read_event_into(&mut buf) {
            match ev {
                Event::Start(ref e) | Event::Empty(ref e) if local(e) == "Relationship" => {
                    if let (Some(id), Some(t)) = (attr(e, "Id"), attr(e, "Target")) {
                        out.insert(id, t);
                    }
                }
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        out
    }

    /// The document's default font size in half points.
    fn default_size(xml: &[u8]) -> f64 {
        let mut r = Reader::from_reader(xml);
        let mut buf = vec![];
        let mut in_defaults = false;
        while let Ok(ev) = r.read_event_into(&mut buf) {
            match ev {
                Event::Start(ref e) | Event::Empty(ref e) => match local(e).as_str() {
                    "rPrDefault" => in_defaults = true,
                    "sz" if in_defaults => {
                        return attr(e, "w:val")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(22.0);
                    }
                    "style" => in_defaults = false,
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        22.0
    }

    fn heading_of(style: &str) -> u8 {
        let s = style.to_ascii_lowercase().replace(' ', "");
        if s == "title" {
            return 1;
        }
        s.strip_prefix("heading")
            .and_then(|n| n.parse().ok())
            .filter(|n| (1..=6).contains(n))
            .unwrap_or(0)
    }

    pub fn parse(path: &Path) -> Result<Vec<Block>, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut z = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        let doc = part(&mut z, "word/document.xml").ok_or("no document.xml")?;
        let nums = part(&mut z, "word/numbering.xml")
            .map(|x| numbering(&x))
            .unwrap_or_default();
        let links = part(&mut z, "word/_rels/document.xml.rels")
            .map(|x| rels(&x))
            .unwrap_or_default();
        let base = part(&mut z, "word/styles.xml").map_or(22.0, |x| default_size(&x));
        let mut counters: HashMap<(String, usize), usize> = HashMap::new();

        let mut blocks: Vec<Block> = vec![];
        let mut r = Reader::from_reader(&doc[..]);
        let mut buf = vec![];
        // Paragraph state.
        let mut runs: Runs = vec![];
        let (mut p_style, mut num_id, mut ilvl) = (String::new(), String::new(), 0usize);
        let mut in_p = false;
        // Run state.
        let mut fmt = Fmt::default();
        let (mut in_rpr, mut in_ppr, mut in_text, mut deleted) = (false, false, false, 0usize);
        let mut link: Option<String> = None;
        // Table state (a nested table folds into its cell).
        let mut table: Option<Vec<Vec<Runs>>> = None;
        let mut depth_tbl = 0usize;
        let mut cell: Runs = vec![];
        let mut row: Vec<Runs> = vec![];
        let mut cell_paras = 0usize;

        let push_text = |runs: &mut Runs, t: &str, fmt: &Fmt, link: &Option<String>| {
            if t.is_empty() {
                return;
            }
            let f = Fmt {
                link: link.clone(),
                ..fmt.clone()
            };
            match runs.last_mut() {
                Some(l) if l.1 == f => l.0.push_str(t),
                _ => runs.push((t.to_owned(), f)),
            }
        };

        loop {
            let ev = r.read_event_into(&mut buf).map_err(|e| e.to_string())?;
            let is_start = matches!(ev, Event::Start(_));
            match ev {
                Event::Start(ref e) | Event::Empty(ref e) => match local(e).as_str() {
                    "p" if is_start => {
                        in_p = true;
                        runs = vec![];
                        (p_style, num_id, ilvl) = (String::new(), String::new(), 0);
                    }
                    "pPr" if is_start => in_ppr = true,
                    "pStyle" if in_ppr => p_style = attr(e, "w:val").unwrap_or_default(),
                    "ilvl" if in_ppr => {
                        ilvl = attr(e, "w:val").and_then(|v| v.parse().ok()).unwrap_or(0)
                    }
                    "numId" if in_ppr => num_id = attr(e, "w:val").unwrap_or_default(),
                    "hyperlink" if is_start => {
                        link = attr(e, "r:id")
                            .and_then(|id| links.get(&id).cloned())
                            .or_else(|| attr(e, "w:anchor").map(|a| format!("#{a}")))
                    }
                    "r" if is_start => fmt = Fmt::default(),
                    "rPr" if is_start => in_rpr = true,
                    "b" if in_rpr => fmt.bold = on(e),
                    "i" if in_rpr => fmt.italic = on(e),
                    "strike" | "dstrike" if in_rpr => fmt.strike = on(e),
                    "u" if in_rpr => fmt.underline = on(e),
                    "rFonts" if in_rpr => {
                        let f = attr(e, "w:ascii").unwrap_or_default().to_lowercase();
                        fmt.code = ["menlo", "courier", "consolas", "monaco", "mono"]
                            .iter()
                            .any(|m| f.contains(m));
                    }
                    "sz" if in_rpr => {
                        if let Some(h) = attr(e, "w:val").and_then(|v| v.parse::<f64>().ok())
                            && (h - base).abs() >= 1.0
                        {
                            // Absolute: w:sz is half points, stored sizes are px.
                            fmt.size = Some(h / 2.0 * crate::features::docs::format::PX);
                        }
                    }
                    "t" if is_start => in_text = true,
                    "delText" => {}
                    "del" if is_start => deleted += 1,
                    "tab" if in_p && deleted == 0 && !in_rpr => {
                        push_text(&mut runs, "\t", &fmt, &link)
                    }
                    "br" | "cr" if in_p && deleted == 0 => {
                        push_text(&mut runs, "\u{2028}", &fmt, &link)
                    }
                    "tbl" if is_start => {
                        depth_tbl += 1;
                        if depth_tbl == 1 {
                            table = Some(vec![]);
                        }
                    }
                    "tr" if is_start && depth_tbl == 1 => row = vec![],
                    "tc" if is_start && depth_tbl == 1 => {
                        cell = vec![];
                        cell_paras = 0;
                    }
                    _ => {}
                },
                Event::Text(ref t) if in_text && deleted == 0 => {
                    push_text(&mut runs, &t.xml10_content(), &fmt, &link)
                }
                Event::GeneralRef(ref g) if in_text && deleted == 0 => {
                    let c = match g.resolve_char_ref() {
                        Ok(Some(c)) => Some(c),
                        _ => match &**g {
                            "lt" => Some('<'),
                            "gt" => Some('>'),
                            "amp" => Some('&'),
                            "quot" => Some('"'),
                            "apos" => Some('\''),
                            _ => None,
                        },
                    };
                    if let Some(c) = c {
                        push_text(&mut runs, &c.to_string(), &fmt, &link);
                    }
                }
                Event::End(ref e) => match e.name().as_ref().rsplit(':').next().unwrap_or_default()
                {
                    "t" => in_text = false,
                    "rPr" => in_rpr = false,
                    "pPr" => in_ppr = false,
                    "hyperlink" => link = None,
                    "del" => deleted = deleted.saturating_sub(1),
                    "p" => {
                        in_p = false;
                        if depth_tbl > 0 {
                            if depth_tbl == 1 {
                                if cell_paras > 0 {
                                    cell.push(("\u{2028}".into(), Fmt::default()));
                                }
                                cell_paras += 1;
                                cell.append(&mut runs);
                            }
                            continue;
                        }
                        let heading = heading_of(&p_style);
                        let mut style = Style::body();
                        style.size = base / 2.0 * crate::features::docs::format::PX;
                        if heading > 0 {
                            style.heading = heading;
                            style.size =
                                super::HEADING_SIZES[usize::from(heading) - 1];
                            style.bold = heading > 4;
                        } else if !num_id.is_empty() && num_id != "0" {
                            let numbered =
                                nums.get(&(num_id.clone(), ilvl)).copied().unwrap_or(false);
                            style.list_depth = ilvl + 1;
                            if numbered {
                                let n = counters.entry((num_id.clone(), ilvl)).or_insert(0);
                                *n += 1;
                                style.marker = format!("{n}.");
                                style.list_format = "{decimal}.";
                            } else {
                                style.marker = "\u{2022}".into();
                                style.list_format = "{disc}";
                            }
                            counters.retain(|k, _| k.0 != num_id || k.1 <= ilvl);
                        }
                        if heading > 0 || num_id.is_empty() {
                            counters.clear();
                        }
                        blocks.push(Block::Para(style.clone(), std::mem::take(&mut runs)));
                    }
                    "tc" if depth_tbl == 1 => row.push(std::mem::take(&mut cell)),
                    "tr" if depth_tbl == 1 => {
                        if let Some(t) = table.as_mut() {
                            t.push(std::mem::take(&mut row));
                        }
                    }
                    "tbl" => {
                        depth_tbl = depth_tbl.saturating_sub(1);
                        if depth_tbl == 0
                            && let Some(t) = table.take()
                            && !t.is_empty()
                        {
                            blocks.push(Block::Table(t));
                        }
                    }
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        Ok(blocks)
    }
}
