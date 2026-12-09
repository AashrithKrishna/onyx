//! The formatting toolbar above the page, drawn as Google Docs' rounded pill: undo, redo and print,
//! zoom, style, font and size, bold, italic, underline and colours, link, comment and picture,
//! then alignment, line spacing, lists and a table. It has no scroll view: when the window is too
//! narrow the groups at the end fold into a "more" menu, so nothing is ever clipped. The state of
//! its buttons follows the selection.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::Message as _;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::NSAccessibility as _;
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSBezierPath, NSBox, NSBoxType, NSButton, NSColor, NSEvent, NSFontTraitMask, NSImage,
    NSImageSymbolConfiguration, NSLineBreakMode, NSMenu, NSMenuItem, NSOpenPanel, NSPopUpButton, NSStackView,
    NSTextAlignment, NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSArray, NSEdgeInsets, NSPoint, NSRange, NSRect, NSSize, NSString};
use onyx_core::fonts::Weight;

use super::editor::{Editor, Target};
use super::format::{self, ListKind, Style};
use crate::context::AppContext;

#[path = "zoom.rs"]
pub mod zoom;

pub const HEIGHT: f64 = 40.0;
const RADIUS: f64 = 20.0;
const PAD: f64 = 8.0;

// Button tags.
pub const UNDO: isize = 1;
pub const REDO: isize = 2;
pub const BOLD: isize = 3;
pub const ITALIC: isize = 4;
pub const UNDERLINE: isize = 5;
pub const STRIKE: isize = 6;
pub const LINK: isize = 7;
pub const BULLETS: isize = 8;
pub const NUMBERS: isize = 9;
pub const CHECKLIST: isize = 10;
pub const LEFT: isize = 11;
pub const CENTRE: isize = 12;
pub const RIGHT: isize = 13;
pub const JUSTIFY: isize = 14;
pub const IMAGE: isize = 15;
pub const TABLE: isize = 16;
pub const COMMENT: isize = 17;
pub const SHARE: isize = 18;
pub const OUTLINE: isize = 19;
pub const SIZE_DOWN: isize = 20;
pub const SIZE_UP: isize = 21;
pub const PRINT: isize = 22;
pub const COMMENTS: isize = 24;
pub const SEARCH: isize = 30;
pub const SPELL: isize = 31;
pub const PAINT: isize = 32;
pub const CLEAR: isize = 33;
pub const INDENT_LESS: isize = 34;
pub const INDENT_MORE: isize = 35;
pub const MODE_EDIT: isize = 36;
pub const MODE_VIEW: isize = 37;
pub const UPLOAD: isize = 38;
pub const BY_URL: isize = 39;
pub const CHECK_STRIKE: isize = 46;
// Popup tags.
pub const STYLE_POPUP: isize = 101;
pub const FONT_POPUP: isize = 102;
pub const SPACING_POPUP: isize = 105;
// Menu item tags: base + index.
pub const SPACING_ITEM: isize = 400;
pub const STYLE_ITEM: isize = 500;
pub const ZOOM_ITEM: isize = 600;
pub const FONT_ITEM: isize = 1000;

const SYSTEM_FONT: &str = "System font";
const SPACINGS: [(&str, f64); 4] = [("Single", 1.0), ("1.15", 1.15), ("1.5", 1.5), ("Double", 2.0)];
fn hex(v: u32) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from((v >> 16) & 255) / 255.0,
        f64::from((v >> 8) & 255) / 255.0,
        f64::from(v & 255) / 255.0,
        1.0,
    )
}


/// How many of the groups (widths in points, first to last) fit in `avail`: all of them, or as
/// many as leave room for the "more" button (`more` wide). Always at least the first group.
pub fn groups_that_fit(widths: &[f64], avail: f64, more: f64) -> usize {
    if widths.iter().sum::<f64>() <= avail {
        return widths.len();
    }
    let mut used = more;
    let mut n = 0;
    for w in widths {
        if used + w > avail {
            break;
        }
        used += w;
        n += 1;
    }
    n.max(1)
}

fn redraw(v: &NSView) {
    v.setNeedsDisplay(true);
}

// MARK: the button

#[derive(Default)]
pub struct ButtonIvars {
    hover: Cell<bool>,
    on: Cell<bool>,
}

define_class!(
    /// A flat toolbar button: a #e8eaed rounded background on hover, #d3e3fd while it is on. With a
    /// menu set, a press opens the menu under the button.
    // SAFETY: NSButton may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocToolButton"]
    #[ivars = ButtonIvars]
    pub struct TbButton;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for TbButton {}

    impl TbButton {
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _e: &NSEvent) {
            self.ivars().hover.set(true);
            redraw(self);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &NSEvent) {
            self.ivars().hover.set(false);
            redraw(self);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            let fill = if self.ivars().on.get() {
                Some(hex(0xd3e3fd))
            } else if self.ivars().hover.get() && self.isEnabled() {
                Some(hex(0xe8eaed))
            } else {
                None
            };
            if let Some(c) = fill {
                c.setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), 6.0, 6.0).fill();
            }
            // SAFETY: NSButton's own drawing (the symbol or the title) goes over the background.
            unsafe {
                let _: () = msg_send![super(self), drawRect: dirty];
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            // A split button (an action and a menu): the icon acts, the arrow at the right opens the menu.
            let at = self.convertPoint_fromView(e.locationInWindow(), None);
            let split_click = self.action().is_some() && at.x < self.bounds().size.width - 16.0;
            if !split_click && let Some(menu) = self.menu() {
                crate::features::window::pop_up_at(&menu, NSPoint::new(0.0, -2.0), self);
                self.ivars().hover.set(false);
                redraw(self);
                return;
            }
            // SAFETY: the button's own tracking loop, which sends the action.
            unsafe {
                let _: () = msg_send![super(self), mouseDown: e];
            }
        }
    }
);

impl TbButton {
    pub(super) fn new(mtm: MainThreadMarker) -> Retained<TbButton> {
        let this = Self::alloc(mtm).set_ivars(ButtonIvars::default());
        // SAFETY: NSButton's `init`.
        let this: Retained<TbButton> = unsafe { msg_send![super(this), init] };
        this.setBordered(false);
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        // SAFETY: the area is owned by the button's view; its owner is held weakly.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::InVisibleRect,
                Some(&*this as &AnyObject),
                None,
            )
        };
        this.addTrackingArea(&area);
        this
    }

    fn set_on(&self, on: bool) {
        self.ivars().on.set(on);
        self.setState(isize::from(on));
        redraw(self);
    }
}

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    let i = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(label)))?;
    // SAFETY: an immutable extern static.
    let weight = unsafe { objc2_app_kit::NSFontWeightRegular };
    i.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPointSize_weight(15.0, weight))
}

fn styled(cx: &AppContext, text: &str) -> Retained<objc2_foundation::NSMutableAttributedString> {
    let attr = objc2_foundation::NSMutableAttributedString::initWithString(objc2_foundation::NSMutableAttributedString::alloc(), &NSString::from_str(text));
    let font = super::header::docs_font(cx, 14.0, Weight::Regular);
    let col = hex(0x1f1f1f);
    let range = objc2_foundation::NSRange::new(0, text.encode_utf16().count());
    // SAFETY: font and colour attributes over the whole string.
    unsafe {
        let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSFont"), value: &*font, range: range];
        let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSColor"), value: &*col, range: range];
    }
    attr
}

fn label_it(b: &NSButton, label: &str) {
    b.setToolTip(Some(&NSString::from_str(label)));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
}

fn size_it(v: &NSView, w: f64) {
    v.widthAnchor().constraintEqualToConstant(w).setActive(true);
    v.heightAnchor().constraintEqualToConstant(28.0).setActive(true);
}

/// An icon button that acts through `docAct:` with `tag`.
fn icon_button(cx: &AppContext, target: &Target, name: &str, label: &str, tag: isize) -> Retained<TbButton> {
    let b = TbButton::new(cx.mtm);
    match symbol(name, label) {
        Some(i) => b.setImage(Some(&i)),
        None => b.setTitle(&NSString::from_str(label)),
    }
    b.setContentTintColor(Some(&hex(0x3c4043)));
    // SAFETY: `docAct:` is on `Target`, which the editor keeps alive.
    unsafe {
        b.setTarget(Some(target));
        b.setAction(Some(sel!(docAct:)));
    }
    b.setTag(tag);
    label_it(&b, label);
    size_it(&b, 28.0);
    b
}

