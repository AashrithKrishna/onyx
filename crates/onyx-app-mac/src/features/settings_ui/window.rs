//! The Settings window: a source-list sidebar (search field, one icon tile per tab) and a page
//! of rounded cards on the right. Built on first open; a page is a scrolling column of titled
//! cards of generated rows, then the tab's contributions.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSAppearance, NSAppearanceCustomization, NSBackingStoreType, NSBezelStyle, NSBox, NSBoxType,
    NSButton, NSColor, NSControl, NSEvent, NSFont, NSImage, NSImageScaling, NSImageView,
    NSLayoutAttribute, NSLayoutConstraintOrientation, NSPopUpButton, NSScrollView, NSSearchField,
    NSSlider, NSStackView, NSStepper, NSSwitch, NSTextAlignment, NSTextField,
    NSUserInterfaceItemIdentification, NSUserInterfaceLayoutOrientation, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::Role;
use onyx_settings::{Entry, Tab, Widget};
use serde_json::Value;

use super::model::{self, Coalescer};
use super::present;
use crate::context::{AppContext, Typography, context};

const WIDTH: f64 = 970.0;
const HEIGHT: f64 = 640.0;
const SIDEBAR: f64 = 232.0;
const PAGE_MAX: f64 = 680.0;
const LABEL: f64 = 13.0;
const HELP: f64 = 11.0;
const ROW_HEIGHT: f64 = 44.0;
const PAD: f64 = 16.0;

define_class!(
    /// A view whose origin is the top left, so a page's rows start at the top of its scroll view.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsPage"]
    struct Flipped;

    impl Flipped {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

define_class!(
    /// The window's backdrop: the welcome tour's teal gradient, corner to corner.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsBackdrop"]
    struct Backdrop;

    impl Backdrop {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let colors = objc2_foundation::NSArray::from_retained_slice(
                &present::GRADIENT.map(|c| hex(c, 1.0)),
            );
            if let Some(g) = objc2_app_kit::NSGradient::initWithColors(
                objc2_app_kit::NSGradient::alloc(),
                &colors,
            ) {
                g.drawInRect_angle(self.bounds(), -55.0);
            }
        }
    }
);

define_class!(
    /// A sidebar row: clicking, pressing it with VoiceOver or Up and Down while it is focused
    /// selects a tab. Its identifier is the tab's index.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsSidebarRow"]
    struct SidebarRow;

    impl SidebarRow {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, p: NSPoint) -> Option<&NSView> {
            let f = self.frame();
            let inside = p.x >= f.origin.x
                && p.x <= f.origin.x + f.size.width
                && p.y >= f.origin.y
                && p.y <= f.origin.y + f.size.height;
            let me: &NSView = self;
            inside.then_some(me)
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.select();
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool {
            self.select();
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let step: isize = match event.keyCode() {
                125 => 1,
                126 => -1,
                _ => return,
            };
            let Some(ui) = ui() else { return };
            let n = Tab::ALL.len() as isize;
            let i = Tab::ALL.iter().position(|t| *t == ui.tab.get()).unwrap_or(0) as isize;
            let next = (i + step).clamp(0, n - 1) as usize;
            show_tab(Tab::ALL[next], None);
            if let Some(row) = ui.side.get(next) {
                ui.window.makeFirstResponder(Some(&row.view));
            }
        }
    }
);

impl SidebarRow {
    fn select(&self) {
        let i = self
            .identifier()
            .and_then(|s| s.to_string().parse::<usize>().ok())
            .unwrap_or(0);
        if let Some(ui) = ui() {
            ui.search.setStringValue(&NSString::from_str(""));
        }
        show_tab(Tab::ALL[i.min(Tab::ALL.len() - 1)], None);
    }
}

define_class!(
    /// Receives every control action in the window.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsTarget"]
    pub struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSWindowDelegate for Target {}

    impl Target {
        #[unsafe(method(valueChanged:))]
        fn value_changed(&self, sender: &NSControl) {
            if let Some(key) = sender.identifier() {
                control_changed(&key.to_string(), sender);
            }
        }

        #[unsafe(method(resetKey:))]
        fn reset_key(&self, sender: &NSButton) {
            if let Some(id) = sender.identifier()
                && let Some(key) = id.to_string().strip_prefix("reset:")
            {
                reset(key);
            }
        }

        #[unsafe(method(chooseFolder:))]
        fn choose_folder(&self, sender: &NSButton) {
            if let Some(id) = sender.identifier()
                && let Some(key) = id.to_string().strip_prefix("folder:")
            {
                choose_folder(key);
            }
        }

        #[unsafe(method(searchChanged:))]
        fn search_changed(&self, sender: &NSSearchField) {
            show_search(&sender.stringValue().to_string());
        }

        #[unsafe(method(jumpTo:))]
        fn jump_to(&self, sender: &NSButton) {
            if let Some(key) = sender.identifier() {
                open_at(&key.to_string());
            }
        }
    }
);

type NumberPair = (Retained<NSTextField>, Retained<NSStepper>);

struct SideRow {
    view: Retained<SidebarRow>,
    bg: Retained<NSBox>,
    text: Retained<NSTextField>,
}

struct Ui {
    window: Retained<NSWindow>,
    target: Retained<Target>,
    side: Vec<SideRow>,
    search: Retained<NSSearchField>,
    page: Retained<NSStackView>,
    scroll: Retained<NSScrollView>,
    tab: Cell<Tab>,
    /// Each row's box, by key.
    rows: RefCell<HashMap<String, Retained<NSBox>>>,
    /// A stepper or slider's value label, by key.
    values: RefCell<HashMap<String, Retained<NSTextField>>>,
    /// A number's field and stepper, by key, kept in step with each other.
    numbers: RefCell<HashMap<String, NumberPair>>,
}

thread_local! {
    static UI: RefCell<Option<std::rc::Rc<Ui>>> = const { RefCell::new(None) };
    static SAVE: RefCell<Coalescer> = RefCell::new(Coalescer::default());
    /// Set while the window itself writes a key, so its own broadcast doesn't rebuild the page
    /// under a slider being dragged.
    static OWN_CHANGE: Cell<bool> = const { Cell::new(false) };
}

fn ui() -> Option<std::rc::Rc<Ui>> {
    UI.with(|u| u.borrow().clone())
}

fn hex(rgb: u32, alpha: f64) -> Retained<NSColor> {
    let c = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), alpha)
}

