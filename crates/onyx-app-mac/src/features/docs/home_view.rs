//! The Docs home screen: a native view that takes over the page area of the `onyx-doc:home` tab,
//! laid out like docs.google.com: a 64 pt top bar with the search pill, the "Start a new document"
//! band with page-preview tiles, and the recent documents as a grid or a list, grouped by day.
//! Always light (aqua), like the editor, whatever the system appearance.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility as _, NSAlert, NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAutoresizingMaskOptions, NSBezierPath, NSBox,
    NSBoxType, NSButton, NSColor, NSControl, NSEvent, NSGraphicsContext, NSImage, NSImageView, NSMenu, NSMenuItem, NSOpenPanel, NSScrollView, NSSearchField,
    NSShadow, NSTextField, NSTitlePosition, NSTrackingArea, NSTrackingAreaOptions, NSView,
};
use objc2_app_kit::NSAttributedStringNSStringDrawing as _;
use objc2_foundation::{NSArray, NSAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString};
use onyx_core::fonts::{Role, Weight};
use uuid::Uuid;

use super::home::{self, Entry, Sort, Template};
use super::{import, search, store};
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;

/// Google's sizes, in points at 100%.
const BAR: f64 = 64.0;
const MAX_COL: f64 = 1092.0;
const TILE: (f64, f64) = (144.0, 186.0);
const TILE_GAP: f64 = 14.0; // 7 tiles fill the 1092 column, as in Google
const TILE_LABEL: f64 = 28.0;
const CARD_W: f64 = 208.0;
const THUMB_H: f64 = 270.0;
const FOOT_H: f64 = 68.0;
const CARD_H: f64 = THUMB_H + FOOT_H;
const GAP: f64 = 16.0;
const ROW: f64 = 48.0;
const MAX_CARDS: usize = 60;
/// A Letter page at 100%, and its 1 inch margin.
const PAGE: (f64, f64) = (816.0, 1056.0);
const MARGIN: f64 = 96.0;
const GROUPS: [&str; 3] = ["Today", "Previous 7 days", "Earlier"];

fn rgb(hex: u32) -> Retained<NSColor> {
    let c = |shift: u32| f64::from((hex >> shift) & 0xff) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), 1.0)
}

/// The interface font at an exact size (Google's sizes are fixed, not on the type scale).
fn font(cx: &AppContext, px: f64, weight: Weight) -> Retained<objc2_app_kit::NSFont> {
    crate::context::resolve_font(cx.typography.settings().choice(Role::Ui), px, weight)
}

define_class!(
    /// The scrolled content: flipped, and arranges its subviews whenever its size changes.
    // SAFETY: NSView may be subclassed; the ivar needs no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocsHomeCanvas"]
    #[ivars = RefCell<Option<Rc<dyn Fn(&NSView)>>>]
    struct Canvas;

    impl Canvas {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: the superclass implementation with the same argument.
            let () = unsafe { msg_send![super(self), setFrameSize: size] };
            let f = self.ivars().borrow().clone();
            if let Some(f) = f {
                f(self);
            }
        }
    }
);

struct CardIvars {
    list: bool,
}

define_class!(
    /// A doc's card or list row: Google's hover (a blue border and a soft shadow on a card, a grey
    /// fill on a row).
    // SAFETY: NSBox may be subclassed; the ivar needs no special Drop handling.
    #[unsafe(super(NSBox))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocsHomeCard"]
    #[ivars = CardIvars]
    struct Card;

    impl Card {
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.hover(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.hover(false);
        }
    }
);

impl Card {
    fn new(mtm: MainThreadMarker, list: bool) -> Retained<Card> {
        let this = Self::alloc(mtm).set_ivars(CardIvars { list });
        // SAFETY: NSBox's designated initialiser.
        let b: Retained<Card> = unsafe { msg_send![super(this), init] };
        b.setBoxType(NSBoxType::Custom);
        b.setTitlePosition(NSTitlePosition::NoTitle);
        b.setCornerRadius(if list { 0.0 } else { 6.0 });
        b.setBorderWidth(if list { 0.0 } else { 1.0 });
        b.setBorderColor(&rgb(0xdadce0));
        b.setFillColor(&rgb(0xffffff));
        b.setContentViewMargins(NSSize::new(0.0, 0.0));
        b.setWantsLayer(true);
        // SAFETY: the tracking area's owner is the card, which outlives it.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect,
                Some(&*b as &AnyObject),
                None,
            )
        };
        b.addTrackingArea(&area);
        b
    }

    fn hover(&self, on: bool) {
        if self.ivars().list {
            self.setFillColor(&rgb(if on { 0xf1f3f4 } else { 0xffffff }));
        } else {
            self.setBorderColor(&rgb(if on { 0x1a73e8 } else { 0xdadce0 }));
            let shadow = on.then(|| {
                let s = NSShadow::new();
                s.setShadowBlurRadius(8.0);
                s.setShadowOffset(NSSize::new(0.0, -2.0));
                s.setShadowColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.22)));
                s
            });
            self.setShadow(shadow.as_deref());
        }
    }
}

struct DocCard {
    id: Uuid,
    title: String,
    group: &'static str,
    view: Retained<NSView>,
}

struct Tile {
    view: Retained<NSBox>,
    label: Retained<NSTextField>,
}

