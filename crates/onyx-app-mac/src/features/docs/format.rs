//! Formatting commands on the text view: fonts and traits, styles, colours, lists, checklists,
//! links, images, tables, the Markdown shortcuts and the doc's key equivalents. Everything goes
//! through `shouldChangeText...` and `didChangeText` so Undo and autosave see it.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{AnyThread, ClassType, Message as _, msg_send, sel};
use objc2_app_kit::NSStandardKeyBindingResponding as _;
use objc2_app_kit::{
    NSColor, NSEvent, NSEventModifierFlags, NSFont, NSFontManager, NSFontTraitMask, NSMutableParagraphStyle,
    NSParagraphStyle, NSTextAlignment, NSTextStorage, NSTextView,
};
use objc2_foundation::{NSArray, NSAttributedString, NSNumber, NSRange, NSString, NSURL};

use std::rc::Rc;

use super::editor::Editor;

/// Fonts are stored in CSS px (points x 4/3) so the page looks like Google Docs at 100%;
/// the size box and .docx files speak points.
pub const PX: f64 = 4.0 / 3.0;
pub const BODY_PT: f64 = 11.0;
pub const BODY_SIZE: f64 = BODY_PT * PX;

/// Arial at `px`, or the system font where Arial is missing.
pub fn body_font(px: f64) -> Retained<NSFont> {
    NSFont::fontWithName_size(&NSString::from_str("Arial"), px).unwrap_or_else(|| NSFont::systemFontOfSize(px))
}
const NOT_FOUND: usize = usize::MAX >> 1;
const OBJECT: char = '\u{fffc}';
const BULLET_FORMAT: &str = "{disc}";
const NUMBER_FORMAT: &str = "{decimal}.";
const CHECK_NAME: &str = "onyx-check";

// MARK: - Attribute keys and small helpers

pub(super) fn ak(name: &str) -> Retained<NSString> {
    NSString::from_str(name)
}

pub(super) fn k_font() -> Retained<NSString> {
    ak("NSFont")
}
pub(super) fn k_para() -> Retained<NSString> {
    ak("NSParagraphStyle")
}
fn k_fg() -> Retained<NSString> {
    ak("NSColor")
}
fn k_bg() -> Retained<NSString> {
    ak("NSBackgroundColor")
}
fn k_under() -> Retained<NSString> {
    ak("NSUnderline")
}
fn k_strike() -> Retained<NSString> {
    ak("NSStrikethrough")
}
pub(super) fn k_link() -> Retained<NSString> {
    ak("NSLink")
}
fn k_attach() -> Retained<NSString> {
    ak("NSAttachment")
}

pub fn storage_of_view(tv: &NSTextView) -> Option<Retained<NSTextStorage>> {
    // SAFETY: a plain getter on the main thread.
    unsafe { tv.textStorage() }
}

pub fn layout_of_view(tv: &NSTextView) -> Option<Retained<objc2_app_kit::NSLayoutManager>> {
    // SAFETY: a plain getter on the main thread.
    unsafe { tv.layoutManager() }
}

pub fn container_of_view(tv: &NSTextView) -> Option<Retained<objc2_app_kit::NSTextContainer>> {
    // SAFETY: a plain getter on the main thread.
    unsafe { tv.textContainer() }
}

pub(super) fn storage(ed: &Editor) -> Option<Retained<NSTextStorage>> {
    storage_of_view(&ed.text)
}

pub(super) fn attr_at(st: &NSTextStorage, name: &NSString, at: usize) -> Option<Retained<AnyObject>> {
    if at >= st.length() {
        return None;
    }
    // SAFETY: attribute lookup inside the string's bounds.
    unsafe { msg_send![st, attribute: name, atIndex: at, effectiveRange: std::ptr::null_mut::<NSRange>()] }
}

fn fm() -> Retained<NSFontManager> {
    NSFontManager::sharedFontManager(objc2::MainThreadMarker::new().expect("main thread"))
}

/// The paragraphs `r` touches, as one range (an empty last line counts).
pub fn paragraph_range(tv: &NSTextView, r: NSRange) -> NSRange {
    tv.string().paragraphRangeForRange(r)
}

pub(super) fn typing(tv: &NSTextView) -> Retained<objc2_foundation::NSMutableDictionary<NSString, AnyObject>> {
    // SAFETY: a mutable copy of the typing attributes dictionary.
    unsafe {
        let d = tv.typingAttributes();
        msg_send![&*d, mutableCopy]
    }
}

fn set_typing(tv: &NSTextView, d: &objc2_foundation::NSMutableDictionary<NSString, AnyObject>) {
    // SAFETY: the dictionary holds attribute keys and values.
    unsafe {
        let _: () = msg_send![tv, setTypingAttributes: d];
    }
}

fn dict_set(d: &objc2_foundation::NSMutableDictionary<NSString, AnyObject>, k: &NSString, v: &AnyObject) {
    // SAFETY: NSMutableDictionary setObject:forKey:.
    unsafe {
        let _: () = msg_send![d, setObject: v, forKey: k];
    }
}

pub(super) fn dict_get(d: &AnyObject, k: &NSString) -> Option<Retained<AnyObject>> {
    // SAFETY: NSDictionary objectForKey:.
    unsafe { msg_send![d, objectForKey: k] }
}

/// The font at the caret or the start of the selection.
pub fn current_font(ed: &Editor) -> Retained<NSFont> {
    let tv = &ed.text;
    let r = tv.selectedRange();
    if r.length > 0
        && let Some(st) = storage(ed)
        && let Some(f) = attr_at(&st, &k_font(), r.location)
        && let Ok(f) = f.downcast::<NSFont>()
    {
        return f;
    }
    let t = tv.typingAttributes();
    let from_typing = dict_get(&t, &k_font()).and_then(|f| f.downcast::<NSFont>().ok());
    from_typing.unwrap_or_else(|| body_font(BODY_SIZE))
}

pub(super) fn begin(ed: &Editor, r: NSRange) -> bool {
    ed.text.shouldChangeTextInRange_replacementString(r, None)
}

pub(super) fn done(ed: &Editor) {
    ed.text.didChangeText();
}

/// Runs `f` on the attribute `name` of each run in `r`, writing back what it returns (`None`
/// removes the attribute).
pub(super) fn map_runs(ed: &Editor, r: NSRange, name: &NSString, f: &dyn Fn(Option<Retained<AnyObject>>) -> Option<Retained<AnyObject>>) {
    let Some(st) = storage(ed) else { return };
    if r.length == 0 {
        return;
    }
    if !begin(ed, r) {
        return;
    }
    st.beginEditing();
    let mut i = r.location;
    let end = r.location + r.length;
    while i < end {
        let mut eff = NSRange::new(0, 0);
        // SAFETY: attribute lookup inside the string with an out range.
        let cur: Option<Retained<AnyObject>> = unsafe { msg_send![&*st, attribute: name, atIndex: i, effectiveRange: &mut eff as *mut NSRange] };
        let run_end = (eff.location + eff.length).min(end);
        let run = NSRange::new(i, run_end - i);
        match f(cur) {
            // SAFETY: setting or removing one attribute on a run.
            Some(v) => unsafe {
                let _: () = msg_send![&*st, addAttribute: name, value: &*v, range: run];
            },
            None => unsafe {
                let _: () = msg_send![&*st, removeAttribute: name, range: run];
            },
        }
        i = run_end.max(i + 1);
    }
    st.endEditing();
    done(ed);
}

/// Changes the font of the selection (or of what is typed next).
pub fn map_fonts(ed: &Editor, f: &dyn Fn(&NSFont) -> Retained<NSFont>) {
    let r = ed.text.selectedRange();
    if r.length == 0 {
        let t = typing(&ed.text);
        let cur = current_font(ed);
        let new = f(&cur);
        dict_set(&t, &k_font(), &new);
        set_typing(&ed.text, &t);
        super::toolbar::sync(ed);
        return;
    }
    map_runs(ed, r, &k_font(), &|cur| {
        let font = cur.and_then(|c| c.downcast::<NSFont>().ok()).unwrap_or_else(|| body_font(BODY_SIZE));
        Some(Retained::into_super(Retained::into_super(f(&font))))
    });
}

fn has_trait(font: &NSFont, t: NSFontTraitMask) -> bool {
    fm().traitsOfFont(font).contains(t)
}

pub fn is_bold(ed: &Editor) -> bool {
    has_trait(&current_font(ed), NSFontTraitMask::BoldFontMask)
}

pub fn is_italic(ed: &Editor) -> bool {
    has_trait(&current_font(ed), NSFontTraitMask::ItalicFontMask)
}

/// Bold or italic on, or off when it is already on.
pub fn toggle_trait(ed: &Editor, t: NSFontTraitMask) {
    let on = has_trait(&current_font(ed), t);
    map_fonts(ed, &|f| {
        let m = fm();
        if on { m.convertFont_toNotHaveTrait(f, t) } else { m.convertFont_toHaveTrait(f, t) }
    });
}

/// The selection's font size in points (the stored size is px).
pub fn font_size(ed: &Editor) -> f64 {
    (current_font(ed).pointSize() / PX * 2.0).round() / 2.0
}

pub fn set_font_size(ed: &Editor, size: f64) {
    let size = size.clamp(6.0, 200.0) * PX;
    map_fonts(ed, &|f| fm().convertFont_toSize(f, size));
}

pub fn set_family(ed: &Editor, family: &str) {
    let fam = NSString::from_str(family);
    map_fonts(ed, &|f| fm().convertFont_toFamily(f, &fam));
}

pub(super) fn number(v: isize) -> Retained<AnyObject> {
    Retained::into_super(Retained::into_super(NSNumber::new_isize(v))).into()
}

fn flag_on(ed: &Editor, name: &NSString) -> bool {
    let tv = &ed.text;
    let r = tv.selectedRange();
    let v = if r.length > 0 {
        storage(ed).and_then(|s| attr_at(&s, name, r.location))
    } else {
        let t = tv.typingAttributes();
        dict_get(&t, name)
    };
    v.and_then(|v| v.downcast::<NSNumber>().ok()).is_some_and(|n| n.integerValue() != 0)
}

pub fn is_underline(ed: &Editor) -> bool {
    flag_on(ed, &k_under())
}

pub fn is_strike(ed: &Editor) -> bool {
    flag_on(ed, &k_strike())
}

fn toggle_flag(ed: &Editor, name: &NSString) {
    let on = flag_on(ed, name);
    set_attr(ed, name, if on { None } else { Some(number(1)) });
}

pub fn toggle_underline(ed: &Editor) {
    toggle_flag(ed, &k_under());
}

pub fn toggle_strike(ed: &Editor) {
    toggle_flag(ed, &k_strike());
}

/// Sets (or, for `None`, removes) one attribute on the selection or the typing attributes.
pub(super) fn set_attr(ed: &Editor, name: &NSString, v: Option<Retained<AnyObject>>) {
    let r = ed.text.selectedRange();
    if r.length == 0 {
        let t = typing(&ed.text);
        match &v {
            Some(v) => dict_set(&t, name, v),
            // SAFETY: NSMutableDictionary removeObjectForKey:.
            None => unsafe {
                let _: () = msg_send![&*t, removeObjectForKey: name];
            },
        }
        set_typing(&ed.text, &t);
        super::toolbar::sync(ed);
        return;
    }
    map_runs(ed, r, name, &|_| v.clone());
}

pub fn set_text_color(ed: &Editor, c: Option<Retained<NSColor>>) {
    set_attr(ed, &k_fg(), c.map(|c| Retained::into_super(c).into()));
}

pub fn set_highlight(ed: &Editor, c: Option<Retained<NSColor>>) {
    set_attr(ed, &k_bg(), c.map(|c| Retained::into_super(c).into()));
}

// MARK: - Paragraph styles

pub(super) fn mutable_style(existing: Option<Retained<AnyObject>>) -> Retained<NSMutableParagraphStyle> {
    match existing {
        // SAFETY: the attribute is an NSParagraphStyle; its mutable copy is an NSMutableParagraphStyle.
        Some(s) => unsafe { msg_send![&*s, mutableCopy] },
        None => NSMutableParagraphStyle::new(),
    }
}