/// A letter button (B, I, U) drawn from a symbol.
fn menu_item(cx: &AppContext, target: &Target, title: &str, tag: isize) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(cx.mtm);
    item.setTitle(&NSString::from_str(title));
    item.setTag(tag);
    // SAFETY: `docAct:` is on `Target`.
    unsafe {
        item.setTarget(Some(target));
        item.setAction(Some(sel!(docAct:)));
    }
    item
}

/// A flat text button with a down arrow that opens `menu`.
fn face_button(cx: &AppContext, label: &str, text: &str, width: f64, menu: &NSMenu) -> Retained<TbButton> {
    let b = TbButton::new(cx.mtm);
    b.setAlignment(NSTextAlignment::Left);
    b.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    b.setAttributedTitle(&styled(cx, &format!("{text} \u{25BE}")));
    // SAFETY: a menu the button keeps for its press.
    unsafe { b.setMenu(Some(menu)) };
    label_it(&b, label);
    size_it(&b, width);
    b
}

/// An icon button with a down arrow that opens `menu`.
fn icon_menu(cx: &AppContext, name: &str, label: &str, menu: &NSMenu) -> Retained<TbButton> {
    let b = TbButton::new(cx.mtm);
    if let Some(i) = symbol(name, label) {
        b.setImage(Some(&i));
    }
    b.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeft);
    b.setAttributedTitle(&styled(cx, "\u{25BE}"));
    b.setContentTintColor(Some(&hex(0x3c4043)));
    // SAFETY: a menu the button keeps for its press.
    unsafe { b.setMenu(Some(menu)) };
    label_it(&b, label);
    size_it(&b, 40.0);
    b
}

fn separator(mtm: MainThreadMarker) -> Retained<NSBox> {
    let s = NSBox::new(mtm);
    s.setBoxType(NSBoxType::Custom);
    s.setBorderWidth(0.0);
    s.setFillColor(&hex(0xc7c7c7));
    s.setTranslatesAutoresizingMaskIntoConstraints(false);
    s.widthAnchor().constraintEqualToConstant(1.0).setActive(true);
    s.heightAnchor().constraintEqualToConstant(20.0).setActive(true);
    s.setAccessibilityElement(false);
    s
}

/// The text colour or highlight menu: the reset entry, Google's colour grid and Custom.
fn grid_menu(cx: &AppContext, target: &Target, none: &str, highlight: bool) -> Retained<NSMenu> {
    use super::header::gmenus::{colour_grid, menu_item, tag_of};
    let menu = NSMenu::new(cx.mtm);
    let code = if highlight { "highlight" } else { "text_colour" };
    menu.addItem(&menu_item(target, cx.mtm, none, tag_of(code, 0), "", false, false));
    let grid = NSMenuItem::new(cx.mtm);
    grid.setView(Some(&colour_grid(cx.mtm, target.tab_id(), highlight)));
    menu.addItem(&grid);
    menu.addItem(&menu_item(target, cx.mtm, "Custom\u{2026}", tag_of(code, 1), "", false, false));
    menu
}

/// The font menu: recent fonts, More fonts, Google's usual fonts (each in its own face), the system font.
fn rebuild_font_menu(cx: &AppContext, target: &Target, menu: &NSMenu, families: &[String], recent: &[String]) {
    menu.removeAllItems();
    let item_for = |name: &str| -> Option<Retained<NSMenuItem>> {
        let i = families.iter().position(|f| f == name)?;
        let it = menu_item(cx, target, name, FONT_ITEM + i as isize);
        if let Some(face) = objc2_app_kit::NSFont::fontWithName_size(&NSString::from_str(name), 14.0) {
            let attr = objc2_foundation::NSMutableAttributedString::initWithString(objc2_foundation::NSMutableAttributedString::alloc(), &NSString::from_str(name));
            // SAFETY: the item's own face over its title.
            unsafe {
                let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSFont"), value: &*face, range: objc2_foundation::NSRange::new(0, name.encode_utf16().count())];
                let _: () = msg_send![&*it, setAttributedTitle: &*attr];
            }
        }
        Some(it)
    };
    let recents: Vec<_> = recent.iter().filter_map(|n| item_for(n)).collect();
    if !recents.is_empty() {
        for r in &recents {
            menu.addItem(r);
        }
        menu.addItem(&NSMenuItem::separatorItem(cx.mtm));
    }
    menu.addItem(&super::header::gmenus::menu_item(target, cx.mtm, "More fonts\u{2026}", super::header::gmenus::tag_of("font_more", 0), "", false, false));
    menu.addItem(&NSMenuItem::separatorItem(cx.mtm));
    for name in super::header::gmenus::COMMON_FONTS {
        if let Some(i) = item_for(name) {
            menu.addItem(&i);
        }
    }
    menu.addItem(&NSMenuItem::separatorItem(cx.mtm));
    if let Some(i) = item_for(SYSTEM_FONT) {
        menu.addItem(&i);
    }
}

fn list_menu(cx: &AppContext, target: &Target, items: &[(String, isize)]) -> Retained<NSMenu> {
    let menu = NSMenu::new(cx.mtm);
    for (t, tag) in items {
        menu.addItem(&menu_item(cx, target, t, *tag));
    }
    menu
}

// MARK: the helper object (colour panel, menu search)

#[derive(Default)]
pub struct AuxIvars {
    target: RefCell<Option<Retained<Target>>>,
    popover: RefCell<Option<Retained<objc2_app_kit::NSPopover>>>,
    field: RefCell<Option<Retained<NSTextField>>>,
    rows: RefCell<Option<Retained<NSStackView>>>,
}

define_class!(
    /// Receives the colour panel's colour and runs the menu search.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocToolbarAux"]
    #[ivars = AuxIvars]
    pub struct Aux;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Aux {}

    impl Aux {
        #[unsafe(method(searchRun:))]
        fn search_run(&self, _sender: Option<&AnyObject>) {
            let q = self.ivars().field.borrow().as_ref().map(|f| f.stringValue().to_string()).unwrap_or_default();
            if let Some((_, tag)) = search(&q).first() {
                self.close();
                self.forward(*tag);
            }
        }

        #[unsafe(method(runRow:))]
        fn run_row(&self, sender: Option<&AnyObject>) {
            // SAFETY: a button.
            let tag: isize = sender.map_or(0, |s| unsafe { msg_send![s, tag] });
            self.close();
            self.forward(tag);
        }

        #[unsafe(method(controlTextDidChange:))]
        fn text_changed(&self, _n: &objc2_foundation::NSNotification) {
            self.refresh();
        }
    }
);

impl Aux {
    fn new(mtm: MainThreadMarker, target: &Target) -> Retained<Aux> {
        let this = Self::alloc(mtm).set_ivars(AuxIvars::default());
        // SAFETY: NSObject's `init`.
        let this: Retained<Aux> = unsafe { msg_send![super(this), init] };
        *this.ivars().target.borrow_mut() = Some(target.retain());
        this
    }

    /// Runs the toolbar action `tag` as if its button was pressed.
    fn forward(&self, tag: isize) {
        let Some(t) = self.ivars().target.borrow().clone() else { return };
        let item = NSMenuItem::new(self.mtm());
        item.setTag(tag);
        // SAFETY: `docAct:` reads only the sender's tag.
        unsafe {
            let _: () = msg_send![&*t, docAct: &*item];
        }
    }

    fn close(&self) {
        if let Some(p) = self.ivars().popover.borrow().as_ref() {
            p.close();
        }
    }