fn ink(alpha: f64) -> Retained<NSColor> {
    hex(present::INK, alpha)
}

fn glass(alpha: f64) -> Retained<NSColor> {
    hex(0xffffff, alpha)
}

pub(super) fn label(mtm: MainThreadMarker, text: &str, size: f64) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(size, false)));
    l.setTextColor(Some(&ink(0.95)));
    l
}

pub(super) fn secondary(mtm: MainThreadMarker, text: &str, size: f64) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(size, false)));
    l.setTextColor(Some(&ink(0.6)));
    l.setPreferredMaxLayoutWidth(PAGE_MAX - 160.0);
    l
}

fn activate(cs: &[Retained<objc2_app_kit::NSLayoutConstraint>]) {
    for c in cs {
        c.setActive(true);
    }
}

fn pin(view: &NSView, to: &NSView, top: f64, side: f64, bottom: f64) {
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    activate(&[
        view.leadingAnchor().constraintEqualToAnchor_constant(&to.leadingAnchor(), side),
        view.trailingAnchor().constraintEqualToAnchor_constant(&to.trailingAnchor(), -side),
        view.topAnchor().constraintEqualToAnchor_constant(&to.topAnchor(), top),
        view.bottomAnchor().constraintEqualToAnchor_constant(&to.bottomAnchor(), -bottom),
    ]);
}

fn symbol(name: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
}

fn srgb(c: (f64, f64, f64)) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.0, c.1, c.2, 1.0)
}

/// `name` drawn with a three-colour palette (white, then softer whites), so layered symbols
/// show their layers instead of one flat glyph. Falls back to the plain symbol.
fn rich_symbol(name: &str) -> Option<Retained<NSImage>> {
    let img = symbol(name)?;
    let colors = [glass(1.0), glass(0.72), glass(0.45)];
    let palette = objc2_foundation::NSArray::from_retained_slice(&colors);
    // SAFETY: `NSImageSymbolConfiguration` is AppKit's (macOS 12+); these class and instance
    // methods take and return the objects typed here, or nil.
    unsafe {
        let cls = objc2::class!(NSImageSymbolConfiguration);
        let cfg: Option<Retained<AnyObject>> = msg_send![cls, configurationWithPaletteColors: &*palette];
        let styled: Option<Retained<NSImage>> =
            msg_send![&*img, imageWithSymbolConfiguration: cfg.as_deref()?];
        Some(styled.unwrap_or(img))
    }
}

/// A coloured rounded square holding a white symbol, like System Settings' sidebar icons.
fn tile(mtm: MainThreadMarker, tab: Tab) -> Retained<NSBox> {
    let t = present::tile(tab);
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setBorderWidth(0.0);
    b.setCornerRadius(5.5);
    b.setFillColor(&srgb(t.rgb));
    b.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    b.setContentViewMargins(NSSize::new(0.0, 0.0));
    if let Some(img) = rich_symbol(t.symbol) {
        let v = NSImageView::imageViewWithImage(&img, mtm);
        v.setImageScaling(NSImageScaling::ScaleProportionallyDown);
        v.setAccessibilityElement(false);
        b.setContentView(Some(&v));
    }
    b.widthAnchor().constraintEqualToConstant(22.0).setActive(true);
    b.heightAnchor().constraintEqualToConstant(22.0).setActive(true);
    b.setAccessibilityElement(false);
    b
}

fn sidebar_row(mtm: MainThreadMarker, i: usize, tab: Tab) -> SideRow {
    let view: Retained<SidebarRow> =
        // SAFETY: NSView's `init`.
        unsafe { msg_send![SidebarRow::alloc(mtm), init] };
    view.setIdentifier(Some(&NSString::from_str(&i.to_string())));
    view.setAccessibilityElement(true);
    view.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
    view.setAccessibilityLabel(Some(&NSString::from_str(tab.title())));

    let bg = NSBox::new(mtm);
    bg.setBoxType(NSBoxType::Custom);
    bg.setBorderWidth(0.0);
    bg.setCornerRadius(7.0);
    bg.setFillColor(&NSColor::clearColor());
    bg.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    bg.setContentViewMargins(NSSize::new(0.0, 0.0));
    bg.setAccessibilityElement(false);

    let text = label(mtm, tab.title(), LABEL);
    text.setAccessibilityElement(false);
    let line = NSStackView::new(mtm);
    line.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    line.setAlignment(NSLayoutAttribute::CenterY);
    line.setSpacing(8.0);
    line.setEdgeInsets(NSEdgeInsets { top: 4.0, left: 8.0, bottom: 4.0, right: 8.0 });
    line.addArrangedSubview(&tile(mtm, tab));
    line.addArrangedSubview(&text);
    bg.setContentView(Some(&line));

    view.addSubview(&bg);
    pin(&bg, &view, 0.0, 0.0, 0.0);
    SideRow { view, bg, text }
}