pub(super) fn default_style() -> Retained<NSMutableParagraphStyle> {
    let s = NSMutableParagraphStyle::new();
    s.setParagraphSpacing(0.0);
    s.setLineHeightMultiple(1.15);
    s
}

/// The text view's defaults for new text: the body font and paragraph style.
pub fn set_defaults(tv: &NSTextView) {
    let t = typing(tv);
    if dict_get(&t, &k_font()).is_none() {
        dict_set(&t, &k_font(), &body_font(BODY_SIZE));
    }
    if dict_get(&t, &k_para()).is_none() {
        dict_set(&t, &k_para(), &default_style());
    }
    set_typing(tv, &t);
    tv.setDefaultParagraphStyle(Some(&default_style().into_super()));
}

/// Applies `f` to the paragraph style of every paragraph the selection touches (and to the
/// style of what is typed next).
pub fn edit_paragraphs(ed: &Editor, f: &dyn Fn(&NSMutableParagraphStyle)) {
    let tv = &ed.text;
    let sel = tv.selectedRange();
    let pr = paragraph_range(tv, sel);
    if let Some(st) = storage(ed)
        && pr.length > 0
        && begin(ed, pr)
    {
        st.beginEditing();
        let mut i = pr.location;
        let end = pr.location + pr.length;
        while i < end {
            let p = paragraph_range(tv, NSRange::new(i, 0));
            let cur = attr_at(&st, &k_para(), i);
            let style = mutable_style(cur);
            f(&style);
            // SAFETY: setting the paragraph style attribute on a paragraph.
            unsafe {
                let _: () = msg_send![&*st, addAttribute: &*k_para(), value: &*style, range: p];
            }
            i = (p.location + p.length).max(i + 1);
        }
        st.endEditing();
        done(ed);
    }
    // What is typed next at an empty line (or at the end) follows.
    let t = typing(tv);
    let style = mutable_style(dict_get(&tv_typing_obj(tv), &k_para()));
    f(&style);
    dict_set(&t, &k_para(), &style);
    set_typing(tv, &t);
    super::toolbar::sync(ed);
}

pub(super) fn tv_typing_obj(tv: &NSTextView) -> Retained<AnyObject> {
    // SAFETY: the typing attributes dictionary as an object.
    unsafe { Retained::cast_unchecked(tv.typingAttributes()) }
}

pub fn set_alignment(ed: &Editor, a: NSTextAlignment) {
    edit_paragraphs(ed, &|s| s.setAlignment(a));
}

pub fn alignment(ed: &Editor) -> NSTextAlignment {
    paragraph_style_at(ed).map_or(NSTextAlignment::Left, |s| s.alignment())
}

pub fn set_line_spacing(ed: &Editor, multiple: f64) {
    edit_paragraphs(ed, &|s| s.setLineHeightMultiple(multiple));
}

pub fn line_spacing(ed: &Editor) -> f64 {
    paragraph_style_at(ed).map_or(1.15, |s| if s.lineHeightMultiple() == 0.0 { 1.0 } else { s.lineHeightMultiple() })
}

pub fn paragraph_style_at(ed: &Editor) -> Option<Retained<NSParagraphStyle>> {
    let tv = &ed.text;
    let r = tv.selectedRange();
    let s = storage(ed)?;
    let at = r.location.min(s.length().saturating_sub(1));
    let from_text = if s.length() > 0 && !(r.length == 0 && r.location == s.length() && ends_with_newline(&s)) {
        attr_at(&s, &k_para(), if r.length == 0 && r.location > 0 && r.location == s.length() { r.location - 1 } else { at })
    } else {
        None
    };
    let obj = from_text.or_else(|| dict_get(&tv_typing_obj(tv), &k_para()))?;
    obj.downcast::<NSParagraphStyle>().ok()
}

fn ends_with_newline(s: &NSTextStorage) -> bool {
    s.string().to_string().ends_with('\n')
}

// MARK: - Styles (Normal, Title, Heading 1-3)

/// A paragraph style of the style popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Normal,
    Title,
    Subtitle,
    Heading(u8),
}

impl Style {
    pub const ALL: [Style; 7] = [
        Style::Normal,
        Style::Title,
        Style::Subtitle,
        Style::Heading(1),
        Style::Heading(2),
        Style::Heading(3),
        Style::Heading(4),
    ];

    pub fn name(self) -> &'static str {
        match self {
            Style::Normal => "Normal text",
            Style::Title => "Title",
            Style::Subtitle => "Subtitle",
            Style::Heading(1) => "Heading 1",
            Style::Heading(2) => "Heading 2",
            Style::Heading(3) => "Heading 3",
            Style::Heading(_) => "Heading 4",
        }
    }

    /// Google Docs' size in points.
    pub fn pt(self) -> f64 {
        match self {
            Style::Normal => BODY_PT,
            Style::Title => 26.0,
            Style::Subtitle => 15.0,
            Style::Heading(1) => 20.0,
            Style::Heading(2) => 16.0,
            Style::Heading(3) => 14.0,
            Style::Heading(_) => 12.0,
        }
    }

    /// The stored font size (px).
    pub fn size(self) -> f64 {
        self.pt() * PX
    }

    /// Google's text colour for the style, if it has one.
    pub fn colour(self) -> Option<u32> {
        match self {
            Style::Subtitle | Style::Heading(4) => Some(0x666666),
            Style::Heading(3) => Some(0x434343),
            _ => None,
        }
    }

    /// (space before, space after) in points, as Google's defaults.
    fn spacing_pt(self) -> (f64, f64) {
        match self {
            Style::Normal => (0.0, 0.0),
            Style::Title => (0.0, 3.0),
            Style::Subtitle => (0.0, 16.0),
            Style::Heading(1) => (20.0, 6.0),
            Style::Heading(2) => (18.0, 6.0),
            Style::Heading(3) => (16.0, 4.0),
            Style::Heading(_) => (14.0, 4.0),
        }
    }

    /// The style a paragraph's first font (stored size, px) says it has. Weight does not matter:
    /// Google's headings are regular.
    pub fn of_font(size: f64) -> Style {
        Style::ALL
            .into_iter()
            .skip(1)
            .find(|s| (s.size() - size).abs() < 0.5)
            .unwrap_or(Style::Normal)
    }
}

/// A heading level (1 to 4) of a paragraph whose first font has stored size `size` (px), or 0.
pub fn heading_level(size: f64) -> u8 {
    match Style::of_font(size) {
        Style::Heading(n) => n,
        _ => 0,
    }
}

pub fn style_of_selection(ed: &Editor) -> Style {
    let f = current_font(ed);
    Style::of_font(f.pointSize())
}

pub fn set_style(ed: &Editor, style: Style) {
    let tv = &ed.text;
    let sel = tv.selectedRange();
    let pr = paragraph_range(tv, sel);
    let m = fm();
    let restyle = |f: &NSFont| {
        m.convertFont_toNotHaveTrait(&m.convertFont_toSize(f, style.size()), NSFontTraitMask::BoldFontMask)
    };
    if pr.length > 0 {
        map_runs(ed, pr, &k_font(), &|cur| {
            let font = cur.and_then(|c| c.downcast::<NSFont>().ok()).unwrap_or_else(|| body_font(BODY_SIZE));
            Some(Retained::into_super(Retained::into_super(restyle(&font))))
        });
    }
    let t = typing(tv);
    let cur = current_font(ed);
    dict_set(&t, &k_font(), &restyle(&cur));
    set_typing(tv, &t);
    // Google's grey for Subtitle and Heading 3/4; other styles drop only those greys.
    let is_default_grey = |c: &AnyObject| {
        // SAFETY: the foreground attribute is an NSColor; a catalogue colour (typed text carries the
        // system text colour) has no red component until it is converted to sRGB.
        unsafe {
            let space: Retained<AnyObject> = msg_send![objc2::class!(NSColorSpace), sRGBColorSpace];
            let rgb: Option<Retained<AnyObject>> = msg_send![c, colorUsingColorSpace: &*space];
            rgb.is_some_and(|rgb| {
                let r: f64 = msg_send![&*rgb, redComponent];
                [0x66, 0x43].contains(&((r * 255.0).round() as u32))
            })
        }
    };
    if pr.length > 0 {
        map_runs(ed, pr, &k_fg(), &|cur| match style.colour() {
            Some(c) => Some(Retained::into_super(Retained::into_super(super::header::hex(c)))),
            None => cur.filter(|c| !is_default_grey(c)),
        });
    }
    edit_paragraphs(ed, &|s| {
        let (before, after) = style.spacing_pt();
        s.setParagraphSpacingBefore(before * PX);
        s.setParagraphSpacing(after * PX);
    });
}

// MARK: - Lists

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Number,
}

fn list_kind(style: &NSParagraphStyle) -> Option<ListKind> {
    let lists = style.textLists();
    let first = lists.firstObject()?;
    let f = first.markerFormat().to_string();
    Some(if f.contains("decimal") || f.contains("alpha") || f.contains("roman") { ListKind::Number } else { ListKind::Bullet })
}

pub(super) fn kind_at(ed: &Editor, at: usize) -> Option<ListKind> {
    let s = storage(ed)?;
    let p = attr_at(&s, &k_para(), at)?.downcast::<NSParagraphStyle>().ok()?;
    list_kind(&p)
}

/// The list kind of the paragraph the caret is in.
pub fn list_kind_of_caret(ed: &Editor) -> Option<ListKind> {
    let r = paragraph_range(&ed.text, ed.text.selectedRange());
    if r.length == 0 {
        // An empty last line: its typing style.
        return dict_get(&tv_typing_obj(&ed.text), &k_para()).and_then(|p| p.downcast::<NSParagraphStyle>().ok()).and_then(|p| list_kind(&p));
    }
    kind_at(ed, r.location)
}

/// The length of a list marker at the start of `s` ("\t•\t", "\t12.\t"), 0 for none.
fn marker_len(s: &str) -> usize {
    let mut chars = s.chars();
    if chars.next() != Some('\t') {
        return 0;
    }
    let mut n = 1;
    for c in chars {
        n += c.len_utf16();
        if c == '\t' {
            return n;
        }
        if c == '\n' || n > 12 {
            return 0;
        }
    }
    0
}

pub(super) fn text_list(kind: ListKind) -> Retained<AnyObject> {
    let fmt = NSString::from_str(if kind == ListKind::Bullet { BULLET_FORMAT } else { NUMBER_FORMAT });
    // SAFETY: NSTextList initialiser with a marker format.
    unsafe {
        let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSTextList), alloc];
        msg_send![a, initWithMarkerFormat: &*fmt, options: 0usize]
    }
}

pub(super) fn apply_list_style(s: &NSMutableParagraphStyle, kind: Option<ListKind>, checklist: bool) {
    // SAFETY: NSMutableParagraphStyle setters.
    unsafe {
        match kind {
            Some(k) => {
                let arr = NSArray::from_retained_slice(&[text_list(k)]);
                let _: () = msg_send![s, setTextLists: &*arr];
                s.setFirstLineHeadIndent(0.0);
                s.setHeadIndent(36.0);
                let tabs = NSArray::from_retained_slice(&[tab_stop(18.0), tab_stop(36.0)]);
                let _: () = msg_send![s, setTabStops: &*tabs];
            }
            None => {
                let empty: Retained<NSArray<AnyObject>> = NSArray::new();
                let _: () = msg_send![s, setTextLists: &*empty];
                let _: () = msg_send![s, setTabStops: &*empty];
                s.setFirstLineHeadIndent(0.0);
                s.setHeadIndent(if checklist { 24.0 } else { 0.0 });
            }
        }
    }
}

fn tab_stop(at: f64) -> Retained<AnyObject> {
    // SAFETY: NSTextTab initialiser (left tab at a location).
    unsafe {
        let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSTextTab), alloc];
        msg_send![a, initWithType: 0usize, location: at]
    }
}