    /// Rebuilds the result rows for the text in the field.
    fn refresh(&self) {
        let q = self.ivars().field.borrow().as_ref().map(|f| f.stringValue().to_string()).unwrap_or_default();
        let found = search(&q);
        let Some(rows) = self.ivars().rows.borrow().clone() else { return };
        for v in rows.arrangedSubviews().iter() {
            rows.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        for (name, tag) in found.iter().take(8) {
            let b = TbButton::new(self.mtm());
            b.setAlignment(NSTextAlignment::Left);
            b.setTitle(&NSString::from_str(name));
            b.setTag(*tag);
            label_it(&b, name);
            // SAFETY: `runRow:` is on this object, which the toolbar keeps alive.
            unsafe {
                b.setTarget(Some(self));
                b.setAction(Some(sel!(runRow:)));
            }
            size_it(&b, 260.0);
            rows.addArrangedSubview(&b);
        }
        let h = 44.0 + 28.0 * found.len().min(8) as f64;
        if let Some(p) = self.ivars().popover.borrow().as_ref() {
            p.setContentSize(NSSize::new(280.0, h));
        }
    }
}

/// Everything the menu search can run: (name, toolbar tag).
pub fn search_entries() -> Vec<(String, isize)> {
    let mut v: Vec<(String, isize)> = vec![
        ("Undo".into(), UNDO),
        ("Redo".into(), REDO),
        ("Print".into(), PRINT),
        ("Spell check".into(), SPELL),
        ("Paint format".into(), PAINT),
        ("Bold".into(), BOLD),
        ("Italic".into(), ITALIC),
        ("Underline".into(), UNDERLINE),
        ("Strikethrough".into(), STRIKE),
        ("Insert link".into(), LINK),
        ("Add comment".into(), COMMENT),
        ("Insert image from computer".into(), UPLOAD),
        ("Insert image by URL".into(), BY_URL),
        ("Insert table".into(), TABLE),
        ("Align left".into(), LEFT),
        ("Align centre".into(), CENTRE),
        ("Align right".into(), RIGHT),
        ("Justify".into(), JUSTIFY),
        ("Bulleted list".into(), BULLETS),
        ("Numbered list".into(), NUMBERS),
        ("Checklist".into(), CHECKLIST),
        ("Decrease indent".into(), INDENT_LESS),
        ("Increase indent".into(), INDENT_MORE),
        ("Clear formatting".into(), CLEAR),
        ("Editing mode".into(), MODE_EDIT),
        ("Viewing mode".into(), MODE_VIEW),
        ("Share".into(), SHARE),
    ];
    v.extend(Style::ALL.iter().enumerate().map(|(i, s)| (s.name().to_owned(), STYLE_ITEM + i as isize)));
    v.extend(SPACINGS.iter().enumerate().map(|(i, s)| (format!("Line spacing: {}", s.0), SPACING_ITEM + i as isize)));
    v.extend(zoom::LEVELS.iter().enumerate().map(|(i, l)| (format!("Zoom: {}", l.0), ZOOM_ITEM + i as isize)));
    v
}

/// The actions whose name matches `query`: exact matches first, then names that start with it,
/// then names that contain it. An empty query lists everything.
pub fn search(query: &str) -> Vec<(String, isize)> {
    let q = query.trim().to_lowercase();
    let all = search_entries();
    let rank = |n: &str| {
        let n = n.to_lowercase();
        if n == q {
            0
        } else if n.starts_with(&q) {
            1
        } else if n.contains(&q) {
            2
        } else {
            3
        }
    };
    let mut hits: Vec<(usize, (String, isize))> = all.into_iter().map(|e| (rank(&e.0), e)).filter(|(r, _)| *r < 3 || q.is_empty()).collect();
    hits.sort_by_key(|h| h.0);
    hits.into_iter().map(|h| h.1).collect()
}

/// The search popover under the magnifier.
fn open_search(ed: &Editor) {
    let t = &ed.toolbar;
    let mtm = ed.cx.mtm;
    let field = objc2_app_kit::NSSearchField::new(mtm);
    field.setPlaceholderString(Some(&NSString::from_str("Search the menus")));
    field.setAccessibilityLabel(Some(&NSString::from_str("Search the menus")));
    field.setSendsWholeSearchString(true);
    field.setTranslatesAutoresizingMaskIntoConstraints(false);
    field.widthAnchor().constraintEqualToConstant(260.0).setActive(true);
    // SAFETY: the helper object is kept alive by the toolbar; it receives Return and text changes.
    unsafe {
        field.setTarget(Some(&t.aux));
        field.setAction(Some(sel!(searchRun:)));
        let center = objc2_foundation::NSNotificationCenter::defaultCenter();
        let _: () = msg_send![&*center, removeObserver: &*t.aux];
        let name = NSString::from_str("NSControlTextDidChangeNotification");
        let _: () = msg_send![&*center, addObserver: &*t.aux, selector: sel!(controlTextDidChange:), name: &*name, object: &*field];
    }
    let rows = NSStackView::new(mtm);
    rows.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    rows.setSpacing(0.0);
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setSpacing(8.0);
    stack.setEdgeInsets(NSEdgeInsets { top: 10.0, left: 10.0, bottom: 10.0, right: 10.0 });
    stack.addArrangedSubview(&field);
    stack.addArrangedSubview(&rows);
    let view: Retained<NSView> = Retained::into_super(stack);
    let vc = objc2_app_kit::NSViewController::new(mtm);
    vc.setView(&view);
    let pop = objc2_app_kit::NSPopover::new(mtm);
    pop.setBehavior(objc2_app_kit::NSPopoverBehavior::Transient);
    pop.setContentViewController(Some(&vc));
    *t.aux.ivars().field.borrow_mut() = Some(Retained::into_super(field));
    *t.aux.ivars().rows.borrow_mut() = Some(rows);
    *t.aux.ivars().popover.borrow_mut() = Some(pop.clone());
    t.aux.refresh();
    pop.showRelativeToRect_ofView_preferredEdge(NSRect::ZERO, &t.search_btn, objc2_foundation::NSRectEdge::MinY);
}

define_class!(
    /// The font size box: a click also drops down the preset sizes.
    // SAFETY: NSTextField may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocSizeField"]
    #[ivars = SizeIvars]
    pub struct SizeField;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for SizeField {}

    impl SizeField {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            // SAFETY: NSTextField's own click (it starts editing).
            unsafe {
                let _: () = msg_send![super(self), mouseDown: e];
            }
            // Cloned out: the menu runs its own loop, and `menu` must not stay borrowed meanwhile.
            let menu = self.ivars().menu.borrow().clone();
            if let Some(m) = menu {
                crate::features::window::pop_up_at(&m, NSPoint::new(0.0, -4.0), self);
            }
        }
    }
);

#[derive(Default)]
pub struct SizeIvars {
    menu: RefCell<Option<Retained<NSMenu>>>,
}


// MARK: folding

/// One line of the "more" menu: an item, or a submenu of items.
enum Entry {
    Item(String, isize),
    Sub(String, Vec<(String, isize)>),
}

pub struct Fold {
    /// Each group's stack and its width.
    groups: Vec<(Retained<NSStackView>, f64)>,
    more: Retained<TbButton>,
    more_width: f64,
    entries: Vec<Vec<Entry>>,
    target: Retained<Target>,
    shown: Cell<usize>,
}

#[derive(Default)]
pub struct PillIvars {
    fold: RefCell<Option<Fold>>,
    row: RefCell<Option<Retained<NSStackView>>>,
}

define_class!(
    /// The rounded bar; it folds the groups that do not fit whenever its size changes.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocToolbar"]
    #[ivars = PillIvars]
    pub struct Pill;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Pill {}

    impl Pill {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            hex(0xedf2fa).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), RADIUS, RADIUS).fill();
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: NSView's own setFrameSize:.
            unsafe {
                let _: () = msg_send![super(self), setFrameSize: size];
            }
            self.fold();
        }

        #[unsafe(method(layout))]
        fn layout(&self) {
            // SAFETY: NSView's own layout.
            unsafe {
                let _: () = msg_send![super(self), layout];
            }
            self.fold();
        }
    }
);

impl Pill {
    /// Shows as many groups as fit and puts the rest in the "more" menu.
    pub fn fold(&self) {
        let guard = self.ivars().fold.borrow();
        let Some(f) = guard.as_ref() else { return };
        let widths: Vec<f64> = f.groups.iter().map(|g| g.1).collect();
        let n = groups_that_fit(&widths, self.bounds().size.width - 2.0 * PAD, f.more_width);
        if n == f.shown.get() && f.groups.iter().enumerate().all(|(i, g)| g.0.isHidden() == (i >= n)) {
            return;
        }
        f.shown.set(n);
        for (i, g) in f.groups.iter().enumerate() {
            g.0.setHidden(i >= n);
        }
        f.more.setHidden(n >= f.groups.len());
        let menu = NSMenu::new(self.mtm());
        for entries in &f.entries[n.min(f.entries.len())..] {
            for e in entries {
                match e {
                    Entry::Item(t, tag) => menu.addItem(&menu_item_for(self.mtm(), &f.target, t, *tag)),
                    Entry::Sub(t, items) => {
                        let sub = NSMenu::new(self.mtm());
                        for (st, tag) in items {
                            sub.addItem(&menu_item_for(self.mtm(), &f.target, st, *tag));
                        }
                        let item = NSMenuItem::new(self.mtm());
                        item.setTitle(&NSString::from_str(t));
                        item.setSubmenu(Some(&sub));
                        menu.addItem(&item);
                    }
                }
            }
            menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
        }
        if menu.numberOfItems() > 0 {
            menu.removeItemAtIndex(menu.numberOfItems() - 1);
        }
        // SAFETY: a menu the button keeps for its press.
        unsafe { f.more.setMenu(Some(&menu)) };
        if let Some(row) = self.ivars().row.borrow().as_ref() {
            row.layoutSubtreeIfNeeded();
        }
    }
}