struct State {
    window: u64,
    cx: Rc<AppContext>,
    canvas: Retained<Canvas>,
    bar: Retained<NSBox>,
    band: Retained<NSBox>,
    logo: Retained<NSImageView>,
    name: Retained<NSTextField>,
    pill: Retained<NSBox>,
    magnifier: Retained<NSImageView>,
    search: Retained<NSSearchField>,
    heading_new: Retained<NSTextField>,
    import: Retained<NSButton>,
    tiles: Vec<Tile>,
    heading_recent: Retained<NSTextField>,
    sort_btn: Retained<NSButton>,
    grid_btn: Retained<NSButton>,
    list_btn: Retained<NSButton>,
    az_btn: Retained<NSButton>,
    group_labels: Vec<Retained<NSTextField>>,
    empty: Retained<NSTextField>,
    docs: RefCell<Vec<DocCard>>,
    sort: Cell<Sort>,
    list: Cell<bool>,
    /// Bindings of the fixed controls, and of the cards (reset when they are rebuilt).
    target: Retained<FnTarget>,
    card_target: Retained<FnTarget>,
}

/// One home screen (one per shown home tab).
pub struct Home {
    pub root: Retained<NSScrollView>,
    state: Rc<State>,
}

fn label(cx: &AppContext, text: &str, px: f64, weight: Weight, ink: u32) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), cx.mtm);
    l.setFont(Some(&font(cx, px, weight)));
    l.setTextColor(Some(&rgb(ink)));
    l
}

fn plain_box(mtm: MainThreadMarker, radius: f64, border: bool, fill: u32) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setCornerRadius(radius);
    b.setBorderWidth(if border { 1.0 } else { 0.0 });
    b.setBorderColor(&rgb(0xdadce0));
    b.setFillColor(&rgb(fill));
    b.setContentViewMargins(NSSize::new(0.0, 0.0));
    b
}

fn frame(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// A transparent button over a card: the click, the right-click menu and the VoiceOver label.
fn overlay(mtm: MainThreadMarker, size: (f64, f64), label: &str) -> Retained<NSButton> {
    let b = button("", mtm);
    b.setBordered(false);
    b.setTransparent(true);
    b.setFrame(frame(0.0, 0.0, size.0, size.1));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b.setToolTip(Some(&NSString::from_str(label)));
    b
}

/// A plain push button (no target yet; `FnTarget::bind` sets it).
pub(super) fn button(title: &str, mtm: MainThreadMarker) -> Retained<NSButton> {
    // SAFETY: a plain button on the main thread; target and action are bound by the caller.
    unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) }
}

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(label)))
}

/// An icon button of `side` points with an SF Symbol at `pt`.
fn icon_button(mtm: MainThreadMarker, name: &str, label: &str, side: f64, pt: f64) -> Retained<NSButton> {
    let b = button("", mtm);
    b.setBordered(false);
    b.setImage(symbol(name, label).as_deref());
    // SAFETY: an immutable extern static.
    let weight = unsafe { objc2_app_kit::NSFontWeightRegular };
    b.setSymbolConfiguration(Some(&objc2_app_kit::NSImageSymbolConfiguration::configurationWithPointSize_weight(pt, weight)));
    b.setImageScaling(objc2_app_kit::NSImageScaling::ScaleProportionallyDown);
    b.setContentTintColor(Some(&rgb(0x5f6368)));
    b.setFrame(frame(0.0, 0.0, side, side));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b.setToolTip(Some(&NSString::from_str(label)));
    b
}