fn build(cx: &AppContext) -> std::rc::Rc<Ui> {
    let mtm = cx.mtm;
    let target: Retained<Target> =
        // SAFETY: NSObject's `init`.
        unsafe { msg_send![Target::alloc(mtm), init] };
    // SAFETY: plain window construction on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, HEIGHT)),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: `UI` keeps the window; AppKit must not release it on close.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("Settings"));
    window.setTitlebarAppearsTransparent(true);
    window.setBackgroundColor(Some(&hex(present::GRADIENT[0], 1.0)));
    // The teal backdrop is dark, so controls draw in their dark style whatever the system is.
    window.setAppearance(NSAppearance::appearanceNamed(&NSString::from_str("NSAppearanceNameDarkAqua")).as_deref());
    window.setMinSize(NSSize::new(720.0, 460.0));

    // Sidebar: a search field, then one row per tab.
    let search = NSSearchField::new(mtm);
    search.setPlaceholderString(Some(&NSString::from_str("Search")));
    search.setAccessibilityLabel(Some(&NSString::from_str("Search settings")));
    search.setSendsSearchStringImmediately(true);
    // SAFETY: `Target` implements `searchChanged:` and lives as long as the window.
    unsafe {
        search.setTarget(Some(&*target as &AnyObject));
        search.setAction(Some(sel!(searchChanged:)));
    }
    let list = NSStackView::new(mtm);
    list.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    list.setAlignment(NSLayoutAttribute::Leading);
    list.setSpacing(1.0);
    list.setAccessibilityLabel(Some(&NSString::from_str("Settings sections")));
    let side: Vec<SideRow> = Tab::ALL
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let r = sidebar_row(mtm, i, *t);
            list.addArrangedSubview(&r.view);
            r.view
                .widthAnchor()
                .constraintEqualToAnchor(&list.widthAnchor())
                .setActive(true);
            r
        })
        .collect();

    // Gaps split the list into related runs.
    for (i, t) in Tab::ALL.iter().enumerate().skip(1) {
        if present::gap_before(*t) {
            list.setCustomSpacing_afterView(14.0, &side[i - 1].view);
        }
    }
    let effect = NSBox::new(mtm);
    effect.setBoxType(NSBoxType::Custom);
    effect.setBorderWidth(0.0);
    effect.setCornerRadius(0.0);
    effect.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    effect.setContentViewMargins(NSSize::new(0.0, 0.0));
    effect.setFillColor(&hex(0x000000, 0.2));
    let side_content = NSView::new(mtm);
    effect.setContentView(Some(&side_content));
    let effect: Retained<NSBox> = effect;
    side_content.addSubview(&search);
    side_content.addSubview(&list);
    search.setTranslatesAutoresizingMaskIntoConstraints(false);
    list.setTranslatesAutoresizingMaskIntoConstraints(false);
    activate(&[
        search.leadingAnchor().constraintEqualToAnchor_constant(&side_content.leadingAnchor(), 12.0),
        search.trailingAnchor().constraintEqualToAnchor_constant(&side_content.trailingAnchor(), -12.0),
        search.topAnchor().constraintEqualToAnchor_constant(&side_content.topAnchor(), 14.0),
        list.leadingAnchor().constraintEqualToAnchor_constant(&side_content.leadingAnchor(), 10.0),
        list.trailingAnchor().constraintEqualToAnchor_constant(&side_content.trailingAnchor(), -10.0),
        list.topAnchor().constraintEqualToAnchor_constant(&search.bottomAnchor(), 12.0),
    ]);

    // Page: a flipped document view holding one centred column.
    let page = NSStackView::new(mtm);
    page.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    page.setAlignment(NSLayoutAttribute::Leading);
    page.setSpacing(6.0);
    let doc: Retained<Flipped> =
        // SAFETY: NSView's `init`.
        unsafe { msg_send![Flipped::alloc(mtm), init] };
    doc.addSubview(&page);
    page.setTranslatesAutoresizingMaskIntoConstraints(false);
    let width = page.widthAnchor().constraintEqualToConstant(PAGE_MAX);
    width.setPriority(750.0);
    activate(&[
        width,
        page.centerXAnchor().constraintEqualToAnchor(&doc.centerXAnchor()),
        page.leadingAnchor().constraintGreaterThanOrEqualToAnchor_constant(&doc.leadingAnchor(), 28.0),
        page.trailingAnchor().constraintLessThanOrEqualToAnchor_constant(&doc.trailingAnchor(), -28.0),
        page.topAnchor().constraintEqualToAnchor_constant(&doc.topAnchor(), 24.0),
        page.bottomAnchor().constraintEqualToAnchor_constant(&doc.bottomAnchor(), -32.0),
    ]);
    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setDrawsBackground(false);
    scroll.setDocumentView(Some(&doc));
    doc.setTranslatesAutoresizingMaskIntoConstraints(false);
    let clip = scroll.contentView();
    activate(&[
        doc.leadingAnchor().constraintEqualToAnchor(&clip.leadingAnchor()),
        doc.trailingAnchor().constraintEqualToAnchor(&clip.trailingAnchor()),
        doc.topAnchor().constraintEqualToAnchor(&clip.topAnchor()),
    ]);

    let divider = NSBox::new(mtm);
    divider.setBoxType(NSBoxType::Custom);
    divider.setBorderWidth(0.0);
    divider.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    divider.setFillColor(&glass(0.13));
    let root: Retained<Backdrop> =
        // SAFETY: NSView's `init`.
        unsafe { msg_send![Backdrop::alloc(mtm), init] };
    root.addSubview(&effect);
    root.addSubview(&divider);
    root.addSubview(&scroll);
    for v in [&*effect as &NSView, &divider, &scroll] {
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
    }
    activate(&[
        effect.leadingAnchor().constraintEqualToAnchor(&root.leadingAnchor()),
        effect.topAnchor().constraintEqualToAnchor(&root.topAnchor()),
        effect.bottomAnchor().constraintEqualToAnchor(&root.bottomAnchor()),
        effect.widthAnchor().constraintEqualToConstant(SIDEBAR),
        divider.leadingAnchor().constraintEqualToAnchor(&effect.trailingAnchor()),
        divider.widthAnchor().constraintEqualToConstant(1.0),
        divider.topAnchor().constraintEqualToAnchor(&root.topAnchor()),
        divider.bottomAnchor().constraintEqualToAnchor(&root.bottomAnchor()),
        scroll.leadingAnchor().constraintEqualToAnchor(&divider.trailingAnchor()),
        scroll.trailingAnchor().constraintEqualToAnchor(&root.trailingAnchor()),
        scroll.topAnchor().constraintEqualToAnchor(&root.topAnchor()),
        scroll.bottomAnchor().constraintEqualToAnchor(&root.bottomAnchor()),
    ]);
    // The window's size comes from these (a preference, then hard minimums), not the page.
    root.setTranslatesAutoresizingMaskIntoConstraints(false);
    let wanted = [
        root.widthAnchor().constraintEqualToConstant(WIDTH),
        root.heightAnchor().constraintEqualToConstant(HEIGHT),
    ];
    for c in &wanted {
        c.setPriority(250.0);
    }
    activate(&wanted);
    activate(&[
        root.widthAnchor().constraintGreaterThanOrEqualToConstant(720.0),
        root.heightAnchor().constraintGreaterThanOrEqualToConstant(460.0),
    ]);
    window.setContentView(Some(&root));
    window.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*target)));

    std::rc::Rc::new(Ui {
        window,
        target,
        side,
        search,
        page,
        scroll,
        tab: Cell::new(Tab::General),
        rows: RefCell::new(HashMap::new()),
        values: RefCell::new(HashMap::new()),
        numbers: RefCell::new(HashMap::new()),
    })
}