/// Makes the paragraph at `p` a list item of `kind` (its old marker replaced).
pub(super) fn set_list(ed: &Editor, st: &NSTextStorage, p: NSRange, kind: Option<ListKind>) {
    let text = st.string().to_string();
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let para = String::from_utf16_lossy(&utf16[p.location..(p.location + p.length).min(utf16.len())]);
    let old = marker_len(&para);
    let loc = p.location;
    if old > 0 {
        st.replaceCharactersInRange_withString(NSRange::new(loc, old), &NSString::from_str(""));
    }
    let style = mutable_style(attr_at(st, &k_para(), loc.min(st.length().saturating_sub(1))));
    apply_list_style(&style, kind, false);
    if let Some(k) = kind {
        let marker = if k == ListKind::Bullet { "\t\u{2022}\t" } else { "\t1.\t" };
        // The marker takes the paragraph's first font so it matches the text.
        let font = attr_at(st, &k_font(), loc.min(st.length().saturating_sub(1)));
        st.replaceCharactersInRange_withString(NSRange::new(loc, 0), &NSString::from_str(marker));
        let mlen = marker.encode_utf16().count();
        if let Some(f) = font {
            // SAFETY: font attribute on the marker.
            unsafe {
                let _: () = msg_send![st, addAttribute: &*k_font(), value: &*f, range: NSRange::new(loc, mlen)];
            }
        }
    }
    let now = paragraph_range(&ed.text, NSRange::new(p.location, 0));
    // SAFETY: paragraph style over the whole paragraph.
    unsafe {
        let _: () = msg_send![st, addAttribute: &*k_para(), value: &*style, range: now];
    }
}

/// Numbers every run of numbered paragraphs 1, 2, 3.
pub fn renumber(ed: &Editor) {
    let Some(st) = storage(ed) else { return };
    let text = st.string().to_string();
    let utf16: Vec<u16> = text.encode_utf16().collect();
    // Collect (marker range, wanted) pairs, then rewrite from the end.
    let mut wanted: Vec<(NSRange, String)> = Vec::new();
    let mut n = 0;
    let mut i = 0;
    while i < utf16.len() {
        let end = utf16[i..].iter().position(|c| *c == 10).map_or(utf16.len(), |p| i + p + 1);
        if kind_at(ed, i) == Some(ListKind::Number) {
            n += 1;
            let para = String::from_utf16_lossy(&utf16[i..end]);
            let m = marker_len(&para);
            if m > 0 {
                let fmt = attr_at(&st, &k_para(), i).and_then(|p| p.downcast::<NSParagraphStyle>().ok()).and_then(|p| p.textLists().firstObject()).map(|l| l.markerFormat().to_string()).unwrap_or_default();
                let want = format!("\t{}\t", number_marker(numbering_of(&fmt), n));
                if para[..para.char_indices().nth(m.min(para.chars().count())).map_or(para.len(), |x| x.0)] != want {
                    wanted.push((NSRange::new(i, m), want));
                }
            }
        } else {
            n = 0;
        }
        i = end;
    }
    if wanted.is_empty() {
        return;
    }
    st.beginEditing();
    for (r, w) in wanted.into_iter().rev() {
        let font = attr_at(&st, &k_font(), r.location);
        st.replaceCharactersInRange_withString(r, &NSString::from_str(&w));
        if let Some(f) = font {
            // SAFETY: font attribute on the new marker.
            unsafe {
                let _: () = msg_send![&*st, addAttribute: &*k_font(), value: &*f, range: NSRange::new(r.location, w.encode_utf16().count())];
            }
        }
    }
    st.endEditing();
}

/// Bullets or numbers on the selected paragraphs, or off when they already have that kind.
pub fn toggle_list(ed: &Editor, kind: ListKind) {
    let tv = &ed.text;
    let Some(st) = storage(ed) else { return };
    let sel = tv.selectedRange();
    let pr = paragraph_range(tv, sel);
    let all_same = pr.length > 0 && {
        let mut i = pr.location;
        let mut same = true;
        while i < pr.location + pr.length {
            if kind_at(ed, i) != Some(kind) {
                same = false;
            }
            let p = paragraph_range(tv, NSRange::new(i, 0));
            i = (p.location + p.length).max(i + 1);
        }
        same
    };
    let target = if all_same { None } else { Some(kind) };
    if pr.length == 0 {
        // An empty line: type the marker.
        begin(ed, NSRange::new(sel.location, 0));
        let marker = match target {
            Some(ListKind::Bullet) => "\t\u{2022}\t",
            Some(ListKind::Number) => "\t1.\t",
            None => "",
        };
        if !marker.is_empty() {
            st.replaceCharactersInRange_withString(NSRange::new(sel.location, 0), &NSString::from_str(marker));
        }
        let style = mutable_style(None);
        apply_list_style(&style, target, false);
        let p = paragraph_range(tv, NSRange::new(sel.location, 0));
        // SAFETY: style over the new line.
        unsafe {
            let _: () = msg_send![&*st, addAttribute: &*k_para(), value: &*style, range: p];
        }
        let t = typing(tv);
        dict_set(&t, &k_para(), &style);
        set_typing(tv, &t);
        done(ed);
        tv.setSelectedRange(NSRange::new(sel.location + marker.encode_utf16().count(), 0));
        return;
    }
    if !begin(ed, pr) {
        return;
    }
    st.beginEditing();
    // From the last paragraph back, so earlier offsets stay true.
    let mut starts = Vec::new();
    let mut i = pr.location;
    while i < pr.location + pr.length {
        let p = paragraph_range(tv, NSRange::new(i, 0));
        starts.push(p);
        i = (p.location + p.length).max(i + 1);
    }
    for p in starts.into_iter().rev() {
        set_list(ed, &st, p, target);
    }
    st.endEditing();
    renumber(ed);
    done(ed);
    let t = typing(tv);
    let style = mutable_style(dict_get(&tv_typing_obj(tv), &k_para()));
    apply_list_style(&style, target, false);
    dict_set(&t, &k_para(), &style);
    set_typing(tv, &t);
    super::toolbar::sync(ed);
}

// MARK: - Checklist

fn check_image(checked: bool) -> Retained<objc2_app_kit::NSImage> {
    use objc2_app_kit::{NSBezierPath, NSImage};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let block = block2::RcBlock::new(move |rect: NSRect| -> objc2::runtime::Bool {
        let inset = NSRect::new(NSPoint::new(rect.origin.x + 1.5, rect.origin.y + 1.5), NSSize::new(rect.size.width - 3.0, rect.size.height - 3.0));
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inset, 3.0, 3.0);
        if checked {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.10, 0.45, 0.42, 1.0).setFill();
            path.fill();
            let tick = NSBezierPath::bezierPath();
            tick.moveToPoint(NSPoint::new(rect.origin.x + 4.5, rect.origin.y + 8.5));
            tick.lineToPoint(NSPoint::new(rect.origin.x + 7.0, rect.origin.y + 5.5));
            tick.lineToPoint(NSPoint::new(rect.origin.x + 11.5, rect.origin.y + 11.5));
            tick.setLineWidth(1.8);
            NSColor::whiteColor().setStroke();
            tick.stroke();
        } else {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.45, 0.45, 0.48, 1.0).setStroke();
            path.setLineWidth(1.3);
            path.stroke();
        }
        objc2::runtime::Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(16.0, 16.0), false, &block)
}

fn png_of(img: &objc2_app_kit::NSImage) -> Option<Retained<objc2_foundation::NSData>> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    let tiff = img.TIFFRepresentation()?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff)?;
    // SAFETY: PNG representation of a bitmap.
    unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &objc2_foundation::NSDictionary::new()) }
}

/// An attachment holding the checkbox picture, named so it can be told from a pasted image.
fn check_attachment(checked: bool) -> Option<Retained<AnyObject>> {
    let data = png_of(&check_image(checked))?;
    let name = NSString::from_str(&format!("{CHECK_NAME}-{}.png", u8::from(checked)));
    // SAFETY: file wrapper and attachment initialisers.
    unsafe {
        let fw: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSFileWrapper), alloc];
        let fw: Retained<AnyObject> = msg_send![fw, initRegularFileWithContents: &*data];
        let _: () = msg_send![&*fw, setPreferredFilename: &*name];
        let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSTextAttachment), alloc];
        let a: Retained<AnyObject> = msg_send![a, initWithFileWrapper: &*fw];
        // Sit on the baseline like a letter.
        let _: () = msg_send![&*a, setBounds: objc2_foundation::NSRect::new(objc2_foundation::NSPoint::new(0.0, -3.0), objc2_foundation::NSSize::new(16.0, 16.0))];
        Some(a)
    }
}

fn attachment_string(a: &AnyObject) -> Retained<NSAttributedString> {
    // SAFETY: NSAttributedString attachment constructor.
    unsafe { msg_send![objc2::class!(NSAttributedString), attributedStringWithAttachment: a] }
}

fn check_state_at(st: &NSTextStorage, at: usize) -> Option<bool> {
    let a = attr_at(st, &k_attach(), at)?;
    // SAFETY: NSTextAttachment fileWrapper.preferredFilename.
    let name: Option<Retained<NSString>> = unsafe {
        let fw: Option<Retained<AnyObject>> = msg_send![&*a, fileWrapper];
        fw.and_then(|fw| msg_send![&*fw, preferredFilename])
    };
    let n = name?.to_string();
    n.strip_prefix(CHECK_NAME).map(|rest| rest.starts_with("-1"))
}

/// Whether the paragraph at `at` starts with a checkbox: its state.
pub fn check_in_paragraph(ed: &Editor, at: usize) -> Option<bool> {
    let st = storage(ed)?;
    let p = paragraph_range(&ed.text, NSRange::new(at, 0));
    if p.length == 0 {
        return None;
    }
    check_state_at(&st, p.location)
}

pub fn is_checklist(ed: &Editor) -> bool {
    let r = paragraph_range(&ed.text, ed.text.selectedRange());
    check_in_paragraph(ed, r.location).is_some()
}

fn insert_check(ed: &Editor, st: &NSTextStorage, at: usize, checked: bool) -> usize {
    let Some(a) = check_attachment(checked) else { return 0 };
    let s = attachment_string(&a);
    let m = objc2_foundation::NSMutableAttributedString::initWithAttributedString(objc2_foundation::NSMutableAttributedString::alloc(), &s);
    m.appendAttributedString(&NSAttributedString::initWithString(NSAttributedString::alloc(), &NSString::from_str(" ")));
    let font = attr_at(st, &k_font(), at.min(st.length().saturating_sub(1))).unwrap_or_else(|| Retained::into_super(Retained::into_super(body_font(BODY_SIZE))));
    // SAFETY: font over the checkbox and its space.
    unsafe {
        let _: () = msg_send![&*m, addAttribute: &*k_font(), value: &*font, range: NSRange::new(0, 2)];
    }
    let _ = ed;
    st.insertAttributedString_atIndex(&m, at);
    2
}

/// A checkbox at the start of each selected paragraph, or off when they all have one.
pub fn toggle_checklist(ed: &Editor) {
    let tv = &ed.text;
    let Some(st) = storage(ed) else { return };
    let sel = tv.selectedRange();
    let pr = paragraph_range(tv, sel);
    let mut paras = Vec::new();
    let mut i = pr.location;
    loop {
        let p = paragraph_range(tv, NSRange::new(i, 0));
        paras.push(p);
        i = p.location + p.length;
        if i >= pr.location + pr.length || p.length == 0 {
            break;
        }
    }
    let all = paras.iter().all(|p| p.length > 0 && check_state_at(&st, p.location).is_some());
    if !begin(ed, NSRange::new(pr.location, pr.length)) {
        return;
    }
    st.beginEditing();
    for p in paras.iter().rev() {
        if all {
            // Remove the box and its space.
            if p.length >= 2 {
                st.deleteCharactersInRange(NSRange::new(p.location, 2));
            }
            let np = paragraph_range(tv, NSRange::new(p.location, 0));
            let style = mutable_style(attr_at(&st, &k_para(), np.location.min(st.length().saturating_sub(1))));
            apply_list_style(&style, None, false);
            if np.length > 0 {
                // SAFETY: style over the paragraph.
                unsafe {
                    let _: () = msg_send![&*st, addAttribute: &*k_para(), value: &*style, range: np];
                }
            }
        } else {
            if p.length > 0 && kind_at(ed, p.location).is_some() {
                set_list(ed, &st, *p, None);
            }
            insert_check(ed, &st, p.location, false);
            let np = paragraph_range(tv, NSRange::new(p.location, 0));
            let style = mutable_style(attr_at(&st, &k_para(), np.location.min(st.length().saturating_sub(1))));
            apply_list_style(&style, None, true);
            // SAFETY: style over the paragraph.
            unsafe {
                let _: () = msg_send![&*st, addAttribute: &*k_para(), value: &*style, range: np];
            }
        }
    }
    st.endEditing();
    done(ed);
    let t = typing(tv);
    let style = mutable_style(dict_get(&tv_typing_obj(tv), &k_para()));
    apply_list_style(&style, None, !all);
    dict_set(&t, &k_para(), &style);
    set_typing(tv, &t);
    super::toolbar::sync(ed);
}