fn menu_item_for(mtm: MainThreadMarker, target: &Target, title: &str, tag: isize) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    item.setTag(tag);
    // SAFETY: `docAct:` is on `Target`.
    unsafe {
        item.setTarget(Some(target));
        item.setAction(Some(sel!(docAct:)));
    }
    item
}

/// What Paint format picked up: the look to give the next selection.
struct Paint {
    attrs: Retained<AnyObject>,
    source: NSRange,
    last: Option<NSRange>,
    sticky: bool,
}

pub struct Toolbar {
    /// The pill itself (height [`HEIGHT`], rounded, no outer margins).
    pub view: Retained<NSView>,
    pill: Retained<Pill>,
    buttons: Vec<(usize, isize, Retained<TbButton>)>,
    /// Every control's accessibility label, left to right.
    labels: Vec<(String, Retained<NSView>)>,
    style: Retained<TbButton>,
    style_menu: Retained<NSMenu>,
    font: Retained<TbButton>,
    font_menu: Retained<NSMenu>,
    families: Vec<String>,
    recent: RefCell<Vec<String>>,
    zoom: Retained<TbButton>,
    zoom_menu: Retained<NSMenu>,
    size: Retained<SizeField>,
    spacing_menu: Retained<NSMenu>,
    check_menu: Retained<NSMenu>,
    mode_menu: Retained<NSMenu>,
    search_btn: Retained<TbButton>,
    aux: Retained<Aux>,
    paint: RefCell<Option<Paint>>,
    paint_pressed: Cell<Option<std::time::Instant>>,
    monitor: RefCell<Option<Retained<AnyObject>>>,
    strike_checked: Cell<bool>,
    viewing: Cell<bool>,
    shown: RefCell<[String; 3]>,
    spacing_value: Cell<f64>,
    syncing: Cell<bool>,
}

/// An icon with a down arrow whose icon part acts (tag `tag`) and whose arrow opens `menu`.
fn split_button(cx: &AppContext, target: &Target, name: &str, label: &str, tag: isize, menu: &NSMenu) -> Retained<TbButton> {
    let b = icon_menu(cx, name, label, menu);
    // SAFETY: `docAct:` is on `Target`, which the editor keeps alive.
    unsafe {
        b.setTarget(Some(target));
        b.setAction(Some(sel!(docAct:)));
    }
    b.setTag(tag);
    b
}

impl Toolbar {
    pub fn build(cx: &Rc<AppContext>, target: &Target) -> Toolbar {
        let mtm = cx.mtm;
        let pill = Pill::alloc(mtm).set_ivars(PillIvars::default());
        // SAFETY: NSView's designated initialiser.
        let pill: Retained<Pill> = unsafe { msg_send![super(pill), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(900.0, HEIGHT))] };
        // The bar is light in dark mode too, like the page.
        // SAFETY: NSAppearance lookup by name.
        unsafe {
            let aqua: Option<Retained<AnyObject>> = msg_send![objc2::class!(NSAppearance), appearanceNamed: &*NSString::from_str("NSAppearanceNameAqua")];
            let _: () = msg_send![&*pill, setAppearance: aqua.as_deref()];
        }
        pill.setAccessibilityLabel(Some(&NSString::from_str("Formatting toolbar")));

        let aux = Aux::new(mtm, target);
        let buttons: RefCell<Vec<(usize, isize, Retained<TbButton>)>> = RefCell::new(Vec::new());
        let labels: RefCell<Vec<(String, Retained<NSView>)>> = RefCell::new(Vec::new());
        let mut groups: Vec<Retained<NSStackView>> = Vec::new();
        let mut entries: Vec<Vec<Entry>> = Vec::new();
        let new_group = |first: bool| {
            let g = NSStackView::new(mtm);
            g.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
            g.setSpacing(2.0);
            if !first {
                let s = separator(mtm);
                g.addArrangedSubview(&s);
                g.setCustomSpacing_afterView(4.0, &s);
            }
            g
        };
        // Adds a control to group `g` and notes its label for the order check.
        let add = |g: &NSStackView, label: &str, v: &NSView| {
            g.addArrangedSubview(v);
            labels.borrow_mut().push((label.to_owned(), v.retain()));
        };
        let icon = |g: &NSStackView, gi: usize, name: &str, label: &str, tag: isize| {
            let b = icon_button(cx, target, name, label, tag);
            add(g, label, &b);
            buttons.borrow_mut().push((gi, tag, b));
        };
        let item = |label: &str, tag: isize| Entry::Item(label.to_owned(), tag);

        // 0: search, undo, redo, print, spell check, paint format.
        let g = new_group(true);
        let search_btn = icon_button(cx, target, "magnifyingglass", "Search the menus", SEARCH);
        add(&g, "Search the menus", &search_btn);
        buttons.borrow_mut().push((0, SEARCH, search_btn.clone()));
        icon(&g, 0, "arrow.uturn.backward", "Undo", UNDO);
        icon(&g, 0, "arrow.uturn.forward", "Redo", REDO);
        icon(&g, 0, "printer", "Print", PRINT);
        icon(&g, 0, "textformat.abc.dottedunderline", "Spell check", SPELL);
        icon(&g, 0, "paintbrush", "Paint format", PAINT);
        entries.push(vec![item("Search the menus", SEARCH), item("Undo", UNDO), item("Redo", REDO), item("Print", PRINT), item("Spell check", SPELL), item("Paint format", PAINT)]);
        groups.push(g);

        // 1: zoom (Fit first, then the percentages).
        let g = new_group(false);
        let zoom_items: Vec<(String, isize)> = zoom::menu_order().into_iter().map(|i| (zoom::LEVELS[i].0.to_owned(), ZOOM_ITEM + i as isize)).collect();
        let zoom_menu = list_menu(cx, target, &zoom_items);
        let zoom_b = face_button(cx, "Zoom", "100%", 60.0, &zoom_menu);
        add(&g, "Zoom", &zoom_b);
        entries.push(vec![Entry::Sub("Zoom".into(), zoom_items)]);
        groups.push(g);

        // 2: paragraph style, each entry drawn in its own style.
        let g = new_group(false);
        let style_items: Vec<(String, isize)> = Style::ALL.iter().enumerate().map(|(i, s)| (s.name().to_owned(), STYLE_ITEM + i as isize)).collect();
        let style_menu = list_menu(cx, target, &style_items);
        for (i, item) in style_menu.itemArray().iter().enumerate() {
            // Each entry is drawn in its own style, as Google's menu does.
            let st = Style::ALL[i];
            let px = match st {
                Style::Normal => 13.0,
                Style::Title => 24.0,
                Style::Subtitle => 15.0,
                Style::Heading(1) => 20.0,
                Style::Heading(2) => 17.0,
                Style::Heading(3) => 15.0,
                Style::Heading(_) => 13.0,
            };
            let attr = objc2_foundation::NSMutableAttributedString::initWithString(objc2_foundation::NSMutableAttributedString::alloc(), &NSString::from_str(st.name()));
            let font = super::header::docs_font(cx, px, Weight::Regular);
            let col = hex(st.colour().unwrap_or(0x1f1f1f));
            let range = objc2_foundation::NSRange::new(0, st.name().encode_utf16().count());
            // SAFETY: font and colour attributes over the whole title.
            unsafe {
                let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSFont"), value: &*font, range: range];
                let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSColor"), value: &*col, range: range];
                let _: () = msg_send![&*item, setAttributedTitle: &*attr];
            }
        }
        let style_b = face_button(cx, "Paragraph style", Style::Normal.name(), 108.0, &style_menu);
        add(&g, "Paragraph style", &style_b);
        entries.push(vec![Entry::Sub("Style".into(), style_items)]);
        groups.push(g);