/// Opens the window (building it the first time) on its current tab.
pub fn open(cx: &AppContext) {
    let ui = match ui() {
        Some(u) => u,
        None => {
            let u = build(cx);
            UI.with(|s| *s.borrow_mut() = Some(u.clone()));
            show_tab(Tab::General, None);
            u.window.center();
            u
        }
    };
    ui.window.makeKeyAndOrderFront(None);
}

/// Opens the window on `key`'s tab and points at its row.
pub fn open_at(key: &str) {
    let Some(cx) = context() else { return };
    open(&cx);
    let Some(e) = cx.settings.borrow().entries().into_iter().find(|e| e.key == key) else {
        return;
    };
    if let Some(ui) = ui() {
        ui.search.setStringValue(&NSString::from_str(""));
    }
    show_tab(model::tab_of(&e), Some(key));
}

/// Rebuilds the page if the window is open and the change came from elsewhere.
pub fn refresh() {
    if OWN_CHANGE.get() {
        return;
    }
    if let Some(ui) = ui()
        && ui.window.isVisible()
        && ui.search.stringValue().is_empty()
    {
        show_tab(ui.tab.get(), None);
    }
}

/// Rebuilds the page once the control action that asked for it has ended.
pub(super) fn refresh_now() {
    DispatchQueue::main().exec_async(|| {
        if let Some(ui) = ui() {
            show_tab(ui.tab.get(), None);
        }
    });
}

fn clear(ui: &Ui) {
    for v in ui.page.arrangedSubviews().iter() {
        ui.page.removeArrangedSubview(&v);
        v.removeFromSuperview();
    }
    ui.rows.borrow_mut().clear();
    ui.values.borrow_mut().clear();
    ui.numbers.borrow_mut().clear();
    // A new page starts at the top.
    ui.scroll.contentView().scrollToPoint(NSPoint::ZERO);
}

fn heading(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let h = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    Typography.set_role_font(&h, Role::Heading, 26.0, true);
    h.setAccessibilityRoleDescription(Some(&NSString::from_str("heading")));
    h
}

fn section_header(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let h = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    h.setFont(Some(&Typography.font(12.0, true)));
    h.setTextColor(Some(&hex(present::HIGHLIGHT, 1.0)));
    h.setAccessibilityRoleDescription(Some(&NSString::from_str("heading")));
    h
}

/// Adds `v` to the page at full column width.
fn add_wide(ui: &Ui, v: &NSView) {
    ui.page.addArrangedSubview(v);
    v.widthAnchor()
        .constraintEqualToAnchor(&ui.page.widthAnchor())
        .setActive(true);
}

fn space_after(ui: &Ui, v: &NSView, points: f64) {
    ui.page.setCustomSpacing_afterView(points, v);
}

/// A rounded card holding `rows`, with a hairline between each.
fn card(mtm: MainThreadMarker, rows: &[Retained<NSView>]) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setCornerRadius(10.0);
    b.setBorderWidth(0.5);
    b.setBorderColor(&glass(0.13));
    b.setFillColor(&glass(0.07));
    b.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    b.setContentViewMargins(NSSize::new(0.0, 0.0));
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(0.0);
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            let wrap = NSView::new(mtm);
            let sep = NSBox::new(mtm);
            sep.setBoxType(NSBoxType::Custom);
            sep.setBorderWidth(0.0);
            sep.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
            sep.setFillColor(&glass(0.13));
            wrap.addSubview(&sep);
            sep.setTranslatesAutoresizingMaskIntoConstraints(false);
            activate(&[
                sep.leadingAnchor().constraintEqualToAnchor_constant(&wrap.leadingAnchor(), PAD),
                sep.trailingAnchor().constraintEqualToAnchor(&wrap.trailingAnchor()),
                sep.topAnchor().constraintEqualToAnchor(&wrap.topAnchor()),
                sep.bottomAnchor().constraintEqualToAnchor(&wrap.bottomAnchor()),
                wrap.heightAnchor().constraintEqualToConstant(1.0),
            ]);
            stack.addArrangedSubview(&wrap);
            wrap.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
        }
        stack.addArrangedSubview(r);
        r.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    }
    b.setContentView(Some(&stack));
    b
}

/// A row for a page body: a title, an optional grey note, and controls on the right.
pub(super) fn simple_row(
    mtm: MainThreadMarker,
    title: &str,
    note: &str,
    controls: &[&NSView],
) -> Retained<NSView> {
    let text = NSStackView::new(mtm);
    text.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    text.setAlignment(NSLayoutAttribute::Leading);
    text.setSpacing(2.0);
    text.addArrangedSubview(&label(mtm, title, LABEL));
    if !note.is_empty() {
        text.addArrangedSubview(&secondary(mtm, note, HELP));
    }
    let line = NSStackView::new(mtm);
    line.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    line.setAlignment(NSLayoutAttribute::CenterY);
    line.setSpacing(12.0);
    line.setEdgeInsets(NSEdgeInsets { top: 8.0, left: PAD, bottom: 8.0, right: PAD });
    line.addArrangedSubview(&text);
    let spacer = NSView::new(mtm);
    spacer.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    line.addArrangedSubview(&spacer);
    for c in controls {
        line.addArrangedSubview(c);
    }
    line.heightAnchor().constraintGreaterThanOrEqualToConstant(ROW_HEIGHT).setActive(true);
    Retained::into_super(line)
}

/// A section header over a card of `rows`, for a page body.
pub(super) fn titled_card(
    mtm: MainThreadMarker,
    title: &str,
    rows: &[Retained<NSView>],
) -> Retained<NSView> {
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(6.0);
    stack.addArrangedSubview(&section_header(mtm, title));
    let c = card(mtm, rows);
    stack.addArrangedSubview(&c);
    c.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    Retained::into_super(stack)
}

