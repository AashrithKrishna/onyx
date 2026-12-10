//! The Settings window: a source-list sidebar (search field, one icon tile per tab) and a page
//! of rounded cards on the right. Built on first open; a page is a scrolling column of titled
//! cards of generated rows, then the tab's contributions.

use std::cell::{Cell, RefCell};
use onyx_core::fonts::{Text, Weight};
use std::collections::HashMap;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSAppearance, NSAppearanceCustomization,
    NSBackingStoreType, NSBezelStyle, NSBezierPath, NSBox, NSBoxType, NSButton, NSColor, NSControl,
    NSEvent, NSLayoutAttribute, NSLayoutConstraintOrientation, NSMenuItem, NSPopUpButton, NSScrollView,
    NSSearchField, NSSlider, NSStackView, NSStepper, NSTextAlignment, NSTextField,
    NSUserInterfaceItemIdentification, NSUserInterfaceLayoutOrientation, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSEdgeInsets, NSNotification, NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::Role;
use onyx_settings::{Entry, Tab, Widget};
use serde_json::Value;

use super::model::{self, Coalescer};
use super::present;
use super::style::{self, Toggle, TileView, glass, hex, highlight, ink};
use crate::context::{AppContext, Typography, context};

const WIDTH: f64 = 1160.0;
const HEIGHT: f64 = 720.0;
const MIN_WIDTH: f64 = 720.0;
const MIN_HEIGHT: f64 = 460.0;
const SIDEBAR: f64 = 232.0;
const PAGE_MAX: f64 = 680.0;
/// The widest the page grows, in two columns.
const PAGE_WIDE: f64 = 1040.0;
const PAGE_MARGIN: f64 = 28.0;
const GAP: f64 = 20.0;
/// Under a new name: the redesign's window is a different size from the one saved as
/// "OnyxSettings".
const AUTOSAVE: &str = "OnyxSettingsWindow.v2";
const LABEL: Text = Text::Body;
pub(crate) const HELP: Text = Text::Caption;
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

        // Only the selected row is in the Tab order, like a radio group; arrows move within it.
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.index() == ui().map(|u| u.tab_index())
        }

        #[unsafe(method(drawFocusRingMask))]
        fn draw_focus_ring_mask(&self) {
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), 7.0, 7.0).fill();
        }

        #[unsafe(method(focusRingMaskBounds))]
        fn focus_ring_mask_bounds(&self) -> NSRect {
            self.bounds()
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
            let n = ui.tabs.len() as isize;
            let i = ui.tab_index() as isize;
            let next = (i + step).clamp(0, n - 1) as usize;
            show_tab(ui.tabs[next], None);
            if let Some(row) = ui.side.get(next) {
                ui.window.makeFirstResponder(Some(&row.view));
            }
        }
    }
);

impl SidebarRow {
    fn index(&self) -> Option<usize> {
        self.identifier().and_then(|s| s.to_string().parse::<usize>().ok())
    }

    fn select(&self) {
        let Some(ui) = ui() else { return };
        let i = self.index().unwrap_or(0).min(ui.tabs.len() - 1);
        ui.search.setStringValue(&NSString::from_str(""));
        show_tab(ui.tabs[i], None);
        ui.window.makeFirstResponder(Some(&ui.side[i].view));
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

    unsafe impl NSWindowDelegate for Target {
        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _n: &NSNotification) {
            relayout_for_width();
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _n: &NSNotification) {
            became_key();
        }

        // A shortcut recorder left armed would swallow the next key typed anywhere.
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _n: &NSNotification) {
            super::shortcuts::disarm();
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _n: &NSNotification) {
            super::shortcuts::disarm();
        }
    }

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
            // Rebuilding the results on every key made typing lag: wait for a short pause.
            let q = sender.stringValue().to_string();
            let n = SEARCH_GEN.with(|g| {
                g.set(g.get() + 1);
                g.get()
            });
            crate::later(150, move || {
                if SEARCH_GEN.with(|g| g.get()) == n {
                    show_search(&q);
                }
            });
        }

        #[unsafe(method(jumpTo:))]
        fn jump_to(&self, sender: &NSButton) {
            if let Some(key) = sender.identifier() {
                let key = key.to_string();
                match key.strip_prefix("item:").and_then(|n| n.parse().ok()) {
                    Some(i) => {
                        open_item(i);
                    }
                    None => open_at(&key),
                }
            }
        }
    }
);

impl Ui {
    fn tab_index(&self) -> usize {
        self.tabs.iter().position(|t| *t == self.tab.get()).unwrap_or(0)
    }
}

type NumberPair = (Retained<NSTextField>, Retained<NSStepper>);

struct SideRow {
    view: Retained<SidebarRow>,
    bg: Retained<NSBox>,
    text: Retained<NSTextField>,
}

struct Ui {
    window: Retained<NSWindow>,
    target: Retained<Target>,
    /// The tabs that have something to show, in sidebar order.
    tabs: Vec<Tab>,
    side: Vec<SideRow>,
    search: Retained<NSSearchField>,
    page: Retained<NSStackView>,
    /// The page column's width: one column, or two on a wide window.
    page_width: Retained<objc2_app_kit::NSLayoutConstraint>,
    columns: Cell<usize>,
    /// Whether Increase Contrast was on when the page was built.
    contrast: Cell<bool>,
    /// Whether the window came back at its saved frame (else it is centred once).
    restored: bool,
    scroll: Retained<NSScrollView>,
    tab: Cell<Tab>,
    /// Each row's Reset button, by key (hidden while the value is the default).
    resets: RefCell<HashMap<String, Retained<NSButton>>>,
    /// Each row's grey note, with its normal text, by key: a bad entry shows a red message there.
    helps: RefCell<HashMap<String, (Retained<NSTextField>, String)>>,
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

/// Whether `w` is the Settings window.
pub(super) fn is_settings_window(w: &NSWindow) -> bool {
    ui().is_some_and(|ui| std::ptr::eq(&*ui.window, w))
}

pub(crate) fn label(mtm: MainThreadMarker, text: &str, size: Text) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(size, Weight::Regular)));
    l.setTextColor(Some(&ink(0.95)));
    l
}

pub(crate) fn secondary(mtm: MainThreadMarker, text: &str, size: Text) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(size, Weight::Regular)));
    l.setTextColor(Some(&ink(0.62)));
    // The column decides the width; a long note wraps instead of widening its row.
    l.setContentCompressionResistancePriority_forOrientation(250.0, NSLayoutConstraintOrientation::Horizontal);
    l.setContentHuggingPriority_forOrientation(250.0, NSLayoutConstraintOrientation::Horizontal);
    l
}