/// An image drawn by `draw` in an unflipped square of `side` points.
fn drawn(side: f64, flipped: bool, draw: impl Fn(NSRect) + 'static) -> Retained<NSImage> {
    let handler = RcBlock::new(move |bounds: NSRect| -> Bool {
        draw(bounds);
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(side, side), flipped, &handler)
}

fn fill_rect(x: f64, y: f64, w: f64, h: f64, c: u32) {
    rgb(c).setFill();
    NSBezierPath::bezierPathWithRect(frame(x, y, w, h)).fill();
}

/// The Docs glyph: a blue page with a folded corner and three white lines.
fn doc_glyph(side: f64) -> Retained<NSImage> {
    drawn(side, false, move |b| {
        let (s, ox) = (b.size.width, b.origin.x);
        let page = NSBezierPath::bezierPath();
        let (l, r, t, bt, cut) = (ox + 0.17 * s, ox + 0.83 * s, 0.96 * s, 0.04 * s, 0.26 * s);
        page.moveToPoint(NSPoint::new(l, bt));
        page.lineToPoint(NSPoint::new(l, t));
        page.lineToPoint(NSPoint::new(r - cut, t));
        page.lineToPoint(NSPoint::new(r, t - cut));
        page.lineToPoint(NSPoint::new(r, bt));
        page.closePath();
        rgb(0x4285f4).setFill();
        page.fill();
        let fold = NSBezierPath::bezierPath();
        fold.moveToPoint(NSPoint::new(r - cut, t));
        fold.lineToPoint(NSPoint::new(r - cut, t - cut));
        fold.lineToPoint(NSPoint::new(r, t - cut));
        fold.closePath();
        rgb(0xa1c2fa).setFill();
        fold.fill();
        for y in [0.50, 0.37, 0.24] {
            fill_rect(ox + 0.29 * s, y * s, 0.42 * s, 0.07 * s, 0xffffff);
        }
    })
}

/// Google's four-colour plus: two thick bars split into four coloured arms.
fn plus_image(side: f64) -> Retained<NSImage> {
    drawn(side, false, move |b| {
        let (s, t) = (b.size.width, b.size.width * 0.25);
        let (lo, hi) = ((s - t) / 2.0, (s + t) / 2.0);
        fill_rect(lo, hi, t, s - hi, 0xea4335);
        fill_rect(hi, lo, s - hi, t, 0x4285f4);
        fill_rect(lo, 0.0, t, lo, 0x34a853);
        fill_rect(0.0, lo, lo, t, 0xfbbc04);
        fill_rect(lo, lo, t, t, 0xea4335);
    })
}

/// The vertical "more" glyph: three dots.
fn kebab_image() -> Retained<NSImage> {
    drawn(24.0, false, |b| {
        rgb(0x5f6368).setFill();
        for y in [5.0, 10.5, 16.0] {
            NSBezierPath::bezierPathWithOvalInRect(frame(b.origin.x + 10.0, y, 4.0, 4.0)).fill();
        }
    })
}

/// A Letter page showing the top of `text` at the page's scale: 1 inch margins, drawn small, in
/// an image of `size` (what Google's thumbnails are).
fn page_image(text: &NSAttributedString, size: NSSize) -> Retained<NSImage> {
    let part = text.attributedSubstringFromRange(NSRange::new(0, text.length().min(1500)));
    let k = size.width / PAGE.0;
    let handler = RcBlock::new(move |bounds: NSRect| -> Bool {
        rgb(0xffffff).setFill();
        NSBezierPath::bezierPathWithRect(bounds).fill();
        NSGraphicsContext::saveGraphicsState_class();
        // SAFETY: a plain NSAffineTransform scaling the current context.
        unsafe {
            let t: Retained<AnyObject> = msg_send![class!(NSAffineTransform), transform];
            let () = msg_send![&t, scaleBy: k];
            let () = msg_send![&t, concat];
        }
        part.drawInRect(frame(MARGIN, MARGIN, PAGE.0 - 2.0 * MARGIN, PAGE.1 - 2.0 * MARGIN));
        NSGraphicsContext::restoreGraphicsState_class();
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(size, true, &handler)
}

fn tz_offset_ms() -> i64 {
    objc2_foundation::NSTimeZone::localTimeZone().secondsFromGMT() as i64 * 1000
}

impl Home {
    pub fn build(cx: &Rc<AppContext>, window: u64) -> Rc<Home> {
        let mtm = cx.mtm;
        let aqua = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua });
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;

        let root = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame(0.0, 0.0, 900.0, 640.0));
        root.setAutoresizingMask(fill);
        root.setHasVerticalScroller(true);
        root.setHasHorizontalScroller(false);
        root.setAutomaticallyAdjustsContentInsets(false);
        root.setContentInsets(objc2_foundation::NSEdgeInsets { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 });
        root.setAutohidesScrollers(true);
        // SAFETY: NSScrollerStyleOverlay is 1; overlay scrollers leave the band and bar edge to edge.
        let () = unsafe { msg_send![&root, setScrollerStyle: 1isize] };
        root.setDrawsBackground(true);
        root.setBackgroundColor(&rgb(0xffffff));
        root.setAppearance(aqua.as_deref());
        root.setAccessibilityLabel(Some(&NSString::from_str("Onyx Docs home")));

        // SAFETY: NSView's designated initialiser on the freshly allocated subclass.
        let canvas: Retained<Canvas> = unsafe {
            let c = Canvas::alloc(mtm).set_ivars(RefCell::default());
            msg_send![super(c), initWithFrame: frame(0.0, 0.0, 900.0, 640.0)]
        };
        canvas.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);

        let bar = plain_box(mtm, 0.0, false, 0xffffff);
        canvas.addSubview(&bar);
        let band = plain_box(mtm, 0.0, false, 0xf1f3f4);
        canvas.addSubview(&band);
        let logo = NSImageView::imageViewWithImage(&doc_glyph(40.0), mtm);
        logo.setAccessibilityLabel(Some(&NSString::from_str("Onyx Docs")));
        canvas.addSubview(&logo);
        let name = label(cx, "Docs", 22.0, Weight::Regular, 0x5f6368);
        canvas.addSubview(&name);
        let pill = plain_box(mtm, 24.0, false, 0xe9eef6);
        canvas.addSubview(&pill);
        let magnifier = NSImageView::imageViewWithImage(&symbol("magnifyingglass", "Search").expect("magnifyingglass symbol"), mtm);
        magnifier.setSymbolConfiguration(Some(&objc2_app_kit::NSImageSymbolConfiguration::configurationWithPointSize_weight(20.0, unsafe {
            objc2_app_kit::NSFontWeightRegular
        })));
        magnifier.setContentTintColor(Some(&rgb(0x444746)));
        magnifier.setAccessibilityElement(false);
        canvas.addSubview(&magnifier);
        let search_field = NSSearchField::initWithFrame(NSSearchField::alloc(mtm), frame(0.0, 0.0, 400.0, 24.0));
        search_field.setBordered(false);
        search_field.setBezeled(false);
        search_field.setDrawsBackground(false);
        search_field.setFocusRingType(objc2_app_kit::NSFocusRingType::None);
        search_field.setPlaceholderString(Some(&NSString::from_str("Search")));
        search_field.setSendsSearchStringImmediately(true);
        search_field.setAccessibilityLabel(Some(&NSString::from_str("Search docs")));
        search_field.setFont(Some(&font(cx, 16.0, Weight::Regular)));
        // The pill draws its own larger magnifier.
        // SAFETY: the search field's cell is an NSSearchFieldCell; a nil button cell hides the icon.
        unsafe {
            if let Some(cell) = search_field.cell() {
                let () = msg_send![&cell, setSearchButtonCell: std::ptr::null::<AnyObject>()];
            }
        }
        canvas.addSubview(&search_field);

        let heading_new = label(cx, "Start a new document", 16.0, Weight::Medium, 0x202124);
        canvas.addSubview(&heading_new);
        let import = button("", mtm);
        import.setBordered(false);
        import.setAttributedTitle(&crate::features::window::colored("Import from Word…", &font(cx, 14.0, Weight::Medium), &rgb(0x444746)));
        import.setAccessibilityLabel(Some(&NSString::from_str("Import from Word")));
        canvas.addSubview(&import);

        let target = FnTarget::new(mtm);
        let card_target = FnTarget::new(mtm);
        let tile_size = NSSize::new(TILE.0 - 2.0, TILE.1 - 2.0);
        let mut tiles = Vec::new();
        for t in Template::ALL {
            let b = plain_box(mtm, 4.0, true, 0xffffff);
            let content = b.contentView().expect("box content view");
            let art = if t == Template::Blank {
                let iv = NSImageView::imageViewWithImage(&plus_image(64.0), mtm);
                iv.setFrame(frame((tile_size.width - 64.0) / 2.0, (tile_size.height - 64.0) / 2.0, 64.0, 64.0));
                iv
            } else {
                let iv = NSImageView::imageViewWithImage(&page_image(&import::from_markdown(t.markdown()), tile_size), mtm);
                iv.setFrame(frame(0.0, 0.0, tile_size.width, tile_size.height));
                iv
            };
            art.setAccessibilityElement(false);
            content.addSubview(&art);
            let btn = overlay(mtm, (tile_size.width, tile_size.height), &format!("New {} doc", t.name().to_lowercase()));
            content.addSubview(&btn);
            let w = window;
            target.bind(&btn, move |_| {
                if let Some(b) = crate::features::window::find(w) {
                    create(&b, t);
                }
            });
            canvas.addSubview(&b);
            let l = label(cx, t.name(), 14.0, Weight::Medium, 0x202124);
            l.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            l.setAccessibilityElement(false);
            canvas.addSubview(&l);
            tiles.push(Tile { view: b, label: l });
        }
        let heading_recent = label(cx, "Recent documents", 16.0, Weight::Medium, 0x202124);
        canvas.addSubview(&heading_recent);
        let sort_btn = button("", mtm);
        sort_btn.setBordered(false);
        canvas.addSubview(&sort_btn);
        let grid_btn = icon_button(mtm, "square.grid.2x2", "Grid view", 24.0, 18.0);
        let list_btn = icon_button(mtm, "list.bullet", "List view", 24.0, 18.0);
        let az_btn = icon_button(mtm, "textformat.abc", "Sort by title, A to Z", 24.0, 18.0);
        for b in [&grid_btn, &list_btn, &az_btn] {
            canvas.addSubview(b);
        }
        let group_labels: Vec<_> = GROUPS.iter().map(|g| label(cx, g, 14.0, Weight::Medium, 0x5f6368)).collect();
        for l in &group_labels {
            canvas.addSubview(l);
        }
        let empty = label(cx, "No docs yet. Start one above, or import a Word file.", 14.0, Weight::Regular, 0x5f6368);
        canvas.addSubview(&empty);

        let state = Rc::new(State {
            window,
            cx: cx.clone(),
            canvas: canvas.clone(),
            bar,
            band,
            logo,
            name,
            pill,
            magnifier,
            search: search_field,
            heading_new,
            import,
            tiles,
            heading_recent,
            sort_btn,
            grid_btn,
            list_btn,
            az_btn,
            group_labels,
            empty,
            docs: RefCell::default(),
            sort: Cell::new(Sort::Opened),
            list: Cell::new(false),
            target,
            card_target,
        });
        let weak = Rc::downgrade(&state);
        let w = weak.clone();
        state.target.bind(&state.search, move |c: &NSControl| {
            if let Some(s) = w.upgrade() {
                filter(&s, &c.stringValue().to_string());
            }
        });
        let w = weak.clone();
        state.target.bind(&state.import, move |_| {
            if let Some(s) = w.upgrade() {
                pick_import(&s);
            }
        });
        for (btn, list) in [(&state.grid_btn, false), (&state.list_btn, true)] {
            let w = weak.clone();
            state.target.bind(btn, move |_| {
                if let Some(s) = w.upgrade() {
                    s.list.set(list);
                    rebuild(&s);
                }
            });
        }
        let w = weak.clone();
        state.target.bind(&state.az_btn, move |_| {
            if let Some(s) = w.upgrade() {
                s.sort.set(if s.sort.get() == Sort::Title { Sort::Opened } else { Sort::Title });
                rebuild(&s);
            }
        });
        let sort_menu = NSMenu::new(mtm);
        for sort in Sort::ALL {
            // SAFETY: a plain menu item with no action yet; `bind_item` sets its target and action.
            let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(sort.name()), None, &NSString::from_str("")) };
            let w = weak.clone();
            state.target.bind_item(&item, move || {
                if let Some(s) = w.upgrade() {
                    s.sort.set(sort);
                    rebuild(&s);
                }
            });
            sort_menu.addItem(&item);
        }
        let w = weak.clone();
        state.target.bind(&state.sort_btn, move |b: &NSControl| {
            if let Some(s) = w.upgrade() {
                for (i, sort) in Sort::ALL.iter().enumerate() {
                    if let Some(item) = sort_menu.itemAtIndex(i as isize) {
                        item.setState(isize::from(*sort == s.sort.get()));
                    }
                }
                sort_menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, b.frame().size.height), Some(b));
            }
        });
        let arrange_state = weak.clone();
        *canvas.ivars().borrow_mut() = Some(Rc::new(move |_| {
            if let Some(s) = arrange_state.upgrade() {
                arrange(&s);
            }
        }));
        rebuild(&state);
        root.setDocumentView(Some(&canvas));
        Rc::new(Home { root, state })
    }

    /// Reads the docs again (a doc was renamed or deleted, or the home was shown again).
    pub fn reload(&self) {
        rebuild(&self.state);
    }

    /// Self-test: the titles of the cards that are showing.
    #[allow(dead_code, reason = "the self-test")]
    pub fn shown_titles(&self) -> Vec<String> {
        self.state.docs.borrow().iter().filter(|c| !c.view.isHidden()).map(|c| c.title.clone()).collect()
    }

    /// Self-test: types `q` in the search field.
    #[allow(dead_code, reason = "the self-test")]
    pub fn search_for(&self, q: &str) {
        self.state.search.setStringValue(&NSString::from_str(q));
        filter(&self.state, q);
    }

    /// Self-test: shows the docs as a list (`true`) or a grid, ordered by `sort`.
    #[allow(dead_code, reason = "the self-test")]
    pub fn show(&self, list: bool, sort: Sort) {
        self.state.list.set(list);
        self.state.sort.set(sort);
        rebuild(&self.state);
    }

    /// Self-test: the frames of the controls that must be on screen, in the canvas's coordinates.
    #[allow(dead_code, reason = "the self-test")]
    pub fn parts(&self) -> Vec<(&'static str, NSRect)> {
        let s = &self.state;
        vec![
            ("logo", s.logo.frame()),
            ("search", s.pill.frame()),
            ("new heading", s.heading_new.frame()),
            ("import", s.import.frame()),
            ("template row", s.tiles.first().map_or(NSRect::ZERO, |t| t.view.frame())),
            ("recent heading", s.heading_recent.frame()),
            ("sort", s.sort_btn.frame()),
        ]
    }
}

