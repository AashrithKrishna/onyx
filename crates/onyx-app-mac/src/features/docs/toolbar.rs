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
use objc2_foundation::{NSArray, NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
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
// Popup tags.
pub const STYLE_POPUP: isize = 101;
pub const FONT_POPUP: isize = 102;
pub const SPACING_POPUP: isize = 105;
// Menu item tags: base + index.
pub const SPACING_ITEM: isize = 400;
pub const STYLE_ITEM: isize = 500;
pub const ZOOM_ITEM: isize = 600;
pub const FONT_ITEM: isize = 1000;
// Colour menu items: tag = base + index into `PALETTE` (0 is "automatic" / "none").
pub const TEXT_COLOUR: isize = 200;
pub const HIGHLIGHT: isize = 300;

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
            if let Some(menu) = self.menu() {
                let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, -2.0), Some(self));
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

pub struct Toolbar {
    /// The pill itself (height [`HEIGHT`], rounded, no outer margins).
    pub view: Retained<NSView>,
    pill: Retained<Pill>,
    buttons: Vec<(usize, isize, Retained<TbButton>)>,
    style: Retained<TbButton>,
    style_menu: Retained<NSMenu>,
    font: Retained<TbButton>,
    font_menu: Retained<NSMenu>,
    families: Vec<String>,
    recent_fonts: RefCell<Vec<String>>,
    zoom: Retained<TbButton>,
    zoom_menu: Retained<NSMenu>,
    size: Retained<NSTextField>,
    spacing_menu: Retained<NSMenu>,
    shown: RefCell<[String; 3]>,
    spacing_value: Cell<f64>,
    syncing: Cell<bool>,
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

        let mut buttons: Vec<(usize, isize, Retained<TbButton>)> = Vec::new();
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
        let icon = |g: &NSStackView, buttons: &mut Vec<(usize, isize, Retained<TbButton>)>, gi: usize, name: &str, label: &str, tag: isize| {
            let b = icon_button(cx, target, name, label, tag);
            g.addArrangedSubview(&b);
            buttons.push((gi, tag, b));
        };
        let item = |label: &str, tag: isize| Entry::Item(label.to_owned(), tag);

        // 0: undo, redo, print.
        let g = new_group(true);
        icon(&g, &mut buttons, 0, "arrow.uturn.backward", "Undo", UNDO);
        icon(&g, &mut buttons, 0, "arrow.uturn.forward", "Redo", REDO);
        icon(&g, &mut buttons, 0, "printer", "Print", PRINT);
        entries.push(vec![item("Undo", UNDO), item("Redo", REDO), item("Print", PRINT)]);
        groups.push(g);

        // 1: zoom.
        let g = new_group(false);
        let zoom_items: Vec<(String, isize)> = zoom::LEVELS.iter().enumerate().map(|(i, l)| (l.0.to_owned(), ZOOM_ITEM + i as isize)).collect();
        let zoom_menu = list_menu(cx, target, &zoom_items);
        let zoom_b = face_button(cx, "Zoom", "100%", 56.0, &zoom_menu);
        g.addArrangedSubview(&zoom_b);
        entries.push(vec![Entry::Sub("Zoom".into(), zoom_items)]);
        groups.push(g);

        // 2: paragraph style.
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
        let style_b = face_button(cx, "Paragraph style", Style::Normal.name(), 100.0, &style_menu);
        g.addArrangedSubview(&style_b);
        entries.push(vec![Entry::Sub("Style".into(), style_items)]);
        groups.push(g);

        // 3: font.
        let g = new_group(false);
        let mut families = vec![SYSTEM_FONT.to_owned()];
        families.extend(NSFontManagerFamilies::all());
        let font_items: Vec<(String, isize)> = families.iter().enumerate().map(|(i, f)| (f.clone(), FONT_ITEM + i as isize)).collect();
        let font_menu = NSMenu::new(cx.mtm);
        let recent_fonts: RefCell<Vec<String>> = RefCell::default();
        rebuild_font_menu(cx, target, &font_menu, &families, &[]);
        let _ = &font_items;
        let font_b = face_button(cx, "Font", SYSTEM_FONT, 84.0, &font_menu);
        g.addArrangedSubview(&font_b);
        entries.push(vec![Entry::Sub("Font".into(), font_items)]);
        groups.push(g);