fn show_tab(tab: Tab, focus: Option<&str>) {
    let (Some(ui), Some(cx)) = (ui(), context()) else {
        return;
    };
    let mtm = cx.mtm;
    ui.tab.set(tab);
    for (r, t) in ui.side.iter().zip(Tab::ALL) {
        let on = t == tab;
        let fill = if on { glass(0.14) } else { NSColor::clearColor() };
        r.bg.setFillColor(&fill);
        let text = if on { ink(1.0) } else { ink(0.78) };
        r.text.setTextColor(Some(&text));
        r.view.setAccessibilitySelected(on);
    }
    clear(&ui);
    let title = heading(mtm, tab.title());
    ui.page.addArrangedSubview(&title);
    space_after(&ui, &title, 14.0);
    let (entries, mode) = {
        let reg = cx.settings.borrow();
        let mode = reg
            .value_json("tabs.sleep.mode")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        (model::visible_entries(&reg, tab), mode)
    };
    let entries: Vec<Entry> = entries
        .into_iter()
        .filter(|e| tab == Tab::Advanced || !present::hidden_by_mode(e.key, &mode))
        .collect();
    if tab == Tab::Advanced {
        let changed = entries.iter().filter(|e| e.modified).count();
        let count = secondary(mtm, &format!("{} options, {changed} changed", entries.len()), HELP);
        ui.page.addArrangedSubview(&count);
        space_after(&ui, &count, 10.0);
    }
    let has_rows = !entries.is_empty();
    for g in present::groups(tab, entries) {
        let header = section_header(mtm, g.title);
        ui.page.addArrangedSubview(&header);
        let rows: Vec<Retained<NSView>> = g
            .entries
            .iter()
            .map(|e| {
                let r = row(mtm, &ui, e, tab == Tab::Advanced);
                ui.rows.borrow_mut().insert(e.key.to_string(), r.clone());
                Retained::into_super(r)
            })
            .collect();
        let c = card(mtm, &rows);
        add_wide(&ui, &c);
        space_after(&ui, &c, 20.0);
        // The custom engines editor sits right under the Search card.
        if tab == Tab::General && g.title == "Search" {
            let v = super::engines::card(&cx);
            add_wide(&ui, &v);
            space_after(&ui, &v, 20.0);
        }
    }
    let contributions = model::contributions(tab);
    let has_contributions = !contributions.is_empty();
    for make in contributions {
        let v = make(&cx);
        add_wide(&ui, &v);
        space_after(&ui, &v, 20.0);
    }
    if !has_rows && !has_contributions {
        ui.page.addArrangedSubview(&secondary(mtm, "Nothing to set here yet.", LABEL));
    }
    if let Some(key) = focus {
        point_at(&ui, key);
    }
}

/// Scrolls to `key`'s row and outlines it for a second (with Reduce Motion, focuses it).
fn point_at(ui: &Ui, key: &str) {
    let Some(row) = ui.rows.borrow().get(key).cloned() else {
        return;
    };
    ui.window.layoutIfNeeded();
    row.scrollRectToVisible(row.bounds());
    let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    if let Some(control) = control_in(&row, key) {
        ui.window.makeFirstResponder(Some(&control));
    }
    if reduce {
        return;
    }
    row.setBorderColor(&hex(present::HIGHLIGHT, 1.0));
    row.setBorderWidth(2.0);
    let key = key.to_string();
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_secs(1)).expect("a short delay"),
        move || {
            if let Some(ui) = self::ui()
                && let Some(row) = ui.rows.borrow().get(&key)
            {
                row.setBorderWidth(0.0);
            }
        },
    );
}

/// The popup choices for `key` as they are now (the Search engine popup includes custom engines).
fn choices(key: &str, items: present::Options) -> present::Choices {
    let custom = context()
        .and_then(|cx| cx.settings.borrow().value_json("search.custom_engines"))
        .unwrap_or_default();
    present::choices_for(key, items, &custom)
}

/// Rebuilds the Search engine popup in place after the custom engines changed, keeping focus
/// where the user is typing.
pub(super) fn refresh_engine_popup() {
    let (Some(ui), Some(cx)) = (ui(), context()) else { return };
    let Some(row) = ui.rows.borrow().get("bar.search_engine").cloned() else { return };
    let Some(p) = control_in(&row, "bar.search_engine").and_then(|v| v.downcast::<NSPopUpButton>().ok()) else {
        return;
    };
    let current = cx
        .settings
        .borrow()
        .value_json("bar.search_engine")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let (titles, i) = present::choice_items(&choices("bar.search_engine", present::SEARCH_ENGINES), &current);
    p.removeAllItems();
    for t in &titles {
        p.addItemWithTitle(&NSString::from_str(t));
    }
    p.selectItemAtIndex(i as isize);
}

/// The control inside `row` that edits `key`.
fn control_in(row: &NSView, key: &str) -> Option<Retained<NSView>> {
    for v in row.subviews() {
        if v.identifier().is_some_and(|i| i.to_string() == key) {
            return Some(v);
        }
        if let Some(found) = control_in(&v, key) {
            return Some(found);
        }
    }
    None
}

fn set_target(c: &NSControl, target: &Target, key: &str) {
    c.setIdentifier(Some(&NSString::from_str(key)));
    // SAFETY: `Target` implements `valueChanged:` and lives as long as the window.
    unsafe {
        c.setTarget(Some(target as &AnyObject));
        c.setAction(Some(sel!(valueChanged:)));
    }
}

fn field_view(f: Retained<NSTextField>) -> Retained<NSView> {
    Retained::into_super(Retained::into_super(f))
}

fn text_field(mtm: MainThreadMarker, ui: &Ui, e: &Entry, text: &str, mono: bool, width: Option<f64>) -> Retained<NSTextField> {
    let f = NSTextField::textFieldWithString(&NSString::from_str(text), mtm);
    if mono {
        f.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(
            12.0,
            // SAFETY: an immutable extern static.
            unsafe { objc2_app_kit::NSFontWeightRegular },
        )));
    } else {
        f.setFont(Some(&Typography.font(LABEL, false)));
    }
    if let Some(w) = width {
        f.widthAnchor().constraintEqualToConstant(w).setActive(true);
    }
    set_target(&f, &ui.target, e.key);
    f.setAccessibilityLabel(Some(&NSString::from_str(present::display_label(e.label))));
    f
}

