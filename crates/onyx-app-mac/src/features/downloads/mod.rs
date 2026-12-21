//! Step 13c: the downloads UI. Plan: `docs/superpowers/plans/2026-12-05-onyx-step-13.md`
//! (Tasks 13, 14 and 16).
//!
//! The security feature still decides where a file goes, warns before a dangerous type and
//! quarantines it; this feature only watches (through the engine's download observer) and shows:
//! the sidebar's downloads button with its progress ring, the popover list, an optional toolbar
//! indicator, a popover, a flight animation, Quick Look, and the Library's section.

pub mod bar;
pub mod dock;
pub mod external;
pub mod fast;
pub mod notify;
pub mod flight;
pub mod indicator;
pub mod library_body;
pub mod popover;
pub mod preview;
pub mod resume;
pub mod store_io;
pub mod tidy;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadOnly, define_class};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSPopoverDelegate, NSLayoutAttribute, NSLayoutConstraint, NSPasteboard,
    NSPasteboardTypeString, NSPopover, NSPopoverBehavior, NSScrollView, NSStackView, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSViewController, NSWorkspace,
};
use objc2_foundation::{NSArray, NSEdgeInsets, NSRectEdge, NSString, NSURL};
use onyx_settings::{Info, Key, Registry as Settings, Tab, Widget};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::{browser, find, for_context};
use crate::features::Feature;
use indicator::Indicator;
use popover::{Action, RowViews};

pub struct Downloads;

const SHOW: &str = "downloads.show";

pub static FEATURE: Downloads = Downloads;

struct Keys {
    animation: Key<bool>,
    animation_ms: Key<u32>,
    popup: Key<String>,
    keep: Key<u32>,
    notify: Key<bool>,
    open_safe: Key<bool>,
    remove_after: Key<String>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// Where the downloads list lives, from `downloads.popup_position`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// The sidebar's bottom-bar button, with its progress ring (the default).
    BottomBar,
    /// An indicator in the top toolbar row, which folds into "More" when the sidebar is narrow.
    Toolbar,
}

/// "top_toolbar" is the toolbar; anything else (including the old "toolbar" and "sidebar", which
/// were never visible at normal widths) is the bottom bar.
pub fn position_of(setting: &str) -> Position {
    if setting == "top_toolbar" { Position::Toolbar } else { Position::BottomBar }
}

pub fn position(cx: &AppContext) -> Position {
    KEYS.get().map_or(Position::BottomBar, |k| position_of(&cx.settings.borrow().get(&k.popup)))
}

const LIST_MAX: f64 = 320.0;

thread_local! {
    static INDICATORS: RefCell<Vec<Rc<Indicator>>> = const { RefCell::new(Vec::new()) };
    static POPOVER: RefCell<Option<Open>> = const { RefCell::new(None) };
    static OBSERVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// One line of the list: a download (or the empty message), kept between redraws.
struct Row {
    id: Uuid,
    key: String,
    view: Retained<NSView>,
    live: Option<RowViews>,
}

/// The popover that is showing, and what fills it.
struct Open {
    popover: Retained<NSPopover>,
    window: u64,
    list: Retained<NSStackView>,
    column: Retained<NSStackView>,
    /// The list's height, which follows its rows up to [`LIST_MAX`].
    height: Retained<NSLayoutConstraint>,
    rows: Vec<Row>,
    /// Serves the rows' buttons (bound once per row built).
    target: Retained<FnTarget>,
    /// Serves the footer, built once.
    _button_target: Retained<FnTarget>,
    /// The popover holds its delegate weakly.
    _delegate: Retained<PopoverDelegate>,
}

fn setting_bool(cx: &AppContext, f: impl Fn(&Keys) -> &Key<bool>) -> bool {
    KEYS.get().is_none_or(|k| cx.settings.borrow().get(f(k)))
}

fn is_private(window: u64) -> bool {
    find(window).is_some_and(|b| b.controller.try_borrow().is_ok_and(|c| c.is_private()))
}

// MARK: - Redrawing

/// Redraws every view of the list: the buttons, the indicators, the popover, the Library
/// section. Only what changed moves. For a change of state (started, finished, removed).
pub fn refresh() {
    refresh_ring();
    fill_popover();
    crate::features::library::reload_downloads();
}

/// The buttons, the indicators and the Dock tile: what a progress tick has to move.
fn refresh_ring() {
    INDICATORS.with(|i| {
        i.borrow_mut().retain(|ind| find(ind.window).is_some());
        for ind in i.borrow().iter() {
            let Some(b) = find(ind.window) else { continue };
            let items = store_io::items_for(is_private(ind.window));
            let unseen = store_io::with(|m| items.iter().filter(|x| m.unseen.contains(&x.id)).count())
                .unwrap_or(0);
            let mut model = indicator::model(&items, unseen);
            model.visible &= position(&b.cx) == Position::Toolbar;
            ind.apply(&model);
        }
    });
    bar::apply_all();
    // Finished while the list is open: it is seen already (the button still bounced above).
    if POPOVER.with(|p| p.try_borrow().is_ok_and(|p| p.as_ref().is_some_and(is_shown)))
        && store_io::with(|m| !std::mem::take(&mut m.unseen).is_empty()) == Some(true)
    {
        bar::apply_all();
    }
    dock::update();
}

/// How often the numbers on screen move while a download runs.
const TICK_MS: u64 = 250;

thread_local! {
    static TICK_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LIBRARY_AT: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Progress arrived: moves the ring, the open list's changed row and the Dock tile at most four
/// times a second however many downloads run. The Library follows once a second.
fn tick() {
    if TICK_PENDING.replace(true) {
        return;
    }
    let _ = dispatch2::DispatchQueue::main().after(
        dispatch2::DispatchTime::try_from(std::time::Duration::from_millis(TICK_MS)).expect("a short delay"),
        || {
            TICK_PENDING.set(false);
            refresh_ring();
            fill_popover();
            let now = store_io::now();
            if now - LIBRARY_AT.get() >= 1.0 {
                LIBRARY_AT.set(now);
                crate::features::library::reload_downloads();
            }
        },
    );
}

fn empty_view(mtm: objc2::MainThreadMarker, private: bool) -> Retained<NSView> {
    let col = NSStackView::new(mtm);
    col.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    col.setAlignment(NSLayoutAttribute::CenterX);
    col.setSpacing(6.0);
    if let Some(i) = objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("arrow.down.circle"),
        None,
    ) {
        let v = objc2_app_kit::NSImageView::imageViewWithImage(&i, mtm);
        v.setContentTintColor(Some(&objc2_app_kit::NSColor::tertiaryLabelColor()));
        v.setAccessibilityElement(false);
        for a in [v.widthAnchor(), v.heightAnchor()] {
            a.constraintEqualToConstant(36.0).setActive(true);
        }
        col.addArrangedSubview(&v);
    }
    let title = NSTextField::labelWithString(&NSString::from_str("No downloads yet"), mtm);
    title.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Semibold)));
    let hint = if private { "Downloads in a private window aren't saved." } else { "Files you download show up here." };
    let hint = NSTextField::labelWithString(&NSString::from_str(hint), mtm);
    hint.setTextColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
    hint.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Caption, onyx_core::fonts::Weight::Regular)));
    col.addArrangedSubview(&title);
    col.addArrangedSubview(&hint);
    col.setEdgeInsets(NSEdgeInsets { top: 28.0, left: 0.0, bottom: 28.0, right: 0.0 });
    Retained::into_super(col)
}