/// A click on the checkbox at `at`: ticks or unticks it and strikes the rest of the line.
pub fn toggle_check_at(ed: &Editor, at: usize) {
    let Some(st) = storage(ed) else { return };
    let Some(on) = check_state_at(&st, at) else { return };
    let p = paragraph_range(&ed.text, NSRange::new(at, 0));
    if !begin(ed, p) {
        return;
    }
    st.beginEditing();
    if let Some(a) = check_attachment(!on) {
        let s = attachment_string(&a);
        let m = objc2_foundation::NSMutableAttributedString::initWithAttributedString(objc2_foundation::NSMutableAttributedString::alloc(), &s);
        if let Some(f) = attr_at(&st, &k_font(), at) {
            // SAFETY: font on the new box.
            unsafe {
                let _: () = msg_send![&*m, addAttribute: &*k_font(), value: &*f, range: NSRange::new(0, 1)];
            }
        }
        st.replaceCharactersInRange_withAttributedString(NSRange::new(at, 1), &m);
    }
    let rest_start = at + 2;
    let rest_end = p.location + p.length;
    let rest_end = if rest_end > rest_start && st.string().to_string().encode_utf16().nth(rest_end - 1) == Some(10) { rest_end - 1 } else { rest_end };
    if rest_end > rest_start {
        let r = NSRange::new(rest_start, rest_end - rest_start);
        // SAFETY: strike-through and grey on the finished item.
        unsafe {
            if on {
                let _: () = msg_send![&*st, removeAttribute: &*k_strike(), range: r];
                let _: () = msg_send![&*st, removeAttribute: &*k_fg(), range: r];
            } else {
                let _: () = msg_send![&*st, addAttribute: &*k_strike(), value: &*number(1), range: r];
                let grey: Retained<AnyObject> = Retained::into_super(NSColor::colorWithSRGBRed_green_blue_alpha(0.5, 0.5, 0.52, 1.0)).into();
                let _: () = msg_send![&*st, addAttribute: &*k_fg(), value: &*grey, range: r];
            }
        }
    }
    st.endEditing();
    done(ed);
}

/// Whether the paragraph's checkbox is ticked, for tests: the states of every checkbox.
pub fn check_states(ed: &Editor) -> Vec<bool> {
    let Some(st) = storage(ed) else { return Vec::new() };
    (0..st.length()).filter_map(|i| check_state_at(&st, i)).collect()
}

// MARK: - Import and export copies

/// An imported text made editable like the editor's own: checklist items (a "check" list with
/// `export::CHECKED_ATTR`) become the editor's clickable boxes.
pub fn from_import(attr: &NSAttributedString) -> Retained<NSAttributedString> {
    use super::export::CHECKED_ATTR;
    // SAFETY: NSTextStorage is an NSMutableAttributedString; this is its inherited initialiser.
    let st: Retained<NSTextStorage> = unsafe { msg_send![NSTextStorage::alloc(), initWithAttributedString: attr] };
    let ns = st.string();
    let mut paras = Vec::new();
    let mut i = 0;
    while i < ns.length() {
        let r = ns.paragraphRangeForRange(NSRange::new(i, 0));
        if r.length == 0 {
            break;
        }
        paras.push(r);
        i = r.location + r.length;
    }
    for r in paras.iter().rev() {
        let mut r = *r;
        let Some(p) = attr_at(&st, &k_para(), r.location).and_then(|p| p.downcast::<NSParagraphStyle>().ok()) else { continue };
        let is_check = p.textLists().firstObject().is_some_and(|l| l.markerFormat().to_string().contains("check"));
        let mut checked = attr_at(&st, &NSString::from_str(CHECKED_ATTR), r.location)
            .and_then(|n| n.downcast::<NSNumber>().ok())
            .is_some_and(|n| n.integerValue() > 0);
        // A Word checklist reads back as plain text starting with the box glyph and a space.
        let head: Vec<u16> = ns.substringWithRange(NSRange::new(r.location, r.length.min(2))).to_string().encode_utf16().collect();
        let glyph = !is_check && head.len() == 2 && head[1] == 0x20 && matches!(head[0], 0x2610 | 0x2611);
        if !is_check && !glyph {
            continue;
        }
        if glyph {
            checked = head[0] == 0x2611;
            st.deleteCharactersInRange(NSRange::new(r.location, 2));
            r.length -= 2;
        }
        let style = mutable_style(Some(Retained::into_super(p).into()));
        apply_list_style(&style, None, true);
        let Some(a) = check_attachment(checked) else { continue };
        let m = objc2_foundation::NSMutableAttributedString::initWithAttributedString(objc2_foundation::NSMutableAttributedString::alloc(), &attachment_string(&a));
        m.appendAttributedString(&NSAttributedString::initWithString(NSAttributedString::alloc(), &NSString::from_str(" ")));
        let font = attr_at(&st, &k_font(), r.location);
        // SAFETY: font and paragraph style over the box and its space, then over the line.
        unsafe {
            if let Some(f) = &font {
                let _: () = msg_send![&*m, addAttribute: &*k_font(), value: &**f, range: NSRange::new(0, 2)];
            }
            let _: () = msg_send![&*st, addAttribute: &*k_para(), value: &*style, range: r];
        }
        st.insertAttributedString_atIndex(&m, r.location);
    }
    NSAttributedString::initWithAttributedString(NSAttributedString::alloc(), &st)
}

// MARK: - Export copy

/// A copy of `attr` ready for the exporters: each heading carries its level
/// (`export::HEADING_ATTR`), and each checklist line loses its box picture and becomes a
/// "check" list item carrying `export::CHECKED_ATTR`. The saved file is never touched.
pub fn export_copy(attr: &NSAttributedString) -> Retained<NSAttributedString> {
    use super::export::{CHECKED_ATTR, HEADING_ATTR};
    // SAFETY: NSTextStorage is an NSMutableAttributedString; this is its inherited initialiser.
    let st: Retained<NSTextStorage> = unsafe { msg_send![NSTextStorage::alloc(), initWithAttributedString: attr] };
    let ns = st.string();
    let mut paras = Vec::new();
    let mut i = 0;
    while i < ns.length() {
        let r = ns.paragraphRangeForRange(NSRange::new(i, 0));
        if r.length == 0 {
            break;
        }
        paras.push(r);
        i = r.location + r.length;
    }
    for r in paras.iter().rev() {
        let mut r = *r;
        let checked = check_state_at(&st, r.location);
        if checked.is_some() {
            let n = if r.length >= 2 { 2 } else { r.length };
            st.deleteCharactersInRange(NSRange::new(r.location, n));
            r.length -= n;
            if r.length == 0 {
                continue;
            }
        }
        if checked.is_none() {
            let font = attr_at(&st, &k_font(), r.location).and_then(|f| f.downcast::<NSFont>().ok());
            let level = font.map_or(0, |f| heading_level(f.pointSize()));
            if level > 0 {
                // SAFETY: a custom NSNumber attribute over the paragraph.
                unsafe {
                    let _: () = msg_send![&*st, addAttribute: &*NSString::from_str(HEADING_ATTR), value: &*number(isize::from(level)), range: r];
                }
            }
        } else {
            let style = mutable_style(attr_at(&st, &k_para(), r.location));
            // SAFETY: a "check" marker list, and the checked flag, over the paragraph.
            unsafe {
                let list: Retained<AnyObject> = {
                    let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSTextList), alloc];
                    msg_send![a, initWithMarkerFormat: &*NSString::from_str("{check}"), options: 0usize]
                };
                let arr = NSArray::from_retained_slice(&[list]);
                let _: () = msg_send![&*style, setTextLists: &*arr];
                let _: () = msg_send![&*st, addAttribute: &*k_para(), value: &*style, range: r];
                let _: () = msg_send![&*st, addAttribute: &*NSString::from_str(CHECKED_ATTR), value: &*number(isize::from(checked == Some(true))), range: r];
            }
        }
    }
    NSAttributedString::initWithAttributedString(NSAttributedString::alloc(), &st)
}

// MARK: - Links, images, tables

/// Links the selection (or inserts the address as text and links that).
pub fn set_link(ed: &Editor, url: &str) {
    let url = url.trim();
    if url.is_empty() {
        return;
    }
    let with_scheme = if url.contains("://") || url.starts_with("mailto:") { url.to_owned() } else { format!("https://{url}") };
    let Some(nsurl) = NSURL::URLWithString(&NSString::from_str(&with_scheme)) else { return };
    let tv = &ed.text;
    let mut r = tv.selectedRange();
    if r.length == 0 {
        let at = r.location;
        let len = with_scheme.encode_utf16().count();
        if !begin(ed, NSRange::new(at, 0)) {
            return;
        }
        if let Some(st) = storage(ed) {
            st.replaceCharactersInRange_withString(NSRange::new(at, 0), &NSString::from_str(&with_scheme));
        }
        done(ed);
        r = NSRange::new(at, len);
    }
    let obj: Retained<AnyObject> = Retained::into_super(Retained::into_super(nsurl));
    map_runs(ed, r, &k_link(), &|_| Some(obj.clone()));
}

/// The link at the selection, for the link sheet's initial text.
pub fn link_at_selection(ed: &Editor) -> String {
    let r = ed.text.selectedRange();
    let Some(st) = storage(ed) else { return String::new() };
    attr_at(&st, &k_link(), r.location)
        .map(|l| {
            // SAFETY: NSURL or NSString both answer `description`.
            let d: Retained<NSString> = unsafe { msg_send![&*l, description] };
            d.to_string()
        })
        .unwrap_or_default()
}

/// A click on a link opens a tab.
pub fn open_link(ed: &Editor, link: &AnyObject) -> bool {
    // SAFETY: NSURL or NSString both answer `description`.
    let d: Retained<NSString> = unsafe { msg_send![link, description] };
    if open_heading(ed, &d.to_string()) {
        return true;
    }
    let Ok(url) = url::Url::parse(&d.to_string()) else { return true };
    if matches!(url.scheme(), "http" | "https" | "mailto")
        && let Some(b) = crate::features::window::find(ed.window)
    {
        b.open_tab(url);
    }
    true
}