/// A compact number field and stepper with the unit after them.
fn number_control(
    mtm: MainThreadMarker,
    ui: &Ui,
    e: &Entry,
    (min, max, step): (f64, f64, f64),
    empty_is_blank: bool,
) -> Retained<NSView> {
    let x = e.value.as_f64();
    let field = text_field(
        mtm,
        ui,
        e,
        &x.map(present::fmt_number).unwrap_or_default(),
        false,
        Some(64.0),
    );
    field.setAlignment(NSTextAlignment::Right);
    if empty_is_blank {
        field.setPlaceholderString(Some(&NSString::from_str("None")));
    }
    let s = NSStepper::new(mtm);
    s.setMinValue(min);
    s.setMaxValue(max);
    s.setIncrement(step);
    s.setValueWraps(false);
    s.setDoubleValue(x.unwrap_or(min));
    set_target(&s, &ui.target, e.key);
    s.setAccessibilityLabel(Some(&NSString::from_str(&format!(
        "{} stepper",
        present::display_label(e.label)
    ))));
    ui.numbers.borrow_mut().insert(e.key.to_string(), (field.clone(), s.clone()));
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    stack.setAlignment(NSLayoutAttribute::CenterY);
    stack.setSpacing(4.0);
    stack.addArrangedSubview(&field);
    stack.addArrangedSubview(&s);
    let unit = present::unit(e.key);
    if !unit.is_empty() {
        let u = label(mtm, unit, LABEL);
        u.setTextColor(Some(&ink(0.6)));
        u.setAccessibilityElement(false);
        u.widthAnchor().constraintGreaterThanOrEqualToConstant(28.0).setActive(true);
        stack.addArrangedSubview(&u);
    }
    Retained::into_super(stack)
}

/// The control for `e`'s widget.
fn control(mtm: MainThreadMarker, ui: &Ui, e: &Entry) -> Retained<NSView> {
    let key = e.key;
    let ax = NSString::from_str(present::display_label(e.label));
    let v = &e.value;
    match present::widget_for(e) {
        Widget::Switch => {
            let s = NSSwitch::new(mtm);
            s.setState(isize::from(v.as_bool() == Some(true)));
            set_target(&s, &ui.target, key);
            s.setAccessibilityLabel(Some(&ax));
            Retained::into_super(Retained::into_super(s))
        }
        Widget::Stepper { min, max, step } => number_control(mtm, ui, e, (min, max, step), false),
        Widget::Slider { min, max } => {
            // SAFETY: `Target` implements `valueChanged:` and lives as long as the window.
            let s = unsafe {
                NSSlider::sliderWithValue_minValue_maxValue_target_action(
                    v.as_f64().unwrap_or(min),
                    min,
                    max,
                    Some(&*ui.target as &AnyObject),
                    Some(sel!(valueChanged:)),
                    mtm,
                )
            };
            s.setIdentifier(Some(&NSString::from_str(key)));
            s.widthAnchor().constraintEqualToConstant(180.0).setActive(true);
            s.setAccessibilityLabel(Some(&ax));
            let value = label(mtm, &value_text(e, v), LABEL);
            value.setAlignment(NSTextAlignment::Right);
            value.setTextColor(Some(&ink(0.6)));
            value.setAccessibilityElement(false);
            value.widthAnchor().constraintEqualToConstant(48.0).setActive(true);
            ui.values.borrow_mut().insert(key.to_string(), value.clone());
            let stack = NSStackView::new(mtm);
            stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
            stack.setAlignment(NSLayoutAttribute::CenterY);
            stack.addArrangedSubview(&s);
            stack.addArrangedSubview(&value);
            Retained::into_super(stack)
        }
        Widget::Popup(items) => {
            let p = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                NSRect::ZERO,
                false,
            );
            let (titles, i) = present::choice_items(&choices(key, items), v.as_str().unwrap_or(""));
            for t in &titles {
                p.addItemWithTitle(&NSString::from_str(t));
            }
            p.selectItemAtIndex(i as isize);
            p.setFont(Some(&Typography.font(LABEL, false)));
            set_target(&p, &ui.target, key);
            p.setAccessibilityLabel(Some(&ax));
            Retained::into_super(Retained::into_super(Retained::into_super(p)))
        }
        Widget::Text | Widget::Custom if v.is_string() => {
            field_view(text_field(mtm, ui, e, v.as_str().unwrap_or(""), false, Some(220.0)))
        }
        Widget::Text => field_view(text_field(mtm, ui, e, "", false, Some(220.0))),
        Widget::List => field_view(text_field(mtm, ui, e, &model::list_text(v), false, None)),
        // The one optional number: blank means no limit.
        Widget::Json if key == "tabs.sleep.max_awake" => {
            number_control(mtm, ui, e, present::range_for(key, false), true)
        }
        Widget::Json | Widget::Custom => field_view(text_field(mtm, ui, e, &v.to_string(), true, None)),
        Widget::Folder => {
            let home = std::env::home_dir();
            let shown = present::folder_label(v.as_str().unwrap_or(""), home.as_deref());
            let path = label(mtm, &shown, LABEL);
            path.setTextColor(Some(&ink(0.6)));
            path.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingMiddle);
            path.widthAnchor().constraintLessThanOrEqualToConstant(240.0).setActive(true);
            path.setAccessibilityLabel(Some(&NSString::from_str(&format!("{}, {shown}", present::display_label(e.label)))));
            // SAFETY: `Target` implements `chooseFolder:` and lives as long as the window.
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str("Choose…"),
                    Some(&*ui.target as &AnyObject),
                    Some(sel!(chooseFolder:)),
                    mtm,
                )
            };
            b.setIdentifier(Some(&NSString::from_str(&format!("folder:{key}"))));
            b.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                "Choose {}",
                present::display_label(e.label).to_lowercase()
            ))));
            let stack = NSStackView::new(mtm);
            stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
            stack.setAlignment(NSLayoutAttribute::CenterY);
            stack.setSpacing(8.0);
            stack.addArrangedSubview(&path);
            stack.addArrangedSubview(&b);
            Retained::into_super(stack)
        }
    }
}