/// A row's text column: its labels at the column's full width, taking whatever width the row's
/// controls leave (so wrapping text wraps there instead of collapsing or widening the row).
fn text_column(mtm: MainThreadMarker, views: &[&NSView]) -> Retained<NSStackView> {
    let text = NSStackView::new(mtm);
    text.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    text.setAlignment(NSLayoutAttribute::Leading);
    text.setSpacing(2.0);
    for v in views {
        text.addArrangedSubview(v);
        v.widthAnchor().constraintEqualToAnchor(&text.widthAnchor()).setActive(true);
    }
    text.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    text.setContentCompressionResistancePriority_forOrientation(250.0, NSLayoutConstraintOrientation::Horizontal);
    text
}

/// A row laid out with constraints, not a stack: `leading` views, then `text` taking all the
/// width the `trailing` views (right-aligned, each at its own size) leave, centred vertically.
/// A long note wraps in that width; the row grows with it and is never under ROW_HEIGHT.
/// `reset`, when given, sits just left of the trailing views in space always kept free for it
/// (it is hidden until the value differs from the default).
fn row_container(
    mtm: MainThreadMarker,
    leading: &[&NSView],
    text: &NSView,
    trailing: &[&NSView],
    reset: Option<&NSView>,
    pad: f64,
) -> Retained<NSView> {
    let row = NSView::new(mtm);
    let mut cs: Vec<Retained<objc2_app_kit::NSLayoutConstraint>> = Vec::new();
    // Trailing views, chained from the right edge.
    let mut right = row.trailingAnchor();
    let mut right_gap = -pad;
    let mut first: Option<&NSView> = None;
    for c in trailing.iter().rev() {
        row.addSubview(c);
        c.setTranslatesAutoresizingMaskIntoConstraints(false);
        c.setContentHuggingPriority_forOrientation(750.0, NSLayoutConstraintOrientation::Horizontal);
        c.setContentCompressionResistancePriority_forOrientation(900.0, NSLayoutConstraintOrientation::Horizontal);
        cs.push(c.trailingAnchor().constraintEqualToAnchor_constant(&right, right_gap));
        cs.push(c.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()));
        right = c.leadingAnchor();
        right_gap = -12.0;
        first = Some(c);
    }
    let mut gap = 12.0;
    if let Some(r) = reset {
        row.addSubview(r);
        r.setTranslatesAutoresizingMaskIntoConstraints(false);
        cs.push(r.trailingAnchor().constraintEqualToAnchor_constant(&right, -8.0));
        cs.push(r.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()));
        // The button's width plus its gaps stay free for it.
        gap = 12.0 + 8.0 + 18.0;
    }
    let mut prev: Option<&NSView> = None;
    for l in leading {
        row.addSubview(l);
        l.setTranslatesAutoresizingMaskIntoConstraints(false);
        let x = match prev {
            Some(p) => l.leadingAnchor().constraintEqualToAnchor_constant(&p.trailingAnchor(), 10.0),
            None => l.leadingAnchor().constraintEqualToAnchor_constant(&row.leadingAnchor(), pad),
        };
        cs.push(x);
        cs.push(l.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()));
        prev = Some(l);
    }
    row.addSubview(text);
    text.setTranslatesAutoresizingMaskIntoConstraints(false);
    cs.push(match prev {
        Some(p) => text.leadingAnchor().constraintEqualToAnchor_constant(&p.trailingAnchor(), 10.0),
        None => text.leadingAnchor().constraintEqualToAnchor_constant(&row.leadingAnchor(), pad),
    });
    cs.push(match first {
        Some(f) => text.trailingAnchor().constraintLessThanOrEqualToAnchor_constant(&f.leadingAnchor(), -gap),
        None => text.trailingAnchor().constraintLessThanOrEqualToAnchor_constant(&row.trailingAnchor(), -pad),
    });
    // The text takes all the width left, so a wrapping note is as wide as it may be.
    let fill = match first {
        Some(f) => text.trailingAnchor().constraintEqualToAnchor_constant(&f.leadingAnchor(), -gap),
        None => text.trailingAnchor().constraintEqualToAnchor_constant(&row.trailingAnchor(), -pad),
    };
    fill.setPriority(700.0);
    cs.push(fill);
    cs.push(row.heightAnchor().constraintGreaterThanOrEqualToConstant(ROW_HEIGHT));
    // Centred in the row; the row is at least as tall as the text plus its margins.
    cs.push(text.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()));
    cs.push(text.topAnchor().constraintGreaterThanOrEqualToAnchor_constant(&row.topAnchor(), 8.0));
    cs.push(text.bottomAnchor().constraintLessThanOrEqualToAnchor_constant(&row.bottomAnchor(), -8.0));
    activate(&cs);
    row
}

/// A row's title: wraps rather than truncating when the column is narrow.
pub(crate) fn title_label(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(LABEL, Weight::Regular)));
    l.setTextColor(Some(&ink(0.95)));
    l.setContentCompressionResistancePriority_forOrientation(250.0, NSLayoutConstraintOrientation::Horizontal);
    l.setContentHuggingPriority_forOrientation(250.0, NSLayoutConstraintOrientation::Horizontal);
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