        // 3: font.
        let g = new_group(false);
        let mut families = vec![SYSTEM_FONT.to_owned()];
        families.extend(NSFontManagerFamilies::all());
        let font_menu = NSMenu::new(mtm);
        rebuild_font_menu(cx, target, &font_menu, &families, &[]);
        let font_b = face_button(cx, "Font", SYSTEM_FONT, 96.0, &font_menu);
        add(&g, "Font", &font_b);
        let font_items: Vec<(String, isize)> = super::header::gmenus::COMMON_FONTS.iter().filter_map(|n| families.iter().position(|f| f == n).map(|i| ((*n).to_owned(), FONT_ITEM + i as isize))).collect();
        entries.push(vec![Entry::Sub("Font".into(), font_items)]);
        groups.push(g);

        // 4: size.
        let g = new_group(false);
        icon(&g, 4, "minus", "Decrease font size", SIZE_DOWN);
        let size = SizeField::alloc(mtm).set_ivars(SizeIvars::default());
        // SAFETY: NSTextField's `init`.
        let size: Retained<SizeField> = unsafe { msg_send![super(size), init] };
        size.setStringValue(&NSString::from_str("11"));
        size.setFont(Some(&super::header::docs_font(cx, 14.0, Weight::Regular)));
        size.setTextColor(Some(&hex(0x202124)));
        size.setAlignment(NSTextAlignment::Center);
        size.setBordered(false);
        size.setEditable(true);
        size.setDrawsBackground(false);
        size.setFocusRingType(objc2_app_kit::NSFocusRingType::None);
        size.setAccessibilityLabel(Some(&NSString::from_str("Font size")));
        let size_menu = NSMenu::new(mtm);
        super::header::gmenus::fill_into(mtm, target, &size_menu, super::header::gmenus::SIZES.iter().map(|p| super::header::gmenus::size_node(*p)).collect());
        *size.ivars().menu.borrow_mut() = Some(size_menu);
        // SAFETY: `docSize:` is on `Target`.
        unsafe {
            size.setTarget(Some(target));
            size.setAction(Some(sel!(docSize:)));
        }
        let boxed = NSBox::new(mtm);
        boxed.setBoxType(NSBoxType::Custom);
        boxed.setBorderColor(&hex(0x747775));
        boxed.setBorderWidth(1.0);
        boxed.setCornerRadius(4.0);
        boxed.setFillColor(&NSColor::clearColor());
        boxed.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
        boxed.setContentViewMargins(NSSize::ZERO);
        // The field sits centred in a plain holder: a text field fills its frame from the top.
        let holder = NSView::new(mtm);
        size.setTranslatesAutoresizingMaskIntoConstraints(false);
        holder.addSubview(&size);
        size.centerYAnchor().constraintEqualToAnchor(&holder.centerYAnchor()).setActive(true);
        size.leadingAnchor().constraintEqualToAnchor(&holder.leadingAnchor()).setActive(true);
        size.trailingAnchor().constraintEqualToAnchor(&holder.trailingAnchor()).setActive(true);
        boxed.setContentView(Some(&holder));
        boxed.setTranslatesAutoresizingMaskIntoConstraints(false);
        boxed.widthAnchor().constraintEqualToConstant(30.0).setActive(true);
        boxed.heightAnchor().constraintEqualToConstant(22.0).setActive(true);
        add(&g, "Font size", &boxed);
        icon(&g, 4, "plus", "Increase font size", SIZE_UP);
        let size_entries = vec![item("Decrease font size", SIZE_DOWN), item("Increase font size", SIZE_UP)];
        entries.push(size_entries);
        groups.push(g);

        // 5: bold, italic, underline, text colour, highlight.
        let g = new_group(false);
        icon(&g, 5, "bold", "Bold", BOLD);
        icon(&g, 5, "italic", "Italic", ITALIC);
        icon(&g, 5, "underline", "Underline", UNDERLINE);
        let text_menu = grid_menu(cx, target, "Reset", false);
        add(&g, "Text colour", &icon_menu(cx, "textformat", "Text colour", &text_menu));
        let hi_menu = grid_menu(cx, target, "None", true);
        add(&g, "Highlight colour", &icon_menu(cx, "highlighter", "Highlight colour", &hi_menu));
        let swatch_subs = |base: isize, none: &str| {
            let mut v = vec![(none.to_owned(), base)];
            v.extend(super::header::gmenus::palette()[1].iter().enumerate().map(|(i, c)| (format!("#{c:06x}"), base + 1 + i as isize)));
            v
        };
        entries.push(vec![
            item("Bold", BOLD),
            item("Italic", ITALIC),
            item("Underline", UNDERLINE),
            Entry::Sub("Text colour".into(), swatch_subs(super::header::gmenus::tag_of("text_colour", 0), "Reset")),
            Entry::Sub("Highlight colour".into(), swatch_subs(super::header::gmenus::tag_of("highlight", 0), "None")),
        ]);
        groups.push(g);

        // 6: link, comment, image.
        let g = new_group(false);
        icon(&g, 6, "link", "Insert link", LINK);
        icon(&g, 6, "plus.bubble", "Add comment", COMMENT);
        let image_items: Vec<(String, isize)> = vec![("Upload from computer".into(), UPLOAD), ("By URL".into(), BY_URL)];
        add(&g, "Insert image", &icon_menu(cx, "photo", "Insert image", &list_menu(cx, target, &image_items)));
        entries.push(vec![item("Insert link", LINK), item("Add comment", COMMENT), Entry::Sub("Insert image".into(), image_items)]);
        groups.push(g);

        // 7: alignment, spacing, checklist, bullets, numbers.
        let g = new_group(false);
        let align_items: Vec<(String, isize)> =
            [("Align left", LEFT), ("Align centre", CENTRE), ("Align right", RIGHT), ("Justify", JUSTIFY)].iter().map(|(t, k)| ((*t).to_owned(), *k)).collect();
        let align_menu = NSMenu::new(mtm);
        super::header::gmenus::fill_into(mtm, target, &align_menu, super::header::gmenus::align_nodes());
        add(&g, "Align", &icon_menu(cx, "text.alignleft", "Align", &align_menu));
        let spacing_menu = NSMenu::new(mtm);
        let spacing_items: Vec<(String, isize)> = SPACINGS.iter().enumerate().map(|(i, s)| (s.0.to_owned(), SPACING_ITEM + i as isize)).collect();
        super::header::gmenus::fill_into(mtm, target, &spacing_menu, super::header::gmenus::spacing_nodes(None));
        add(&g, "Line & paragraph spacing", &icon_menu(cx, "arrow.up.and.down.text.horizontal", "Line & paragraph spacing", &spacing_menu));
        let check_menu = NSMenu::new(mtm);
        check_menu.addItem(&menu_item(cx, target, "Checklist", CHECKLIST));
        check_menu.addItem(&menu_item(cx, target, "Strike through checked items", CHECK_STRIKE));
        let b = split_button(cx, target, "checklist", "Checklist", CHECKLIST, &check_menu);
        add(&g, "Checklist", &b);
        buttons.borrow_mut().push((7, CHECKLIST, b));
        let styles_nodes = || super::header::gmenus::list_style_nodes();
        let bullet_menu = NSMenu::new(mtm);
        super::header::gmenus::fill_into(mtm, target, &bullet_menu, styles_nodes());
        let b = split_button(cx, target, "list.bullet", "Bulleted list", BULLETS, &bullet_menu);
        add(&g, "Bulleted list", &b);
        buttons.borrow_mut().push((7, BULLETS, b));
        let number_menu = NSMenu::new(mtm);
        super::header::gmenus::fill_into(mtm, target, &number_menu, styles_nodes());
        let b = split_button(cx, target, "list.number", "Numbered list", NUMBERS, &number_menu);
        add(&g, "Numbered list", &b);
        buttons.borrow_mut().push((7, NUMBERS, b));
        entries.push(vec![
            Entry::Sub("Align".into(), align_items),
            Entry::Sub("Line & paragraph spacing".into(), spacing_items),
            item("Checklist", CHECKLIST),
            item("Bulleted list", BULLETS),
            item("Numbered list", NUMBERS),
        ]);
        groups.push(g);

        // 8: indent and clear formatting.
        let g = new_group(false);
        icon(&g, 8, "decrease.indent", "Decrease indent", INDENT_LESS);
        icon(&g, 8, "increase.indent", "Increase indent", INDENT_MORE);
        icon(&g, 8, "pencil.slash", "Clear formatting", CLEAR);
        entries.push(vec![item("Decrease indent", INDENT_LESS), item("Increase indent", INDENT_MORE), item("Clear formatting", CLEAR)]);
        groups.push(g);