/// "Choose…" on a folder row: an open panel for a folder, then the key is set to its path.
fn choose_folder(key: &str) {
    let Some(cx) = context() else { return };
    let panel = objc2_app_kit::NSOpenPanel::openPanel(cx.mtm);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setCanCreateDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setPrompt(Some(&NSString::from_str("Choose")));
    panel.setMessage(Some(&NSString::from_str("Choose a folder")));
    if panel.runModal() != objc2_app_kit::NSModalResponseOK {
        return;
    }
    let Some(path) = panel.URL().and_then(|u| u.path()) else { return };
    if super::set(&cx, key, Value::from(path.to_string()))
        && let Some(ui) = ui()
    {
        show_tab(ui.tab.get(), None);
    }
}

fn value_text(e: &Entry, v: &Value) -> String {
    model::value_text(e.key, &present::widget_for(e), v)
}

/// One setting: label and help on the left, the control and a reset button on the right (or, for
/// lists and JSON, the field under the label).
fn row(mtm: MainThreadMarker, ui: &Ui, e: &Entry, show_key: bool) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setBorderWidth(0.0);
    b.setCornerRadius(0.0);
    b.setFillColor(&NSColor::clearColor());
    b.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    b.setContentViewMargins(NSSize::new(0.0, 0.0));

    let widget = present::widget_for(e);
    let text = NSStackView::new(mtm);
    text.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    text.setAlignment(NSLayoutAttribute::Leading);
    text.setSpacing(2.0);
    text.addArrangedSubview(&label(mtm, present::display_label(e.label), LABEL));
    let help = if show_key { e.key } else { present::help_for(e.key, e.info.help) };
    if !help.is_empty() {
        text.addArrangedSubview(&secondary(mtm, help, HELP));
    }

    let reset = e.modified.then(|| {
        // SAFETY: `Target` implements `resetKey:` and lives as long as the window.
        let r = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str("Reset"),
                Some(&*ui.target as &AnyObject),
                Some(sel!(resetKey:)),
                mtm,
            )
        };
        if let Some(img) = symbol("arrow.counterclockwise") {
            r.setImage(Some(&img));
            r.setTitle(&NSString::from_str(""));
        }
        r.setBezelStyle(NSBezelStyle::AccessoryBarAction);
        r.setBordered(false);
        r.setToolTip(Some(&NSString::from_str("Reset to default")));
        r.setIdentifier(Some(&NSString::from_str(&format!("reset:{}", e.key))));
        r.setAccessibilityLabel(Some(&NSString::from_str(&format!(
            "Reset {}",
            present::display_label(e.label)
        ))));
        r
    });

    let line = NSStackView::new(mtm);
    line.setAlignment(NSLayoutAttribute::CenterY);
    line.setSpacing(12.0);
    line.setEdgeInsets(NSEdgeInsets { top: 8.0, left: PAD, bottom: 8.0, right: PAD });
    if present::stacked(&widget) {
        line.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        line.setAlignment(NSLayoutAttribute::Leading);
        let head = NSStackView::new(mtm);
        head.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        head.setAlignment(NSLayoutAttribute::CenterY);
        head.addArrangedSubview(&text);
        if let Some(r) = &reset {
            let spacer = NSView::new(mtm);
            spacer.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
            head.addArrangedSubview(&spacer);
            head.addArrangedSubview(r);
        }
        line.addArrangedSubview(&head);
        head.widthAnchor()
            .constraintEqualToAnchor_constant(&line.widthAnchor(), -2.0 * PAD)
            .setActive(true);
        let c = control(mtm, ui, e);
        line.addArrangedSubview(&c);
        c.widthAnchor()
            .constraintEqualToAnchor_constant(&line.widthAnchor(), -2.0 * PAD)
            .setActive(true);
    } else {
        line.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        line.addArrangedSubview(&text);
        let spacer = NSView::new(mtm);
        spacer.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
        line.addArrangedSubview(&spacer);
        if let Some(r) = &reset {
            line.addArrangedSubview(r);
        }
        let c = control(mtm, ui, e);
        c.setContentHuggingPriority_forOrientation(750.0, NSLayoutConstraintOrientation::Horizontal);
        line.addArrangedSubview(&c);
    }
    line.heightAnchor()
        .constraintGreaterThanOrEqualToConstant(ROW_HEIGHT)
        .setActive(true);
    b.setContentView(Some(&line));
    b
}

/// The value a control shows, shaped like `e`'s default.
fn read(e: &Entry, sender: &NSControl) -> Option<Value> {
    Some(match present::widget_for(e) {
        Widget::Switch => Value::Bool(sender.downcast_ref::<NSSwitch>()?.state() == 1),
        Widget::Stepper { min, max, .. } => {
            model::number_value(&e.default, sender.doubleValue().clamp(min, max))
        }
        Widget::Slider { .. } => model::number_value(&e.default, sender.doubleValue()),
        Widget::Popup(items) => {
            let i = usize::try_from(sender.downcast_ref::<NSPopUpButton>()?.indexOfSelectedItem()).ok()?;
            // The extra "Other" item (an unlisted value) writes nothing.
            Value::from(choices(e.key, items).get(i)?.0.clone())
        }
        Widget::Text => Value::from(sender.stringValue().to_string()),
        Widget::Custom if e.default.is_string() => Value::from(sender.stringValue().to_string()),
        Widget::Json if e.key == "tabs.sleep.max_awake" => {
            let s = sender.stringValue().to_string();
            match s.trim().parse::<f64>() {
                Ok(x) if x >= 1.0 => Value::from(x.round() as u64),
                _ => Value::Null,
            }
        }
        Widget::Custom | Widget::Json => {
            serde_json::from_str(&sender.stringValue().to_string()).ok()?
        }
        Widget::List => model::list_value(&sender.stringValue().to_string()),
        // The Choose button sets the key itself (`choose_folder`).
        Widget::Folder => return None,
    })
}

/// Shows `v` in a number's field and stepper (after either one changed it, or a clamp).
fn sync_number(ui: &Ui, key: &str, v: &Value) {
    if let Some((f, s)) = ui.numbers.borrow().get(key) {
        match v.as_f64() {
            Some(x) => {
                f.setStringValue(&NSString::from_str(&present::fmt_number(x)));
                s.setDoubleValue(x);
            }
            None => f.setStringValue(&NSString::from_str("")),
        }
    }
}