fn symbol(name: &str) -> Option<Retained<objc2_app_kit::NSImage>> {
    objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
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
    let at = Tab::ALL.iter().position(|t| *t == tab).unwrap_or(0);
    line.addArrangedSubview(&TileView::new(mtm, at, 22.0));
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
    crate::features::window::skip_snapshot(&window);
    window.setTitle(&NSString::from_str("Settings"));
    window.setTitlebarAppearsTransparent(true);
    window.setBackgroundColor(Some(&hex(present::GRADIENT[0], 1.0)));
    // The teal backdrop is dark, so controls draw in their dark style whatever the system is.
    window.setAppearance(NSAppearance::appearanceNamed(&NSString::from_str("NSAppearanceNameDarkAqua")).as_deref());
    window.setMinSize(NSSize::new(MIN_WIDTH, MIN_HEIGHT));
    // The saved frame comes back when there is one; else the window is centred on first open.
    // A headless debug run never saves: its windows sit offscreen.
    // `setFrameAutosaveName:` answers YES for any name not in use, saved frame or not, so ask
    // for the saved frame first: `setFrameUsingName:` says whether there was one.
    let restored = !crate::features::options::headless() && {
        let name = NSString::from_str(AUTOSAVE);
        let found = window.setFrameUsingName(&name);
        window.setFrameAutosaveName(&name);
        found
    };
    let tabs = visible_tabs(cx);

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
    let side: Vec<SideRow> = tabs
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
    for (i, t) in tabs.iter().enumerate().skip(1) {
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
    search.setTranslatesAutoresizingMaskIntoConstraints(false);
    // The list scrolls, so every tab stays reachable in a short window.
    let list_doc: Retained<Flipped> =
        // SAFETY: NSView's `init`.
        unsafe { msg_send![Flipped::alloc(mtm), init] };
    list_doc.addSubview(&list);
    list.setTranslatesAutoresizingMaskIntoConstraints(false);
    let list_scroll = NSScrollView::new(mtm);
    list_scroll.setHasVerticalScroller(true);
    list_scroll.setAutohidesScrollers(true);
    list_scroll.setDrawsBackground(false);
    list_scroll.setDocumentView(Some(&list_doc));
    list_scroll.setTranslatesAutoresizingMaskIntoConstraints(false);
    list_doc.setTranslatesAutoresizingMaskIntoConstraints(false);
    side_content.addSubview(&list_scroll);
    let list_clip = list_scroll.contentView();
    activate(&[
        list_doc.leadingAnchor().constraintEqualToAnchor(&list_clip.leadingAnchor()),
        list_doc.trailingAnchor().constraintEqualToAnchor(&list_clip.trailingAnchor()),
        list_doc.topAnchor().constraintEqualToAnchor(&list_clip.topAnchor()),
        list.leadingAnchor().constraintEqualToAnchor_constant(&list_doc.leadingAnchor(), 10.0),
        list.trailingAnchor().constraintEqualToAnchor_constant(&list_doc.trailingAnchor(), -10.0),
        list.topAnchor().constraintEqualToAnchor_constant(&list_doc.topAnchor(), 4.0),
        list.bottomAnchor().constraintEqualToAnchor_constant(&list_doc.bottomAnchor(), -12.0),
        search.leadingAnchor().constraintEqualToAnchor_constant(&side_content.leadingAnchor(), 12.0),
        search.trailingAnchor().constraintEqualToAnchor_constant(&side_content.trailingAnchor(), -12.0),
        search.topAnchor().constraintEqualToAnchor_constant(&side_content.topAnchor(), 14.0),
        list_scroll.leadingAnchor().constraintEqualToAnchor(&side_content.leadingAnchor()),
        list_scroll.trailingAnchor().constraintEqualToAnchor(&side_content.trailingAnchor()),
        list_scroll.topAnchor().constraintEqualToAnchor_constant(&search.bottomAnchor(), 8.0),
        list_scroll.bottomAnchor().constraintEqualToAnchor(&side_content.bottomAnchor()),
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
        width.clone(),
        page.centerXAnchor().constraintEqualToAnchor(&doc.centerXAnchor()),
        page.leadingAnchor().constraintGreaterThanOrEqualToAnchor_constant(&doc.leadingAnchor(), PAGE_MARGIN),
        page.trailingAnchor().constraintLessThanOrEqualToAnchor_constant(&doc.trailingAnchor(), -PAGE_MARGIN),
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
    // The window's size is its frame (saved or the default); these are only the minimums.
    root.setTranslatesAutoresizingMaskIntoConstraints(false);
    activate(&[
        root.widthAnchor().constraintGreaterThanOrEqualToConstant(MIN_WIDTH),
        root.heightAnchor().constraintGreaterThanOrEqualToConstant(MIN_HEIGHT),
    ]);
    window.setContentView(Some(&root));
    window.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*target)));

    window.setInitialFirstResponder(Some(&search));
    std::rc::Rc::new(Ui {
        window,
        target,
        tab: Cell::new(tabs[0]),
        tabs,
        side,
        search,
        page,
        page_width: width,
        columns: Cell::new(1),
        contrast: Cell::new(style::high_contrast()),
        restored,
        scroll,
        resets: RefCell::new(HashMap::new()),
        helps: RefCell::new(HashMap::new()),
        rows: RefCell::new(HashMap::new()),
        values: RefCell::new(HashMap::new()),
        numbers: RefCell::new(HashMap::new()),
    })
}

/// The origin that centres a window of `size` in `area`, never past the area's lower-left.
fn centered_origin(area: NSRect, size: NSSize) -> NSPoint {
    NSPoint::new(
        area.origin.x + ((area.size.width - size.width) / 2.0).max(0.0),
        area.origin.y + ((area.size.height - size.height) / 2.0).max(0.0),
    )
}

/// Centres `w` on the screen the browser window is on (the menu-bar screen when none shows).
fn center_over_main(w: &NSWindow) {
    let screen = crate::features::window::normal().and_then(|b| b.window.screen());
    match screen {
        Some(s) => w.setFrameOrigin(centered_origin(s.visibleFrame(), w.frame().size)),
        None => w.center(),
    }
}

/// Opens the window (building it the first time) on its current tab.
pub fn open(cx: &AppContext) {
    let ui = match ui() {
        Some(u) => {
            // A change made while the window was closed was not drawn (`refresh` skips a
            // hidden window), so redraw before showing it.
            if !u.window.isVisible() {
                let q = u.search.stringValue().to_string();
                if q.trim().is_empty() {
                    show_tab(u.tab.get(), None);
                } else {
                    show_search(&q);
                }
            }
            u
        }
        None => {
            let u = build(cx);
            UI.with(|s| *s.borrow_mut() = Some(u.clone()));
            show_tab(u.tabs[0], None);
            if !u.restored {
                center_over_main(&u.window);
            }
            u
        }
    };
    ui.window.makeKeyAndOrderFront(None);
}

/// Opens the window on `tab` (the self-test reaches the pages that have no row to link to).
pub fn open_on(tab: Tab) {
    let Some(cx) = context() else { return };
    open(&cx);
    show_tab(tab, None);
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
    // Every page change (tab, search, rebuild) drops the recorder with its button.
    super::shortcuts::disarm();
    for v in ui.page.arrangedSubviews().iter() {
        ui.page.removeArrangedSubview(&v);
        v.removeFromSuperview();
    }
    ui.rows.borrow_mut().clear();
    ui.values.borrow_mut().clear();
    ui.numbers.borrow_mut().clear();
    ui.resets.borrow_mut().clear();
    ui.helps.borrow_mut().clear();
}

