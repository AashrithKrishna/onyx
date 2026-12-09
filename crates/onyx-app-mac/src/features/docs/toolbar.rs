//! The toolbar row above the page: undo and redo, style, font and size, bold, italic, underline,
//! strike-through, colours, link, lists, checklist, alignment, line spacing, image, table,
//! comment, share and the outline toggle. The state of its buttons follows the selection.

use std::cell::Cell;
use std::rc::Rc;

use objc2::{AnyThread, MainThreadOnly};
use objc2::rc::Retained;
use objc2_app_kit::NSAccessibility as _;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSBox, NSBoxType, NSButton, NSColor, NSControlSize, NSFontTraitMask, NSImage, NSMenuItem,
    NSOpenPanel, NSPopUpButton, NSScrollView, NSStackView, NSTextAlignment, NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSArray, NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Text, Weight};

use super::editor::{Editor, Target};
use super::format::{self, ListKind, Style};
use crate::context::AppContext;

pub const HEIGHT: f64 = 40.0;

// Button tags.
const UNDO: isize = 1;
const REDO: isize = 2;
const BOLD: isize = 3;
const ITALIC: isize = 4;
const UNDERLINE: isize = 5;
const STRIKE: isize = 6;
const LINK: isize = 7;
const BULLETS: isize = 8;
const NUMBERS: isize = 9;
const CHECKLIST: isize = 10;
const LEFT: isize = 11;
const CENTRE: isize = 12;
const RIGHT: isize = 13;
const JUSTIFY: isize = 14;
const IMAGE: isize = 15;
const TABLE: isize = 16;
const COMMENT: isize = 17;
const SHARE: isize = 18;
const OUTLINE: isize = 19;
const SIZE_DOWN: isize = 20;
const SIZE_UP: isize = 21;
const COMMENTS: isize = 24;
// Popup tags.
const STYLE_POPUP: isize = 101;
const FONT_POPUP: isize = 102;
const SPACING_POPUP: isize = 105;
// Colour menu items: tag = base + index into `PALETTE` (0 is "automatic" / "none").
const TEXT_COLOUR: isize = 200;
const HIGHLIGHT: isize = 300;

const SYSTEM_FONT: &str = "System font";
const SPACINGS: [(&str, f64); 4] = [("1", 1.0), ("1.15", 1.15), ("1.5", 1.5), ("2", 2.0)];

/// Name, red, green, blue.
const PALETTE: [(&str, f64, f64, f64); 9] = [
    ("Black", 0.0, 0.0, 0.0),
    ("Grey", 0.45, 0.45, 0.48),
    ("Red", 0.80, 0.13, 0.13),
    ("Orange", 0.90, 0.45, 0.05),
    ("Yellow", 0.93, 0.75, 0.05),
    ("Green", 0.10, 0.55, 0.25),
    ("Teal", 0.05, 0.50, 0.50),
    ("Blue", 0.12, 0.38, 0.85),
    ("Purple", 0.50, 0.25, 0.75),
];
const HIGHLIGHTS: [(&str, f64, f64, f64); 6] = [
    ("Yellow", 1.0, 0.93, 0.45),
    ("Green", 0.70, 0.92, 0.70),
    ("Blue", 0.70, 0.84, 1.0),
    ("Pink", 1.0, 0.78, 0.86),
    ("Orange", 1.0, 0.82, 0.60),
    ("Grey", 0.86, 0.86, 0.88),
];

fn colour(c: (&str, f64, f64, f64)) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.1, c.2, c.3, 1.0)
}

pub struct Toolbar {
    pub view: Retained<NSScrollView>,
    buttons: Vec<(isize, Retained<NSButton>)>,
    style: Retained<NSPopUpButton>,
    font: Retained<NSPopUpButton>,
    size: Retained<NSTextField>,
    spacing: Retained<NSPopUpButton>,
    syncing: Cell<bool>,
}