/// Redraws `path` as a PNG no larger than `max` pixels on its long side.
pub fn load_image_png(path: &std::path::Path, max: f64, show_width: f64) -> Option<(Retained<objc2_foundation::NSData>, f64, f64)> {
    use objc2_app_kit::NSImage;
    let img = NSImage::initByReferencingFile(NSImage::alloc(), &NSString::from_str(&path.to_string_lossy()))?;
    // SAFETY: representations' pixel sizes.
    let (pw, ph): (f64, f64) = unsafe {
        let reps = img.representations();
        let first = reps.firstObject()?;
        let w: isize = msg_send![&*first, pixelsWide];
        let h: isize = msg_send![&*first, pixelsHigh];
        (w as f64, h as f64)
    };
    if pw < 1.0 || ph < 1.0 {
        return None;
    }
    // No wider than the text column either: the file is shown at its pixel size.
    let scale = (max / pw.max(ph)).min(show_width / pw).min(1.0);
    let (w, h) = ((pw * scale).round().max(1.0), (ph * scale).round().max(1.0));
    // SAFETY: an RGBA bitmap, the image drawn into it, saved as PNG.
    unsafe {
        let rep: Retained<AnyObject> = {
            let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSBitmapImageRep), alloc];
            msg_send![a,
                initWithBitmapDataPlanes: std::ptr::null_mut::<*mut u8>(),
                pixelsWide: w as isize, pixelsHigh: h as isize,
                bitsPerSample: 8isize, samplesPerPixel: 4isize,
                hasAlpha: true, isPlanar: false,
                colorSpaceName: &*NSString::from_str("NSDeviceRGBColorSpace"),
                bytesPerRow: 0isize, bitsPerPixel: 0isize]
        };
        let ctx: Option<Retained<AnyObject>> = msg_send![objc2::class!(NSGraphicsContext), graphicsContextWithBitmapImageRep: &*rep];
        let ctx = ctx?;
        let _: () = msg_send![objc2::class!(NSGraphicsContext), saveGraphicsState];
        let _: () = msg_send![objc2::class!(NSGraphicsContext), setCurrentContext: &*ctx];
        let dst = objc2_foundation::NSRect::new(objc2_foundation::NSPoint::ZERO, objc2_foundation::NSSize::new(w, h));
        let src = objc2_foundation::NSRect::ZERO;
        let _: () = msg_send![&*img, drawInRect: dst, fromRect: src, operation: 2usize, fraction: 1.0f64];
        let _: () = msg_send![objc2::class!(NSGraphicsContext), restoreGraphicsState];
        // The picture's size in points: as wide as the column at most, so the page shows it fit.
        let shown = show_width.min(w);
        let _: () = msg_send![&*rep, setSize: objc2_foundation::NSSize::new(shown, h * shown / w)];
        let data: Option<Retained<objc2_foundation::NSData>> =
            msg_send![&*rep, representationUsingType: 4usize, properties: &*objc2_foundation::NSDictionary::<NSString, AnyObject>::new()];
        Some((data?, w, h))
    }
}

/// Inserts a picture (a PNG file wrapper attachment) at the caret, scaled to fit the page.
pub fn insert_image(ed: &Editor, path: &std::path::Path) -> bool {
    let Some((data, w, h)) = load_image_png(path, 1600.0, super::editor::PAGE_WIDTH - 144.0) else { return false };
    let name = path.file_stem().map_or_else(|| "image".into(), |s| s.to_string_lossy().into_owned());
    // SAFETY: file wrapper and attachment initialisers.
    let a: Retained<AnyObject> = unsafe {
        let fw: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSFileWrapper), alloc];
        let fw: Retained<AnyObject> = msg_send![fw, initRegularFileWithContents: &*data];
        let _: () = msg_send![&*fw, setPreferredFilename: &*NSString::from_str(&format!("{name}.png"))];
        let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSTextAttachment), alloc];
        let a: Retained<AnyObject> = msg_send![a, initWithFileWrapper: &*fw];
        // Fit the text column (the page less its margins), keeping the shape.
        let max_w = (super::editor::PAGE_WIDTH - 144.0).min(w);
        let (dw, dh) = (max_w, h * max_w / w);
        let _: () = msg_send![&*a, setBounds: objc2_foundation::NSRect::new(objc2_foundation::NSPoint::ZERO, objc2_foundation::NSSize::new(dw, dh))];
        a
    };
    let s = attachment_string(&a);
    let r = ed.text.selectedRange();
    if !begin(ed, r) {
        return false;
    }
    if let Some(st) = storage(ed) {
        st.replaceCharactersInRange_withAttributedString(r, &s);
    }
    ed.fit_width.set(0.0);
    done(ed);
    true
}

/// Sizes every picture to its own size or the text column, whichever is narrower, keeping its
/// shape (the checkbox pictures keep theirs). Called when the column changes width.
pub fn fit_images(tv: &NSTextView, column: f64) {
    let (Some(st), Some(layout)) = (storage_of_view(tv), layout_of_view(tv)) else { return };
    let mut i = 0;
    while i < st.length() {
        let mut range = NSRange::new(0, 0);
        // SAFETY: attribute lookup inside the string; `range` is a valid out pointer.
        let a: Option<Retained<AnyObject>> = unsafe { msg_send![&*st, attribute: &*k_attach(), atIndex: i, effectiveRange: &mut range as *mut NSRange] };
        i = range.location + range.length.max(1);
        let Some(a) = a else { continue };
        // SAFETY: NSTextAttachment fileWrapper, its bytes as an NSImage, then the attachment's bounds.
        unsafe {
            let fw: Option<Retained<AnyObject>> = msg_send![&*a, fileWrapper];
            let Some(fw) = fw else { continue };
            let name: Option<Retained<NSString>> = msg_send![&*fw, preferredFilename];
            if name.is_some_and(|n| n.to_string().starts_with(CHECK_NAME)) {
                continue;
            }
            let data: Option<Retained<objc2_foundation::NSData>> = msg_send![&*fw, regularFileContents];
            let Some(data) = data else { continue };
            let Some(img) = objc2_app_kit::NSImage::initWithData(objc2_app_kit::NSImage::alloc(), &data) else { continue };
            let size = img.size();
            if size.width < 1.0 || size.height < 1.0 {
                continue;
            }
            let k = (column / size.width).min(super::editor::TEXT_HEIGHT / size.height).min(1.0);
            let fit = objc2_foundation::NSSize::new((size.width * k).floor(), (size.height * k).floor());
            // The attachment cell draws the image at the image's own size, so the image is resized too.
            img.setSize(fit);
            let _: () = msg_send![&*a, setImage: &*img];
            let _: () = msg_send![&*a, setBounds: objc2_foundation::NSRect::new(objc2_foundation::NSPoint::ZERO, fit)];
            layout.invalidateLayoutForCharacterRange_actualCharacterRange(range, std::ptr::null_mut());
        }
    }
}

/// Every picture's bounds width, for tests.
pub fn image_widths(ed: &Editor) -> Vec<f64> {
    let Some(st) = storage(ed) else { return vec![] };
    (0..st.length())
        .filter_map(|i| {
            let a = attr_at(&st, &k_attach(), i)?;
            // SAFETY: NSTextAttachment bounds and file name.
            unsafe {
                let fw: Option<Retained<AnyObject>> = msg_send![&*a, fileWrapper];
                let name: Option<Retained<NSString>> = fw.and_then(|f| msg_send![&*f, preferredFilename]);
                if name.is_some_and(|n| n.to_string().starts_with(CHECK_NAME)) {
                    return None;
                }
                let b: objc2_foundation::NSRect = msg_send![&*a, bounds];
                Some(b.size.width)
            }
        })
        .collect()
}

/// The first table cell's (border width, whether its border has a colour) in the text, for tests.
pub fn table_border(ed: &Editor) -> Option<(f64, bool)> {
    let st = storage(ed)?;
    (0..st.length()).find_map(|i| {
        let p = attr_at(&st, &k_para(), i)?.downcast::<NSParagraphStyle>().ok()?;
        let b = p.textBlocks().firstObject()?;
        // SAFETY: NSTextBlock border width and colour of the top edge (0 is NSRectEdgeMinX .. any edge).
        unsafe {
            let w: f64 = msg_send![&*b, widthForLayer: 0isize, edge: 1usize];
            let c: Option<Retained<AnyObject>> = msg_send![&*b, borderColorForEdge: 1usize];
            Some((w, c.is_some()))
        }
    })
}

/// The cells of a table as paragraphs: one `"\n"`-ended cell per (row, column), with the bordered
/// text block of its place. `cells[r][c]` is the cell's text, or empty.
fn table_attr(font: &NSFont, rows: usize, cols: usize, cells: &[Vec<Option<Retained<NSAttributedString>>>]) -> Retained<objc2_foundation::NSMutableAttributedString> {
    let out = objc2_foundation::NSMutableAttributedString::new();
    // SAFETY: NSTextTable and NSTextTableBlock configuration.
    unsafe {
        let table: Retained<AnyObject> = msg_send![objc2::class!(NSTextTable), new];
        let _: () = msg_send![&*table, setNumberOfColumns: cols];
        let grey = NSColor::colorWithSRGBRed_green_blue_alpha(0.72, 0.72, 0.75, 1.0);
        for r in 0..rows {
            for c in 0..cols {
                let block: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSTextTableBlock), alloc];
                let block: Retained<AnyObject> = msg_send![block, initWithTable: &*table, startingRow: r, rowSpan: 1usize, startingColumn: c, columnSpan: 1usize];
                let _: () = msg_send![&*block, setBorderColor: &*grey];
                // Border 1 pt (layer 0), padding 6 pt (layer -1), width an equal share.
                for edge in 0usize..4 {
                    let _: () = msg_send![&*block, setBorderColor: &*grey, forEdge: edge];
                    let _: () = msg_send![&*block, setWidth: 1.0f64, type: 0usize, forLayer: 0isize, edge: edge];
                    let _: () = msg_send![&*block, setWidth: 6.0f64, type: 0usize, forLayer: -1isize, edge: edge];
                }
                let _: () = msg_send![&*block, setValue: 100.0 / cols as f64, type: 1usize, forDimension: 0usize];
                let style = default_style();
                style.setParagraphSpacing(0.0);
                let blocks = NSArray::from_retained_slice(&[block]);
                let _: () = msg_send![&*style, setTextBlocks: &*blocks];
                let f: Retained<AnyObject> = Retained::cast_unchecked(font.retain());
                let p: Retained<AnyObject> = Retained::cast_unchecked(style.clone());
                let d = objc2_foundation::NSDictionary::from_retained_objects(&[&*k_font(), &*k_para()], &[f, p.clone()]);
                let cell = objc2_foundation::NSMutableAttributedString::initWithString_attributes(objc2_foundation::NSMutableAttributedString::alloc(), &NSString::from_str("\n"), Some(&d));
                if let Some(Some(text)) = cells.get(r).and_then(|row| row.get(c)) {
                    cell.insertAttributedString_atIndex(text, 0);
                    let whole = NSRange::new(0, cell.length());
                    let _: () = msg_send![&*cell, addAttribute: &*k_para(), value: &*p, range: whole];
                }
                out.appendAttributedString(&cell);
            }
        }
    }
    out
}

/// A `rows` x `cols` table of bordered cells at the caret.
pub fn insert_table(ed: &Editor, rows: usize, cols: usize) {
    let Some(st) = storage(ed) else { return };
    let tv = &ed.text;
    let sel = tv.selectedRange();
    let font = current_font(ed);
    let out = table_attr(&font, rows, cols, &[]);
    // A plain line after it to type in.
    // SAFETY: attribute dictionary of a font and a paragraph style.
    let tail = unsafe {
        let f: Retained<AnyObject> = Retained::cast_unchecked(font.clone());
        let p: Retained<AnyObject> = Retained::cast_unchecked(default_style());
        let d = objc2_foundation::NSDictionary::from_retained_objects(&[&*k_font(), &*k_para()], &[f, p]);
        NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str("\n"), Some(&d))
    };
    out.appendAttributedString(&tail);
    // Start on a line of its own.
    let text = st.string().to_string();
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let at_line_start = sel.location == 0 || utf16.get(sel.location - 1) == Some(&10);
    if !begin(ed, sel) {
        return;
    }
    let mut at = sel.location;
    if !at_line_start {
        st.replaceCharactersInRange_withString(sel, &NSString::from_str("\n"));
        at += 1;
    } else if sel.length > 0 {
        st.deleteCharactersInRange(sel);
    }
    st.insertAttributedString_atIndex(&out, at);
    done(ed);
    tv.setSelectedRange(NSRange::new(at, 0));
}

// MARK: - Markdown shortcuts and Return in lists

/// What a Markdown marker typed at the start of a line turns into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Heading(u8),
    Bullet,
    Number,
    Check,
}