/// The newest downloads the popover lists; the Library has the rest.
const POPOVER_ROWS: usize = 20;

fn fill_popover() {
    POPOVER.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else { return };
        let (Some(open), Some(cx)) = (p.as_mut(), crate::context::context()) else {
            return;
        };
        let mtm = cx.mtm;
        let private = is_private(open.window);
        let items: Vec<_> = store_io::items_for(private).into_iter().take(POPOVER_ROWS).collect();
        let mut old = std::mem::take(&mut open.rows);
        let mut next: Vec<Row> = Vec::new();
        if items.is_empty() {
            let kept = old.iter().position(|r| r.live.is_none()).map(|i| old.swap_remove(i));
            next.push(kept.unwrap_or_else(|| Row {
                id: Uuid::nil(),
                key: String::new(),
                view: empty_view(mtm, private),
                live: None,
            }));
        }
        for item in &items {
            let ctx = store_io::row_ctx(item);
            let key = popover::row_key(item, &ctx);
            if let Some(i) = old.iter().position(|r| r.id == item.id && r.key == key) {
                // The same row: only its numbers move.
                let row = old.swap_remove(i);
                if let Some(live) = &row.live {
                    live.update(item, &ctx);
                }
                next.push(row);
            } else {
                let live = popover::row_view(mtm, &open.target, item, &ctx, perform);
                next.push(Row { id: item.id, key, view: live.view.clone(), live: Some(live) });
            }
        }
        // Rearrange (and measure) only when the set or order of rows changed.
        let current: Vec<*const NSView> =
            open.list.arrangedSubviews().iter().map(|v| std::ptr::from_ref(&*v)).collect();
        let wanted: Vec<*const NSView> = next.iter().map(|r| std::ptr::from_ref(&*r.view)).collect();
        open.rows = next;
        if current == wanted {
            return;
        }
        for v in open.list.arrangedSubviews().iter() {
            open.list.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        for r in &open.rows {
            open.list.addArrangedSubview(&r.view);
            if r.live.is_none() {
                // The empty message fills the list's width and centres itself in it.
                r.view.widthAnchor().constraintEqualToAnchor(&open.list.widthAnchor()).setActive(true);
            }
        }
        let h = open.list.fittingSize().height.clamp(60.0, LIST_MAX);
        if (open.height.constant() - h).abs() > 0.5 {
            open.height.setConstant(h);
            open.column.layoutSubtreeIfNeeded();
            let size = open.column.fittingSize();
            open.column.setFrameSize(size);
            open.popover.setContentSize(size);
        }
    });
}

// MARK: - The popover