fn button(cx: &AppContext, target: &Target, symbol: &str, label: &str, tag: isize) -> Retained<NSButton> {
    let mtm = cx.mtm;
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), Some(&NSString::from_str(label)));
    // SAFETY: `Target` implements `docAct:` and the editor keeps it alive.
    let b = unsafe {
        match &image {
            Some(i) => NSButton::buttonWithImage_target_action(i, Some(target as &AnyObject), Some(sel!(docAct:)), mtm),
            None => NSButton::buttonWithTitle_target_action(&NSString::from_str(label), Some(target as &AnyObject), Some(sel!(docAct:)), mtm),
        }
    };
    b.setBordered(false);
    b.setTag(tag);
    b.setToolTip(Some(&NSString::from_str(label)));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b.setTranslatesAutoresizingMaskIntoConstraints(false);
    b.widthAnchor().constraintEqualToConstant(28.0).setActive(true);
    b.heightAnchor().constraintEqualToConstant(26.0).setActive(true);
    b
}

fn separator(mtm: MainThreadMarker) -> Retained<NSBox> {
    let s = NSBox::new(mtm);
    s.setBoxType(NSBoxType::Separator);
    s.setTranslatesAutoresizingMaskIntoConstraints(false);
    s.widthAnchor().constraintEqualToConstant(1.0).setActive(true);
    s.heightAnchor().constraintEqualToConstant(18.0).setActive(true);
    s
}

fn make_popup(cx: &AppContext, target: &Target, tag: isize, label: &str, width: f64) -> Retained<NSPopUpButton> {
    let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(cx.mtm), NSRect::new(NSPoint::ZERO, NSSize::new(width, 24.0)), false);
    p.setControlSize(NSControlSize::Small);
    p.setFont(Some(&cx.typography.font(Text::Label, Weight::Regular)));
    p.setTag(tag);
    // SAFETY: `docPopup:` is on `Target`.
    unsafe {
        p.setTarget(Some(target));
        p.setAction(Some(sel!(docPopup:)));
    }
    p.setAccessibilityLabel(Some(&NSString::from_str(label)));
    p.setToolTip(Some(&NSString::from_str(label)));
    p.setTranslatesAutoresizingMaskIntoConstraints(false);
    p.widthAnchor().constraintEqualToConstant(width).setActive(true);
    p
}

fn colour_menu(cx: &AppContext, target: &Target, symbol: &str, label: &str, base: isize, colours: &[(&str, f64, f64, f64)], none: &str) -> Retained<NSPopUpButton> {
    let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(cx.mtm), NSRect::new(NSPoint::ZERO, NSSize::new(44.0, 24.0)), true);
    p.setControlSize(NSControlSize::Small);
    p.setFont(Some(&cx.typography.font(Text::Label, Weight::Regular)));
    p.setAccessibilityLabel(Some(&NSString::from_str(label)));
    p.setToolTip(Some(&NSString::from_str(label)));
    p.setTranslatesAutoresizingMaskIntoConstraints(false);
    p.widthAnchor().constraintEqualToConstant(44.0).setActive(true);
    // The pull-down's own (first) item is the button face.
    p.addItemWithTitle(&NSString::from_str(""));
    if let Some(first) = p.itemAtIndex(0) {
        first.setImage(NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), Some(&NSString::from_str(label))).as_deref());
    }
    let Some(menu) = p.menu() else { return p };
    for (i, c) in std::iter::once(&(none, 0.0, 0.0, 0.0)).chain(colours.iter()).enumerate() {
        let item = NSMenuItem::new(cx.mtm);
        let swatch = if i == 0 { String::new() } else { "\u{25A0}  ".to_owned() };
        let title = format!("{swatch}{}", c.0);
        item.setTitle(&NSString::from_str(&title));
        if i > 0 {
            // The square takes the colour, the name stays the menu's own.
            let attr = objc2_foundation::NSMutableAttributedString::initWithString(objc2_foundation::NSMutableAttributedString::alloc(), &NSString::from_str(&title));
            let col: Retained<AnyObject> = Retained::into_super(colour(*c)).into();
            // SAFETY: foreground colour over the swatch glyph.
            unsafe {
                let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSColor"), value: &*col, range: objc2_foundation::NSRange::new(0, 1)];
                let _: () = msg_send![&*item, setAttributedTitle: &*attr];
            }
        }
        item.setTag(base + i as isize);
        // SAFETY: `docAct:` is on `Target`.
        unsafe {
            item.setTarget(Some(target));
            item.setAction(Some(sel!(docAct:)));
        }
        menu.addItem(&item);
    }
    p
}