        // 4: size.
        let g = new_group(false);
        icon(&g, &mut buttons, 4, "minus", "Smaller text", SIZE_DOWN);
        let size = NSTextField::textFieldWithString(&NSString::from_str("11"), mtm);
        size.setFont(Some(&super::header::docs_font(cx, 14.0, Weight::Regular)));
        size.setTextColor(Some(&hex(0x202124)));
        size.setAlignment(NSTextAlignment::Center);
        size.setBordered(false);
        size.setDrawsBackground(false);
        size.setFocusRingType(objc2_app_kit::NSFocusRingType::None);
        size.setAccessibilityLabel(Some(&NSString::from_str("Font size")));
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
        g.addArrangedSubview(&boxed);
        // The size presets (Google opens them from the box).
        let size_menu = NSMenu::new(cx.mtm);
        super::header::gmenus::fill_into(mtm, target, &size_menu, super::header::gmenus::SIZES.iter().map(|p| super::header::gmenus::size_node(*p)).collect());
        let chevron = TbButton::new(mtm);
        chevron.setAttributedTitle(&styled(cx, "\u{25BE}"));
        // SAFETY: a menu the button keeps for its press.
        unsafe { chevron.setMenu(Some(&size_menu)) };
        label_it(&chevron, "Font size presets");
        chevron.widthAnchor().constraintEqualToConstant(16.0).setActive(true);
        chevron.heightAnchor().constraintEqualToConstant(28.0).setActive(true);
        g.addArrangedSubview(&chevron);
        icon(&g, &mut buttons, 4, "plus", "Larger text", SIZE_UP);
        entries.push(vec![item("Smaller text", SIZE_DOWN), item("Larger text", SIZE_UP)]);
        groups.push(g);

        // 5: bold, italic, underline, colours.
        let g = new_group(false);
        icon(&g, &mut buttons, 5, "bold", "Bold", BOLD);
        icon(&g, &mut buttons, 5, "italic", "Italic", ITALIC);
        icon(&g, &mut buttons, 5, "underline", "Underline", UNDERLINE);
        let text_menu = grid_menu(cx, target, "Reset", false);
        g.addArrangedSubview(&icon_menu(cx, "textformat", "Text colour", &text_menu));
        let hi_menu = grid_menu(cx, target, "None", true);
        g.addArrangedSubview(&icon_menu(cx, "highlighter", "Highlight colour", &hi_menu));
        let text_items: Vec<(String, isize)> =
            std::iter::once("Automatic").chain(PALETTE.iter().map(|c| c.0)).enumerate().map(|(i, n)| (n.to_owned(), TEXT_COLOUR + i as isize)).collect();
        let hi_items: Vec<(String, isize)> =
            std::iter::once("No highlight").chain(HIGHLIGHTS.iter().map(|c| c.0)).enumerate().map(|(i, n)| (n.to_owned(), HIGHLIGHT + i as isize)).collect();
        entries.push(vec![
            item("Bold", BOLD),
            item("Italic", ITALIC),
            item("Underline", UNDERLINE),
            Entry::Sub("Text colour".into(), text_items),
            Entry::Sub("Highlight colour".into(), hi_items),
        ]);
        groups.push(g);

        // 6: link, comment, image.
        let g = new_group(false);
        icon(&g, &mut buttons, 6, "link", "Insert link", LINK);
        icon(&g, &mut buttons, 6, "plus.bubble", "Add comment", COMMENT);
        icon(&g, &mut buttons, 6, "photo", "Insert image", IMAGE);
        entries.push(vec![item("Insert link", LINK), item("Add comment", COMMENT), item("Insert image", IMAGE)]);
        groups.push(g);