        // The "more" button, then a spring, then the editing-mode menu at the right end.
        let more = icon_button(cx, target, "ellipsis", "More tools", 0);
        // SAFETY: no action: a press opens the menu.
        unsafe { more.setAction(None) };
        more.setHidden(true);
        let spring = NSView::new(mtm);
        spring.setTranslatesAutoresizingMaskIntoConstraints(false);
        spring.setContentHuggingPriority_forOrientation(1.0, objc2_app_kit::NSLayoutConstraintOrientation::Horizontal);
        let mode_menu = list_menu(cx, target, &[("Editing".to_owned(), MODE_EDIT), ("Viewing".to_owned(), MODE_VIEW)]);
        let mode = icon_menu(cx, "pencil", "Editing mode", &mode_menu);
        mark(&mode_menu, MODE_EDIT);
        labels.borrow_mut().push(("Editing mode".to_owned(), Retained::into_super(Retained::into_super(Retained::into_super(mode.clone())))));

        let row = NSStackView::new(mtm);
        row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        row.setSpacing(5.0);
        row.setEdgeInsets(NSEdgeInsets { top: 0.0, left: PAD, bottom: 0.0, right: PAD });
        row.setTranslatesAutoresizingMaskIntoConstraints(false);
        for g in &groups {
            row.addArrangedSubview(g);
        }
        row.addArrangedSubview(&more);
        row.addArrangedSubview(&spring);
        row.addArrangedSubview(&mode);
        pill.addSubview(&row);
        row.leadingAnchor().constraintEqualToAnchor(&pill.leadingAnchor()).setActive(true);
        row.topAnchor().constraintEqualToAnchor(&pill.topAnchor()).setActive(true);
        row.bottomAnchor().constraintEqualToAnchor(&pill.bottomAnchor()).setActive(true);
        // Pins the mode menu to the right end while the pill is wider than the groups.
        let pin = row.trailingAnchor().constraintEqualToAnchor(&pill.trailingAnchor());
        pin.setPriority(100.0);
        pin.setActive(true);

        let widths: Vec<f64> = groups
            .iter()
            .map(|g| {
                g.layoutSubtreeIfNeeded();
                g.fittingSize().width
            })
            .collect();
        *pill.ivars().row.borrow_mut() = Some(row);
        // The "more" button and the mode menu always show: the groups fold to make room for both.
        let more_width = 36.0 + 5.0 + 40.0 + 10.0;
        *pill.ivars().fold.borrow_mut() = Some(Fold {
            groups: groups.into_iter().zip(widths).collect(),
            more,
            more_width,
            entries,
            target: target.retain(),
            shown: Cell::new(usize::MAX),
        });
        pill.fold();
        let view: Retained<NSView> = Retained::into_super(pill.clone());
        Toolbar {
            view,
            pill,
            buttons: buttons.into_inner(),
            labels: labels.into_inner(),
            style: style_b,
            style_menu,
            font: font_b,
            font_menu,
            families,
            recent: RefCell::new(Vec::new()),
            zoom: zoom_b,
            zoom_menu,
            size,
            spacing_menu,
            check_menu,
            mode_menu,
            search_btn,
            aux,
            paint: RefCell::new(None),
            paint_pressed: Cell::new(None),
            monitor: RefCell::new(None),
            strike_checked: Cell::new(true),
            viewing: Cell::new(false),
            shown: RefCell::new(Default::default()),
            spacing_value: Cell::new(1.15),
            syncing: Cell::new(false),
        }
    }

    /// The labels of the controls that show, left to right, for tests.
    pub fn order(&self) -> Vec<String> {
        self.labels.iter().filter(|(_, v)| !v.isHiddenOrHasHiddenAncestor()).map(|(l, _)| l.clone()).collect()
    }

    /// Whether Paint format is waiting for a selection, for tests.
    pub fn paint_armed(&self) -> bool {
        self.paint.borrow().is_some()
    }

    /// Whether the doc is in Viewing mode, for tests.
    pub fn viewing(&self) -> bool {
        self.viewing.get()
    }


    fn button(&self, tag: isize) -> Option<&Retained<TbButton>> {
        self.buttons.iter().find(|(_, t, _)| *t == tag).map(|(_, _, b)| b)
    }

    /// What the style, font, size and spacing controls show now, for tests.
    pub fn popup_values(&self) -> [String; 4] {
        let face = |b: &TbButton| b.attributedTitle().string().to_string().trim_end_matches(" \u{25BE}").to_owned();
        let sp = SPACINGS.iter().find(|(_, v)| (v - self.spacing_value.get()).abs() < 0.03).map_or("1.15", |s| s.0);
        [face(&self.style), face(&self.font), self.size.stringValue().to_string(), sp.to_owned()]
    }

    /// The titles of the style, font, zoom and line spacing dropdowns, for tests.
    pub fn dropdown_titles(&self) -> Vec<(&'static str, Vec<String>)> {
        let names = |m: &NSMenu| m.itemArray().iter().map(|i| if i.isSeparatorItem() { "-".to_owned() } else { i.title().to_string() }).collect::<Vec<_>>();
        vec![("style", names(&self.style_menu)), ("font", names(&self.font_menu)), ("zoom", names(&self.zoom_menu)), ("spacing", names(&self.spacing_menu))]
    }

    /// Whether the toggle with `tag` shows as on (its tint), for tests.
    pub fn is_on(&self, tag: isize) -> bool {
        self.button(tag).is_some_and(|b| b.state() == 1)
    }

    /// How many groups show (the rest are in the "more" menu), for tests.
    pub fn groups_shown(&self) -> usize {
        self.pill.ivars().fold.borrow().as_ref().map_or(0, |f| f.shown.get())
    }

    /// Checks the bar is laid out: it has a width, every button that shows is inside it, and every
    /// button that does not show is in the "more" menu. Returns what is wrong, if anything.
    pub fn audit(&self) -> Result<String, String> {
        let bounds = self.view.bounds();
        if bounds.size.width <= 0.0 {
            return Err("the toolbar has no width".into());
        }
        let guard = self.pill.ivars().fold.borrow();
        let Some(f) = guard.as_ref() else { return Err("no fold state".into()) };
        let more_tags: Vec<isize> = f.more.menu().map_or(Vec::new(), |m| menu_tags(&m));
        let (mut seen, mut folded) = (0, 0);
        for (g, tag, b) in &self.buttons {
            if *g < f.shown.get() {
                let r = b.convertRect_toView(b.bounds(), Some(&self.view));
                if b.isHiddenOrHasHiddenAncestor() || r.origin.x < -0.5 || r.origin.x + r.size.width > bounds.size.width + 0.5 {
                    return Err(format!("button {tag} is clipped or hidden (x {:.0}..{:.0} of {:.0})", r.origin.x, r.origin.x + r.size.width, bounds.size.width));
                }
                seen += 1;
            } else if more_tags.contains(tag) {
                folded += 1;
            } else {
                return Err(format!("button {tag} is neither visible nor in the more menu"));
            }
        }
        let faces_ok = f.groups.iter().enumerate().all(|(i, _)| i < f.shown.get() || f.entries.get(i).is_some_and(|e| !e.is_empty()));
        if !faces_ok {
            return Err("a folded group has no menu entries".into());
        }
        Ok(format!("{seen} buttons show, {folded} in the more menu, {} of {} groups", f.shown.get(), f.groups.len()))
    }
}