define_class!(
    /// Hears the popover close (a click elsewhere, Esc, another app), so the button and the list
    /// know it is closed.
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(objc2::runtime::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDownloadsPopoverDelegate"]
    struct PopoverDelegate;

    unsafe impl NSObjectProtocol for PopoverDelegate {}

    unsafe impl NSPopoverDelegate for PopoverDelegate {
        #[unsafe(method(popoverDidClose:))]
        fn did_close(&self, _n: &objc2_foundation::NSNotification) {
            forget_closed();
        }
    }
);

impl PopoverDelegate {
    fn new(mtm: objc2::MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's designated initialiser.
        unsafe { objc2::msg_send![super(this), init] }
    }
}

thread_local! {
    /// When, and for which window, AppKit last closed the list by itself.
    static CLOSED_AT: std::cell::Cell<Option<(u64, std::time::Instant)>> = const { std::cell::Cell::new(None) };
}

/// The list is no longer on screen: drops its state. A click on the button while it is open
/// closes it on the mouse down and fires the button's action after, so the close is stamped:
/// that action must not open the list again.
fn forget_closed() {
    drop_entry(false);
}

/// Whether the popover is on screen. Test windows never are, so a self-test trusts the entry.
fn is_shown(o: &Open) -> bool {
    o.popover.isShown() || crate::features::self_test::instant()
}

/// Forgets the open list when AppKit closed it (or always, with `force`), and stamps the close.
fn drop_entry(force: bool) {
    POPOVER.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else { return };
        if let Some(o) = p.as_ref().filter(|o| force || !is_shown(o)) {
            CLOSED_AT.set(Some((o.window, std::time::Instant::now())));
            *p = None;
        }
    });
}

/// Closes the list the way a click elsewhere would, for the self-test.
pub fn dismiss_like_a_click_elsewhere() {
    let popover = POPOVER.with(|p| p.borrow().as_ref().map(|o| o.popover.clone()));
    if let Some(p) = popover {
        p.close();
    }
    // A test window is never on screen, so AppKit has nothing to report: do what it would.
    drop_entry(true);
}

fn footer_button(
    mtm: objc2::MainThreadMarker,
    target: &FnTarget,
    title: &str,
    label: &str,
    accent: bool,
    f: impl Fn() + 'static,
) -> Retained<NSButton> {
    // SAFETY: a plain push button; the target is bound below.
    let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) };
    b.setBordered(false);
    let font = crate::context::Typography.font(onyx_core::fonts::Text::Label, onyx_core::fonts::Weight::Regular);
    let tint = if accent {
        crate::features::window::look::accent()
    } else {
        objc2_app_kit::NSColor::secondaryLabelColor()
    };
    b.setAttributedTitle(&crate::features::window::address::colored(title, &font, &tint));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    target.bind(&b, move |_| f());
    b
}

fn close_popover() {
    if let Some(o) = POPOVER.with(|p| p.borrow_mut().take()) {
        o.popover.close();
    }
}

/// Whether window `window`'s downloads list is open.
pub fn popover_open(window: u64) -> bool {
    POPOVER.with(|p| p.borrow().as_ref().is_some_and(|o| o.window == window && is_shown(o)))
}

/// The open popover's list column.
pub fn popover_view() -> Option<Retained<NSView>> {
    POPOVER.with(|p| p.borrow().as_ref().map(|o| Retained::into_super(o.column.clone())))
}

/// The view the list opens from and the flight lands on: the bottom-bar button, or the
/// toolbar indicator when the setting says so.
fn anchor_view(window: u64) -> Option<Retained<NSView>> {
    let b = find(window)?;
    if position(&b.cx) == Position::Toolbar
        && let Some(ind) = INDICATORS.with(|i| i.borrow().iter().find(|i| i.window == window).cloned())
    {
        return Some(Retained::into_super(ind.view.clone()));
    }
    bar::button_for(&b.sidebar.bottom_row()).map(|x| Retained::into_super(Retained::into_super(x.button.clone())))
}