impl Toolbar {
    pub fn build(cx: &Rc<AppContext>, target: &Target) -> Toolbar {
        let mtm = cx.mtm;
        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        stack.setSpacing(2.0);
        stack.setEdgeInsets(NSEdgeInsets { top: 7.0, left: 12.0, bottom: 7.0, right: 12.0 });
        let mut buttons: Vec<(isize, Retained<NSButton>)> = Vec::new();

        let add_btn = |stack: &NSStackView, buttons: &mut Vec<(isize, Retained<NSButton>)>, symbol: &str, label: &str, tag: isize| {
            let b = button(cx, target, symbol, label, tag);
            stack.addArrangedSubview(&b);
            buttons.push((tag, b));
        };
        let sep = |stack: &NSStackView| {
            let s = separator(mtm);
            stack.addArrangedSubview(&s);
            stack.setCustomSpacing_afterView(8.0, &s);
        };

        add_btn(&stack, &mut buttons, "arrow.uturn.backward", "Undo", UNDO);
        add_btn(&stack, &mut buttons, "arrow.uturn.forward", "Redo", REDO);
        sep(&stack);

        let style = make_popup(cx, target, STYLE_POPUP, "Paragraph style", 112.0);
        for s in Style::ALL {
            style.addItemWithTitle(&NSString::from_str(s.name()));
        }
        stack.addArrangedSubview(&style);
        let font = make_popup(cx, target, FONT_POPUP, "Font", 128.0);
        font.addItemWithTitle(&NSString::from_str(SYSTEM_FONT));
        let families = NSFontManagerFamilies::all();
        for f in &families {
            font.addItemWithTitle(&NSString::from_str(f));
        }
        stack.addArrangedSubview(&font);
        sep(&stack);

        add_btn(&stack, &mut buttons, "minus", "Smaller text", SIZE_DOWN);
        let size = NSTextField::textFieldWithString(&NSString::from_str("14"), mtm);
        size.setFont(Some(&cx.typography.font(Text::Label, Weight::Regular)));
        size.setAlignment(NSTextAlignment::Center);
        size.setAccessibilityLabel(Some(&NSString::from_str("Font size")));
        size.setTranslatesAutoresizingMaskIntoConstraints(false);
        size.widthAnchor().constraintEqualToConstant(38.0).setActive(true);
        // SAFETY: `docSize:` is on `Target`.
        unsafe {
            size.setTarget(Some(target));
            size.setAction(Some(sel!(docSize:)));
        }
        stack.addArrangedSubview(&size);
        add_btn(&stack, &mut buttons, "plus", "Larger text", SIZE_UP);
        sep(&stack);

        add_btn(&stack, &mut buttons, "bold", "Bold", BOLD);
        add_btn(&stack, &mut buttons, "italic", "Italic", ITALIC);
        add_btn(&stack, &mut buttons, "underline", "Underline", UNDERLINE);
        add_btn(&stack, &mut buttons, "strikethrough", "Strikethrough", STRIKE);
        stack.addArrangedSubview(&colour_menu(cx, target, "textformat", "Text colour", TEXT_COLOUR, &PALETTE, "Automatic"));
        stack.addArrangedSubview(&colour_menu(cx, target, "highlighter", "Highlight colour", HIGHLIGHT, &HIGHLIGHTS, "No highlight"));
        add_btn(&stack, &mut buttons, "link", "Link", LINK);
        sep(&stack);

        add_btn(&stack, &mut buttons, "list.bullet", "Bulleted list", BULLETS);
        add_btn(&stack, &mut buttons, "list.number", "Numbered list", NUMBERS);
        add_btn(&stack, &mut buttons, "checklist", "Checklist", CHECKLIST);
        sep(&stack);
        add_btn(&stack, &mut buttons, "text.alignleft", "Align left", LEFT);
        add_btn(&stack, &mut buttons, "text.aligncenter", "Align centre", CENTRE);
        add_btn(&stack, &mut buttons, "text.alignright", "Align right", RIGHT);
        add_btn(&stack, &mut buttons, "text.justify", "Justify", JUSTIFY);
        let spacing = make_popup(cx, target, SPACING_POPUP, "Line spacing", 54.0);
        for (t, _) in SPACINGS {
            spacing.addItemWithTitle(&NSString::from_str(t));
        }
        stack.addArrangedSubview(&spacing);
        sep(&stack);

        add_btn(&stack, &mut buttons, "photo", "Insert image", IMAGE);
        add_btn(&stack, &mut buttons, "tablecells", "Insert table", TABLE);
        add_btn(&stack, &mut buttons, "text.bubble", "Add comment", COMMENT);
        add_btn(&stack, &mut buttons, "bubble.left.and.bubble.right", "Show comments", COMMENTS);
        sep(&stack);
        add_btn(&stack, &mut buttons, "sidebar.left", "Show outline", OUTLINE);
        add_btn(&stack, &mut buttons, "square.and.arrow.up", "Share", SHARE);

        let fit = stack.fittingSize();
        stack.setFrameSize(NSSize::new(fit.width, HEIGHT));
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(900.0, HEIGHT)));
        scroll.setHasHorizontalScroller(true);
        scroll.setHasVerticalScroller(false);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(true);
        scroll.setBackgroundColor(&NSColor::windowBackgroundColor());
        scroll.setDocumentView(Some(&stack));
        scroll.setAccessibilityLabel(Some(&NSString::from_str("Formatting toolbar")));
        Toolbar { view: scroll, buttons, style, font, size, spacing, syncing: Cell::new(false) }
    }

    fn button(&self, tag: isize) -> Option<&Retained<NSButton>> {
        self.buttons.iter().find(|(t, _)| *t == tag).map(|(_, b)| b)
    }

    /// What the style, font, size and spacing popups show now, for tests.
    pub fn popup_values(&self) -> [String; 4] {
        let t = |p: &NSPopUpButton| p.titleOfSelectedItem().map(|s| s.to_string()).unwrap_or_default();
        [t(&self.style), t(&self.font), self.size.stringValue().to_string(), t(&self.spacing)]
    }

    /// The share button, where the share picker anchors.
    pub fn share_anchor(&self) -> Option<Retained<NSView>> {
        self.button(SHARE).map(|b| Retained::into_super(b.clone()).into_super())
    }

    /// Whether the toggle with `tag` shows as on (its tint), for tests.
    pub fn is_on(&self, tag: isize) -> bool {
        self.button(tag).is_some_and(|b| b.state() == 1)
    }
}