/// The trigger for the text before a typed space (`#`, `##`, `###`, `-`, `*`, `1.`, `[]`).
pub fn trigger_for(prefix: &str) -> Option<Trigger> {
    Some(match prefix {
        "#" => Trigger::Heading(1),
        "##" => Trigger::Heading(2),
        "###" => Trigger::Heading(3),
        "-" | "*" => Trigger::Bullet,
        "1." => Trigger::Number,
        "[]" => Trigger::Check,
        _ => return None,
    })
}

/// Typing a space after a lower-case word that opens a sentence capitalises it (when switched on).
fn capitalise_sentence(ed: &Editor, at: usize) {
    if !super::header::gmenus::pref(&ed.cx, "capitalise") {
        return;
    }
    let tv = &ed.text;
    let p = paragraph_range(tv, NSRange::new(at, 0));
    if at <= p.location {
        return;
    }
    let before = tv.string().substringWithRange(NSRange::new(p.location, at - p.location)).to_string();
    let Some(i) = super::header::gmenus::sentence_start_word(&before) else { return };
    let Some(c) = before.chars().nth(i) else { return };
    let upper: String = c.to_uppercase().collect();
    if upper.encode_utf16().count() != c.len_utf16() {
        return;
    }
    let loc = p.location + before.chars().take(i).map(char::len_utf16).sum::<usize>();
    let r = NSRange::new(loc, c.len_utf16());
    if let Some(st) = storage(ed)
        && begin(ed, r)
    {
        st.replaceCharactersInRange_withString(r, &NSString::from_str(&upper));
        done(ed);
    }
}

/// Called before a change; true means the change was handled here and must not happen.
pub fn before_typing(ed: &Editor, range: NSRange, replacement: Option<&str>) -> bool {
    if replacement != Some(" ") || range.length != 0 {
        return false;
    }
    capitalise_sentence(ed, range.location);
    if !super::header::gmenus::pref(&ed.cx, "lists") {
        return false;
    }
    let tv = &ed.text;
    let p = paragraph_range(tv, NSRange::new(range.location, 0));
    if range.location <= p.location {
        return false;
    }
    let s = tv.string();
    let prefix = s.substringWithRange(NSRange::new(p.location, range.location - p.location)).to_string();
    let Some(trigger) = trigger_for(&prefix) else { return false };
    // Not when the paragraph is already a list item or a table cell's content only.
    let Some(st) = storage(ed) else { return false };
    if !begin(ed, NSRange::new(p.location, range.location - p.location)) {
        return false;
    }
    st.deleteCharactersInRange(NSRange::new(p.location, range.location - p.location));
    done(ed);
    tv.setSelectedRange(NSRange::new(p.location, 0));
    match trigger {
        Trigger::Heading(n) => set_style(ed, Style::Heading(n)),
        Trigger::Bullet => toggle_list(ed, ListKind::Bullet),
        Trigger::Number => toggle_list(ed, ListKind::Number),
        Trigger::Check => toggle_checklist(ed),
    }
    true
}

/// `insertNewline:` in a list or checklist continues it (or ends it on an empty item); after a
/// heading the next line is normal text. True when handled.
pub fn command(ed: &Editor, command: Sel) -> bool {
    if command != sel!(insertNewline:) {
        return false;
    }
    let tv = &ed.text;
    let sel = tv.selectedRange();
    let p = paragraph_range(tv, NSRange::new(sel.location, 0));
    let Some(st) = storage(ed) else { return false };
    let text = st.string().to_string();
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let para = String::from_utf16_lossy(&utf16[p.location.min(utf16.len())..(p.location + p.length).min(utf16.len())]);
    let content = para.trim_end_matches('\n');
    // A checklist item.
    if let Some(on) = check_in_paragraph(ed, p.location) {
        let _ = on;
        let rest: String = content.chars().skip(2).collect();
        if rest.trim().is_empty() {
            toggle_checklist(ed);
            return true;
        }
        // Split here: a fresh unchecked item follows.
        // SAFETY: the text views own newline command.
        unsafe { tv.insertNewline(None) };
        let np = paragraph_range(tv, tv.selectedRange());
        if np.length == 0 || check_in_paragraph(ed, np.location).is_none() {
            toggle_checklist(ed);
        }
        return true;
    }
    match list_kind_of_caret(ed) {
        Some(kind) => {
            let m = marker_len(content);
            if content.chars().count() <= m.max(1) && sel.location >= p.location + p.length.saturating_sub(1) {
                // An empty item ends the list.
                toggle_list(ed, kind);
                return true;
            }
            // SAFETY: the text views own newline command.
        unsafe { tv.insertNewline(None) };
            let cur = tv.selectedRange();
            let np = paragraph_range(tv, NSRange::new(cur.location, 0));
            let has_marker = {
                let s = st.string().to_string();
                let u: Vec<u16> = s.encode_utf16().collect();
                marker_len(&String::from_utf16_lossy(&u[np.location.min(u.len())..(np.location + np.length).min(u.len())])) > 0
            };
            if !has_marker {
                let marker = if kind == ListKind::Bullet { "\t\u{2022}\t" } else { "\t1.\t" };
                // SAFETY: NSTextInputClient insertText:replacementRange: with "no range".
                unsafe {
                    let _: () = msg_send![&**tv, insertText: &*NSString::from_str(marker), replacementRange: NSRange::new(NOT_FOUND, 0)];
                }
            }
            renumber(ed);
            true
        }
        None => {
            // After a heading or title the next line is normal text.
            let style = style_of_selection(ed);
            if style != Style::Normal && sel.location >= p.location + p.length.saturating_sub(1) {
                // SAFETY: the text views own newline command.
        unsafe { tv.insertNewline(None) };
                set_style(ed, Style::Normal);
                return true;
            }
            false
        }
    }
}

// MARK: - Menu commands (Format, Insert and Edit menus)

/// The baseline shift of the selection: 1 superscript, -1 subscript, 0 none.
fn script_value(ed: &Editor) -> isize {
    let name = ak("NSSuperscript");
    let r = ed.text.selectedRange();
    let v = if r.length > 0 { storage(ed).and_then(|s| attr_at(&s, &name, r.location)) } else { dict_get(&tv_typing_obj(&ed.text), &name) };
    v.and_then(|v| v.downcast::<NSNumber>().ok()).map_or(0, |n| n.integerValue())
}

pub fn is_script(ed: &Editor, up: bool) -> bool {
    script_value(ed) == if up { 1 } else { -1 }
}

/// Superscript or subscript on the selection (or what is typed next); the same command again clears it.
pub fn toggle_script(ed: &Editor, up: bool) {
    let want = if up { 1 } else { -1 };
    let on = script_value(ed) == want;
    set_attr(ed, &ak("NSSuperscript"), if on { None } else { Some(number(want)) });
}

/// How [`recase`] changes letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Lower,
    Upper,
    Title,
}

/// `s` in another case, one letter for one letter (so formatting runs keep their places). Title
/// case capitalises the first letter of each word and lowercases the rest.
pub fn recase(s: &str, case: Case) -> String {
    let mut start = true;
    s.chars()
        .map(|c| {
            let one = |mut it: std::vec::IntoIter<char>| match (it.next(), it.next()) {
                (Some(a), None) => a,
                _ => c,
            };
            let lower = || one(c.to_lowercase().collect::<Vec<_>>().into_iter());
            let upper = || one(c.to_uppercase().collect::<Vec<_>>().into_iter());
            let out = match case {
                Case::Lower => lower(),
                Case::Upper => upper(),
                Case::Title if start => upper(),
                Case::Title => lower(),
            };
            start = !c.is_alphanumeric() && c != '\'' && c != '\u{2019}';
            out
        })
        .collect()
}

/// Changes the case of the selected text.
pub fn set_capitalisation(ed: &Editor, case: Case) {
    let r = ed.text.selectedRange();
    let Some(st) = storage(ed) else { return };
    if r.length == 0 || r.location + r.length > st.length() {
        return;
    }
    let old = st.string().substringWithRange(r).to_string();
    let new = recase(&old, case);
    if new == old || !begin(ed, r) {
        return;
    }
    st.beginEditing();
    // Letter by letter, so each keeps its own font, colour and link.
    let mut at = r.location;
    for (a, b) in old.chars().zip(new.chars()) {
        let n = a.len_utf16();
        if a != b && b.len_utf16() == n {
            st.replaceCharactersInRange_withString(NSRange::new(at, n), &NSString::from_str(&b.to_string()));
        }
        at += n;
    }
    st.endEditing();
    done(ed);
    ed.text.setSelectedRange(r);
}

/// Indents (or outdents) the selected paragraphs by half an inch.
pub fn indent(ed: &Editor, dir: i32) {
    let d = if dir >= 0 { 48.0 } else { -48.0 };
    edit_paragraphs(ed, &|s| {
        s.setFirstLineHeadIndent((s.firstLineHeadIndent() + d).max(0.0));
        s.setHeadIndent((s.headIndent() + d).max(0.0));
    });
}

/// The indent of the paragraph at the caret (px).
pub fn indent_of(ed: &Editor) -> f64 {
    paragraph_style_at(ed).map_or(0.0, |s| s.headIndent())
}

/// Google's "add space" is 10 points.
const SPACE_PT: f64 = 10.0;

pub fn space_before(ed: &Editor) -> bool {
    paragraph_style_at(ed).is_some_and(|s| s.paragraphSpacingBefore() > 0.5)
}

pub fn space_after(ed: &Editor) -> bool {
    paragraph_style_at(ed).is_some_and(|s| s.paragraphSpacing() > 0.5)
}

/// Adds (or removes) the space before (`after` false) or after the selected paragraphs.
pub fn toggle_space(ed: &Editor, after: bool) {
    let on = if after { space_after(ed) } else { space_before(ed) };
    let v = if on { 0.0 } else { SPACE_PT * PX };
    edit_paragraphs(ed, &|s| if after { s.setParagraphSpacing(v) } else { s.setParagraphSpacingBefore(v) });
}

/// Line spacing (a multiple) and the space before and after paragraphs (points).
pub fn set_spacing(ed: &Editor, line: f64, before_pt: f64, after_pt: f64) {
    edit_paragraphs(ed, &|s| {
        s.setLineHeightMultiple(line);
        s.setParagraphSpacingBefore(before_pt * PX);
        s.setParagraphSpacing(after_pt * PX);
    });
}

/// (line, before pt, after pt) at the caret.
pub fn spacing_values(ed: &Editor) -> (f64, f64, f64) {
    let s = paragraph_style_at(ed);
    (line_spacing(ed), s.as_ref().map_or(0.0, |s| s.paragraphSpacingBefore() / PX), s.as_ref().map_or(0.0, |s| s.paragraphSpacing() / PX))
}

/// Types `text` at the caret (replacing the selection) in the typing attributes.
pub fn insert_plain(ed: &Editor, text: &str) {
    let r = ed.text.selectedRange();
    // SAFETY: NSTextInputClient insertText:replacementRange: as typing does.
    unsafe {
        let _: () = msg_send![&*ed.text, insertText: &*NSString::from_str(text), replacementRange: r];
    }
}

fn at_line_start(ed: &Editor) -> bool {
    let at = ed.text.selectedRange().location;
    at == 0 || ed.text.string().substringWithRange(NSRange::new(at - 1, 1)).to_string() == "\n"
}

/// Pastes the pasteboard's plain text, without its fonts or colours.
pub fn paste_plain_from(ed: &Editor, pb: &objc2_app_kit::NSPasteboard) -> bool {
    // SAFETY: the plain string type's name.
    let ty = unsafe { objc2_app_kit::NSPasteboardTypeString };
    let Some(text) = pb.stringForType(ty) else { return false };
    insert_plain(ed, &text.to_string());
    true
}

/// A thin rule across the page (a line of box-drawing dashes), on a line of its own.
pub fn insert_hrule(ed: &Editor, column: f64) {
    let font = current_font(ed);
    // SAFETY: attribute dictionary of a font.
    let one = unsafe {
        let f: Retained<AnyObject> = Retained::cast_unchecked(font);
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str("\u{2500}"),
            Some(&objc2_foundation::NSDictionary::from_retained_objects(&[&*k_font()], &[f])),
        )
    };
    // SAFETY: NSAttributedString's `size` (NSStringDrawing).
    let w: objc2_foundation::NSSize = unsafe { msg_send![&*one, size] };
    let n = ((column - 4.0) / w.width.max(1.0)).floor().max(4.0) as usize;
    let line = "\u{2500}".repeat(n);
    insert_plain(ed, &format!("{}{line}\n", if at_line_start(ed) { "" } else { "\n" }));
}