fn filter(s: &State, q: &str) {
    let full: Vec<Uuid> = if q.trim().is_empty() {
        Vec::new()
    } else {
        search::find_in(&s.cx.data_dir, q).into_iter().filter_map(|m| Uuid::parse_str(&m.uuid).ok()).collect()
    };
    for c in s.docs.borrow().iter() {
        c.view.setHidden(!(q.trim().is_empty() || home::matches(&c.title, q) || full.contains(&c.id)));
    }
    arrange(s);
}

fn rebuild(s: &State) {
    for c in s.docs.borrow_mut().drain(..) {
        c.view.removeFromSuperview();
    }
    s.card_target.reset();
    let (now, off, sort, list) = (store::now_ms(), tz_offset_ms(), s.sort.get(), s.list.get());
    let sort_title = format!("{} \u{25be}", sort.name());
    s.sort_btn.setAttributedTitle(&crate::features::window::colored(&sort_title, &font(&s.cx, 14.0, Weight::Medium), &rgb(0x444746)));
    s.sort_btn.setAccessibilityLabel(Some(&NSString::from_str(&format!("Sort: {}", sort.name()))));
    for (b, on) in [(&s.grid_btn, !list), (&s.list_btn, list)] {
        b.setContentTintColor(Some(&rgb(if on { 0x1a73e8 } else { 0x5f6368 })));
    }
    s.az_btn.setContentTintColor(Some(&rgb(if sort == Sort::Title { 0x1a73e8 } else { 0x5f6368 })));
    let cards: Vec<DocCard> = home::sorted(home::recent(&s.cx), sort)
        .into_iter()
        .take(MAX_CARDS)
        .map(|e| {
            let group = if sort == Sort::Title { "" } else { home::group_of(now, home::listed_at(&e, sort), off) };
            let view = if list { doc_row(s, &e, now, off, sort) } else { doc_card(s, &e, now, off) };
            DocCard { id: e.id, title: e.title.clone(), group, view }
        })
        .collect();
    for c in &cards {
        s.canvas.addSubview(&c.view);
    }
    *s.docs.borrow_mut() = cards;
    filter(s, &s.search.stringValue().to_string());
}