fn menu_tags(m: &NSMenu) -> Vec<isize> {
    let mut v = Vec::new();
    for i in m.itemArray().iter() {
        v.push(i.tag());
        if let Some(s) = i.submenu() {
            v.extend(menu_tags(&s));
        }
    }
    v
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

fn set_on(b: &TbButton, on: bool) {
    b.set_on(on);
    b.setContentTintColor(Some(&hex(if on { 0x041e49 } else { 0x3c4043 })));
}

/// Puts a check mark on the menu item with `tag` only.
fn mark(menu: &NSMenu, tag: isize) {
    for i in menu.itemArray().iter() {
        i.setState(isize::from(i.tag() == tag));
    }
}

fn face_text(cx: &AppContext, b: &TbButton, text: &str) {
    b.setAttributedTitle(&styled(cx, &format!("{text} \u{25BE}")));
}

/// Brings the toolbar's state in line with the selection.
pub fn sync(ed: &Editor) {
    let t = &ed.toolbar;
    if t.syncing.replace(true) {
        return;
    }
    paint_follow(ed);
    set_on_tag(t, PAINT, t.paint_armed());
    mark(&t.check_menu, if t.strike_checked.get() { CHECK_STRIKE } else { CHECKLIST });
    restyle_checks(ed);
    set_on_tag(t, BOLD, format::is_bold(ed));
    set_on_tag(t, ITALIC, format::is_italic(ed));
    set_on_tag(t, UNDERLINE, format::is_underline(ed));
    set_on_tag(t, STRIKE, format::is_strike(ed));
    let list = format::list_kind_of_caret(ed);
    set_on_tag(t, BULLETS, list == Some(ListKind::Bullet));
    set_on_tag(t, NUMBERS, list == Some(ListKind::Number));
    set_on_tag(t, CHECKLIST, format::is_checklist(ed));
    let (can_undo, can_redo) = ed.text.undoManager().map_or((false, false), |u| (u.canUndo(), u.canRedo()));
    for (tag, on) in [(UNDO, can_undo), (REDO, can_redo)] {
        if let Some(b) = t.button(tag) {
            b.setEnabled(on);
        }
    }
    let style = format::style_of_selection(ed);
    let si = Style::ALL.iter().position(|s| *s == style).unwrap_or(0);
    mark(&t.style_menu, STYLE_ITEM + si as isize);
    let font = format::current_font(ed);
    let family = font.familyName().map(|f| f.to_string()).unwrap_or_default();
    let shown = if family.starts_with('.') || family.is_empty() { SYSTEM_FONT.to_owned() } else { family };
    let fi = t.families.iter().position(|f| *f == shown).unwrap_or(0);
    let zoom = format!("{}%", (ed.scroll.magnification() * 100.0).round() as i64);
    {
        let mut cache = t.shown.borrow_mut();
        if cache[0] != style.name() {
            face_text(&ed.cx, &t.style, style.name());
            cache[0] = style.name().to_owned();
        }
        if cache[1] != t.families[fi] {
            face_text(&ed.cx, &t.font, &t.families[fi]);
            mark(&t.font_menu, FONT_ITEM + fi as isize);
            cache[1] = t.families[fi].clone();
        }
        if cache[2] != zoom {
            face_text(&ed.cx, &t.zoom, &zoom);
            let level = zoom::LEVELS.iter().position(|l| (l.1 * 100.0).round() as i64 == (ed.scroll.magnification() * 100.0).round() as i64);
            mark(&t.zoom_menu, level.map_or(-1, |l| ZOOM_ITEM + l as isize));
            cache[2] = zoom;
        }
    }
    let size = format::font_size(ed);
    t.size.setStringValue(&NSString::from_str(&if (size - size.round()).abs() < 0.05 { format!("{}", size.round() as i64) } else { format!("{size:.1}") }));
    let ls = format::line_spacing(ed);
    t.spacing_value.set(ls);
    let idx = SPACINGS.iter().position(|(_, v)| (v - ls).abs() < 0.03).unwrap_or(1);
    mark(&t.spacing_menu, super::header::gmenus::tag_of("spacing", idx as isize));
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
        IMAGE | UPLOAD => image_panel(ed),
        BY_URL => url_sheet(ed),
        TABLE => table_sheet(ed),
        COMMENT => super::comments::add_sheet(ed),
        COMMENTS => ed.show_comments(!ed.comments_shown()),
        SHARE => share(ed),
        PRINT => ed.print(),
        SEARCH => {
            open_search(ed);
            return;
        }
        SPELL => {
            // SAFETY: NSTextView's spelling actions (the panel, then the next misspelling).
            unsafe {
                let _: () = msg_send![&**tv, showGuessPanel: std::ptr::null::<AnyObject>()];
                let _: () = msg_send![&**tv, checkSpelling: std::ptr::null::<AnyObject>()];
            }
            return;
        }
        PAINT => paint_press(ed),
        CLEAR => format::clear_formatting(ed),
        INDENT_LESS => format::indent(ed, -1),
        INDENT_MORE => format::indent(ed, 1),
        MODE_EDIT | MODE_VIEW => set_viewing(ed, tag == MODE_VIEW),
        CHECK_STRIKE => {
            ed.toolbar.strike_checked.set(!ed.toolbar.strike_checked.get());
            restyle_checks(ed);
        }
        t if (SPACING_ITEM..SPACING_ITEM + 10).contains(&t) => {
            format::set_line_spacing(ed, SPACINGS.get((t - SPACING_ITEM) as usize).map_or(1.15, |s| s.1));
        }
        t if (STYLE_ITEM..STYLE_ITEM + 10).contains(&t) => {
            format::set_style(ed, Style::ALL.get((t - STYLE_ITEM) as usize).copied().unwrap_or(Style::Normal));
        }
        t if (ZOOM_ITEM..ZOOM_ITEM + 10).contains(&t) => {
            zoom::apply(ed, (t - ZOOM_ITEM) as usize);
            // The face follows the new magnification.
            ed.toolbar.shown.borrow_mut()[2].clear();
        }
        t if t >= FONT_ITEM => {
            let i = (t - FONT_ITEM) as usize;
            if let Some(name) = ed.toolbar.families.get(i).cloned() {
                popup(ed, FONT_POPUP, i, &name);
                return;
            }
        }
        OUTLINE => ed.show_outline(!ed.outline_shown()),
        SIZE_DOWN => format::set_font_size(ed, format::font_size(ed) - step(format::font_size(ed), false)),
        SIZE_UP => format::set_font_size(ed, format::font_size(ed) + step(format::font_size(ed), true)),
        _ => {}
    }
    ed.focus();
    sync(ed);
}

/// Viewing makes the text read-only; Editing makes it editable again.
pub fn set_viewing(ed: &Editor, viewing: bool) {
    ed.toolbar.viewing.set(viewing);
    ed.text.setEditable(!viewing);
    mark(&ed.toolbar.mode_menu, if viewing { MODE_VIEW } else { MODE_EDIT });
}

/// Checked items strike through, or not, as the checklist menu says.
fn restyle_checks(ed: &Editor) {
    if ed.toolbar.strike_checked.get() {
        return;
    }
    let Some(st) = format::storage_of_view(&ed.text) else { return };
    let len = st.length();
    let mut i = 0;
    while i < len {
        let p = format::paragraph_range(&ed.text, NSRange::new(i, 0));
        if format::check_in_paragraph(ed, p.location) == Some(true) && p.length > 2 {
            let r = NSRange::new(p.location + 2, p.length - 2);
            // SAFETY: removing the strike and grey a ticked item got.
            unsafe {
                let _: () = msg_send![&*st, removeAttribute: &*NSString::from_str("NSStrikethrough"), range: r];
                let _: () = msg_send![&*st, removeAttribute: &*NSString::from_str("NSColor"), range: r];
            }
        }
        i = (p.location + p.length).max(i + 1);
    }
}

// MARK: clear formatting and paint format

const LOOK_KEYS: [&str; 6] = ["NSFont", "NSColor", "NSBackgroundColor", "NSUnderline", "NSStrikethrough", "NSParagraphStyle"];

fn attr_value(ed: &Editor, key: &str) -> Option<Retained<AnyObject>> {
    let r = ed.text.selectedRange();
    let k = NSString::from_str(key);
    if r.length > 0
        && let Some(st) = format::storage_of_view(&ed.text)
    {
        // SAFETY: attribute lookup inside the string.
        return unsafe { msg_send![&*st, attribute: &*k, atIndex: r.location, effectiveRange: std::ptr::null_mut::<NSRange>()] };
    }
    let t = ed.text.typingAttributes();
    // SAFETY: NSDictionary objectForKey:.
    unsafe { msg_send![&*t, objectForKey: &*k] }
}