/// Opens or closes window `window`'s list, anchored to `from` (the bottom-bar button, or the
/// toolbar indicator); `upward` opens it above the anchor.
fn toggle_popover(window: u64, from: Option<Retained<NSView>>, upward: bool) {
    // What is really on screen decides, and for which window.
    match POPOVER.with(|p| p.borrow().as_ref().map(|o| (o.window, is_shown(o)))) {
        Some((w, true)) if w == window => return close_popover(),
        Some((_, true)) => close_popover(),
        Some((_, false)) => forget_closed(),
        None => {}
    }
    // This click's own mouse down just closed the list: it is the click that closes it.
    if CLOSED_AT.get().is_some_and(|(w, t)| w == window && t.elapsed() < std::time::Duration::from_millis(350)) {
        CLOSED_AT.set(None);
        return;
    }
    let (Some(b), Some(anchor)) = (find(window), from.or_else(|| anchor_view(window))) else {
        return;
    };
    let cx = &b.cx;
    let mtm = cx.mtm;
    let target = FnTarget::new(mtm);
    let rows_target = FnTarget::new(mtm);
    let list = NSStackView::new(mtm);
    list.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    list.setAlignment(NSLayoutAttribute::Leading);
    list.setSpacing(0.0);
    list.setTranslatesAutoresizingMaskIntoConstraints(false);
    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDrawsBackground(false);
    scroll.setBorderType(objc2_app_kit::NSBorderType::NoBorder);
    scroll.setDocumentView(Some(&list));
    let clip = scroll.contentView();
    list.topAnchor().constraintEqualToAnchor(&clip.topAnchor()).setActive(true);
    list.leadingAnchor().constraintEqualToAnchor(&clip.leadingAnchor()).setActive(true);
    list.trailingAnchor().constraintEqualToAnchor(&clip.trailingAnchor()).setActive(true);
    let height = scroll.heightAnchor().constraintEqualToConstant(120.0);
    height.setActive(true);

    let typo = &crate::context::Typography;
    let title = NSTextField::labelWithString(&NSString::from_str("Downloads"), mtm);
    title.setFont(Some(&typo.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Semibold)));
    title.setAccessibilityLabel(Some(&NSString::from_str("Downloads")));
    let header = NSStackView::new(mtm);
    header.setSpacing(8.0);
    header.setEdgeInsets(NSEdgeInsets { top: 0.0, left: 14.0, bottom: 0.0, right: 14.0 });
    header.addArrangedSubview(&title);
    if is_private(window) {
        let tag = NSTextField::labelWithString(&NSString::from_str("Private window"), mtm);
        tag.setFont(Some(&typo.font(onyx_core::fonts::Text::Caption, onyx_core::fonts::Weight::Regular)));
        tag.setTextColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
        header.addArrangedSubview(&tag);
    } else {
        let ext_cfg = external::config(cx);
        if ext_cfg.manager != "onyx" && !ext_cfg.manager.is_empty() {
            let hdr_spacer = NSView::new(mtm);
            hdr_spacer.setContentHuggingPriority_forOrientation(
                1.0,
                objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
            );
            header.addArrangedSubview(&hdr_spacer);
            let name = ext_cfg.display_name(&ext_cfg.manager).to_string();
            let paused = external::is_paused();
            let pill_text = if paused {
                format!("{name} paused")
            } else {
                format!("\u{2192} {name}")
            };
            let pill = footer_button(
                mtm,
                &target,
                &pill_text,
                &format!("Toggle {name} external download manager for this session"),
                !paused,
                move || {
                    let next = !external::is_paused();
                    external::set_paused(next);
                    close_popover();
                    if let Some(b) = browser() {
                        if next {
                            b.toast(&format!("Paused {name} for this session — using Onyx"));
                        } else {
                            b.toast(&format!("Resumed sending downloads to {name}"));
                        }
                    }
                },
            );
            pill.setToolTip(Some(&NSString::from_str(
                "Click to pause or resume sending downloads to your external download manager for this session.",
            )));
            header.addArrangedSubview(&pill);
        }
    }

    let clear = footer_button(mtm, &target, "Clear", "Clear finished downloads from the list", false, || {
        store_io::clear_finished();
        store_io::schedule_save();
        refresh();
    });
    clear.setToolTip(Some(&NSString::from_str("Clear finished downloads from the list. The files stay.")));
    let library = footer_button(mtm, &target, "Show all", "Show all downloads in the Library", true, || {
        close_popover();
        crate::features::library::open(Some(onyx_core::library::LibraryTab::Downloads));
    });
    // Tidy and Open folder wait behind "more".
    let more_target = target.clone();
    let more_image = objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("ellipsis.circle"),
        Some(&NSString::from_str("More downloads actions")),
    );
    // SAFETY: a plain button; the target is bound below.
    let more = unsafe {
        match &more_image {
            Some(i) => NSButton::buttonWithImage_target_action(i, None, None, mtm),
            None => NSButton::buttonWithTitle_target_action(&NSString::from_str("More"), None, None, mtm),
        }
    };
    more.setBordered(false);
    more.setContentTintColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
    more.setToolTip(Some(&NSString::from_str("More")));
    more.setAccessibilityLabel(Some(&NSString::from_str("More downloads actions")));
    let folder = crate::features::options::downloads_dir_now();
    let menu = objc2_app_kit::NSMenu::new(mtm);
    let add = |title: &str, f: Box<dyn Fn()>| {
        let mi = objc2_app_kit::NSMenuItem::new(mtm);
        mi.setTitle(&NSString::from_str(title));
        more_target.bind_item(&mi, f);
        menu.addItem(&mi);
    };
    add("Tidy downloads\u{2026}", Box::new(|| {
        if let Some(cx) = crate::context::context() {
            tidy::run(&cx);
        }
    }));
    add("Open Downloads folder", Box::new(move || {
        if let Some(dir) = &folder {
            NSWorkspace::sharedWorkspace().openURL(&file_url(dir));
        }
        close_popover();
    }));
    add("External download manager\u{2026}", Box::new(|| {
        close_popover();
        crate::features::settings_ui::window::open_at("downloads.external.manager");
    }));
    let menu_button = more.clone();
    target.bind(&more, move |_| {
        let at = objc2_foundation::NSPoint::new(0.0, menu_button.bounds().size.height + 4.0);
        crate::features::window::pop_up_at(&menu, at, &menu_button);
    });
    let spacer = NSView::new(mtm);
    spacer.setContentHuggingPriority_forOrientation(1.0, objc2_app_kit::NSLayoutConstraintOrientation::Horizontal);
    let footer = NSStackView::new(mtm);
    footer.setSpacing(12.0);
    footer.setEdgeInsets(NSEdgeInsets { top: 0.0, left: 14.0, bottom: 0.0, right: 14.0 });
    for v in [&*clear as &NSView, &*spacer, &*library, &*more] {
        footer.addArrangedSubview(v);
    }
    footer.widthAnchor().constraintEqualToConstant(popover::ROW_WIDTH).setActive(true);
    header.widthAnchor().constraintEqualToConstant(popover::ROW_WIDTH).setActive(true);

    let column = NSStackView::new(mtm);
    column.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    column.setAlignment(NSLayoutAttribute::Leading);
    column.setSpacing(8.0);
    column.setEdgeInsets(NSEdgeInsets { top: 14.0, left: 0.0, bottom: 12.0, right: 0.0 });
    column.addArrangedSubview(&header);
    column.addArrangedSubview(&scroll);
    column.addArrangedSubview(&footer);
    column.widthAnchor().constraintEqualToConstant(popover::ROW_WIDTH).setActive(true);
    scroll.widthAnchor().constraintEqualToConstant(popover::ROW_WIDTH).setActive(true);
    let controller = NSViewController::new(mtm);
    controller.setView(&column);
    let popover = NSPopover::new(mtm);
    let delegate = PopoverDelegate::new(mtm);
    popover.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    popover.setContentViewController(Some(&controller));
    popover.setBehavior(NSPopoverBehavior::Transient);
    POPOVER.with(|p| {
        *p.borrow_mut() = Some(Open {
            popover: popover.clone(),
            window,
            list,
            column: column.clone(),
            height,
            rows: Vec::new(),
            target: rows_target,
            _button_target: target,
            _delegate: delegate,
        });
    });
    // Looking at the list clears "finished and unseen", and asks the disk afresh.
    store_io::with(|m| m.unseen.clear());
    store_io::forget_exists(None);
    fill_popover();
    column.layoutSubtreeIfNeeded();
    let size = column.fittingSize();
    column.setFrameSize(size);
    popover.setContentSize(size);
    // Upward from the bottom bar; below the toolbar indicator.
    let edge = if upward { NSRectEdge::MaxY } else { NSRectEdge::MinY };
    popover.showRelativeToRect_ofView_preferredEdge(anchor.bounds(), &anchor, edge);
    refresh();
}