/// The ⋮ button of a card or row, showing `menu` below itself.
fn kebab(s: &State, menu: &Retained<NSMenu>, title: &str) -> Retained<NSButton> {
    let b = button("", s.cx.mtm);
    b.setBordered(false);
    b.setImage(Some(&kebab_image()));
    b.setFrame(frame(0.0, 0.0, 24.0, 24.0));
    b.setAccessibilityLabel(Some(&NSString::from_str(&format!("More actions for {title}"))));
    b.setToolTip(Some(&NSString::from_str("More actions")));
    let menu = menu.clone();
    s.card_target.bind(&b, move |c: &NSControl| {
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, 0.0), Some(c));
    });
    b
}

/// Open in new tab, Rename and Remove for doc `id`.
fn doc_menu(s: &State, e: &Entry) -> Retained<NSMenu> {
    let mtm = s.cx.mtm;
    let (w, id, name) = (s.window, e.id, e.title.clone());
    let menu = NSMenu::new(mtm);
    for (text, act) in [("Open", 0), ("Open in new tab", 1), ("Rename…", 2), ("Remove…", 3)] {
        // SAFETY: a plain menu item with no action yet; `bind_item` sets its target and action.
        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(text), None, &NSString::from_str("")) };
        let name = name.clone();
        s.card_target.bind_item(&item, move || match act {
            0 => open(w, id, false),
            1 => open(w, id, true),
            2 => rename_sheet(w, id, &name),
            _ => delete_sheet(w, id, &name),
        });
        menu.addItem(&item);
    }
    menu
}