fn paint_press(ed: &Rc<Editor>) {
    let t = &ed.toolbar;
    let now = std::time::Instant::now();
    let double = t.paint_pressed.replace(Some(now)).is_some_and(|p| now.duration_since(p).as_millis() < 450);
    if t.paint.borrow().is_some() {
        if double {
            // A double click keeps it on until Esc.
            if let Some(p) = t.paint.borrow_mut().as_mut() {
                p.sticky = true;
            }
        } else {
            paint_stop(ed);
        }
        return;
    }
    // SAFETY: a mutable dictionary of the look at the selection.
    let attrs: Retained<AnyObject> = unsafe { msg_send![objc2::class!(NSMutableDictionary), new] };
    for k in LOOK_KEYS {
        if let Some(v) = attr_value(ed, k) {
            // SAFETY: setting an attribute value under its name.
            unsafe {
                let _: () = msg_send![&*attrs, setObject: &*v, forKey: &*NSString::from_str(k)];
            }
        }
    }
    *t.paint.borrow_mut() = Some(Paint { attrs, source: ed.text.selectedRange(), last: None, sticky: false });
    let weak = Rc::downgrade(ed);
    let block = block2::RcBlock::new(move |e: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: the event the monitor was given.
        if unsafe { e.as_ref() }.keyCode() == 53
            && let Some(ed) = weak.upgrade()
            && ed.toolbar.paint_armed()
        {
            paint_stop(&ed);
            return std::ptr::null_mut();
        }
        e.as_ptr()
    });
    // SAFETY: removed again in `paint_stop`.
    let m = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(objc2_app_kit::NSEventMask::KeyDown, &block) };
    *t.monitor.borrow_mut() = m;
}

/// Ends Paint format (Esc, a second press, or the one selection it painted).
pub fn paint_stop(ed: &Editor) {
    ed.toolbar.paint.borrow_mut().take();
    if let Some(m) = ed.toolbar.monitor.borrow_mut().take() {
        // SAFETY: the monitor `paint_press` added.
        unsafe { NSEvent::removeMonitor(&m) };
    }
    sync(ed);
}

/// Gives the selection the copied look, once the selection is a new one (called from `sync`).
fn paint_follow(ed: &Editor) {
    let t = &ed.toolbar;
    let sel = ed.text.selectedRange();
    let (attrs, source, last, sticky) = match t.paint.borrow().as_ref() {
        Some(p) => (p.attrs.clone(), p.source, p.last, p.sticky),
        None => return,
    };
    if sel.length == 0 {
        // Clicking away after painting ends the one-shot.
        if last.is_some() && !sticky {
            t.paint.borrow_mut().take();
            if let Some(m) = t.monitor.borrow_mut().take() {
                // SAFETY: the monitor `paint_press` added.
                unsafe { NSEvent::removeMonitor(&m) };
            }
        }
        return;
    }
    if sel == source && last.is_none() || last == Some(sel) {
        return;
    }
    let Some(st) = format::storage_of_view(&ed.text) else { return };
    if !ed.text.shouldChangeTextInRange_replacementString(sel, None) {
        return;
    }
    st.beginEditing();
    for k in LOOK_KEYS {
        let key = NSString::from_str(k);
        // SAFETY: copying or removing one attribute over the selection.
        unsafe {
            let v: Option<Retained<AnyObject>> = msg_send![&*attrs, objectForKey: &*key];
            match v {
                Some(v) => {
                    let _: () = msg_send![&*st, addAttribute: &*key, value: &*v, range: sel];
                }
                None if k != "NSParagraphStyle" => {
                    let _: () = msg_send![&*st, removeAttribute: &*key, range: sel];
                }
                None => {}
            }
        }
    }
    st.endEditing();
    ed.text.didChangeText();
    if let Some(p) = t.paint.borrow_mut().as_mut() {
        p.last = Some(sel);
    }
}

// MARK: pictures by address

fn notice(cx: &AppContext, text: &str) {
    let alert = NSAlert::new(cx.mtm);
    alert.setMessageText(&NSString::from_str(text));
    alert.addButtonWithTitle(&NSString::from_str("OK"));
    if let Some(b) = crate::features::window::for_context(cx) {
        crate::features::window::sheet::alert_on(&alert, &b.window, |_| {});
    } else {
        crate::features::window::sheet::alert(&alert, cx.mtm, |_| {});
    }
}

/// The "By URL" sheet: asks for an address, fetches the picture and puts it in at the caret.
pub fn url_sheet(ed: &Editor) {
    let cx = ed.cx.clone();
    let field = NSTextField::textFieldWithString(&NSString::from_str(""), cx.mtm);
    field.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(320.0, 24.0)));
    field.setPlaceholderString(Some(&NSString::from_str("https://example.com/picture.png")));
    field.setAccessibilityLabel(Some(&NSString::from_str("Image address")));
    let read = field.clone();
    let tab = ed.tab;
    sheet_alert(&cx, "Insert image by URL", "Paste the address of a picture.", "Insert", &field, move |r| {
        if r == NSAlertFirstButtonReturn {
            fetch_image(tab, read.stringValue().to_string().trim().to_owned());
        }
    });
}

fn fetch_image(tab: uuid::Uuid, url: String) {
    let ok = url.starts_with("https://") || url.starts_with("http://");
    if !ok {
        if let Some(e) = super::editor_of(tab) {
            notice(&e.cx, "That is not a web address. Start it with https://");
        }
        return;
    }
    std::thread::spawn(move || {
        let got = ureq::get(&url).call().ok().and_then(|mut r| r.body_mut().with_config().limit(25 * 1024 * 1024).read_to_vec().ok());
        let path = got.and_then(|bytes| {
            let p = std::env::temp_dir().join(format!("onyx-docimg-{}", uuid::Uuid::new_v4()));
            std::fs::write(&p, bytes).ok().map(|()| p)
        });
        dispatch2::DispatchQueue::main().exec_async(move || {
            let Some(e) = super::editor_of(tab) else { return };
            match path {
                Some(p) => {
                    let done = format::insert_image(&e, &p);
                    let _ = std::fs::remove_file(&p);
                    if done {
                        e.focus();
                    } else {
                        notice(&e.cx, "That address is not a picture Onyx Docs can show.");
                    }
                }
                None => notice(&e.cx, "Onyx Docs could not fetch that picture."),
            }
        });
    });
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
        FONT_POPUP => {
            format::set_family(ed, title);
            let t = &ed.toolbar;
            {
                let mut r = t.recent.borrow_mut();
                r.retain(|f| f != title);
                r.insert(0, title.to_owned());
                r.truncate(5);
            }
            t.shown.borrow_mut()[1].clear();
            rebuild_font_menu(&ed.cx, &ed.target, &t.font_menu, &t.families, &t.recent.borrow());
        }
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

pub(super) fn sheet_alert(cx: &AppContext, title: &str, info: &str, ok: &str, accessory: &NSView, done: impl FnOnce(isize) + 'static) {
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

#[cfg(test)]
mod tests {
    use super::{groups_that_fit, search};
    use crate::features::docs::header::gmenus::{palette, COMMON_FONTS as GOOGLE_FONTS, SIZES as SIZE_PRESETS};

    #[test]
    fn the_palette_is_googles_80_distinct_colours() {
        let p: Vec<u32> = palette().iter().flatten().copied().collect();
        assert_eq!(p.len(), 80);
        let mut sorted = p.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 80);
        assert_eq!((p[0], p[9], p[60], p[79]), (0x000000, 0xffffff, 0x85200c, 0x4c1130));
    }

    #[test]
    fn size_presets_and_fonts_are_googles() {
        assert_eq!(SIZE_PRESETS, [8, 9, 10, 11, 12, 14, 18, 24, 30, 36, 48, 60, 72, 96]);
        assert_eq!(GOOGLE_FONTS[0], "Arial");
        assert_eq!(GOOGLE_FONTS.len(), 9);
    }

    #[test]
    fn menu_search_ranks_exact_names_first() {
        assert_eq!(search("heading 1").first().map(|h| h.0.as_str()), Some("Heading 1"));
        assert!(search("zzzz").is_empty());
        assert!(search("").len() > 30);
    }

    const W: [f64; 4] = [100.0, 80.0, 120.0, 60.0];

    #[test]
    fn everything_fits_in_a_wide_bar() {
        assert_eq!(groups_that_fit(&W, 400.0, 36.0), 4);
        assert_eq!(groups_that_fit(&W, 360.0, 36.0), 4);
    }

    #[test]
    fn the_last_groups_fold_and_leave_room_for_more() {
        assert_eq!(groups_that_fit(&W, 359.0, 36.0), 3);
        assert_eq!(groups_that_fit(&W, 216.0, 36.0), 2);
        assert_eq!(groups_that_fit(&W, 215.0, 36.0), 1);
    }

    #[test]
    fn the_first_group_always_stays() {
        assert_eq!(groups_that_fit(&W, 10.0, 36.0), 1);
        assert_eq!(groups_that_fit(&[], 10.0, 36.0), 0);
    }
}