/// The bottom-bar button was clicked: opens or closes the list from it.
pub fn toggle_from_bar(window: u64) {
    let from = find(window).and_then(|b| {
        bar::button_for(&b.sidebar.bottom_row()).map(|x| Retained::into_super(Retained::into_super(x.button.clone())))
    });
    toggle_popover(window, from, true);
}

// MARK: - Actions

/// Does `action` for download `id`.
pub fn perform(action: Action, id: Uuid) {
    let item = store_io::with(|m| m.list.get(id).cloned()).flatten();
    let Some(item) = item else { return };
    let path = item.path.clone().filter(|p| p.exists());
    match action {
        Action::Cancel => {
            store_io::with(|m| m.list.cancel(id, store_io::now()));
            onyx_engine_webkit::cancel_download(id);
        }
        Action::Open => {
            if let Some(p) = &path
                && !crate::features::pdf::open_file(p)
            {
                NSWorkspace::sharedWorkspace().openURL(&file_url(p));
            }
        }
        Action::ShowInFinder => {
            if let Some(p) = &path {
                NSWorkspace::sharedWorkspace()
                    .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file_url(p)]));
            }
        }
        Action::QuickLook => {
            let files: Vec<_> = preview::previewable(&[&item], &|p| p.exists())
                .into_iter()
                .map(Path::to_path_buf)
                .collect();
            preview::show(&files);
        }
        Action::MoveToTrash | Action::Delete => {
            if let Some(p) = &path {
                trash(p, id);
            }
            store_io::forget_exists(Some(id));
            store_io::with(|m| m.needs_check.remove(&id));
        }
        Action::CopyLink => {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            // SAFETY: an immutable extern static.
            let ty = unsafe { NSPasteboardTypeString };
            pb.setString_forType(&NSString::from_str(item.url.as_str()), ty);
        }
        Action::Remove => {
            store_io::with(|m| {
                m.list.remove(id);
                m.needs_check.remove(&id);
                m.trashed.remove(&id);
                m.unseen.remove(&id);
            });
            store_io::sweep_resume();
        }
        Action::Keep => {
            store_io::with(|m| m.needs_check.remove(&id));
        }
        Action::Resume => {
            let record = store_io::resume_record(id);
            // The same address, query and all; `fast::try_fast` picks the record up from here.
            if let (Some(rec), Some(page)) = (record, browser().and_then(|b| b.shown_page())) {
                let url = rec.url.clone();
                resume::set_pending(id, rec);
                page.download_url(&url);
            }
        }
        Action::TryAgain => {
            // The download's own address, from whichever page is shown.
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                store_io::with(|m| m.list.remove(id));
                page.download_url(&item.url);
            }
        }
    }
    store_io::schedule_save();
    refresh();
}

fn file_url(p: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()))
}

/// Moves `p` to the Trash; on success the record says "Moved to Trash".
fn trash(p: &Path, id: Uuid) {
    let urls = NSArray::from_retained_slice(&[file_url(p)]);
    let done = block2::RcBlock::new(
        move |_moved: std::ptr::NonNull<objc2_foundation::NSDictionary<NSURL, NSURL>>,
              err: *mut objc2_foundation::NSError| {
            if err.is_null() {
                store_io::with(|m| m.trashed.insert(id));
                refresh();
            }
        },
    );
    NSWorkspace::sharedWorkspace().recycleURLs_completionHandler(&urls, Some(&done));
}