fn doc_icon(mtm: MainThreadMarker, side: f64) -> Retained<NSImageView> {
    let iv = NSImageView::imageViewWithImage(&doc_glyph(side), mtm);
    iv.setFrame(frame(0.0, 0.0, side, side));
    iv.setAccessibilityElement(false);
    iv
}

fn doc_card(s: &State, e: &Entry, now: i64, off: i64) -> Retained<NSView> {
    let (cx, mtm) = (&*s.cx, s.cx.mtm);
    let b = Card::new(mtm, false);
    let content = b.contentView().expect("box content view");
    let inner = CARD_W - 2.0;
    let thumb = NSSize::new(inner, THUMB_H);
    let text = store::read_text(cx, e.id).unwrap_or_default();
    let tv = NSImageView::imageViewWithImage(&page_image(&text, thumb), mtm);
    tv.setFrame(frame(0.0, FOOT_H - 2.0, thumb.width, thumb.height));
    tv.setAccessibilityElement(false);
    content.addSubview(&tv);
    let line = plain_box(mtm, 0.0, false, 0xdadce0);
    line.setFrame(frame(0.0, FOOT_H - 2.0, inner, 1.0));
    content.addSubview(&line);
    let title = label(cx, &e.title, 14.0, Weight::Medium, 0x202124);
    title.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    title.setFrame(frame(12.0, 38.0, inner - 24.0, 20.0));
    title.setAccessibilityElement(false);
    content.addSubview(&title);
    let icon = doc_icon(mtm, 16.0);
    icon.setFrame(frame(12.0, 14.0, 16.0, 16.0));
    content.addSubview(&icon);
    let when = label(cx, &format!("Opened {}", home::when(now, e.last_used(), off)), 12.0, Weight::Regular, 0x5f6368);
    when.setFrame(frame(36.0, 12.0, inner - 36.0 - 40.0, 18.0));
    when.setAccessibilityElement(false);
    content.addSubview(&when);

    let btn = overlay(mtm, (inner, THUMB_H + FOOT_H - 2.0), &format!("Open {}", e.title));
    let (w, id) = (s.window, e.id);
    s.card_target.bind(&btn, move |_| open(w, id, false));
    let menu = doc_menu(s, e);
    // SAFETY: the menu is owned by the button from here on.
    unsafe { btn.setMenu(Some(&menu)) };
    content.addSubview(&btn);
    let more = kebab(s, &menu, &e.title);
    more.setFrame(frame(inner - 32.0, 10.0, 24.0, 24.0));
    content.addSubview(&more);
    Retained::into_super(Retained::into_super(b))
}

fn doc_row(s: &State, e: &Entry, now: i64, off: i64, sort: Sort) -> Retained<NSView> {
    let (cx, mtm) = (&*s.cx, s.cx.mtm);
    let b = Card::new(mtm, true);
    // Laid out at 1000 wide; the date and ⋮ keep their distance from the right edge when resized.
    b.setFrame(frame(0.0, 0.0, 1000.0, ROW));
    let content = b.contentView().expect("box content view");
    let fixed = NSAutoresizingMaskOptions::ViewMinXMargin;
    let icon = doc_icon(mtm, 24.0);
    icon.setFrame(frame(16.0, 12.0, 24.0, 24.0));
    content.addSubview(&icon);
    let date = label(cx, &home::when(now, home::listed_at(e, sort), off), 14.0, Weight::Regular, 0x5f6368);
    date.setFrame(frame(1000.0 - 16.0 - 24.0 - 12.0 - 120.0, 14.0, 120.0, 20.0));
    date.setAutoresizingMask(fixed);
    date.setAccessibilityElement(false);
    let title = label(cx, &e.title, 14.0, Weight::Medium, 0x202124);
    title.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    title.setFrame(frame(56.0, 14.0, 1000.0 - 56.0 - 200.0, 20.0));
    title.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    title.setAccessibilityElement(false);
    content.addSubview(&title);
    content.addSubview(&date);
    let line = plain_box(mtm, 0.0, false, 0xe8eaed);
    line.setFrame(frame(0.0, 0.0, 10_000.0, 1.0));
    content.addSubview(&line);
    let btn = overlay(mtm, (10_000.0, ROW), &format!("Open {}", e.title));
    let (w, id) = (s.window, e.id);
    s.card_target.bind(&btn, move |_| open(w, id, false));
    let menu = doc_menu(s, e);
    // SAFETY: the menu is owned by the button from here on.
    unsafe { btn.setMenu(Some(&menu)) };
    content.addSubview(&btn);
    let more = kebab(s, &menu, &e.title);
    more.setFrame(frame(1000.0 - 16.0 - 24.0, 12.0, 24.0, 24.0));
    more.setAutoresizingMask(fixed);
    content.addSubview(&more);
    Retained::into_super(Retained::into_super(b))
}