/// The installed font families, sorted.
struct NSFontManagerFamilies;

impl NSFontManagerFamilies {
    fn all() -> Vec<String> {
        let fm = objc2_app_kit::NSFontManager::sharedFontManager(MainThreadMarker::new().expect("main thread"));
        let list: Retained<NSArray<NSString>> = fm.availableFontFamilies();
        let mut v: Vec<String> = list.iter().map(|s| s.to_string()).filter(|s| !s.starts_with('.')).collect();
        v.sort_by_key(|s| s.to_lowercase());
        v.dedup();
        v
    }
}

fn set_on(b: &NSButton, on: bool) {
    b.setState(isize::from(on));
    let tint = if on { Some(NSColor::controlAccentColor()) } else { Some(NSColor::secondaryLabelColor()) };
    b.setContentTintColor(tint.as_deref());
}

/// Brings the toolbar's state in line with the selection.
pub fn sync(ed: &Editor) {
    let t = &ed.toolbar;
    if t.syncing.replace(true) {
        return;
    }
    set_on_tag(t, BOLD, format::is_bold(ed));
    set_on_tag(t, ITALIC, format::is_italic(ed));
    set_on_tag(t, UNDERLINE, format::is_underline(ed));
    set_on_tag(t, STRIKE, format::is_strike(ed));
    let list = format::list_kind_of_caret(ed);
    set_on_tag(t, BULLETS, list == Some(ListKind::Bullet));
    set_on_tag(t, NUMBERS, list == Some(ListKind::Number));
    set_on_tag(t, CHECKLIST, format::is_checklist(ed));
    let a = format::alignment(ed);
    set_on_tag(t, LEFT, a == NSTextAlignment::Left || a == NSTextAlignment::Natural);
    set_on_tag(t, CENTRE, a == NSTextAlignment::Center);
    set_on_tag(t, RIGHT, a == NSTextAlignment::Right);
    set_on_tag(t, JUSTIFY, a == NSTextAlignment::Justified);
    set_on_tag(t, OUTLINE, ed.outline_shown());
    set_on_tag(t, COMMENTS, ed.comments_shown());
    let (can_undo, can_redo) = ed.text.undoManager().map_or((false, false), |u| (u.canUndo(), u.canRedo()));
    for (tag, on) in [(UNDO, can_undo), (REDO, can_redo)] {
        if let Some(b) = t.button(tag) {
            b.setEnabled(on);
        }
    }
    let style = format::style_of_selection(ed);
    t.style.selectItemAtIndex(Style::ALL.iter().position(|s| *s == style).unwrap_or(0) as isize);
    let font = format::current_font(ed);
    let family = font.familyName().map(|f| f.to_string()).unwrap_or_default();
    let shown = if family.starts_with('.') || family.is_empty() { SYSTEM_FONT.to_owned() } else { family };
    t.font.selectItemWithTitle(&NSString::from_str(&shown));
    if !shown.is_empty() && t.font.titleOfSelectedItem().is_none_or(|s| s.to_string() != shown) {
        t.font.selectItemAtIndex(0);
    }
    let size = font.pointSize();
    t.size.setStringValue(&NSString::from_str(&if (size - size.round()).abs() < 0.05 { format!("{}", size.round() as i64) } else { format!("{size:.1}") }));
    let ls = format::line_spacing(ed);
    let idx = SPACINGS.iter().position(|(_, v)| (v - ls).abs() < 0.03).unwrap_or(1);
    t.spacing.selectItemAtIndex(idx as isize);
    t.syncing.set(false);
}