/// "A download is in progress. Quit anyway?", or nothing to ask when none runs.
pub fn quit_warning(running: usize) -> Option<String> {
    match running {
        0 => None,
        1 => Some("A download is in progress. Quit anyway?".into()),
        n => Some(format!("{n} downloads are in progress. Quit anyway?")),
    }
}

fn remove_after(cx: &AppContext) -> String {
    KEYS.get().map_or_else(|| "manual".into(), |k| cx.settings.borrow().get(&k.remove_after))
}

/// Drops finished downloads older than the "remove finished downloads" setting allows.
fn prune() {
    let Some(cx) = crate::context::context() else { return };
    let secs = match remove_after(&cx).as_str() {
        "day" => 86_400.0,
        "week" => 7.0 * 86_400.0,
        _ => return,
    };
    store_io::with(|m| m.list.remove_finished_before(store_io::now() - secs));
    store_io::sweep_resume();
    store_io::schedule_save();
}

/// A download ended well: opens it if it is a safe kind and the setting says so, and tells the
/// person with a notification if that is on.
pub fn on_finished(id: Uuid) {
    let Some(cx) = crate::context::context() else { return };
    prune();
    let Some(item) = store_io::with(|m| m.list.get(id).cloned()).flatten() else { return };
    if item.state != onyx_downloads::list::State::Done {
        return;
    }
    if let Some(path) = &item.path
        && crate::features::docs::word::finished(&item.url, path)
    {
        return;
    }
    if setting_bool(&cx, |k| &k.open_safe) && popover::safe_to_open(&item.name) {
        perform(Action::Open, id);
    }
    // Notification Center keeps what it shows on disk: never for a private window's download.
    if setting_bool(&cx, |k| &k.notify) && !item.private && !crate::features::self_test::instant() {
        notify::finished(&item.name);
    }
}

// MARK: - The feature

impl Feature for Downloads {
    fn register_settings(&self, settings: &mut Settings) {
        let k = Keys {
            animation: settings.register(
                "downloads.animation",
                true,
                "Download animation",
                &["flight", "motion", "icon flies"],
            ),
            animation_ms: settings.register(
                "downloads.animation_ms",
                1000u32,
                "Download animation length (milliseconds)",
                &["flight", "duration", "speed"],
            ),
            popup: settings.register(
                "downloads.popup_position",
                "bottom_bar".to_string(),
                "Downloads list position",
                &["popup", "popover", "toolbar", "sidebar", "bottom bar"],
            ),
            keep: settings.register(
                "downloads.keep_records",
                200u32,
                "Downloads to remember",
                &["history", "records", "list length"],
            ),
            notify: settings.register(
                "downloads.notify",
                true,
                "Notify when a download finishes",
                &["notification", "alert", "finished", "banner"],
            ),
            open_safe: settings.register(
                "downloads.open_safe",
                false,
                "Open safe files after downloading",
                &["open", "automatically", "pdf", "images", "safe"],
            ),
            remove_after: settings.register(
                "downloads.remove_after",
                "manual".to_string(),
                "Remove finished downloads from the list",
                &["clear", "automatically", "history", "day", "week", "quit"],
            ),
        };
        settings.describe(
            "downloads.animation_ms",
            Info {
                tab: Tab::General,
                widget: Widget::Stepper { min: 200.0, max: 3000.0, step: 100.0 },
                help: "200 to 3000. Reduce Motion turns the animation off.",
                applied: true,
            },
        );
        settings.describe(
            "downloads.popup_position",
            Info {
                tab: Tab::General,
                widget: Widget::Popup(&[("bottom_bar", "Bottom bar"), ("top_toolbar", "Top toolbar")]),
                help: "The bottom bar button shows progress and opens the list. The top toolbar puts the same list behind an indicator there.",
                applied: true,
            },
        );
        settings.describe(
            "downloads.keep_records",
            Info {
                tab: Tab::General,
                widget: Widget::Stepper { min: 20.0, max: 1000.0, step: 10.0 },
                help: "Older downloads leave the list. Files are never deleted.",
                applied: true,
            },
        );
        settings.describe(
            "downloads.notify",
            Info {
                tab: Tab::General,
                widget: Widget::Switch,
                help: "A macOS notification when a download is done. macOS asks the first time.",
                applied: true,
            },
        );
        settings.describe(
            "downloads.open_safe",
            Info {
                tab: Tab::General,
                widget: Widget::Switch,
                help: "Opens PDFs, pictures, text, movies and sound when they finish. Never archives, installers or apps.",
                applied: true,
            },
        );
        settings.describe(
            "downloads.remove_after",
            Info {
                tab: Tab::General,
                widget: Widget::Popup(&[
                    ("manual", "Manually"),
                    ("day", "After one day"),
                    ("week", "After one week"),
                    ("quit", "When Onyx quits"),
                ]),
                help: "Finished downloads leave the list. Files are never deleted.",
                applied: true,
            },
        );
        settings.register(
            "downloads.external.manager",
            "onyx".to_string(),
            "Default download manager",
            &["external", "download manager", "prism", "aria2", "downie"],
        );
        settings.describe(
            "downloads.external.manager",
            Info {
                tab: Tab::General,
                widget: Widget::Popup(&[
                    ("onyx", "Onyx (built-in)"),
                    ("ask", "Ask every time"),
                ]),
                help: "Hand downloads off to Prism or any external download manager. Hold Option while clicking a download to flip once.",
                applied: true,
            },
        );
        settings.register(
            "downloads.external.fallback_to_onyx",
            true,
            "Fall back to Onyx if external manager fails",
            &["external", "download manager", "fallback", "prism"],
        );
        settings.describe(
            "downloads.external.fallback_to_onyx",
            Info {
                tab: Tab::General,
                widget: Widget::Switch,
                help: "If your external download manager isn't running or can't accept a link, Onyx downloads the file instead.",
                applied: true,
            },
        );
        settings.register(
            "downloads.external.min_size_mb",
            0u32,
            "Minimum file size for external manager",
            &["external", "download manager", "size", "megabytes", "small files"],
        );
        settings.describe(
            "downloads.external.min_size_mb",
            Info {
                tab: Tab::General,
                widget: Widget::Stepper { min: 0.0, max: 10000.0, step: 5.0 },
                help: "0 sends every download. Larger values keep small files inside Onyx when the server reports a size.",
                applied: true,
            },
        );
        settings.register(
            "downloads.external.allow_private",
            false,
            "Use external manager in private windows",
            &["external", "download manager", "private", "incognito"],
        );
        settings.describe(
            "downloads.external.allow_private",
            Info {
                tab: Tab::General,
                widget: Widget::Switch,
                help: "Off: downloads in private windows always stay inside Onyx.",
                applied: true,
            },
        );
        settings.register(
            "downloads.external.bypass_domains",
            Vec::<String>::new(),
            "Always use Onyx on these sites",
            &["external", "download manager", "bypass", "exclude", "domains", "sites"],
        );
        settings.describe(
            "downloads.external.bypass_domains",
            Info {
                tab: Tab::General,
                widget: Widget::List,
                help: "Domains (comma-separated) whose downloads always stay inside Onyx.",
                applied: true,
            },
        );
        settings.register(
            "downloads.external.custom_managers",
            serde_json::Value::Array(Vec::new()),
            "Custom external download managers",
            &["external", "download manager", "custom", "cli", "scheme", "app"],
        );
        settings.describe(
            "downloads.external.custom_managers",
            Info {
                tab: Tab::General,
                widget: Widget::Custom,
                help: "Custom apps, URL schemes, and command-line downloaders edited in the card below.",
                applied: true,
            },
        );
        settings.register(
            "downloads.external.allowed_native_hosts",
            serde_json::Value::Array(Vec::new()),
            "Approved extension native messaging hosts",
            &["external", "native messaging", "prism", "extensions", "host"],
        );
        settings.describe(
            "downloads.external.allowed_native_hosts",
            Info {
                tab: Tab::General,
                widget: Widget::Custom,
                help: "Native messaging hosts you approved for browser extensions (such as Prism).",
                applied: true,
            },
        );
        let _ = KEYS.set(k);
    }