/// Lays everything out for the canvas's width and sets its height.
fn arrange(s: &State) {
    let canvas = &s.canvas;
    let w = canvas.frame().size.width;
    let col = (w - 48.0).clamp(200.0, MAX_COL);
    let x0 = ((w - col) / 2.0).max(24.0_f64.min(w / 4.0));
    s.bar.setFrame(frame(0.0, 0.0, w, BAR));
    s.logo.setFrame(frame(16.0, 12.0, 40.0, 40.0));
    s.name.sizeToFit();
    let nw = s.name.frame().size.width;
    let nh = s.name.frame().size.height;
    s.name.setFrame(frame(64.0, (BAR - nh) / 2.0, nw, nh));
    let left = 64.0 + nw + 24.0;
    let pw = 720.0_f64.min((w - left - 16.0).max(120.0));
    let px = ((w - pw) / 2.0).max(left).min(w - pw - 16.0).max(0.0);
    s.pill.setFrame(frame(px, 8.0, pw, 48.0));
    s.magnifier.setFrame(frame(px + 16.0, 20.0, 24.0, 24.0));
    s.search.setFrame(frame(px + 52.0, 22.0, (pw - 52.0 - 16.0).max(40.0), 24.0));

    // The band.
    let mut y = BAR + 16.0;
    s.heading_new.sizeToFit();
    s.heading_new.setFrame(frame(x0, y, s.heading_new.frame().size.width, 22.0));
    s.import.sizeToFit();
    let iw = s.import.frame().size.width + 16.0;
    s.import.setFrame(frame(x0 + col - iw, y - 4.0, iw, 30.0));
    y += 22.0 + 16.0;
    // The tile row wraps when the window is narrow.
    let per = (((col + TILE_GAP) / (TILE.0 + TILE_GAP)).floor() as usize).max(1);
    let row_h = TILE.1 + TILE_LABEL;
    for (i, t) in s.tiles.iter().enumerate() {
        let (r, c) = (i / per, i % per);
        let (tx, ty) = (x0 + c as f64 * (TILE.0 + TILE_GAP), y + r as f64 * (row_h + TILE_GAP));
        t.view.setFrame(frame(tx, ty, TILE.0, TILE.1));
        t.label.setFrame(frame(tx, ty + TILE.1 + 8.0, TILE.0, 20.0));
    }
    y += s.tiles.len().div_ceil(per) as f64 * (row_h + TILE_GAP) + 8.0;
    s.band.setFrame(frame(0.0, BAR, w, y - BAR));

    // The recent documents header: title left; sort, view toggles and A-Z right.
    y += 16.0;
    s.heading_recent.sizeToFit();
    s.heading_recent.setFrame(frame(x0, y + 2.0, s.heading_recent.frame().size.width, 22.0));
    let mut rx = x0 + col;
    for b in [&s.az_btn, &s.list_btn, &s.grid_btn] {
        rx -= 24.0;
        b.setFrame(frame(rx, y, 24.0, 24.0));
        rx -= 8.0;
    }
    s.sort_btn.sizeToFit();
    let sw = s.sort_btn.frame().size.width + 8.0;
    s.sort_btn.setFrame(frame(rx - sw, y - 2.0, sw, 28.0));
    y += 24.0 + 16.0;

    let docs = s.docs.borrow();
    let visible: Vec<&DocCard> = docs.iter().filter(|c| !c.view.isHidden()).collect();
    s.empty.setHidden(!visible.is_empty());
    s.empty.sizeToFit();
    s.empty.setFrame(frame(x0, y, col, 22.0));
    s.empty.setStringValue(&NSString::from_str(if docs.is_empty() {
        "No docs yet. Start one above, or import a Word file."
    } else {
        "No docs match that search."
    }));
    for l in &s.group_labels {
        l.setHidden(true);
    }
    let list = s.list.get();
    let cols = if list { 1 } else { (((col + GAP) / (CARD_W + GAP)).floor() as usize).max(1) };
    let (cw, ch) = if list { (col, ROW) } else { (CARD_W, CARD_H) };
    let (mut k, mut group) = (0usize, "none");
    for c in &visible {
        if c.group != group {
            if k > 0 {
                y += (k.div_ceil(cols)) as f64 * (ch + if list { 0.0 } else { GAP }) + 8.0;
                k = 0;
            }
            group = c.group;
            if let Some(l) = GROUPS.iter().position(|g| *g == group).and_then(|i| s.group_labels.get(i)) {
                l.sizeToFit();
                l.setFrame(frame(x0, y, col, 20.0));
                l.setHidden(false);
                y += 28.0;
            }
        }
        let (r, i) = (k / cols, k % cols);
        c.view.setFrame(frame(x0 + i as f64 * (cw + GAP), y + r as f64 * (ch + if list { 0.0 } else { GAP }), cw, ch));
        k += 1;
    }
    if k > 0 {
        y += (k.div_ceil(cols)) as f64 * (ch + if list { 0.0 } else { GAP });
    } else {
        y += 30.0;
    }
    let clip_h = // SAFETY: reads the clip view the canvas sits in.
    unsafe { canvas.superview() }.map_or(0.0, |v| v.bounds().size.height);
    let h = (y + 16.0).max(clip_h);
    if (canvas.frame().size.height - h).abs() > 0.5 {
        canvas.setFrameSize(NSSize::new(w, h));
    }
}