fn set_on_tag(t: &Toolbar, tag: isize, on: bool) {
    if let Some(b) = t.button(tag) {
        set_on(b, on);
    }
}

/// A toolbar button or menu item with `tag` was used.
pub fn act(ed: &Rc<Editor>, tag: isize) {
    let tv = &ed.text;
    match tag {
        UNDO => tv.undoManager().iter().for_each(|u| u.undo()),
        REDO => tv.undoManager().iter().for_each(|u| u.redo()),
        BOLD => format::toggle_trait(ed, NSFontTraitMask::BoldFontMask),
        ITALIC => format::toggle_trait(ed, NSFontTraitMask::ItalicFontMask),
        UNDERLINE => format::toggle_underline(ed),
        STRIKE => format::toggle_strike(ed),
        LINK => link_sheet(ed),
        BULLETS => format::toggle_list(ed, ListKind::Bullet),
        NUMBERS => format::toggle_list(ed, ListKind::Number),
        CHECKLIST => format::toggle_checklist(ed),
        LEFT => format::set_alignment(ed, NSTextAlignment::Left),
        CENTRE => format::set_alignment(ed, NSTextAlignment::Center),
        RIGHT => format::set_alignment(ed, NSTextAlignment::Right),
        JUSTIFY => format::set_alignment(ed, NSTextAlignment::Justified),
        IMAGE => image_panel(ed),
        TABLE => table_sheet(ed),
        COMMENT => super::comments::add_sheet(ed),
        COMMENTS => ed.show_comments(!ed.comments_shown()),
        SHARE => share(ed),
        OUTLINE => ed.show_outline(!ed.outline_shown()),
        SIZE_DOWN => format::set_font_size(ed, format::font_size(ed) - step(format::font_size(ed), false)),
        SIZE_UP => format::set_font_size(ed, format::font_size(ed) + step(format::font_size(ed), true)),
        t if (TEXT_COLOUR..TEXT_COLOUR + 100).contains(&t) => {
            let i = (t - TEXT_COLOUR) as usize;
            format::set_text_color(ed, if i == 0 { None } else { PALETTE.get(i - 1).map(|c| colour(*c)) });
        }
        t if (HIGHLIGHT..HIGHLIGHT + 100).contains(&t) => {
            let i = (t - HIGHLIGHT) as usize;
            format::set_highlight(ed, if i == 0 { None } else { HIGHLIGHTS.get(i - 1).map(|c| colour(*c)) });
        }
        _ => {}
    }
    ed.focus();
    sync(ed);
}