        // 7: alignment, spacing, lists, table.
        let g = new_group(false);
        let align_items: Vec<(String, isize)> =
            [("Align left", LEFT), ("Align centre", CENTRE), ("Align right", RIGHT), ("Justify", JUSTIFY)].iter().map(|(t, k)| ((*t).to_owned(), *k)).collect();
        let align_menu = NSMenu::new(cx.mtm);
        super::header::gmenus::fill_into(mtm, target, &align_menu, super::header::gmenus::align_nodes());
        g.addArrangedSubview(&icon_menu(cx, "text.alignleft", "Align", &align_menu));
        let spacing_items: Vec<(String, isize)> = SPACINGS.iter().enumerate().map(|(i, s)| (s.0.to_owned(), SPACING_ITEM + i as isize)).collect();
        let spacing_menu = NSMenu::new(cx.mtm);
        super::header::gmenus::fill_into(mtm, target, &spacing_menu, super::header::gmenus::spacing_nodes(None));
        g.addArrangedSubview(&icon_menu(cx, "arrow.up.and.down.text.horizontal", "Line spacing", &spacing_menu));
        icon(&g, &mut buttons, 7, "checklist", "Checklist", CHECKLIST);
        icon(&g, &mut buttons, 7, "list.bullet", "Bulleted list", BULLETS);
        icon(&g, &mut buttons, 7, "list.number", "Numbered list", NUMBERS);
        let styles_menu = NSMenu::new(cx.mtm);
        super::header::gmenus::fill_into(mtm, target, &styles_menu, super::header::gmenus::list_style_nodes());
        g.addArrangedSubview(&icon_menu(cx, "list.bullet.below.rectangle", "List styles", &styles_menu));
        icon(&g, &mut buttons, 7, "tablecells", "Insert table", TABLE);
        entries.push(vec![
            Entry::Sub("Align".into(), align_items),
            Entry::Sub("Line spacing".into(), spacing_items),
            item("Checklist", CHECKLIST),
            item("Bulleted list", BULLETS),
            item("Numbered list", NUMBERS),
            item("Insert table", TABLE),
        ]);
        groups.push(g);

        // The "more" button, last in the row.
        let more = icon_button(cx, target, "ellipsis", "More tools", 0);
        // SAFETY: no action: a press opens the menu.
        unsafe { more.setAction(None) };
        more.setHidden(true);

        let row = NSStackView::new(mtm);
        row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        row.setSpacing(5.0);
        row.setEdgeInsets(NSEdgeInsets { top: 0.0, left: PAD, bottom: 0.0, right: PAD });
        row.setTranslatesAutoresizingMaskIntoConstraints(false);
        for g in &groups {
            row.addArrangedSubview(g);
        }
        row.addArrangedSubview(&more);
        pill.addSubview(&row);
        row.leadingAnchor().constraintEqualToAnchor(&pill.leadingAnchor()).setActive(true);
        row.topAnchor().constraintEqualToAnchor(&pill.topAnchor()).setActive(true);
        row.bottomAnchor().constraintEqualToAnchor(&pill.bottomAnchor()).setActive(true);

        let widths: Vec<f64> = groups
            .iter()
            .map(|g| {
                g.layoutSubtreeIfNeeded();
                g.fittingSize().width
            })
            .collect();
        *pill.ivars().row.borrow_mut() = Some(row);
        let more_width = 36.0;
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
            buttons,
            style: style_b,
            style_menu,
            font: font_b,
            font_menu,
            families,
            recent_fonts,
            zoom: zoom_b,
            zoom_menu,
            size,
            spacing_menu,
            shown: RefCell::new(Default::default()),
            spacing_value: Cell::new(1.15),
            syncing: Cell::new(false),
        }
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
        IMAGE => image_panel(ed),
        TABLE => table_sheet(ed),
        COMMENT => super::comments::add_sheet(ed),
        COMMENTS => ed.show_comments(!ed.comments_shown()),
        SHARE => share(ed),
        PRINT => ed.print(),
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
        FONT_POPUP => {
            format::set_family(ed, title);
            let t = &ed.toolbar;
            {
                let mut r = t.recent_fonts.borrow_mut();
                r.retain(|f| f != title);
                r.insert(0, title.to_owned());
                r.truncate(5);
            }
            rebuild_font_menu(&ed.cx, &ed.target, &t.font_menu, &t.families, &t.recent_fonts.borrow());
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
    use super::groups_that_fit;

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