/// A new doc from template `t`, in a new tab.
pub fn create(b: &crate::features::window::Browser, t: Template) {
    if b.controller.borrow().is_private() {
        return b.toast("Docs aren't available in private windows.");
    }
    match t.title() {
        None => super::new_doc(b),
        Some(title) => {
            super::store::new_doc_from(&b.cx, &import::from_markdown(t.markdown()), title);
        }
    }
}

pub fn open(window: u64, id: Uuid, new_tab: bool) {
    let (Some(b), Some(url)) = (crate::features::window::find(window), super::doc_url(id)) else { return };
    if new_tab {
        b.open_tab(url);
    } else {
        super::open_url(&b, &url);
    }
}

fn reload_home(window: u64) {
    if let Some(h) = super::home_of_window(window) {
        h.reload();
    }
    super::sidebar::refresh_all();
}

fn alert_text(cx: &AppContext, title: &str, detail: &str, ok: &str) -> Retained<NSAlert> {
    let a = NSAlert::new(cx.mtm);
    a.setMessageText(&NSString::from_str(title));
    if !detail.is_empty() {
        a.setInformativeText(&NSString::from_str(detail));
    }
    a.addButtonWithTitle(&NSString::from_str(ok));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    a
}

fn rename_sheet(window: u64, id: Uuid, current: &str) {
    let Some(b) = crate::features::window::find(window) else { return };
    let cx = b.cx.clone();
    let a = alert_text(&cx, "Rename doc", "", "Rename");
    let field = NSTextField::initWithFrame(NSTextField::alloc(cx.mtm), frame(0.0, 0.0, 280.0, 24.0));
    field.setStringValue(&NSString::from_str(current));
    field.setAccessibilityLabel(Some(&NSString::from_str("Doc name")));
    a.setAccessoryView(Some(&field));
    let f = field.clone();
    crate::features::window::sheet::alert(&a, cx.mtm, move |r| {
        let name = f.stringValue().to_string();
        if r == 1000 && !name.trim().is_empty() {
            rename_doc(&cx, id, name.trim());
            reload_home(window);
        }
    });
}

/// Gives doc `id` a new title everywhere: its file, its open editor and tab, and the search index.
pub fn rename_doc(cx: &AppContext, id: Uuid, title: &str) {
    let mut m = store::load_meta(cx, id);
    m.title = title.to_owned();
    store::save_meta(cx, id, &m);
    if let Some(text) = store::read_text(cx, id) {
        search::index(&id.to_string(), title, &text.string().to_string());
    }
    let tab = super::TABS.with(|t| t.borrow().iter().find(|(_, d)| d.doc == id).map(|(tab, d)| (*tab, d.editor.borrow().clone())));
    if let Some((tab, ed)) = tab {
        if let Some(ed) = ed {
            ed.meta.borrow_mut().title = title.to_owned();
        }
        super::set_tab_title(cx, tab, title);
    }
}

pub(super) fn delete_sheet(window: u64, id: Uuid, title: &str) {
    let Some(b) = crate::features::window::find(window) else { return };
    let cx = b.cx.clone();
    let a = alert_text(&cx, &format!("Delete \u{201c}{title}\u{201d}?"), "The doc and its version history are deleted. This can't be undone.", "Delete");
    a.setAlertStyle(objc2_app_kit::NSAlertStyle::Warning);
    crate::features::window::sheet::alert(&a, cx.mtm, move |r| {
        if r == 1000 {
            delete_doc(window, id);
        }
    });
}

/// Closes doc `id`'s tab (if open) and deletes its files.
pub fn delete_doc(window: u64, id: Uuid) {
    if let Some(b) = crate::features::window::find(window)
        && let Some(tab) = super::tab_of_doc(&b, id)
    {
        let _ = b.controller.borrow_mut().close(tab);
    }
    // After the closed tab's editor has saved for the last time.
    crate::later(150, move || {
        let Some(cx) = crate::context::context() else { return };
        store::delete_files(&cx, id);
        search::remove(&id.to_string());
        home::forget_opened(&cx, id);
        reload_home(window);
    });
}

fn pick_import(s: &State) {
    let panel = NSOpenPanel::openPanel(s.cx.mtm);
    panel.setMessage(Some(&NSString::from_str("Choose a Word, Rich Text or Markdown file to open as a doc")));
    let types: Vec<Retained<NSString>> = import::EXTENSIONS.iter().map(|e| NSString::from_str(e)).collect();
    #[allow(deprecated, reason = "extension filtering without UTType")]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
    let shown = panel.clone();
    crate::features::window::sheet::panel(&panel, s.cx.mtm, move |chosen| {
        if let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() {
            import::open_path(std::path::Path::new(&path.to_string()));
        }
    });
}