/// How far the -/+ buttons move the size (Google Docs steps by 1 up to 12, then by 2 or more).
fn step(size: f64, up: bool) -> f64 {
    let s = if up { size } else { size - 0.1 };
    if s < 12.0 {
        1.0
    } else if s < 36.0 {
        2.0
    } else {
        6.0
    }
}

/// A popup changed: 101 style, 102 font, 105 spacing.
pub fn popup(ed: &Rc<Editor>, tag: isize, index: usize, title: &str) {
    if ed.toolbar.syncing.get() {
        return;
    }
    match tag {
        STYLE_POPUP => format::set_style(ed, Style::ALL.get(index).copied().unwrap_or(Style::Normal)),
        FONT_POPUP if title == SYSTEM_FONT => {
            format::map_fonts(ed, &|f| {
                let m = objc2_app_kit::NSFontManager::sharedFontManager(MainThreadMarker::new().expect("main thread"));
                let sys = objc2_app_kit::NSFont::systemFontOfSize(f.pointSize());
                let mut out = sys;
                for t in [NSFontTraitMask::BoldFontMask, NSFontTraitMask::ItalicFontMask] {
                    if m.traitsOfFont(f).contains(t) {
                        out = m.convertFont_toHaveTrait(&out, t);
                    }
                }
                out
            });
        }
        FONT_POPUP => format::set_family(ed, title),
        SPACING_POPUP => format::set_line_spacing(ed, SPACINGS.get(index).map_or(1.15, |s| s.1)),
        _ => {}
    }
    ed.focus();
    sync(ed);
}

/// The size field's text was entered.
pub fn size_typed(ed: &Rc<Editor>, text: &str) {
    if let Ok(v) = text.trim().parse::<f64>() {
        format::set_font_size(ed, v);
    }
    ed.focus();
    sync(ed);
}

fn sheet_alert(cx: &AppContext, title: &str, info: &str, ok: &str, accessory: &NSView, done: impl FnOnce(isize) + 'static) {
    let alert = NSAlert::new(cx.mtm);
    alert.setMessageText(&NSString::from_str(title));
    if !info.is_empty() {
        alert.setInformativeText(&NSString::from_str(info));
    }
    alert.setAccessoryView(Some(accessory));
    for t in [ok, "Cancel"] {
        let b = alert.addButtonWithTitle(&NSString::from_str(t));
        b.setAccessibilityLabel(Some(&NSString::from_str(t)));
    }
    if let Some(b) = crate::features::window::for_context(cx) {
        crate::features::window::sheet::alert_on(&alert, &b.window, done);
    } else {
        crate::features::window::sheet::alert(&alert, cx.mtm, done);
    }
}