    fn install(&self, cx: &AppContext) {
        let Some(b) = for_context(cx) else { return };
        let keep = KEYS
            .get()
            .map_or(200, |k| cx.settings.borrow().get(&k.keep).clamp(20, 1000)) as usize;
        store_io::init(&cx.data_dir, keep);
        external::sync_approved_native_hosts(cx);
        let id = b.id;
        let ind = Rc::new(Indicator::new(cx.mtm, id, move || toggle_popover(id, None, false)));
        INDICATORS.with(|i| i.borrow_mut().push(ind));
        if !OBSERVING.replace(true) {
            onyx_engine_webkit::set_download_observer(Rc::new(store_io::Observer {
                changed: Rc::new(refresh),
                started: Rc::new(on_started),
                ticked: Rc::new(tick),
            }));
            // The saved list loads after the first frame, never before.
            dispatch2::DispatchQueue::main().exec_async(|| {
                migrate_position();
                store_io::load();
                prune();
                store_io::sweep_resume();
                refresh();
            });
        } else {
            // A window opened later: its button and indicator get the list as it is.
            dispatch2::DispatchQueue::main().exec_async(refresh);
        }
    }

    fn toolbar_items(&self, cx: &AppContext) -> Vec<(&'static str, Retained<NSView>)> {
        let Some(b) = for_context(cx) else { return Vec::new() };
        INDICATORS.with(|i| {
            i.borrow()
                .iter()
                .find(|ind| ind.window == b.id)
                .map(|ind| vec![("downloads.indicator", Retained::into_super(ind.view.clone()))])
                .unwrap_or_default()
        })
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action == SHOW {
            if let Some(b) = browser() {
                toggle_popover(b.id, None, position(&b.cx) == Position::BottomBar);
            }
            return true;
        }
        if action == "settings.changed:downloads.remove_after" {
            prune();
            refresh();
        }
        if action == "settings.changed:downloads.popup_position" {
            refresh();
        }
        if action == "settings.changed:downloads.external.allowed_native_hosts" {
            external::sync_approved_native_hosts(cx);
        }
        if action == "settings.changed:downloads.external.manager" {
            external::set_paused(false);
            let mgr = external::config(cx).manager;
            if let Some(p) = onyx_downloads::external::preset(&mgr)
                && let Some(host_name) = p.native_host
            {
                let _ = external::approve_native_host(cx, host_name);
            }
        }
        if action == "settings.changed:downloads.keep_records"
            && let Some(k) = KEYS.get()
        {
            let keep = cx.settings.borrow().get(&k.keep).clamp(20, 1000) as usize;
            store_io::with(|m| m.list.set_keep(keep));
            store_io::schedule_save();
            refresh();
        }
        false
    }