fn control_changed(key: &str, sender: &NSControl) {
    let Some(cx) = context() else { return };
    let Some(e) = cx.settings.borrow().entries().into_iter().find(|e| e.key == key) else {
        return;
    };
    let value = read(&e, sender);
    if let Some(Err(msg)) = value.as_ref().map(|v| model::validate(key, v)) {
        let a = objc2_app_kit::NSAlert::new(cx.mtm);
        a.setMessageText(&NSString::from_str(msg));
        a.runModal();
        if let Some(ui) = ui() {
            show_tab(ui.tab.get(), None);
        }
        return;
    }
    let ok = value.is_some_and(|v| {
        let ok = model::apply_change(&mut cx.settings.borrow_mut(), key, v.clone()).is_ok();
        if ok && let Some(ui) = ui() {
            sync_number(&ui, key, &v);
            if let Some(l) = ui.values.borrow().get(key) {
                l.setStringValue(&NSString::from_str(&value_text(&e, &v)));
            }
        }
        ok
    });
    if !ok {
        // Refused: the old value stays and the row shows it again.
        objc2_app_kit::NSBeep();
        if let Some(ui) = ui() {
            show_tab(ui.tab.get(), None);
        }
        return;
    }
    changed(&cx, key);
    // The Reset button and the custom sleep rules depend on values: redraw once the action ends.
    let rebuild = key == "tabs.sleep.mode" || !e.modified;
    if rebuild {
        DispatchQueue::main().exec_async(|| {
            if let Some(ui) = ui() {
                show_tab(ui.tab.get(), None);
            }
        });
    }
}

fn reset(key: &str) {
    let Some(cx) = context() else { return };
    cx.settings.borrow_mut().reset(key);
    changed(&cx, key);
    if let Some(ui) = ui() {
        show_tab(ui.tab.get(), None);
    }
}

/// After the window wrote `key`: save soon, then tell every feature.
pub fn changed(cx: &AppContext, key: &str) {
    schedule_save();
    OWN_CHANGE.set(true);
    super::broadcast(cx, &format!("settings.changed:{key}"));
    OWN_CHANGE.set(false);
}

/// Saves the settings file half a second after the first of a burst of changes.
pub fn schedule_save() {
    if !SAVE.with(|s| s.borrow_mut().mark()) {
        return;
    }
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_millis(500)).expect("a short delay"),
        || {
            if SAVE.with(|s| s.borrow_mut().take()) {
                save_now();
            }
        },
    );
}

pub fn save_now() {
    let Some(cx) = context() else { return };
    let path = onyx_store::settings_file(&cx.data_dir);
    let saved = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let json = model::merged_for_save(saved, &cx.settings.borrow());
    let bytes = serde_json::to_vec_pretty(&json).unwrap_or_default();
    if let Err(e) = onyx_store::atomic::write(&path, &bytes) {
        eprintln!("onyx: couldn't save settings: {e}");
    }
}

/// Search results replace the page; an empty query brings the tab back.
fn show_search(q: &str) {
    let (Some(ui), Some(cx)) = (ui(), context()) else {
        return;
    };
    if q.trim().is_empty() {
        return show_tab(ui.tab.get(), None);
    }
    let mtm = cx.mtm;
    clear(&ui);
    let hits = model::search(&cx.settings.borrow(), q);
    let title = heading(mtm, "Search results");
    ui.page.addArrangedSubview(&title);
    space_after(&ui, &title, 14.0);
    if hits.is_empty() {
        ui.page.addArrangedSubview(&secondary(mtm, "No settings match.", LABEL));
        return;
    }
    let rows: Vec<Retained<NSView>> = hits
        .iter()
        .map(|h| {
            let text = NSStackView::new(mtm);
            text.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
            text.setAlignment(NSLayoutAttribute::Leading);
            text.setSpacing(2.0);
            text.addArrangedSubview(&label(mtm, present::display_label(h.label), LABEL));
            text.addArrangedSubview(&secondary(mtm, h.tab, HELP));
            // SAFETY: `Target` implements `jumpTo:` and lives as long as the window.
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str("Show"),
                    Some(&*ui.target as &AnyObject),
                    Some(sel!(jumpTo:)),
                    mtm,
                )
            };
            b.setIdentifier(Some(&NSString::from_str(h.key)));
            b.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                "Show {}, in {}",
                present::display_label(h.label),
                h.tab
            ))));
            let line = NSStackView::new(mtm);
            line.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
            line.setAlignment(NSLayoutAttribute::CenterY);
            line.setEdgeInsets(NSEdgeInsets { top: 8.0, left: PAD, bottom: 8.0, right: PAD });
            line.addArrangedSubview(&text);
            let spacer = NSView::new(mtm);
            spacer.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
            line.addArrangedSubview(&spacer);
            line.addArrangedSubview(&b);
            line.heightAnchor().constraintGreaterThanOrEqualToConstant(ROW_HEIGHT).setActive(true);
            Retained::into_super(line)
        })
        .collect();
    add_wide(&ui, &card(mtm, &rows));
}

/// Debug runner: shows tab number `arg` (opening the window first).
pub fn debug_tab(arg: &str) {
    let Some(cx) = context() else { return };
    open(&cx);
    if let Some(ui) = ui() {
        ui.search.setStringValue(&NSString::from_str(""));
    }
    let i = arg.trim().parse::<usize>().unwrap_or(0).min(Tab::ALL.len() - 1);
    show_tab(Tab::ALL[i], None);
}

/// Debug runner: resizes the window's content to "<width> <height>".
pub fn debug_size(arg: &str) {
    let mut n = arg.split_whitespace().filter_map(|s| s.parse::<f64>().ok());
    if let (Some(w), Some(h), Some(ui)) = (n.next(), n.next(), ui()) {
        ui.window.setContentSize(NSSize::new(w, h));
    }
}

/// Debug runner: types `q` into the search field.
pub fn debug_search(q: &str) {
    let Some(cx) = context() else { return };
    open(&cx);
    if let Some(ui) = ui() {
        ui.search.setStringValue(&NSString::from_str(q));
    }
    show_search(q);
}