/// The link sheet (Cmd-K): the address to put on the selection.
pub fn link_sheet(ed: &Editor) {
    let cx = ed.cx.clone();
    let field = NSTextField::textFieldWithString(&NSString::from_str(&format::link_at_selection(ed)), cx.mtm);
    field.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(300.0, 24.0)));
    field.setPlaceholderString(Some(&NSString::from_str("https://")));
    field.setAccessibilityLabel(Some(&NSString::from_str("Link address")));
    let read = field.clone();
    let tab = ed.tab;
    sheet_alert(&cx, "Add a link", "Enter the address the selected text should open.", "Add link", &field, move |r| {
        if r == NSAlertFirstButtonReturn
            && let Some(e) = super::editor_of(tab)
        {
            format::set_link(&e, &read.stringValue().to_string());
            e.focus();
        }
    });
}

/// The table sheet: rows and columns.
pub fn table_sheet(ed: &Editor) {
    let cx = ed.cx.clone();
    let mtm = cx.mtm;
    let rows = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(70.0, 24.0)), false);
    let cols = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::new(NSPoint::new(100.0, 0.0), NSSize::new(70.0, 24.0)), false);
    for n in 1..=12 {
        rows.addItemWithTitle(&NSString::from_str(&n.to_string()));
    }
    for n in 1..=8 {
        cols.addItemWithTitle(&NSString::from_str(&n.to_string()));
    }
    rows.selectItemAtIndex(2);
    cols.selectItemAtIndex(2);
    rows.setAccessibilityLabel(Some(&NSString::from_str("Rows")));
    cols.setAccessibilityLabel(Some(&NSString::from_str("Columns")));
    let times = NSTextField::labelWithString(&NSString::from_str("\u{00d7}"), mtm);
    times.setFrame(NSRect::new(NSPoint::new(76.0, 3.0), NSSize::new(20.0, 18.0)));
    let holder = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(180.0, 26.0)));
    holder.addSubview(&rows);
    holder.addSubview(&times);
    holder.addSubview(&cols);
    let (r, c, tab) = (rows.clone(), cols.clone(), ed.tab);
    sheet_alert(&cx, "Insert a table", "Rows \u{00d7} columns", "Insert", &holder, move |resp| {
        if resp == NSAlertFirstButtonReturn
            && let Some(e) = super::editor_of(tab)
        {
            format::insert_table(&e, (r.indexOfSelectedItem() + 1) as usize, (c.indexOfSelectedItem() + 1) as usize);
            e.focus();
        }
    });
}

/// The image chooser; the picture goes in at the caret, no larger than 1600 px.
pub fn image_panel(ed: &Editor) {
    let panel = NSOpenPanel::openPanel(ed.cx.mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    let types: Vec<Retained<NSString>> = ["png", "jpg", "jpeg", "gif", "heic", "tiff", "webp"].iter().map(|s| NSString::from_str(s)).collect();
    // SAFETY: allowedFileTypes takes an array of extensions.
    unsafe {
        let arr = NSArray::from_retained_slice(&types);
        let _: () = msg_send![&*panel, setAllowedFileTypes: &*arr];
    }
    panel.setMessage(Some(&NSString::from_str("Choose a picture to put in the doc")));
    let tab = ed.tab;
    let p2 = panel.clone();
    crate::features::window::sheet::panel(&panel, ed.cx.mtm, move |ok| {
        if !ok {
            return;
        }
        let Some(e) = super::editor_of(tab) else { return };
        if let Some(url) = p2.URL()
            && let Some(path) = url.path()
        {
            format::insert_image(&e, std::path::Path::new(&path.to_string()));
            e.focus();
        }
    });
}

/// The share button: the share picker (Word and PDF copies, mail, AirDrop) for this doc.
pub fn share(ed: &Editor) {
    super::share::show(&ed.cx);
}