    fn on_quit(&self, cx: &AppContext) {
        if remove_after(cx) == "quit" {
            store_io::clear_finished();
        }
        store_io::save_now();
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<crate::features::MenuItem> {
        vec![crate::features::MenuItem {
            menu: "Navigate",
            title: "Show or hide downloads".into(),
            key: "j".into(),
            modifiers: objc2_app_kit::NSEventModifierFlags::Command | objc2_app_kit::NSEventModifierFlags::Shift,
            action: SHOW,
        }]
    }

    fn should_quit(&self, cx: &AppContext) -> bool {
        let running = store_io::with(|m| m.list.active()).unwrap_or(0);
        let Some(message) = quit_warning(running) else { return true };
        let alert = objc2_app_kit::NSAlert::new(cx.mtm);
        alert.setMessageText(&NSString::from_str(&message));
        alert.addButtonWithTitle(&NSString::from_str("Quit"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        crate::features::options::hide_if_headless(&alert.window());
        let mtm = cx.mtm;
        // As the other quit warning: a sheet, and "Quit" starts the quit again without asking.
        if crate::features::window::sheet::parent(mtm).is_none() {
            crate::features::window::assert_modal_ok("the quit alert");
            return alert.runModal() == objc2_app_kit::NSAlertFirstButtonReturn;
        }
        crate::features::window::sheet::alert(&alert, mtm, move |response| {
            if response == objc2_app_kit::NSAlertFirstButtonReturn {
                crate::features::shell::quit_without_asking(mtm);
            }
        });
        false
    }
}

/// The old values ("toolbar", "sidebar") become "bottom_bar": the toolbar was the default and
/// its indicator never showed at normal widths.
fn migrate_position() {
    let (Some(cx), Some(k)) = (crate::context::context(), KEYS.get()) else { return };
    let old = cx.settings.borrow().get(&k.popup);
    if matches!(old.as_str(), "toolbar" | "sidebar") {
        crate::features::settings_ui::set(&cx, "downloads.popup_position", "bottom_bar".into());
    }
}

/// Dims the button for an instant and back: the quiet version of the flight.
fn pulse(window: u64) {
    if let Some(v) = anchor_view(window) {
        v.setAlphaValue(0.4);
        let _ = dispatch2::DispatchQueue::main().after(
            dispatch2::DispatchTime::try_from(std::time::Duration::from_millis(180)).expect("a short delay"),
            move || {
                if let Some(v) = anchor_view(window) {
                    v.setAlphaValue(1.0);
                }
            },
        );
    }
}

/// A download started: fly an icon to the button, if allowed.
fn on_started() {
    let Some(b) = browser() else { return };
    let cx = &b.cx;
    let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    let animation = setting_bool(cx, |k| &k.animation);
    if flight::should_pulse(animation, reduce) {
        pulse(b.id);
    }
    if !flight::should_fly(animation, reduce) {
        return;
    }
    let ms = KEYS.get().map_or(1000, |k| cx.settings.borrow().get(&k.animation_ms));
    let Some(target) = anchor_view(b.id) else { return };
    let bounds = cx.content.bounds();
    let from = (bounds.size.width / 2.0, bounds.size.height / 2.0);
    let centre = objc2_foundation::NSPoint::new(
        target.bounds().size.width / 2.0,
        target.bounds().size.height / 2.0,
    );
    let to = cx.content.convertPoint_fromView(centre, Some(&target));
    flight::fly(&cx.content, from, (to.x, to.y), ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_follows_setting_and_old_values_mean_the_bottom_bar() {
        assert_eq!(position_of("top_toolbar"), Position::Toolbar);
        assert_eq!(position_of("bottom_bar"), Position::BottomBar);
        for old in ["toolbar", "sidebar", "nonsense", ""] {
            assert_eq!(position_of(old), Position::BottomBar, "{old:?}");
        }
    }

    #[test]
    fn downloads_settings_register_with_the_plan_defaults() {
        let mut s = Settings::default();
        FEATURE.register_settings(&mut s);
        assert_eq!(s.value_json("downloads.animation"), Some(true.into()));
        assert_eq!(s.value_json("downloads.animation_ms"), Some(1000.into()));
        assert_eq!(s.value_json("downloads.popup_position"), Some("bottom_bar".into()));
        assert_eq!(s.value_json("downloads.keep_records"), Some(200.into()));
        assert_eq!(s.value_json("downloads.notify"), Some(true.into()));
        assert_eq!(s.value_json("downloads.open_safe"), Some(false.into()));
        assert_eq!(s.value_json("downloads.remove_after"), Some("manual".into()));
    }

    #[test]
    fn quitting_asks_only_while_a_download_runs() {
        assert_eq!(quit_warning(0), None);
        assert_eq!(quit_warning(1).as_deref(), Some("A download is in progress. Quit anyway?"));
        assert_eq!(quit_warning(3).as_deref(), Some("3 downloads are in progress. Quit anyway?"));
    }
}