/// A link to heading `n` of the outline, kept as `onyx-heading://n`.
pub const HEADING_SCHEME: &str = "onyx-heading";

/// The table of contents: one linked line per heading, indented by level.
pub fn insert_toc(ed: &Editor) {
    let heads = super::outline::headings_of(ed);
    let entries = super::header::gmenus::toc_entries(&heads.iter().map(|h| (h.level, h.title.clone())).collect::<Vec<_>>());
    let out = objc2_foundation::NSMutableAttributedString::new();
    let font = body_font(BODY_SIZE);
    for (i, (indent, title)) in entries.iter().enumerate() {
        let style = default_style();
        style.setFirstLineHeadIndent(*indent as f64 * 18.0);
        style.setHeadIndent(*indent as f64 * 18.0);
        let url = NSURL::URLWithString(&NSString::from_str(&format!("{HEADING_SCHEME}://{i}")));
        // SAFETY: attribute dictionary of a font, a paragraph style and a link.
        let line = unsafe {
            let f: Retained<AnyObject> = Retained::cast_unchecked(font.clone());
            let p: Retained<AnyObject> = Retained::cast_unchecked(style);
            let (k_f, k_p, k_l) = (k_font(), k_para(), k_link());
            let mut keys = vec![&*k_f, &*k_p];
            let mut vals = vec![f, p];
            if let Some(u) = url {
                keys.push(&*k_l);
                vals.push(Retained::cast_unchecked(u));
            }
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(&format!("{title}\n")),
                Some(&objc2_foundation::NSDictionary::from_retained_objects(&keys, &vals)),
            )
        };
        out.appendAttributedString(&line);
    }
    if out.length() == 0 {
        let note = NSAttributedString::initWithString(NSAttributedString::alloc(), &NSString::from_str("Add headings to the doc to build a table of contents.\n"));
        out.appendAttributedString(&note);
    }
    let r = ed.text.selectedRange();
    let Some(st) = storage(ed) else { return };
    if !begin(ed, r) {
        return;
    }
    let lead = usize::from(!at_line_start(ed));
    if lead == 1 {
        st.replaceCharactersInRange_withString(r, &NSString::from_str("\n"));
    } else if r.length > 0 {
        st.deleteCharactersInRange(r);
    }
    st.insertAttributedString_atIndex(&out, r.location + lead);
    done(ed);
    ed.text.setSelectedRange(NSRange::new(r.location + lead + out.length(), 0));
}

/// Follows an `onyx-heading://n` link (the table of contents) to its heading.
fn open_heading(ed: &Editor, d: &str) -> bool {
    let Some(n) = d.strip_prefix(&format!("{HEADING_SCHEME}://")).and_then(|n| n.trim_end_matches('/').parse::<isize>().ok()) else { return false };
    super::outline::click(ed, n);
    true
}

// MARK: Table edits

/// Which edit of the table at the caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableOp {
    RowAbove,
    RowBelow,
    ColLeft,
    ColRight,
    DeleteRow,
    DeleteCol,
    DeleteTable,
}

/// The table the caret is in: its paragraph range, its cells (row, column, text) and the caret's cell.
struct Grid {
    range: NSRange,
    rows: usize,
    cols: usize,
    cells: Vec<(usize, usize, Retained<NSAttributedString>)>,
    at: (usize, usize),
}

fn block_of(st: &NSTextStorage, at: usize) -> Option<(Retained<AnyObject>, usize, usize)> {
    let p = attr_at(st, &k_para(), at)?.downcast::<NSParagraphStyle>().ok()?;
    let b = p.textBlocks().firstObject()?;
    // SAFETY: NSTextTableBlock accessors; `table` is the shared NSTextTable.
    unsafe {
        let table: Option<Retained<AnyObject>> = msg_send![&*b, table];
        let (r, c): (usize, usize) = (msg_send![&*b, startingRow], msg_send![&*b, startingColumn]);
        Some((table?, r, c))
    }
}

fn grid_at_caret(ed: &Editor) -> Option<Grid> {
    let st = storage(ed)?;
    let tv = &ed.text;
    let caret = tv.selectedRange().location.min(st.length().saturating_sub(1));
    let (table, row, col) = block_of(&st, caret)?;
    let same = |at: usize| block_of(&st, at).is_some_and(|(t, _, _)| std::ptr::eq(&*t as *const AnyObject, &*table as *const AnyObject));
    let mut start = paragraph_range(tv, NSRange::new(caret, 0)).location;
    while start > 0 && same(start - 1) {
        start = paragraph_range(tv, NSRange::new(start - 1, 0)).location;
    }
    let mut end = start;
    let mut cells = Vec::new();
    while end < st.length() && same(end) {
        let p = paragraph_range(tv, NSRange::new(end, 0));
        let (_, r, c) = block_of(&st, end)?;
        let content = NSRange::new(p.location, p.length.saturating_sub(1));
        cells.push((r, c, st.attributedSubstringFromRange(content)));
        end = (p.location + p.length).max(end + 1);
    }
    let rows = cells.iter().map(|c| c.0 + 1).max()?;
    // SAFETY: NSTextTable's column count.
    let cols: usize = unsafe { msg_send![&*table, numberOfColumns] };
    Some(Grid { range: NSRange::new(start, end - start), rows, cols, cells, at: (row, col) })
}

/// Whether the caret is inside a table.
pub fn in_table(ed: &Editor) -> bool {
    storage(ed).is_some_and(|st| st.length() > 0 && block_of(&st, ed.text.selectedRange().location.min(st.length() - 1)).is_some())
}

/// Rows and columns of the table at the caret.
pub fn table_size(ed: &Editor) -> Option<(usize, usize)> {
    grid_at_caret(ed).map(|g| (g.rows, g.cols))
}

/// Inserts or deletes a row, a column or the table at the caret. False outside a table.
pub fn table_op(ed: &Editor, op: TableOp) -> bool {
    let Some(g) = grid_at_caret(ed) else { return false };
    let Some(st) = storage(ed) else { return false };
    let font = current_font(ed);
    let (row, col) = g.at;
    let (mut rows, mut cols) = (g.rows, g.cols);
    let mut grid: Vec<Vec<Option<Retained<NSAttributedString>>>> = vec![vec![None; cols]; rows];
    for (r, c, t) in &g.cells {
        if let Some(slot) = grid.get_mut(*r).and_then(|x| x.get_mut(*c)) {
            *slot = Some(t.clone());
        }
    }
    #[allow(clippy::needless_late_init, reason = "each arm edits the grid too")]
    let caret: (usize, usize);
    match op {
        TableOp::RowAbove => {
            grid.insert(row, vec![None; cols]);
            rows += 1;
            caret = (row, col);
        }
        TableOp::RowBelow => {
            grid.insert(row + 1, vec![None; cols]);
            rows += 1;
            caret = (row + 1, col);
        }
        TableOp::ColLeft | TableOp::ColRight => {
            let at = if op == TableOp::ColLeft { col } else { col + 1 };
            grid.iter_mut().for_each(|r| r.insert(at, None));
            cols += 1;
            caret = (row, at);
        }
        TableOp::DeleteRow if rows > 1 => {
            grid.remove(row);
            rows -= 1;
            caret = (row.min(rows - 1), col);
        }
        TableOp::DeleteCol if cols > 1 => {
            grid.iter_mut().for_each(|r| {
                r.remove(col);
            });
            cols -= 1;
            caret = (row, col.min(cols - 1));
        }
        TableOp::DeleteRow | TableOp::DeleteCol | TableOp::DeleteTable => {
            if !begin(ed, g.range) {
                return true;
            }
            st.deleteCharactersInRange(g.range);
            done(ed);
            ed.text.setSelectedRange(NSRange::new(g.range.location.min(st.length()), 0));
            return true;
        }
    }
    if !begin(ed, g.range) {
        return true;
    }
    let new = table_attr(&font, rows, cols, &grid);
    st.replaceCharactersInRange_withAttributedString(g.range, &new);
    done(ed);
    // The caret goes to the start of its cell.
    let mut at = g.range.location;
    for (r, line) in grid.iter().enumerate() {
        for (c, cell) in line.iter().enumerate() {
            if (r, c) == caret {
                ed.text.setSelectedRange(NSRange::new(at, 0));
                return true;
            }
            at += cell.as_ref().map_or(0, |t| t.length()) + 1;
        }
    }
    true
}

// MARK: List styles

/// How a list's markers look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListStyle {
    Glyph(char),
    Decimal,
    Alpha,
    Roman,
}

/// Google's bulleted and numbered list styles, in menu order.
pub const LIST_STYLES: [(&str, ListStyle); 8] = [
    ("\u{2022}  Disc", ListStyle::Glyph('\u{2022}')),
    ("\u{25E6}  Circle", ListStyle::Glyph('\u{25E6}')),
    ("\u{25AA}  Square", ListStyle::Glyph('\u{25AA}')),
    ("\u{27A2}  Arrow", ListStyle::Glyph('\u{27A2}')),
    ("\u{2713}  Check mark", ListStyle::Glyph('\u{2713}')),
    ("1.  Numbers", ListStyle::Decimal),
    ("a.  Letters", ListStyle::Alpha),
    ("i.  Roman numerals", ListStyle::Roman),
];

/// The marker of item `n` (1-based) in a list of `style`.
pub fn number_marker(style: ListStyle, n: usize) -> String {
    match style {
        ListStyle::Glyph(c) => c.to_string(),
        ListStyle::Decimal => format!("{n}."),
        ListStyle::Alpha => {
            let mut n = n.max(1);
            let mut s = String::new();
            while n > 0 {
                n -= 1;
                s.insert(0, char::from(b'a' + (n % 26) as u8));
                n /= 26;
            }
            format!("{s}.")
        }
        ListStyle::Roman => {
            let (mut n, mut s) = (n.min(3999), String::new());
            for (v, r) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
                while n >= v {
                    s.push_str(r);
                    n -= v;
                }
            }
            format!("{s}.")
        }
    }
}

/// The numbering a marker format ("{lower-alpha}.", "{decimal}.") stands for.
fn numbering_of(fmt: &str) -> ListStyle {
    if fmt.contains("alpha") {
        ListStyle::Alpha
    } else if fmt.contains("roman") {
        ListStyle::Roman
    } else {
        ListStyle::Decimal
    }
}