/// Scrolls the page to `y` (a flipped document: 0 is the top) and tells the scroller.
fn scroll_to(ui: &Ui, y: f64) {
    let clip = ui.scroll.contentView();
    clip.scrollToPoint(NSPoint::new(0.0, y.max(0.0)));
    ui.scroll.reflectScrolledClipView(&clip);
}

fn scroll_y(ui: &Ui) -> f64 {
    ui.scroll.contentView().bounds().origin.y
}

/// The width the page area has: the window less the sidebar and its divider.
fn page_area_width(ui: &Ui) -> f64 {
    ui.window.contentLayoutRect().size.width - SIDEBAR - 1.0
}

/// Sets one or two columns for the current window width; true when that changed.
fn set_columns(ui: &Ui) -> bool {
    let w = page_area_width(ui);
    let cols = present::columns_for(w);
    ui.page_width.setConstant(if cols == 2 { PAGE_WIDE.min(w - 2.0 * PAGE_MARGIN) } else { PAGE_MAX });
    ui.columns.replace(cols) != cols
}

fn heading(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let h = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    Typography.set_role_font(&h, Role::Heading, Text::Display, Weight::Bold);
    h.setAccessibilityRoleDescription(Some(&NSString::from_str("heading")));
    h
}

pub(crate) fn section_header(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let h = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    h.setFont(Some(&Typography.font(Text::Label, Weight::Bold)));
    h.setTextColor(Some(&highlight()));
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
pub(crate) fn card(mtm: MainThreadMarker, rows: &[Retained<NSView>]) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setCornerRadius(10.0);
    b.setBorderWidth(if style::high_contrast() { 1.0 } else { 0.5 });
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
pub(crate) fn simple_row(
    mtm: MainThreadMarker,
    title: &str,
    note: &str,
    controls: &[&NSView],
) -> Retained<NSView> {
    row_with(mtm, &[], title, note, controls)
}

/// `simple_row` with views (a colour swatch) before the title.
pub(crate) fn row_with(
    mtm: MainThreadMarker,
    leading: &[&NSView],
    title: &str,
    note: &str,
    controls: &[&NSView],
) -> Retained<NSView> {
    let title = title_label(mtm, title);
    let note = (!note.is_empty()).then(|| secondary(mtm, note, HELP));
    let mut views: Vec<&NSView> = vec![&title];
    if let Some(n) = &note {
        views.push(n);
    }
    let text = text_column(mtm, &views);
    for c in controls {
        c.setContentHuggingPriority_forOrientation(750.0, NSLayoutConstraintOrientation::Horizontal);
    }
    row_container(mtm, leading, &text, controls, None, PAD)
}

/// A row holding one full-width view (a table, a grid of choices) inside a card, inset like
/// the other rows.
pub(crate) fn wide_row(mtm: MainThreadMarker, content: &NSView, top: f64, bottom: f64) -> Retained<NSView> {
    let wrap = NSView::new(mtm);
    wrap.addSubview(content);
    pin(content, &wrap, top, PAD, bottom);
    wrap
}

/// A section header over a card of `rows`, for a page body.
pub(crate) fn titled_card(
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

/// Two group views side by side, equal width, tops aligned.
pub(crate) fn pair_view(mtm: MainThreadMarker, a: &NSView, b: &NSView) -> Retained<NSView> {
    let row = NSStackView::new(mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setAlignment(NSLayoutAttribute::Top);
    row.setDistribution(objc2_app_kit::NSStackViewDistribution::FillEqually);
    row.setSpacing(GAP);
    row.addArrangedSubview(a);
    row.addArrangedSubview(b);
    Retained::into_super(row)
}

/// `a` and `b` side by side on a wide window, else one above the other.
pub(crate) fn side_by_side(mtm: MainThreadMarker, a: &NSView, b: &NSView) -> Retained<NSView> {
    if columns() == 2 {
        return pair_view(mtm, a, b);
    }
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(GAP);
    for v in [a, b] {
        stack.addArrangedSubview(v);
        v.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    }
    Retained::into_super(stack)
}

/// 1, or 2 on a window wide enough for two columns: contributed pages may split their cards.
pub(crate) fn columns() -> usize {
    ui().map_or(1, |u| u.columns.get())
}

/// The tabs that have something to show: a tab with neither rows nor a contributed page is not
/// listed.
fn visible_tabs(cx: &AppContext) -> Vec<Tab> {
    let reg = cx.settings.borrow();
    let tabs: Vec<Tab> = Tab::ALL
        .into_iter()
        .filter(|t| !model::visible_entries(&reg, *t).is_empty() || !model::contributions(*t).is_empty())
        .collect();
    if tabs.is_empty() { vec![Tab::General] } else { tabs }
}

/// Shows `tab`. A new tab starts at the top; the same tab rebuilt keeps its scroll position.
fn show_tab(tab: Tab, focus: Option<&str>) {
    let Some(ui) = ui() else { return };
    let keep = ui.tab.get() == tab && focus.is_none() && ui.search.stringValue().is_empty();
    let y = scroll_y(&ui);
    build_tab(&ui, tab, focus);
    crate::features::fonts::restyle::adopt_window(objc2::MainThreadMarker::new().expect("main thread"), &ui.window);
    ui.window.layoutIfNeeded();
    scroll_to(&ui, if keep { y } else { 0.0 });
    if let Some(key) = focus {
        point_at(&ui, key);
    }
    ui.window.recalculateKeyViewLoop();
}

fn build_tab(ui: &Ui, tab: Tab, _focus: Option<&str>) {
    let Some(cx) = context() else { return };
    let mtm = cx.mtm;
    ui.tab.set(tab);
    ui.contrast.set(style::high_contrast());
    set_columns(ui);
    for (r, t) in ui.side.iter().zip(&ui.tabs) {
        let on = *t == tab;
        let fill = if on { glass(0.14) } else { NSColor::clearColor() };
        r.bg.setFillColor(&fill);
        let text = if on { ink(1.0) } else { ink(0.8) };
        r.text.setTextColor(Some(&text));
        r.view.setAccessibilitySelected(on);
        if on {
            r.view.scrollRectToVisible(r.view.bounds());
        }
    }
    clear(ui);
    let title = heading(mtm, tab.title());
    ui.page.addArrangedSubview(&title);
    space_after(ui, &title, 14.0);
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
        space_after(ui, &count, 10.0);
    }
    let two = ui.columns.get() == 2;
    let groups = present::groups(tab, entries);
    // (view, may sit beside another) for each card, in order.
    let views: Vec<(Retained<NSView>, bool, bool)> = groups
        .iter()
        .map(|g| {
            let rows: Vec<Retained<NSView>> = g
                .entries
                .iter()
                .map(|e| {
                    let r = row(mtm, ui, e, tab == Tab::Advanced);
                    ui.rows.borrow_mut().insert(e.key.to_string(), r.clone());
                    Retained::into_super(r)
                })
                .collect();
            let v = titled_card(mtm, g.title, &rows);
            let engines = tab == Tab::General && g.title == "Search";
            (v, two && !engines && present::is_compact(&g.entries), engines)
        })
        .collect();
    let mut i = 0;
    while i < views.len() {
        let (v, compact, engines) = &views[i];
        if *compact && let Some((w, true, _)) = views.get(i + 1) {
            let p = pair_view(mtm, v, w);
            add_wide(ui, &p);
            space_after(ui, &p, GAP);
            i += 2;
            continue;
        }
        add_wide(ui, v);
        space_after(ui, v, GAP);
        // The custom engines editor sits right under the Search card.
        if *engines {
            let e = super::engines::card(&cx);
            add_wide(ui, &e);
            space_after(ui, &e, GAP);
        }
        i += 1;
    }
    for make in model::contributions(tab) {
        let v = make(&cx);
        add_wide(ui, &v);
        space_after(ui, &v, GAP);
    }
}

/// The window got a new width: switch between one and two columns when it crosses the line.
fn relayout_for_width() {
    let Some(ui) = ui() else { return };
    let before = ui.columns.get();
    let w = page_area_width(&ui);
    if present::columns_for(w) != before {
        rebuild(&ui);
    } else {
        ui.page_width.setConstant(if before == 2 { PAGE_WIDE.min(w - 2.0 * PAGE_MARGIN) } else { PAGE_MAX });
    }
}

/// Builds the current page or search again in place, keeping the scroll position.
fn rebuild(ui: &Ui) {
    let y = scroll_y(ui);
    let q = ui.search.stringValue().to_string();
    if q.trim().is_empty() {
        build_tab(ui, ui.tab.get(), None);
    } else {
        build_search(ui, &q);
    }
    ui.window.layoutIfNeeded();
    scroll_to(ui, y);
    ui.window.recalculateKeyViewLoop();
}

/// The window became key: Increase Contrast may have changed, and the default browser may
/// have been changed in macOS's own dialog.
fn became_key() {
    let Some(ui) = ui() else { return };
    if ui.contrast.get() != style::high_contrast() {
        rebuild(&ui);
    }
    super::pages::refresh_default_browser();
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
    fill_popup(cx.mtm, &p, &choices("bar.search_engine", present::SEARCH_ENGINES), &current);
}

/// Fills `p` with `choices` and selects `current` (an unlisted value gets an extra "Other"
/// item). Each item carries its value as its represented object and is added as an item of its
/// own, so two choices with one title stay two items (`addItemWithTitle:` would merge them) and
/// reading the popup never goes by title or position.
fn fill_popup(mtm: MainThreadMarker, p: &NSPopUpButton, choices: &present::Choices, current: &str) {
    p.removeAllItems();
    let (titles, i) = present::choice_items(choices, current);
    let menu = p.menu();
    for (n, t) in titles.iter().enumerate() {
        // SAFETY: public API on the main thread; a nil action is allowed, the title is a string.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(t),
                None,
                &NSString::new(),
            )
        };
        if let Some((value, _)) = choices.get(n) {
            // SAFETY: the item retains the NSString it is given.
            unsafe { item.setRepresentedObject(Some(&NSString::from_str(value))) };
        }
        if let Some(menu) = &menu {
            menu.addItem(&item);
        }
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

/// Keeps a composite control (a stack of field, stepper and unit) at the width of its contents
/// instead of stretching along a wide row.
fn rigid(v: Retained<NSStackView>) -> Retained<NSView> {
    let c = v.widthAnchor().constraintEqualToConstant(v.fittingSize().width);
    c.setPriority(800.0);
    c.setActive(true);
    Retained::into_super(v)
}

fn field_view(f: Retained<NSTextField>) -> Retained<NSView> {
    style::well(f.mtm(), &f)
}

fn text_field(mtm: MainThreadMarker, ui: &Ui, e: &Entry, text: &str, mono: bool, width: Option<f64>) -> Retained<NSTextField> {
    let f = NSTextField::textFieldWithString(&NSString::from_str(text), mtm);
    if mono {
        f.setFont(Some(&Typography.code(Text::Label)));
    } else {
        f.setFont(Some(&Typography.font(LABEL, Weight::Regular)));
    }
    if let Some(w) = width {
        f.widthAnchor().constraintEqualToConstant(w).setActive(true);
    }
    set_target(&f, &ui.target, e.key);
    f.setAccessibilityLabel(Some(&NSString::from_str(present::display_label(e.label))));
    style::style_field(&f);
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
    stack.addArrangedSubview(&style::well(mtm, &field));
    stack.addArrangedSubview(&s);
    let unit = present::unit(e.key);
    if !unit.is_empty() {
        let u = label(mtm, unit, LABEL);
        u.setTextColor(Some(&ink(0.6)));
        u.setAccessibilityElement(false);
        u.widthAnchor().constraintGreaterThanOrEqualToConstant(28.0).setActive(true);
        stack.addArrangedSubview(&u);
    }
    rigid(stack)
}

/// The control for `e`'s widget.
fn control(mtm: MainThreadMarker, ui: &Ui, e: &Entry) -> Retained<NSView> {
    let key = e.key;
    let ax = NSString::from_str(present::display_label(e.label));
    let v = &e.value;
    match present::widget_for(e) {
        Widget::Switch => {
            let s = Toggle::new(mtm, v.as_bool() == Some(true));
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
            s.setTrackFillColor(Some(&highlight()));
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
            rigid(stack)
        }
        Widget::Popup(items) => {
            let p = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                NSRect::ZERO,
                false,
            );
            fill_popup(mtm, &p, &choices(key, items), v.as_str().unwrap_or(""));
            p.setFont(Some(&Typography.font(LABEL, Weight::Regular)));
            set_target(&p, &ui.target, key);
            p.setAccessibilityLabel(Some(&ax));
            Retained::into_super(Retained::into_super(Retained::into_super(p)))
        }
        // A custom string sits under its label, the row's width (see `present::stacked`).
        Widget::Custom if v.is_string() => {
            field_view(text_field(mtm, ui, e, v.as_str().unwrap_or(""), false, None))
        }
        Widget::Text if v.is_string() => {
            field_view(text_field(mtm, ui, e, v.as_str().unwrap_or(""), false, Some(220.0)))
        }
        Widget::Text => field_view(text_field(mtm, ui, e, "", false, Some(220.0))),
        Widget::List => {
            let f = text_field(mtm, ui, e, &model::list_text(v), false, None);
            // An empty list should still say what goes in it.
            f.setPlaceholderString(Some(&NSString::from_str("example.com, news.example.org")));
            field_view(f)
        }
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
            rigid(stack)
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
    let (shown, key) = (panel.clone(), key.to_owned());
    crate::features::window::sheet::panel(&panel, cx.mtm, move |chosen| {
        let Some(cx) = context() else { return };
        let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() else { return };
        if super::set(&cx, &key, Value::from(path.to_string()))
            && let Some(ui) = ui()
        {
            show_tab(ui.tab.get(), None);
        }
    });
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
    let title = title_label(mtm, present::display_label(e.label));
    let help = if show_key { e.key } else { present::help_for(e.key, e.info.help) };
    // Always present: a bad entry puts its message here. Empty means hidden.
    let note = secondary(mtm, help, HELP);
    note.setHidden(help.is_empty());
    let text = text_column(mtm, &[&title, &note]);
    ui.helps.borrow_mut().insert(e.key.to_string(), (note, help.to_string()));

    // Always present too, shown only while the value differs from the default.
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
    r.setContentTintColor(Some(&ink(0.8)));
    r.setToolTip(Some(&NSString::from_str("Reset to default")));
    r.setIdentifier(Some(&NSString::from_str(&format!("reset:{}", e.key))));
    r.setAccessibilityLabel(Some(&NSString::from_str(&format!(
        "Reset {}",
        present::display_label(e.label)
    ))));
    r.setHidden(!e.modified);
    ui.resets.borrow_mut().insert(e.key.to_string(), r.clone());
    let reset = r;

    // The optional number is JSON to the registry but sits beside its label like the others.
    let line: Retained<NSView> = if present::stacked(&widget) && e.key != "tabs.sleep.max_awake" {
        // The field goes under the title, the width of the row.
        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(NSLayoutAttribute::Leading);
        stack.setSpacing(8.0);
        stack.setEdgeInsets(NSEdgeInsets { top: 8.0, left: PAD, bottom: 10.0, right: PAD });
        let head = row_container(mtm, &[], &text, &[&reset], None, 0.0);
        stack.addArrangedSubview(&head);
        let c = control(mtm, ui, e);
        stack.addArrangedSubview(&c);
        for v in [&*head, &*c] {
            v.widthAnchor().constraintEqualToAnchor_constant(&stack.widthAnchor(), -2.0 * PAD).setActive(true);
        }
        Retained::into_super(stack)
    } else {
        let c = control(mtm, ui, e);
        c.setContentHuggingPriority_forOrientation(750.0, NSLayoutConstraintOrientation::Horizontal);
        row_container(mtm, &[], &text, &[&c], Some(&reset), PAD)
    };
    line.heightAnchor().constraintGreaterThanOrEqualToConstant(ROW_HEIGHT).setActive(true);
    b.setContentView(Some(&line));
    b
}

/// What a control holds: a value to store, text saying why its entry is refused, or nothing
/// (the control writes the key itself).
enum Read {
    Value(Value),
    Bad(String),
    Nothing,
}

/// The value a control shows, shaped like `e`'s default.
fn read(e: &Entry, sender: &NSControl) -> Read {
    let number = |min: f64, max: f64, optional: bool| {
        // A typed entry is parsed strictly; the stepper's own value is always a number.
        let text = if sender.downcast_ref::<NSTextField>().is_some() {
            sender.stringValue().to_string()
        } else {
            present::fmt_number(sender.doubleValue())
        };
        present::parse_number(&text, min, max, optional)
    };
    match present::widget_for(e) {
        Widget::Switch => match sender.downcast_ref::<Toggle>() {
            Some(t) => Read::Value(Value::Bool(t.is_on())),
            None => Read::Nothing,
        },
        Widget::Stepper { min, max, .. } => match number(min, max, false) {
            Ok(Some(x)) => Read::Value(model::number_value(&e.default, x)),
            Ok(None) => Read::Nothing,
            Err(m) => Read::Bad(m),
        },
        Widget::Slider { .. } => Read::Value(model::number_value(&e.default, sender.doubleValue())),
        Widget::Popup(_) => {
            // The extra "Other" item (an unlisted value) has no represented object: it writes
            // nothing.
            let v = sender
                .downcast_ref::<NSPopUpButton>()
                .and_then(|p| p.selectedItem())
                .and_then(|i| i.representedObject())
                .and_then(|o| o.downcast::<NSString>().ok());
            match v {
                Some(v) => Read::Value(Value::from(v.to_string())),
                None => Read::Nothing,
            }
        }
        Widget::Text => Read::Value(Value::from(sender.stringValue().to_string())),
        Widget::Custom if e.default.is_string() => Read::Value(Value::from(sender.stringValue().to_string())),
        // The one optional number: blank means no limit.
        Widget::Json if e.key == "tabs.sleep.max_awake" => {
            let (min, max, _) = present::range_for(e.key, false);
            match number(min, max, true) {
                Ok(Some(x)) => Read::Value(Value::from(x.round() as u64)),
                Ok(None) => Read::Value(Value::Null),
                Err(m) => Read::Bad(m),
            }
        }
        Widget::Custom | Widget::Json => match serde_json::from_str(&sender.stringValue().to_string()) {
            Ok(v) => Read::Value(v),
            Err(_) => Read::Bad("That isn't valid JSON.".to_string()),
        },
        Widget::List => Read::Value(model::list_value(&sender.stringValue().to_string())),
        // The Choose button sets the key itself (`choose_folder`).
        Widget::Folder => Read::Nothing,
    }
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

/// Puts `message` in red on `key`'s row (an entry that was refused), or with `None` puts the
/// row's normal note back. No sound: the message and the stored value shown again say it.
fn show_note(ui: &Ui, key: &str, message: Option<&str>) {
    let helps = ui.helps.borrow();
    let Some((label, normal)) = helps.get(key) else { return };
    match message {
        Some(m) => {
            label.setStringValue(&NSString::from_str(m));
            label.setTextColor(Some(&hex(0xff8f70, 1.0)));
            label.setHidden(false);
        }
        None => {
            label.setStringValue(&NSString::from_str(normal));
            label.setTextColor(Some(&ink(0.62)));
            label.setHidden(normal.is_empty());
        }
    }
}

/// After a refused entry: the control shows what is stored again.
fn redisplay(ui: &Ui, e: &Entry) {
    let stored = context().and_then(|cx| cx.settings.borrow().value_json(e.key)).unwrap_or(Value::Null);
    if ui.numbers.borrow().contains_key(e.key) {
        sync_number(ui, e.key, &stored);
    } else {
        refresh_now();
    }
}

fn control_changed(key: &str, sender: &NSControl) {
    let (Some(cx), Some(ui)) = (context(), ui()) else { return };
    let Some(e) = cx.settings.borrow().entries().into_iter().find(|e| e.key == key) else {
        return;
    };
    let value = match read(&e, sender) {
        Read::Value(v) => v,
        Read::Nothing => return,
        Read::Bad(msg) => {
            show_note(&ui, key, Some(&msg));
            redisplay(&ui, &e);
            return;
        }
    };
    if let Err(msg) = model::validate(key, &value) {
        crate::features::window::sheet::notice(cx.mtm, msg, None);
        refresh_now();
        return;
    }
    let ok = model::apply_change(&mut cx.settings.borrow_mut(), key, value.clone()).is_ok();
    if !ok {
        // Refused: the old value stays, shown again with a note.
        show_note(&ui, key, Some("That value isn't allowed."));
        redisplay(&ui, &e);
        return;
    }
    show_note(&ui, key, None);
    sync_number(&ui, key, &value);
    if let Some(l) = ui.values.borrow().get(key) {
        l.setStringValue(&NSString::from_str(&value_text(&e, &value)));
    }
    // The Reset button follows the value, in place.
    let modified = cx.settings.borrow().entries().into_iter().find(|x| x.key == key).is_some_and(|x| x.modified);
    if let Some(r) = ui.resets.borrow().get(key) {
        r.setHidden(!modified);
    }
    changed(&cx, key);
    // Only rows that depend on this value are rebuilt, once the action has ended.
    if present::needs_rebuild(key) {
        refresh_now();
    }
}

fn reset(key: &str) {
    let Some(cx) = context() else { return };
    cx.settings.borrow_mut().reset(key);
    changed(&cx, key);
    if let Some(ui) = ui() {
        rebuild(&ui);
    }
}

/// After the window wrote `key`: save soon, then tell every feature.
pub fn changed(cx: &AppContext, key: &str) {
    schedule_save();
    // The window's own control already shows the value, so it is not rebuilt.
    OWN_CHANGE.set(true);
    announce(cx, key);
    OWN_CHANGE.set(false);
}

/// Tells every feature `key` changed (the file is saved by the caller); an open Settings
/// window shows the new value.
pub(super) fn announce(cx: &AppContext, key: &str) {
    super::broadcast(cx, &format!("settings.changed:{key}"));
    // The Search engine popup follows its setting however it changed.
    if key == "bar.search_engine" {
        refresh_engine_popup();
    }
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
    if let Some(cx) = context() {
        super::write_file(&cx, &[]);
    }
}

thread_local! {
    /// The latest search keystroke; older pending searches are dropped.
    static SEARCH_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Search results replace the page; an empty query brings the tab back.
fn show_search(q: &str) {
    let Some(ui) = ui() else { return };
    if q.trim().is_empty() {
        return show_tab(ui.tab.get(), None);
    }
    build_search(&ui, q);
    ui.window.layoutIfNeeded();
    scroll_to(&ui, 0.0);
    ui.window.recalculateKeyViewLoop();
}

/// The results page: one card of matches, best first. Each shows its title, a line about it,
/// the tab it lives on as a caption, and a Show (jump to it) or Open (run it) button.
fn build_search(ui: &Ui, q: &str) {
    let Some(cx) = context() else { return };
    let mtm = cx.mtm;
    clear(ui);
    ui.contrast.set(style::high_contrast());
    set_columns(ui);
    for r in &ui.side {
        r.bg.setFillColor(&NSColor::clearColor());
        r.text.setTextColor(Some(&ink(0.8)));
        r.view.setAccessibilitySelected(false);
    }
    // The best 30 are plenty, and far fewer rows to build.
    let mut hits = model::search(&cx.settings.borrow(), q);
    hits.truncate(30);
    let title = heading(mtm, "Search results");
    ui.page.addArrangedSubview(&title);
    space_after(ui, &title, 14.0);
    if hits.is_empty() {
        let none = title_label(mtm, &format!("Nothing matches \u{201c}{}\u{201d}. Try another word.", q.trim()));
        none.setTextColor(Some(&ink(0.62)));
        ui.page.addArrangedSubview(&none);
        return;
    }
    let count = secondary(mtm, &format!("{} {}", hits.len(), if hits.len() == 1 { "result" } else { "results" }), HELP);
    ui.page.addArrangedSubview(&count);
    space_after(ui, &count, 10.0);
    let items = model::items();
    let rows: Vec<Retained<NSView>> = hits
        .iter()
        .map(|h| {
            let opens = h.item.and_then(|i| items.get(i)).is_some_and(|it| it.action.is_some());
            let verb = if opens { "Open" } else { "Show" };
            let name = present::display_label(h.label);
            // SAFETY: `Target` implements `jumpTo:` and lives as long as the window.
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str(verb),
                    Some(&*ui.target as &AnyObject),
                    Some(sel!(jumpTo:)),
                    mtm,
                )
            };
            let id = h.item.map_or_else(|| h.key.to_string(), |i| format!("item:{i}"));
            b.setIdentifier(Some(&NSString::from_str(&id)));
            b.setAccessibilityLabel(Some(&NSString::from_str(&format!("{verb} {name}, in {}", h.tab))));
            let t = title_label(mtm, name);
            let mut views: Vec<Retained<NSTextField>> = vec![t];
            if !h.help.is_empty() {
                let d = secondary(mtm, h.help, HELP);
                d.setMaximumNumberOfLines(1);
                d.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
                views.push(d);
            }
            let tab = secondary(mtm, h.tab, Text::Caption);
            tab.setTextColor(Some(&ink(0.45)));
            views.push(tab);
            let refs: Vec<&NSView> = views.iter().map(|v| &***v as &NSView).collect();
            let text = text_column(mtm, &refs);
            b.setContentHuggingPriority_forOrientation(750.0, NSLayoutConstraintOrientation::Horizontal);
            row_container(mtm, &[], &text, &[&b], None, PAD)
        })
        .collect();
    let c = card(mtm, &rows);
    add_wide(ui, &c);
}

/// The first view under `v` that is a label reading `text`.
fn find_label(v: &NSView, text: &str) -> Option<Retained<NSView>> {
    for s in v.subviews() {
        if let Some(t) = s.downcast_ref::<NSTextField>()
            && !t.isEditable()
            && t.stringValue().to_string() == text
        {
            return Some(s);
        }
        if let Some(f) = find_label(&s, text) {
            return Some(f);
        }
    }
    None
}

/// Opens Settings on registered item `i`: runs its action, or shows its tab scrolled to its
/// card. True when it ran or found its card.
pub fn open_item(i: usize) -> bool {
    let Some(cx) = context() else { return false };
    let Some(it) = model::items().get(i).copied() else { return false };
    if let Some(action) = it.action {
        return crate::features::dispatch_action(&cx, action);
    }
    open(&cx);
    let Some(ui) = ui() else { return false };
    ui.search.setStringValue(&NSString::from_str(""));
    show_tab(it.tab, None);
    let Some(card) = (!it.anchor.is_empty()).then(|| find_label(&ui.page, it.anchor)).flatten() else {
        return it.anchor.is_empty();
    };
    ui.window.layoutIfNeeded();
    card.scrollRectToVisible(card.bounds());
    true
}

/// The tab the window shows, for self-tests.
pub fn current_tab() -> Option<Tab> {
    ui().map(|u| u.tab.get())
}

/// The Settings window's content view, for self-test shots.
pub fn content_view() -> Option<Retained<NSView>> {
    ui().and_then(|u| u.window.contentView())
}

/// Debug runner: shows tab number `arg` (opening the window first).
pub fn debug_tab(arg: &str) {
    let Some(cx) = context() else { return };
    open(&cx);
    let Some(ui) = ui() else { return };
    ui.search.setStringValue(&NSString::from_str(""));
    let i = arg.trim().parse::<usize>().unwrap_or(0).min(ui.tabs.len() - 1);
    show_tab(ui.tabs[i], None);
}

/// Debug runner: resizes the window's content to "<width> <height>".
pub fn debug_size(arg: &str) {
    let mut n = arg.split_whitespace().filter_map(|s| s.parse::<f64>().ok());
    if let (Some(w), Some(h), Some(ui)) = (n.next(), n.next(), ui()) {
        ui.window.setContentSize(NSSize::new(w, h));
        ui.window.layoutIfNeeded();
        relayout_for_width();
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

/// Debug runner: logs every control on every tab (and the search page) that has no
/// VoiceOver label, and how many controls it checked.
pub fn debug_audit() {
    fn walk(v: &NSView, bad: &mut Vec<String>, n: &mut usize) {
        if let Some(c) = v.downcast_ref::<NSControl>() {
            let labelled = v.accessibilityLabel().is_some_and(|l| !l.to_string().is_empty())
                || v.downcast_ref::<NSButton>().is_some_and(|b| !b.title().to_string().is_empty());
            let is_text_label = v.downcast_ref::<NSTextField>().is_some_and(|t| !t.isEditable());
            if !is_text_label {
                *n += 1;
                if !labelled {
                    bad.push(format!("{} id={:?}", v.class().name().to_string_lossy(), c.identifier().map(|i| i.to_string())));
                }
            }
        }
        if let Some(t) = v.downcast_ref::<objc2_app_kit::NSTableView>() {
            *n += 1;
            if t.accessibilityLabel().is_none() {
                bad.push("NSTableView".to_string());
            }
        }
        for sub in v.subviews().iter() {
            walk(&sub, bad, n);
        }
    }
    let Some(cx) = context() else { return };
    open(&cx);
    let Some(ui) = ui() else { return };
    let (mut bad, mut n) = (Vec::new(), 0);
    for t in ui.tabs.clone() {
        show_tab(t, None);
        ui.window.layoutIfNeeded();
        let before = bad.len();
        if let Some(c) = ui.window.contentView() {
            walk(&c, &mut bad, &mut n);
        }
        for b in &mut bad[before..] {
            *b = format!("{}: {b}", t.title());
        }
    }
    eprintln!("onyx-debug: audit checked {n} controls, {} without a label: {bad:?}", bad.len());
}

/// Debug runner: logs the frames of the first row's views, to find layout problems.
pub fn debug_dump() {
    fn walk(v: &NSView, depth: usize) {
        let f = v.frame();
        eprintln!(
            "onyx-debug: {}{} x={:.0} y={:.0} w={:.0} h={:.0}",
            "  ".repeat(depth),
            v.class().name().to_string_lossy(),
            f.origin.x, f.origin.y, f.size.width, f.size.height
        );
        if depth < 5 {
            for sub in v.subviews().iter() {
                walk(&sub, depth + 1);
            }
        }
    }
    let Some(ui) = ui() else { return };
    let rows = ui.rows.borrow();
    let mut keys: Vec<_> = rows.keys().cloned().collect();
    keys.sort();
    if let Some(k) = keys.first() {
        eprintln!("onyx-debug: row {k}");
        walk(&rows[k], 0);
    }
    eprintln!("onyx-debug: page width constant {}", ui.page_width.constant());
    walk(&ui.page, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_window_is_centred_on_the_screen_area_not_at_its_corner() {
        let area = NSRect::new(NSPoint::new(100.0, 40.0), NSSize::new(1600.0, 900.0));
        let o = centered_origin(area, NSSize::new(1160.0, 720.0));
        assert_eq!((o.x, o.y), (320.0, 130.0));
        // A window larger than the screen sits at the corner, not off to a negative side.
        let o = centered_origin(area, NSSize::new(2000.0, 1000.0));
        assert_eq!((o.x, o.y), (100.0, 40.0));
    }
}