/// Puts the selected paragraphs in a list of `style` (starting one when they are not in a list).
pub fn set_list_style(ed: &Editor, style: ListStyle) {
    let tv = &ed.text;
    let bullet = matches!(style, ListStyle::Glyph(_));
    let want = if bullet { ListKind::Bullet } else { ListKind::Number };
    let pr = paragraph_range(tv, tv.selectedRange());
    let n_paras = {
        let (mut i, mut n) = (pr.location, 0);
        while i < pr.location + pr.length {
            let p = paragraph_range(tv, NSRange::new(i, 0));
            i = (p.location + p.length).max(i + 1);
            n += 1;
        }
        n.max(1)
    };
    if kind_at(ed, pr.location) != Some(want) {
        // A list of the other kind (or none) becomes this one: off, then on.
        if kind_at(ed, pr.location).is_some() {
            toggle_list(ed, if bullet { ListKind::Number } else { ListKind::Bullet });
        }
        toggle_list(ed, want);
    }
    let Some(st) = storage(ed) else { return };
    // The markers the list change added moved the selection: take the same paragraphs again.
    let mut end = pr.location;
    for _ in 0..n_paras {
        let p = paragraph_range(tv, NSRange::new(end.min(st.length()), 0));
        end = (p.location + p.length).max(end + 1);
    }
    let pr = NSRange::new(pr.location, end.min(st.length()) - pr.location);
    tv.setSelectedRange(pr);
    if !begin(ed, pr) {
        return;
    }
    st.beginEditing();
    let mut i = pr.location;
    let mut paras = Vec::new();
    while i < pr.location + pr.length {
        let p = paragraph_range(tv, NSRange::new(i, 0));
        paras.push(p);
        i = (p.location + p.length).max(i + 1);
    }
    let count = paras.len();
    for p in paras.into_iter().rev() {
        let para = st.attributedSubstringFromRange(p).string().to_string();
        let old = marker_len(&para);
        if old == 0 {
            continue;
        }
        let marker = format!("\t{}\t", number_marker(if bullet { style } else { ListStyle::Decimal }, 1));
        // SAFETY: the list's marker format, set on the paragraph's style.
        unsafe {
            let fmt = NSString::from_str(match style {
                ListStyle::Alpha => "{lower-alpha}.",
                ListStyle::Roman => "{lower-roman}.",
                ListStyle::Decimal => NUMBER_FORMAT,
                ListStyle::Glyph(_) => BULLET_FORMAT,
            });
            let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSTextList), alloc];
            let list: Retained<AnyObject> = msg_send![a, initWithMarkerFormat: &*fmt, options: 0usize];
            let cur = mutable_style(attr_at(&st, &k_para(), p.location));
            let arr = NSArray::from_retained_slice(&[list]);
            let _: () = msg_send![&*cur, setTextLists: &*arr];
            let _: () = msg_send![&*st, addAttribute: &*k_para(), value: &*cur, range: p];
        }
        let font = attr_at(&st, &k_font(), p.location);
        st.replaceCharactersInRange_withString(NSRange::new(p.location, old), &NSString::from_str(&marker));
        if let Some(f) = font {
            // SAFETY: font attribute on the marker.
            unsafe {
                let _: () = msg_send![&*st, addAttribute: &*k_font(), value: &*f, range: NSRange::new(p.location, marker.encode_utf16().count())];
            }
        }
    }
    // Second pass over the new paragraph ranges: every item takes the style's list.
    let (fmt, mut at) = (
        match style {
            ListStyle::Alpha => "{lower-alpha}.",
            ListStyle::Roman => "{lower-roman}.",
            ListStyle::Decimal => NUMBER_FORMAT,
            ListStyle::Glyph(_) => BULLET_FORMAT,
        },
        pr.location,
    );
    for _ in 0..count {
        if at >= st.length() {
            break;
        }
        let p = paragraph_range(tv, NSRange::new(at, 0));
        // SAFETY: the list's marker format on the paragraph's style.
        unsafe {
            let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSTextList), alloc];
            let list: Retained<AnyObject> = msg_send![a, initWithMarkerFormat: &*NSString::from_str(fmt), options: 0usize];
            let cur = mutable_style(attr_at(&st, &k_para(), p.location));
            let arr = NSArray::from_retained_slice(&[list]);
            let _: () = msg_send![&*cur, setTextLists: &*arr];
            let _: () = msg_send![&*st, addAttribute: &*k_para(), value: &*cur, range: p];
        }
        at = (p.location + p.length).max(at + 1);
    }
    st.endEditing();
    renumber(ed);
    done(ed);
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    #[test]
    fn recase_keeps_length_and_words() {
        assert_eq!(recase("hello WORLD it's", Case::Title), "Hello World It's");
        assert_eq!(recase("Mixed Case", Case::Lower), "mixed case");
        assert_eq!(recase("Mixed case", Case::Upper), "MIXED CASE");
        assert_eq!(recase("stra\u{df}e", Case::Upper).chars().count(), 6);
    }

    #[test]
    fn list_markers_count_in_letters_and_numerals() {
        assert_eq!(number_marker(ListStyle::Decimal, 3), "3.");
        assert_eq!(number_marker(ListStyle::Alpha, 1), "a.");
        assert_eq!(number_marker(ListStyle::Alpha, 27), "aa.");
        assert_eq!(number_marker(ListStyle::Roman, 4), "iv.");
        assert_eq!(number_marker(ListStyle::Roman, 1994), "mcmxciv.");
        assert_eq!(numbering_of("{lower-alpha}."), ListStyle::Alpha);
    }
}


/// Back to plain text: normal style, no colours, bold, italic, underline, strikethrough or scripts.
pub fn clear_formatting(ed: &Editor) {
    set_style(ed, Style::Normal);
    set_text_color(ed, None);
    set_highlight(ed, None);
    if is_bold(ed) {
        toggle_trait(ed, NSFontTraitMask::BoldFontMask);
    }
    if is_italic(ed) {
        toggle_trait(ed, NSFontTraitMask::ItalicFontMask);
    }
    if is_underline(ed) {
        toggle_underline(ed);
    }
    if is_strike(ed) {
        toggle_strike(ed);
    }
    for up in [true, false] {
        if is_script(ed, up) {
            toggle_script(ed, up);
        }
    }
}

thread_local! {
    /// The look copied by Paint format: font, colour, highlight, underline, strikethrough.
    static PAINT: std::cell::RefCell<Vec<(&'static str, Retained<AnyObject>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[allow(dead_code, reason = "Paint format is called by the toolbar")]
const PAINT_KEYS: [&str; 5] = ["NSFont", "NSColor", "NSBackgroundColor", "NSUnderline", "NSStrikethrough"];

/// Paint format, step one: remembers the look of the selection (or of the caret).
#[allow(dead_code, reason = "Paint format is called by the toolbar")]
pub fn copy_format(ed: &Editor) {
    let Some(st) = storage(ed) else { return };
    let at = ed.text.selectedRange().location.min(st.length().saturating_sub(1));
    let got: Vec<_> = PAINT_KEYS.iter().filter_map(|k| attr_at(&st, &ak(k), at).map(|v| (*k, v))).collect();
    PAINT.with(|p| *p.borrow_mut() = got);
}

/// Whether a look is waiting to be applied.
#[allow(dead_code, reason = "Paint format is called by the toolbar")]
pub fn format_copied() -> bool {
    PAINT.with(|p| !p.borrow().is_empty())
}

/// Paint format, step two: puts the remembered look on the selection (once).
#[allow(dead_code, reason = "Paint format is called by the toolbar")]
pub fn paste_format(ed: &Editor) {
    let r = ed.text.selectedRange();
    let look = PAINT.with(|p| std::mem::take(&mut *p.borrow_mut()));
    if r.length == 0 || look.is_empty() {
        return;
    }
    for k in PAINT_KEYS {
        let v = look.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        map_runs(ed, r, &ak(k), &|_| v.clone());
    }
}

/// What is typed next gets a plain paragraph style (after a page break, whose line is stretched).
pub fn reset_typing_paragraph(ed: &Editor) {
    let t = typing(&ed.text);
    let style = mutable_style(dict_get(&tv_typing_obj(&ed.text), &k_para()));
    style.setMinimumLineHeight(0.0);
    style.setMaximumLineHeight(0.0);
    dict_set(&t, &k_para(), &style);
    set_typing(&ed.text, &t);
}

/// Puts the selected picture back to its own size (or the column, if narrower).
pub fn reset_image_size(ed: &Editor) {
    let Some(st) = storage(ed) else { return };
    let r = ed.text.selectedRange();
    if r.location >= st.length() {
        return;
    }
    let Some(att) = attr_at(&st, &k_attach(), r.location) else { return };
    // SAFETY: NSTextAttachment's file wrapper data read as an image.
    unsafe {
        let fw: Option<Retained<AnyObject>> = msg_send![&*att, fileWrapper];
        let data: Option<Retained<objc2_foundation::NSData>> = fw.and_then(|f| msg_send![&*f, regularFileContents]);
        let Some(data) = data else { return };
        let img: Option<Retained<objc2_app_kit::NSImage>> = objc2_app_kit::NSImage::initWithData(objc2_app_kit::NSImage::alloc(), &data);
        let Some(img) = img else { return };
        let size = img.size();
        let _: () = msg_send![&*att, setBounds: objc2_foundation::NSRect::new(objc2_foundation::NSPoint::ZERO, size)];
    }
    ed.fit_width.set(0.0);
    ed.relayout();
}

// MARK: - Keys

/// The doc's key equivalents: Cmd-B, I, U, K, Shift-X, Opt-1 to 3 and 0, Z and Shift-Z.
/// True when handled (the text view must be the first responder).
pub fn key(ed: &Rc<Editor>, event: &NSEvent) -> bool {
    let is_first = ed.text.window().is_some_and(|w| w.firstResponder().is_some_and(|r| std::ptr::addr_eq(&*r as *const _, &*ed.text as *const _)));
    if !is_first {
        return false;
    }
    let mods = event.modifierFlags() & (NSEventModifierFlags::Command | NSEventModifierFlags::Option | NSEventModifierFlags::Control | NSEventModifierFlags::Shift);
    let chars = event.charactersIgnoringModifiers().map(|c| c.to_string().to_lowercase()).unwrap_or_default();
    let cmd = mods == NSEventModifierFlags::Command;
    let cmd_shift = mods == (NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    let cmd_opt = mods == (NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    match (chars.as_str(), cmd, cmd_shift, cmd_opt) {
        ("b", true, _, _) => toggle_trait(ed, NSFontTraitMask::BoldFontMask),
        ("i", true, _, _) => toggle_trait(ed, NSFontTraitMask::ItalicFontMask),
        ("u", true, _, _) => toggle_underline(ed),
        ("k", true, _, _) => super::toolbar::link_sheet(ed),
        ("x", _, true, _) => toggle_strike(ed),
        ("z", true, _, _) => ed.text.undoManager().iter().for_each(|u| u.undo()),
        ("z", _, true, _) => ed.text.undoManager().iter().for_each(|u| u.redo()),
        ("0", _, _, true) => set_style(ed, Style::Normal),
        ("1", _, _, true) => set_style(ed, Style::Heading(1)),
        ("2", _, _, true) => set_style(ed, Style::Heading(2)),
        ("3", _, _, true) => set_style(ed, Style::Heading(3)),
        ("4", _, _, true) => set_style(ed, Style::Heading(4)),
        ("l", _, true, _) => set_alignment(ed, NSTextAlignment::Left),
        ("e", _, true, _) => set_alignment(ed, NSTextAlignment::Center),
        ("r", _, true, _) => set_alignment(ed, NSTextAlignment::Right),
        ("j", _, true, _) => set_alignment(ed, NSTextAlignment::Justified),
        _ => return super::header::gmenus::key(ed, event),
    }
    true
}

#[allow(dead_code, reason = "OBJECT documents the attachment character")]
const _: char = OBJECT;
#[allow(dead_code)]
fn _class() -> &'static objc2::runtime::AnyClass {
    NSTextView::class()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_markers_map_to_formats() {
        assert_eq!(trigger_for("#"), Some(Trigger::Heading(1)));
        assert_eq!(trigger_for("###"), Some(Trigger::Heading(3)));
        assert_eq!(trigger_for("-"), Some(Trigger::Bullet));
        assert_eq!(trigger_for("1."), Some(Trigger::Number));
        assert_eq!(trigger_for("[]"), Some(Trigger::Check));
        assert_eq!(trigger_for("####"), None);
        assert_eq!(trigger_for("a-"), None);
    }

    #[test]
    fn styles_are_told_by_size_and_weight() {
        assert_eq!(Style::of_font(11.0 * PX), Style::Normal);
        assert_eq!(Style::of_font(20.0 * PX), Style::Heading(1));
        assert_eq!(Style::of_font(26.0 * PX), Style::Title);
        assert_eq!(Style::of_font(15.0 * PX), Style::Subtitle);
        assert_eq!(heading_level(16.0 * PX), 2);
        assert_eq!(heading_level(12.0 * PX), 4);
        assert_eq!(heading_level(30.0), 0);
    }

    #[test]
    fn list_markers_are_measured() {
        assert_eq!(marker_len("\t\u{2022}\thello"), 3);
        assert_eq!(marker_len("\t12.\tx"), 5);
        assert_eq!(marker_len("hello"), 0);
        assert_eq!(marker_len("\t\n"), 0);
    }
}
