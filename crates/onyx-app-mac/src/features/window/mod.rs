//! The browser window: no toolbar (the sidebar holds the traffic lights, navigation and
//! address), the space backdrop, the split view, the page area's views, and the controller wiring.
//! Page lifecycle lives in `page_area`, hover cards in `hover_preview`, sleeping in `sleeper`,
//! banners in `toasts`; each adds its own `impl Browser` block.

mod actions;
pub(crate) mod address;
pub(crate) mod chrome;
pub(crate) mod handoff;
pub(crate) mod layout;
pub(crate) mod load_cue;
pub(crate) mod look;
pub(crate) mod sheet;
pub(crate) mod theme_look;

use onyx_core::fonts::{Text, Weight};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSBackingStoreType, NSButton, NSColor,
    NSFocusRingType, NSImage, NSLayoutAttribute, NSLayoutConstraintOrientation,
    NSSplitViewController, NSSplitViewItem, NSStackView, NSStackViewGravity, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSViewController, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowStyleMask,
    NSWindowTitleVisibility,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_browser::coordinator::SaveLevel;
use onyx_browser::{Controller, Event};
use onyx_core::model::SidebarSection;
use onyx_core::url_input::Navigation;
use onyx_settings::Registry as Settings;
use onyx_store::pages::PageCache;
use url::Url;
use uuid::Uuid;

pub use actions::Actions;
use address::AddressField;
pub(crate) use address::colored;

use crate::context::{AppContext, Typography, set_context};
use crate::features::favicons::Favicons;
use crate::features::hover_preview::Preview;
use crate::features::page_area::pages::Pages;
use crate::features::sidebar::Sidebar;
use crate::features::{FEATURES, WindowEvent, toasts};
use theme_look::Tone;

/// The engine list and the id of the search engine chosen in Settings (`bar.search_engine`, a
/// built-in or a custom one).
fn typed_engine() -> (onyx_history::EngineList, String) {
    // Text is typed in the key window; a private one may use its own engine.
    let private = browser().is_some_and(|b| b.kind != WindowKind::Normal);
    let (id, custom) = crate::context::context()
        .map(|cx| {
            let s = cx.settings.borrow();
            let engine = |k: &str| {
                s.value_json(k)
                    .and_then(|v| v.as_str().map(str::to_string))
                    .filter(|e| !e.is_empty())
            };
            (
                private
                    .then(|| engine("bar.private_search_engine"))
                    .flatten()
                    .or_else(|| engine("bar.search_engine"))
                    .unwrap_or_default(),
                s.value_json("search.custom_engines").unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    (
        onyx_history::search_sets(&onyx_history::UserEngine::parse_list(&custom)).0,
        id,
    )
}

/// Typed text as a navigation, with the chosen engine for searches. Every place that turns
/// typed text into a page or a search goes through this or [`typed_search_url`].
pub(crate) fn interpret_typed(text: &str) -> onyx_core::url_input::Navigation {
    let (engines, id) = typed_engine();
    onyx_browser::bar::interpret_typed(text, &engines, &id)
}

/// The chosen engine's URL for searching `text` (never opens it as an address).
pub(crate) fn typed_search_url(text: &str) -> Option<Url> {
    let (engines, id) = typed_engine();
    Url::parse(&engines.search_url_or_google(&id, text.trim())).ok()
}

thread_local! {
    /// Every open window: the one normal window (window sync is step 12) and any private ones.
    static BROWSERS: RefCell<Vec<Rc<Browser>>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

/// Normal, or private with its window number (its throwaway data store).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Normal,
    Private(u64),
}

/// Whether a window shares its tab list with the others (see `little_window::sync`).
/// Private windows are `Private`; a normal window is `Synced` unless opened unsynced.
pub use onyx_browser::windows::WindowKind as SyncKind;

/// Whether a window's tabs, snapshots, favicons and history may touch the disk.
/// Turns off AppKit's saved picture of `window` (about 14 MB of memory for a full-size one).
/// Onyx brings its own tabs back at launch, so the picture is never wanted.
pub(crate) fn skip_snapshot(window: &objc2_app_kit::NSWindow) {
    let sel = sel!(disableSnapshotRestoration);
    // SAFETY: respondsToSelector: and a void method without arguments, on the main thread.
    unsafe {
        let ok: bool = msg_send![window, respondsToSelector: sel];
        if ok {
            let _: () = msg_send![window, disableSnapshotRestoration];
        }
    }
}

pub fn persists(kind: WindowKind) -> bool {
    kind == WindowKind::Normal
}

/// The open window numbered `id`, if it is still open.
pub fn find(id: u64) -> Option<Rc<Browser>> {
    windows().into_iter().find(|b| b.id == id)
}

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};

static MODAL_VIOLATIONS: AtomicU64 = AtomicU64::new(0);
static MODAL_PROBES: AtomicU64 = AtomicU64::new(0);
static MODAL_PROBE: AtomicBool = AtomicBool::new(false);

/// True when nothing holds `b`'s controller (so a menu or dialog running its own event loop
/// cannot make a callback panic with "already borrowed").
pub(crate) fn is_unborrowed(b: &Browser) -> bool {
    b.controller.try_borrow_mut().is_ok()
}

/// Debug builds and the self-test: records a failure when a nested-loop menu or dialog is about
/// to open while `b`'s controller is borrowed.
pub(crate) fn assert_unborrowed(b: &Browser, what: &str) -> bool {
    let ok = is_unborrowed(b);
    if !ok && (cfg!(debug_assertions) || crate::features::self_test::instant()) {
        MODAL_VIOLATIONS.fetch_add(1, AtomicOrdering::SeqCst);
        eprintln!(
            "onyx: {what} opened while the controller was borrowed (a callback in its loop would panic)"
        );
    }
    ok
}

/// [`assert_unborrowed`] for every window: the call before any menu or dialog's own loop.
pub(crate) fn assert_modal_ok(what: &str) {
    for b in windows() {
        assert_unborrowed(&b, what);
    }
    if MODAL_PROBE.load(AtomicOrdering::SeqCst) {
        MODAL_PROBES.fetch_add(1, AtomicOrdering::SeqCst);
    }
}

/// Self-test: while on, menus are checked but not shown (a shown menu would block the run).
pub(crate) fn set_modal_probe(on: bool) {
    MODAL_PROBE.store(on, AtomicOrdering::SeqCst);
}

/// (menus checked while probing, times one opened with the controller borrowed).
pub(crate) fn modal_counts() -> (u64, u64) {
    (
        MODAL_PROBES.load(AtomicOrdering::SeqCst),
        MODAL_VIOLATIONS.load(AtomicOrdering::SeqCst),
    )
}

/// Shows `menu` at `at` in `view` (its own event loop), after the borrow check. Returns false
/// when it was only probed.
pub(crate) fn pop_up_at(
    menu: &objc2_app_kit::NSMenu,
    at: NSPoint,
    view: &objc2_app_kit::NSView,
) -> bool {
    assert_modal_ok("a menu");
    if MODAL_PROBE.load(AtomicOrdering::SeqCst) {
        return false;
    }
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(view))
}

/// Every open window.
pub fn windows() -> Vec<Rc<Browser>> {
    BROWSERS.with(|b| b.borrow().clone())
}

#[cfg(debug_assertions)]
thread_local! {
    /// Debug builds: the window `browser()` answers with, set by `ONYX_DEBUG_SCRIPT`'s `front`
    /// step, because an offscreen test instance never has a key window.
    static DEBUG_FRONT: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Debug builds: makes window `id` the front window for menu actions (`None` to undo).
#[cfg(debug_assertions)]
pub fn debug_set_front(id: Option<u64>) {
    DEBUG_FRONT.set(id);
}

/// The front window: the key window, else the normal one. Menu actions and clicks go here.
pub fn browser() -> Option<Rc<Browser>> {
    #[cfg(debug_assertions)]
    if let Some(b) = DEBUG_FRONT.get().and_then(find) {
        return Some(b);
    }
    let all = windows();
    all.iter()
        .find(|b| b.window.isKeyWindow())
        // The command bar is a floating panel: while it has the keyboard, its own window counts.
        .or_else(|| {
            crate::features::command_bar::owner_window()
                .and_then(|id| all.iter().find(|b| b.id == id))
        })
        .or_else(|| all.iter().find(|b| b.kind == WindowKind::Normal))
        .or_else(|| all.first())
        .cloned()
}

/// The window and tab whose live page draws in `view` (a page's context menu names its view).
pub(crate) fn owner_of_view(view: &objc2_web_kit::WKWebView) -> Option<(Rc<Browser>, Uuid)> {
    windows().into_iter().find_map(|b| {
        let tab = b.pages.borrow().tab_of_view(view)?;
        Some((b, tab))
    })
}

/// The window whose context `cx` is.
pub fn for_context(cx: &AppContext) -> Option<Rc<Browser>> {
    windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx))
}

/// How the sidebar sits in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChromeMode {
    Docked,
    Hidden,
    /// Shown over the page while compact mode reveals it.
    Overlay,
}

/// Docks, hides or reveals the sidebar of `cx`'s window. Onyx has no separate toolbar: the
/// sidebar holds navigation and the address field.
// shortcut: `Overlay` un-collapses the sidebar, so the page narrows while it shows; a true
// floating overlay needs the sidebar out of the split view controller.
pub fn set_chrome(cx: &AppContext, sidebar: ChromeMode, animate: bool) {
    let Some(b) = for_context(cx) else {
        return;
    };
    let item = b.side.clone();
    let collapse = sidebar == ChromeMode::Hidden;
    if item.isCollapsed() != collapse {
        if animate {
            use objc2_app_kit::NSAnimatablePropertyContainer;
            item.animator().setCollapsed(collapse);
        } else {
            item.setCollapsed(collapse);
        }
    }
    b.sidebar.view().setAccessibilityHidden(collapse);
    b.update_insets();
}
pub use crate::features::shell::open_window;

/// The web address inside a `.webloc` (a plist with a `URL` key) or `.url` (`URL=` in an
/// `[InternetShortcut]` section); only http and https, never a script or another file.
pub(crate) fn shortcut_target(path: &std::path::Path) -> Option<Url> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    // A real, small file only: a pipe or a huge file must not freeze the window.
    if !matches!(ext.as_str(), "webloc" | "inetloc" | "url")
        || !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024)
    {
        return None;
    }
    let text = std::fs::read(path).ok()?;
    let raw = if ext != "url" {
        // macOS reads both the XML and the binary plist forms Safari and Finder write.
        use objc2_foundation::{NSDictionary, NSString};
        let file = NSString::from_str(path.to_str()?);
        // SAFETY: a class method on NSDictionary with a path string; it returns nil on failure.
        let dict: Option<objc2::rc::Retained<NSDictionary<NSString, objc2::runtime::AnyObject>>> = unsafe {
            objc2::msg_send![objc2::class!(NSDictionary), dictionaryWithContentsOfFile: &*file]
        };
        let value = dict?.objectForKey(&NSString::from_str("URL"))?;
        value.downcast::<NSString>().ok()?.to_string()
    } else {
        String::from_utf8_lossy(&text)
            .lines()
            .find_map(|l| l.trim().strip_prefix("URL=").map(str::to_owned))?
    };
    Url::parse(raw.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
}
pub(crate) use layout::set_test_lights_spread;

/// The normal window: URLs from the system, favicons and the save check go here.
pub fn normal() -> Option<Rc<Browser>> {
    windows().into_iter().find(|b| b.kind == WindowKind::Normal)
}

/// Where a link from another app goes: the frontmost normal window (not the oldest one, which
/// may be on another desktop), else `normal()`.
pub fn front_normal() -> Option<Rc<Browser>> {
    let list = windows();
    let ordered = MainThreadMarker::new().map(|mtm| {
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        // SAFETY: a public NSApplication property getter (windows, front to back), on the main thread.
        let all: Retained<objc2_foundation::NSArray<objc2_app_kit::NSWindow>> =
            unsafe { msg_send![&*app, orderedWindows] };
        all
    });
    ordered
        .into_iter()
        .flat_map(|o| o.iter().collect::<Vec<_>>())
        .find_map(|w| {
            list.iter()
                .find(|b| b.kind == WindowKind::Normal && std::ptr::eq(&*b.window, &*w))
                .cloned()
        })
        .or_else(normal)
}

/// What `Browser::open` needs besides the main-thread marker.
pub struct Launch {
    pub typography: Typography,
    pub settings: Settings,
    pub data_dir: PathBuf,
    pub controller: Rc<RefCell<Controller>>,
    pub cache: PageCache,
    pub saving_level: SaveLevel,
    pub favicons: Favicons,
    pub preview_delay_ms: u64,
    pub kind: WindowKind,
    pub sync: SyncKind,
}

pub struct Browser {
    /// This window's number, for callbacks that must come back to it (see [`find`]).
    pub(crate) id: u64,
    pub(crate) kind: WindowKind,
    pub(crate) sync: SyncKind,
    pub(crate) cx: Rc<AppContext>,
    pub(crate) window: Retained<NSWindow>,
    pub(crate) pages: RefCell<Pages>,
    /// Holds the shown web view, the snapshot cover and the overlays.
    pub(crate) content: Retained<NSView>,
    /// The tab's last snapshot, shown until its live page first paints.
    pub(crate) cover: Retained<crate::features::pager::picture::PictureView>,
    pub(crate) covering: Cell<Option<Uuid>>,
    /// Bumped whenever the cover changes, so a late timer or fade of an older one does nothing.
    pub(crate) cover_gen: Cell<u64>,
    /// Empty pages made ahead of time for the neighbour spaces' profiles (see `page_area`).
    pub(crate) spares: RefCell<Vec<crate::features::page_area::Spare>>,
    /// The newest hide of each tab, so a late detach from an older hide is ignored.
    pub(crate) hides: RefCell<HashMap<Uuid, u64>>,
    /// Per tab, how many loads and address changes it has had, and the count (with the page's
    /// scroll, wheel, key and click count) its saved picture was taken at: equal means the
    /// picture is still current and a hide doesn't take another.
    pub(crate) snap_events: RefCell<HashMap<Uuid, u64>>,
    pub(crate) snap_marks: RefCell<HashMap<Uuid, crate::features::page_area::SnapMark>>,
    /// Per tab, the scroll place and page height its saved picture shows, so a woken page is
    /// revealed only once it has the same (kept while the app runs).
    pub(crate) snap_geom: RefCell<HashMap<Uuid, (f64, f64)>>,
    /// The picture of the sleeping tab the pointer is on, decoded before the click (one only,
    /// dropped after 5 s).
    /// Bumped by each predecode, so only the newest one's 5 s timer drops the picture.
    pub(crate) predecode_gen: Cell<u64>,
    pub(crate) predecoded: RefCell<Option<(Uuid, Retained<objc2_app_kit::NSImage>)>>,
    pub(crate) actions: Retained<Actions>,
    pub(crate) field: Retained<AddressField>,
    pub(crate) back: Retained<NSButton>,
    pub(crate) forward: Retained<NSButton>,
    pub(crate) reload: Retained<NSButton>,
    /// The address field's rounded background; brighter while editing.
    pub(crate) pill: Retained<objc2_app_kit::NSBox>,
    pub(crate) backdrop: Retained<look::Backdrop>,
    pub(crate) notice: Retained<NSTextField>,
    pub(crate) error: Retained<NSStackView>,
    pub(crate) error_reason: Retained<NSTextField>,
    pub(crate) banner: Retained<NSTextField>,
    pub(crate) toast: Retained<NSTextField>,
    pub(crate) split: Retained<NSSplitViewController>,
    /// The sidebar's item in `split` (first or last, by the layout's side).
    pub(crate) side: Retained<NSSplitViewItem>,
    /// The top toolbar of the `sidebar_toolbar` layout; in the window only in that mode.
    pub(crate) toolbar: Retained<NSStackView>,
    /// The mode last applied, the width the layout wants and whether we are moving the divider.
    pub(crate) layout_mode: Cell<Option<onyx_core::layout::LayoutMode>>,
    /// The tab layout last applied, and the toolbar's top edge (below the tab strip when shown).
    pub(crate) layout_tabs: Cell<Option<onyx_core::layout::TabLayout>>,
    pub(crate) toolbar_top: RefCell<Option<Retained<objc2_app_kit::NSLayoutConstraint>>>,
    pub(crate) width_wanted: Cell<f64>,
    pub(crate) applying_width: Cell<bool>,
    pub(crate) width_saved: Cell<u64>,
    /// Whether the last applied layout wanted the sidebar hidden, so a layout change that
    /// leaves that alone doesn't re-dock a sidebar the user hid by hand.
    pub(crate) layout_hidden: Cell<bool>,
    /// The split view's width at the last resize notice: a change means the window was resized.
    pub(crate) split_width: Cell<f64>,
    /// Whether the sidebar was hidden at the last resize notice (see `note_collapse`).
    pub(crate) was_collapsed: Cell<bool>,
    /// The split view's resize observer, removed when the window's `Browser` goes.
    pub(crate) drag_observer: RefCell<Option<layout::DragObserver>>,
    /// The top row's frame observers (for "More"), removed with the window.
    pub(crate) top_row_observers: RefCell<Vec<layout::DragObserver>>,
    pub(crate) sidebar: Sidebar,
    pub(crate) favicons: Rc<Favicons>,
    pub(crate) preview: Preview,
    pub(crate) controller: Rc<RefCell<Controller>>,
    /// The shown tab's URL, for the address field.
    pub(crate) current: RefCell<Option<Url>>,
    /// Cmd-T was pressed: the next address entered opens a new tab.
    pub(crate) new_tab: Cell<bool>,
    pub(crate) failed: RefCell<Option<Url>>,
    pub(crate) warmed: Cell<bool>,
    /// A feature's view shown in place of a single web view (see `Feature::page_content`).
    pub(crate) hosted: RefCell<Option<Retained<NSView>>>,
}

impl Browser {
    pub fn open(mtm: MainThreadMarker, launch: Launch) -> Rc<Browser> {
        let Launch {
            typography,
            settings,
            data_dir,
            controller,
            cache,
            saving_level,
            favicons,
            preview_delay_ms,
            kind,
            sync,
        } = launch;
        // The first window makes the one app-wide memory coordinator at the saved level.
        let _ = crate::features::sleeper::with(saving_level, |_| ());
        let actions = Actions::new(mtm);
        let target: &AnyObject = &actions;
        let button = |symbol: &NSString, label: &NSString, action| {
            let image =
                NSImage::imageWithSystemSymbolName_accessibilityDescription(symbol, Some(label))
                    .expect("SF Symbol exists");
            // Nook's 15 pt symbol.
            let image = image
                .imageWithSymbolConfiguration(
                    &objc2_app_kit::NSImageSymbolConfiguration::configurationWithPointSize_weight(
                        crate::features::sidebar::hover_box::SYMBOL,
                        // SAFETY: an immutable extern static.
                        unsafe { objc2_app_kit::NSFontWeightRegular },
                    ),
                )
                .unwrap_or(image);
            // SAFETY: `Actions` implements the action selector and outlives the button.
            let b = unsafe {
                NSButton::buttonWithImage_target_action(&image, Some(target), Some(action), mtm)
            };
            b.setBordered(false);
            b.setContentTintColor(Some(&look::color(Tone::Ink2)));
            b.setAccessibilityLabel(Some(label));
            for (anchor, size) in [
                (b.widthAnchor(), crate::features::sidebar::hover_box::BUTTON),
                (
                    b.heightAnchor(),
                    crate::features::sidebar::hover_box::BUTTON,
                ),
            ] {
                anchor.constraintEqualToConstant(size).setActive(true);
            }
            b
        };
        let back = button(ns_string!("arrow.left"), ns_string!("Back"), sel!(goBack:));
        let forward = button(
            ns_string!("arrow.right"),
            ns_string!("Forward"),
            sel!(goForward:),
        );
        let reload = button(
            ns_string!("arrow.clockwise"),
            ns_string!("Reload"),
            sel!(reload:),
        );
        back.setEnabled(false);
        forward.setEnabled(false);

        let field = AddressField::new(mtm);
        typography.set_role_font(
            &field,
            onyx_core::fonts::Role::UrlBar,
            Text::Body,
            Weight::Regular,
        );
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setTextColor(Some(&look::color(Tone::Ink)));
        // The pill brightens while editing instead of a square focus ring.
        field.setFocusRingType(NSFocusRingType::None);
        field.setPlaceholderAttributedString(Some(&address::colored(
            "Search or enter address",
            &typography.font_for(onyx_core::fonts::Role::UrlBar, Text::Body, Weight::Regular),
            &look::color(Tone::Ink3),
        )));
        field.setAccessibilityLabel(Some(ns_string!("Address")));
        // SAFETY: as for the buttons.
        unsafe {
            field.setTarget(Some(target));
            field.setAction(Some(sel!(addressEntered:)));
        }
        let pill = look::rounded_box(mtm, &look::color(Tone::Glass), 10.0, NSSize::new(10.0, 8.0));
        pill.setContentView(Some(&field));
        // One line, and the pill keeps its height; the tab list takes the sidebar's slack.
        field.setUsesSingleLineMode(true);
        field.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
        // Long titles truncate instead of widening the sidebar.
        field.setContentCompressionResistancePriority_forOrientation(
            250.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        pill.heightAnchor()
            .constraintEqualToConstant(34.0)
            .setActive(true);

        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1280.0, 800.0));
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;
        // The page sits on the gradient, inset by the gap (the split's divider is the left one).
        let holder = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let gap = look::GAP;
        let content = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(
                NSPoint::new(0.0, gap),
                NSSize::new(frame.size.width - gap, frame.size.height - 2.0 * gap),
            ),
        );
        content.setAutoresizingMask(fill);
        look::round_corners(&content, look::PAGE_RADIUS);
        holder.addSubview(&content);
        let paper = look::rounded_box(mtm, &NSColor::textBackgroundColor(), 0.0, NSSize::ZERO);
        paper.setFrame(content.bounds());
        paper.setAutoresizingMask(fill);
        content.addSubview(&paper);
        // Web views go below the cover; the overlays added after it sit above both.
        let cover = crate::features::pager::picture::PictureView::new(mtm);
        cover.setAccessibilityRole(Some(ns_string!("AXImage")));
        cover.setFrame(frame);
        cover.setAutoresizingMask(fill);
        cover.setAccessibilityLabel(Some(ns_string!("Page preview")));
        cover.setHidden(true);
        content.addSubview(&cover);

        let heading = NSTextField::labelWithString(ns_string!("Can't open this page"), mtm);
        heading.setFont(Some(&typography.font(Text::Heading, Weight::Bold)));
        let error_reason = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
        error_reason.setFont(Some(&typography.font(Text::Body, Weight::Regular)));
        error_reason.setPreferredMaxLayoutWidth(480.0);
        // SAFETY: as for the toolbar buttons.
        let try_again = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!("Try again"),
                Some(target),
                Some(sel!(tryAgain:)),
                mtm,
            )
        };
        try_again.setFont(Some(&typography.font(Text::Body, Weight::Regular)));
        let error = NSStackView::new(mtm);
        error.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        error.setAlignment(NSLayoutAttribute::CenterX);
        error.setSpacing(12.0);
        for view in [&*heading as &NSView, &error_reason, &try_again] {
            error.addView_inGravity(view, NSStackViewGravity::Center);
        }
        error.setHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
        error.setFrame(frame);
        error.setAutoresizingMask(fill);
        error.setHidden(true);
        content.addSubview(&error);

        let toasts::Banners {
            notice,
            banner,
            toast,
        } = toasts::add_banners(mtm, &typography, &content);

        let id = NEXT_ID.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        favicons.set_owner(id);
        let favicons = Rc::new(favicons);
        let sidebar = Sidebar::new(
            mtm,
            controller.clone(),
            &typography,
            favicons.clone(),
            &[&*back as &NSView, &forward, &*reload],
            &pill,
        );
        let preview = Preview::new(mtm, &typography, preview_delay_ms);
        let pane = |view: &NSView| {
            let vc = NSViewController::new(mtm);
            vc.setView(view);
            vc
        };
        // A plain item, not `sidebarWithViewController`: that one paints its own material
        // over the space gradient.
        // The sidebar's content sits in a plain container, pinned left with a breakable right
        // edge: what the rows ask for never decides the sidebar's width (it once ranged from
        // 268 to 420 pt with the favourites and titles), and anything wider is clipped.
        let side_view = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(
                NSPoint::new(0.0, 0.0),
                NSSize::new(look::SIDEBAR_START, frame.size.height),
            ),
        );
        look::round_corners(&side_view, 0.0);
        let stack = sidebar.view();
        side_view.addSubview(&stack);
        stack.setTranslatesAutoresizingMaskIntoConstraints(false);
        stack
            .leadingAnchor()
            .constraintEqualToAnchor(&side_view.leadingAnchor())
            .setActive(true);
        stack
            .topAnchor()
            .constraintEqualToAnchor(&side_view.topAnchor())
            .setActive(true);
        stack
            .bottomAnchor()
            .constraintEqualToAnchor(&side_view.bottomAnchor())
            .setActive(true);
        let right = stack
            .trailingAnchor()
            .constraintEqualToAnchor(&side_view.trailingAnchor());
        right.setPriority(760.0);
        right.setActive(true);
        let side = NSSplitViewItem::splitViewItemWithViewController(&pane(&side_view));
        side.setMinimumThickness(onyx_core::layout::SIDEBAR_MIN);
        side.setPreferredThicknessFraction(0.0);
        side.setMaximumThickness(onyx_core::layout::SIDEBAR_MAX);
        side.setCanCollapse(true);
        let toolbar = NSStackView::new(mtm);
        toolbar.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        toolbar.setSpacing(6.0);
        toolbar.setAlignment(NSLayoutAttribute::CenterY);
        toolbar.setTranslatesAutoresizingMaskIntoConstraints(false);
        // The pill takes the toolbar's slack; the buttons keep their size.
        pill.setContentHuggingPriority_forOrientation(
            250.0,
            NSLayoutConstraintOrientation::Horizontal,
        );
        let split = NSSplitViewController::new(mtm);
        split.setSplitView(&look::GapSplitView::new(mtm));
        split.addSplitViewItem(&side);
        let page_item = NSSplitViewItem::splitViewItemWithViewController(&pane(&holder));
        page_item.setHoldingPriority(1.0);
        split.addSplitViewItem(&page_item);

        // Window blur, then the space gradient, then the sidebar and page.
        let root = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
        root.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
        root.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        root.setState(NSVisualEffectState::Active);
        let backdrop = look::Backdrop::new(mtm, frame);
        backdrop.setAutoresizingMask(fill);
        root.addSubview(&backdrop);
        let split_view = split.view();
        split_view.setFrame(frame);
        split_view.setAutoresizingMask(fill);
        root.addSubview(&split_view);

        // SAFETY: standard NSWindow initialiser on the main thread.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable
                    | NSWindowStyleMask::FullSizeContentView,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: the browser keeps the window alive; AppKit must not release it on close.
        unsafe { window.setReleasedWhenClosed(false) };
        skip_snapshot(&window);
        window.setTitle(if persists(kind) {
            ns_string!("Onyx")
        } else {
            ns_string!("Private")
        });
        // SAFETY: the delegate is weak; `Actions` lives as long as the browser.
        window.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*actions)));
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setTitlebarAppearsTransparent(true);
        window.setMovableByWindowBackground(true);
        window.setContentView(Some(&root));
        window.setContentSize(frame.size);
        window.center();

        let cx = Rc::new(AppContext {
            mtm,
            controller: controller.clone(),
            typography,
            data_dir,
            settings: RefCell::new(settings),
            window: window.clone(),
            content: content.clone(),
        });
        if persists(kind) && sync == SyncKind::Synced {
            set_context(cx.clone());
        }

        let this = Rc::new(Browser {
            id,
            kind,
            sync,
            cx,
            window,
            pages: RefCell::new(Pages::new(cache)),
            content,
            cover,
            covering: Cell::new(None),
            cover_gen: Cell::new(0),
            hides: RefCell::default(),
            snap_events: RefCell::default(),
            snap_marks: RefCell::default(),
            snap_geom: RefCell::default(),
            predecode_gen: Cell::new(0),
            predecoded: RefCell::default(),
            actions,
            field,
            back,
            forward,
            reload,
            pill,
            backdrop,
            notice,
            error,
            error_reason,
            banner,
            toast,
            split,
            side,
            toolbar,
            layout_mode: Cell::new(None),
            layout_tabs: Cell::new(None),
            toolbar_top: RefCell::new(None),
            width_wanted: Cell::new(f64::NAN),
            applying_width: Cell::new(false),
            width_saved: Cell::new(0),
            layout_hidden: Cell::new(false),
            split_width: Cell::new(0.0),
            was_collapsed: Cell::new(false),
            drag_observer: RefCell::new(None),
            top_row_observers: RefCell::new(Vec::new()),
            sidebar,
            favicons,
            preview,
            controller,
            current: RefCell::new(None),
            new_tab: Cell::new(false),
            failed: RefCell::new(None),
            warmed: Cell::new(false),
            hosted: RefCell::new(None),
            spares: RefCell::default(),
        });
        BROWSERS.with(|b| b.borrow_mut().push(this.clone()));
        this.install_features();
        this.send_window_event(WindowEvent::Opened);

        // Listeners run inside controller calls; defer so handlers can borrow the controller.
        let me = this.id;
        this.controller
            .borrow_mut()
            .subscribe(Box::new(move |event| {
                let switch = matches!(
                    event,
                    Event::SpaceChanged(_) | Event::SelectionChanged(_) | Event::TreeChanged
                );
                let event = event.clone();
                // A switch made at the lift of a swipe is built in run-loop turns of its own,
                // after the one that started the settle spring has handed the spring to the
                // render server; the rest of the main queue's work does not share its turn.
                if switch && crate::features::pager::is_moving() {
                    let serial = SWITCH_GEN.with(|g| {
                        // Only the newest `SelectionChanged` is built: it reads the model as
                        // it is, so the ones before it would build the same thing again.
                        if matches!(event, Event::SelectionChanged(_)) {
                            g.set(g.get() + 1);
                        }
                        g.get()
                    });
                    crate::later(2, move || deliver_when_still(me, event, serial));
                } else {
                    DispatchQueue::main().exec_async(move || {
                        if let Some(b) = crate::features::window::find(me) {
                            b.on_controller(event);
                        }
                    });
                }
            }));
        this.reload_sidebar();
        // First frame: the snapshot only; the web view comes on the next runloop turn.
        this.show_selected_gated(true);
        if persists(kind) {
            toasts::schedule_save_check();
        }

        crate::show_window(&this.window);
        // The split only honours a width once it is laid out: apply the saved layout (or the
        // defaults) now, the same way every launch.
        this.split.splitView().layoutSubtreeIfNeeded();
        this.apply_layout(&this.cx.settings.borrow());
        this.watch_sidebar_drag();
        this.watch_top_row();
        this.watch_active();
        this.watch_lights();
        // Once more after the first full layout pass, which can move the divider.
        let me = this.id;
        DispatchQueue::main().exec_async(move || {
            if let (Some(b), Some(cx)) = (find(me), crate::context::context()) {
                b.apply_layout(&cx.settings.borrow());
            }
        });
        this.focus_address();
        // Commit the first frame now, so the window is on screen before the web view is built.
        this.window.displayIfNeeded();
        if let Some(transaction) = objc2::runtime::AnyClass::get(c"CATransaction") {
            // SAFETY: +[CATransaction flush] is public QuartzCore API with no arguments.
            let () = unsafe { msg_send![transaction, flush] };
        }
        crate::report_first_frame();
        this
    }

    /// Runs each feature's `install`, then places its overlays, sidebar sections and toolbar items.
    fn install_features(&self) {
        let cx = &*self.cx;
        for f in FEATURES {
            f.install(cx);
            for view in f.overlays(cx) {
                view.setFrame(self.content.bounds());
                self.content.addSubview(&view);
            }
            for view in f.sidebar_sections(cx) {
                self.sidebar.add_section(&view);
            }
            for (id, view) in f.toolbar_items(cx) {
                self.sidebar.add_nav_item_as(id, &view);
            }
        }
        crate::features::customize::apply_toolbar(self);
        self.sidebar.drop_frame_constraints();
    }

    pub(crate) fn send_window_event(&self, event: WindowEvent) {
        for f in FEATURES {
            f.on_window_event(&self.cx, event);
        }
    }

    /// A window closed. A private window's pages, tab tree and data store go. A normal window
    /// goes from the list only when another normal window remains (the last one stays, as it
    /// always has, so URLs sent to a closed Onyx still have somewhere to land).
    pub(crate) fn closed(&self) {
        self.send_window_event(WindowEvent::WillClose);
        crate::features::shell::recent::window_closed(self);
        if persists(self.kind) {
            let others = windows()
                .iter()
                .any(|w| persists(w.kind) && !std::ptr::eq(&**w, self));
            if others {
                self.flush_pages();
                BROWSERS.with(|b| b.borrow_mut().retain(|w| !std::ptr::eq(&**w, self)));
                // The app's context was this window's: it passes to another synced one, or
                // every lookup by context would find a window that no longer exists.
                if crate::context::context().is_some_and(|c| Rc::ptr_eq(&c, &self.cx))
                    && let Some(next) = windows()
                        .into_iter()
                        .find(|w| persists(w.kind) && w.sync == SyncKind::Synced)
                {
                    set_context(next.cx.clone());
                }
            }
            return;
        }
        // Collected first: the borrow in the `for` header would last through the loop body.
        let ids = self.pages.borrow().ids();
        for id in ids {
            if let Some(page) = self.pages.borrow_mut().drop_closed(id) {
                page.ns_view().removeFromSuperview();
            }
            for f in FEATURES {
                f.on_tab_closed(&self.cx, id);
            }
        }
        if let WindowKind::Private(n) = self.kind {
            crate::features::spaces::data_stores().drop_private(n);
        }
        BROWSERS.with(|b| b.borrow_mut().retain(|w| !std::ptr::eq(&**w, self)));
    }

    /// Saves every awake page's history (a window is going while the app keeps running).
    fn flush_pages(&self) {
        self.pages.borrow().save_all_states();
    }

    pub fn actions(&self) -> &Actions {
        &self.actions
    }

    pub fn context(&self) -> &AppContext {
        &self.cx
    }

    /// Opens URLs from the system or a forwarding launch, each in a new tab.
    pub fn open_urls(&self, urls: &[String]) {
        // Web links go to the features first (the Little window takes them if the user chose
        // that); the rest, and any a feature leaves, open as tabs.
        let web: Vec<Url> = urls
            .iter()
            .filter_map(|s| Url::parse(s).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .collect();
        let taken = !web.is_empty() && FEATURES.iter().any(|f| f.on_external_urls(&self.cx, &web));
        if taken && web.len() == urls.len() {
            return; // a panel took them all: leave the main window where it is
        }
        for s in urls {
            if taken && Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
                continue;
            }
            // A Word, Markdown or RTF file becomes a new doc.
            if let Some(path) = Url::parse(s)
                .ok()
                .filter(|u| u.scheme() == "file")
                .and_then(|u| u.to_file_path().ok())
                && crate::features::docs::ENABLED
                && crate::features::docs::word::open_file(&path)
            {
                continue;
            }
            // A PDF from Finder opens in the viewer, in a tab of its own.
            if let Ok(u) = Url::parse(s)
                && crate::features::pdf::is_pdf_file(&u)
            {
                self.open_tab(u);
                continue;
            }
            // A local page another app opens (a dashboard's "board.html"): open the file itself.
            // A link file (.webloc from Safari or Finder, .url from Windows): open the link inside.
            if let Some(target) = Url::parse(s)
                .ok()
                .filter(|u| u.scheme() == "file")
                .and_then(|u| u.to_file_path().ok())
                .and_then(|p| shortcut_target(&p))
            {
                if !crate::features::new_tab_request(&self.cx, &target) {
                    self.open_tab(target);
                }
                continue;
            }
            // A link file whose link is missing or not a web address is refused, not opened.
            if Url::parse(s)
                .ok()
                .filter(|u| u.scheme() == "file")
                .is_some_and(|u| {
                    let p = u.path().to_ascii_lowercase();
                    p.ends_with(".webloc") || p.ends_with(".inetloc") || p.ends_with(".url")
                })
            {
                self.toast("That link file has no web address Onyx can open.");
                continue;
            }
            if let Ok(u) = Url::parse(s)
                && u.scheme() == "file"
                && u.to_file_path().is_ok_and(|p| p.is_file())
            {
                if !crate::features::new_tab_request(&self.cx, &u) {
                    self.open_tab(u);
                }
                continue;
            }
            if Url::parse(s).is_ok_and(|u| u.scheme() == "onyx") {
                crate::features::command_bar::url_command::handle(self, s);
                continue;
            }
            match interpret_typed(s) {
                Navigation::Go(u)
                    if crate::features::privacy::page_files::view_source_of(self, &u) => {}
                Navigation::Go(u) | Navigation::Search(u) => {
                    if !crate::features::new_tab_request(&self.cx, &u) {
                        self.open_tab(u);
                    }
                }
                Navigation::Refused(r) => eprintln!("onyx: refused to open {s:?}: {r:?}"),
            }
        }
        crate::show_window(&self.window);
    }

    pub(crate) fn open_tab(&self, url: Url) {
        let open = crate::features::spaces::duplicates::already_open(self, &url);
        let result = self
            .controller
            .borrow_mut()
            .new_tab(url, "", SidebarSection::Tabs);
        match result {
            Ok(()) => crate::features::spaces::duplicates::announce(self, open),
            Err(e) => eprintln!("onyx: couldn't open a tab: {e}"),
        }
    }

    /// Writes any pending save and every awake tab's history now; called on quit.
    pub fn flush(&self) {
        self.pages.borrow().save_all_states();
        self.controller.borrow().flush();
        for f in FEATURES {
            f.on_quit(&self.cx);
        }
    }

    fn on_controller(&self, event: Event) {
        self.handle_controller(event, false);
    }

    /// `on_controller`; `split` builds a selection change in two run-loop turns (the sidebar,
    /// then the page), for the one a swipe's lift made, so a swipe that starts in between
    /// waits for half of it.
    fn handle_controller(&self, event: Event, split: bool) {
        let kind = match event {
            Event::SpaceChanged(_) => "space changed",
            Event::SelectionChanged(_) => "selection changed",
            Event::TreeChanged => "tree changed",
            _ => "other",
        };
        if matches!(event, Event::TreeChanged | Event::StoreChanged { .. }) {
            crate::features::sleeper::tree_changed();
        }
        for (i, f) in FEATURES.iter().enumerate() {
            let t = std::time::Instant::now();
            f.on_controller_event(&self.cx, &event);
            if split {
                crate::features::pager::note_piece(
                    &format!("{kind}: feature {i}"),
                    t.elapsed().as_secs_f64() * 1000.0,
                );
            }
        }
        match event {
            Event::SpaceChanged(_) => self.preview.end(),
            Event::TreeChanged | Event::SelectionChanged(_) => self.validate_hover(),
            _ => {}
        }
        match event {
            // (A tree change that arrives while a swipe moves, such as the title of the page its
            // lift just opened, redraws the sidebar in two turns like the switch itself.)
            Event::TreeChanged if split => {
                self.reload_sidebar_split();
                self.drop_closed_pages();
            }
            Event::TreeChanged => {
                self.reload_sidebar();
                self.drop_closed_pages();
            }
            // A switch always emits `SelectionChanged` right after, which reloads the sidebar:
            // reloading here too would build the whole outline twice.
            Event::SpaceChanged(_) => {
                let t = std::time::Instant::now();
                self.drop_closed_pages();
                if split {
                    crate::features::pager::note_piece(
                        "space changed: drop closed pages",
                        t.elapsed().as_secs_f64() * 1000.0,
                    );
                }
            }
            Event::SelectionChanged(_) if split => {
                let t = std::time::Instant::now();
                self.reload_sidebar_split();
                crate::features::pager::note_piece(
                    "selection changed: sidebar (without space buttons)",
                    t.elapsed().as_secs_f64() * 1000.0,
                );
                let me = self.id;
                crate::later(3, move || {
                    if let Some(b) = find(me) {
                        let t = std::time::Instant::now();
                        b.show_selected_gated(false);
                        crate::features::pager::note_switch_work(
                            t.elapsed().as_secs_f64() * 1000.0,
                        );
                        crate::features::pager::note_piece(
                            "selection changed: show the page",
                            t.elapsed().as_secs_f64() * 1000.0,
                        );
                    }
                });
            }
            Event::SelectionChanged(_) => {
                crate::features::page_area::pre_pieces_clear();
                let t = std::time::Instant::now();
                // Within one space only the old and new tab's rows change: those are redrawn now,
                // the rest of the sidebar in a later turn (the click's turn stays short).
                let (old, new) = (self.shown(), self.controller.borrow().selected());
                let same_space = old.zip(new).is_some_and(|(o, n)| {
                    let c = self.controller.borrow();
                    c.tree().space_id_of(o) == c.tree().space_id_of(n)
                });
                let fast = same_space && new.is_some_and(|n| self.sidebar.move_selection(n));
                if fast {
                    crate::features::page_area::pre_piece("select row", t);
                    let me = self.id;
                    // The two rows (a sleeping tab is drawn faded, an awake one has its moon
                    // button) a frame later, the rest of the sidebar after them.
                    crate::later(20, move || {
                        if let Some(b) = find(me) {
                            for id in [old, new].into_iter().flatten() {
                                b.sidebar.reload_row(id);
                            }
                        }
                    });
                    crate::later(80, move || {
                        if let Some(b) = find(me) {
                            b.reload_sidebar();
                        }
                    });
                } else {
                    self.reload_sidebar();
                }
                crate::features::page_area::pre_piece("reload_sidebar", t);
                self.show_selected_gated(false);
            }
            // The save check hides the banner again once a write succeeds.
            Event::SaveFailed(e) => {
                eprintln!("onyx: saving tabs failed: {e}");
                self.banner.setHidden(false);
            }
            Event::Notice(message) => self.toast(&message),
            // The tab's page belongs to the old profile's store: drop it, and make it again
            // (lazily, at its URL) in the new one.
            Event::StoreChanged { item, .. } => {
                let shown = self.shown() == Some(item);
                if let Some(page) = self.pages.borrow_mut().discard(item) {
                    page.ns_view().removeFromSuperview();
                }
                if shown {
                    self.show_selected_gated(false);
                }
            }
            Event::LastTabClosed(space) => {
                if self.controller.borrow().current_space() == space {
                    if self.controller.borrow().prefs().close_window_when_empty {
                        self.window.performClose(None);
                    } else {
                        self.begin_new_tab();
                    }
                }
            }
        }
    }

    /// Redraws the sidebar and repaints the backdrop in the current space's accent.
    /// `reload_sidebar` with the space buttons redrawn in a turn after the rest.
    fn reload_sidebar_split(&self) {
        self.sidebar.reload_top();
        self.backdrop.set_accent(&self.accent_hex());
        let me = self.id;
        crate::later(2, move || {
            let Some(b) = find(me) else { return };
            let t = std::time::Instant::now();
            b.sidebar.reload_outline();
            crate::features::pager::note_piece("outline", t.elapsed().as_secs_f64() * 1000.0);
            crate::later(2, move || {
                if let Some(b) = find(me) {
                    let t = std::time::Instant::now();
                    b.sidebar.reload_bottom();
                    crate::features::pager::note_piece(
                        "space buttons",
                        t.elapsed().as_secs_f64() * 1000.0,
                    );
                }
            });
        });
    }

    /// The current space's accent.
    fn accent_hex(&self) -> String {
        let c = self.controller.borrow();
        c.tree()
            .space(c.current_space())
            .map(|s| s.accent_hex.clone())
            .unwrap_or_default()
    }

    fn reload_sidebar(&self) {
        self.sidebar.reload();
        let accent = {
            let c = self.controller.borrow();
            c.tree()
                .space(c.current_space())
                .map(|s| s.accent_hex.clone())
                .unwrap_or_default()
        };
        self.backdrop.set_accent(&accent);
    }

    pub fn favicons(&self) -> &Favicons {
        &self.favicons
    }

    pub(crate) fn shown(&self) -> Option<Uuid> {
        self.pages.borrow().shown()
    }

    pub(crate) fn shown_page(&self) -> Option<Rc<onyx_engine_webkit::WebKitPage>> {
        let pages = self.pages.borrow();
        pages.shown().and_then(|id| pages.get(id))
    }

    pub(crate) fn close_tab(&self) {
        let selected = self.controller.borrow().selected();
        // Pinned tabs and favourites follow the pinned close behaviour (Zen's Cmd-W).
        if let Some(id) = selected.filter(|&id| {
            self.controller.borrow().tree().scope(id) == onyx_core::model::Scope::Synced
        }) {
            let unloaded = self.pages.borrow().get(id).is_none();
            let outcomes = self
                .controller
                .borrow_mut()
                .close_with_shortcut(id, unloaded);
            self.perform_close_outcomes(outcomes);
            return;
        }
        let closed = self.controller.borrow_mut().close_selected();
        if closed.is_none() {
            self.window.performClose(None);
        }
    }

    pub(crate) fn focus_address(&self) {
        self.window.makeFirstResponder(Some(&self.field));
    }
}

thread_local! {
    /// Counts the `SelectionChanged` events held back while a swipe moves.
    static SWITCH_GEN: Cell<u64> = const { Cell::new(0) };
    /// When the last held-back event was handed over.
    static LAST_DELIVERY: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
}

/// Hands `event` to window `me`, but not while fingers are on the pager: the sidebar and page
/// of a switch it just made are hidden under the strip until it lands, so building them waits
/// for the fingers to lift rather than costing frames of the next swipe. Held-back events are
/// handed over at least 10 ms apart, each in a turn of its own, and a `SelectionChanged` that a
/// newer one has replaced is dropped.
fn deliver_when_still(me: u64, event: Event, serial: u64) {
    if crate::features::pager::is_dragging() {
        return crate::later(8, move || deliver_when_still(me, event, serial));
    }
    let wait = LAST_DELIVERY
        .with(|l| l.get())
        .map(|t| std::time::Duration::from_millis(10).saturating_sub(t.elapsed()))
        .filter(|d| !d.is_zero());
    if let Some(wait) = wait {
        return crate::later(wait.as_millis() as u64 + 1, move || {
            deliver_when_still(me, event, serial)
        });
    }
    LAST_DELIVERY.with(|l| l.set(Some(std::time::Instant::now())));
    let stale =
        matches!(event, Event::SelectionChanged(_)) && SWITCH_GEN.with(|g| g.get()) != serial;
    if let Some(b) = crate::features::window::find(me) {
        let built = matches!(event, Event::SelectionChanged(_));
        if !stale {
            let t = std::time::Instant::now();
            b.handle_controller(event, true);
            crate::features::pager::note_switch_work(t.elapsed().as_secs_f64() * 1000.0);
        }
        if built {
            crate::features::pager::commit_built();
        }
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::shortcut_target;

    #[test]
    fn reads_webloc_and_url_files_and_refuses_other_schemes() {
        let d = tempfile::tempdir().unwrap();
        let w = d.path().join("a.webloc");
        std::fs::write(&w, r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>URL</key><string>https://example.com/x</string></dict></plist>"#).unwrap();
        assert_eq!(
            shortcut_target(&w).unwrap().as_str(),
            "https://example.com/x"
        );
        let u = d.path().join("b.url");
        std::fs::write(&u, "[InternetShortcut]\r\nURL=https://example.org/\r\n").unwrap();
        assert_eq!(
            shortcut_target(&u).unwrap().as_str(),
            "https://example.org/"
        );
        let bad = d.path().join("c.url");
        std::fs::write(&bad, "[InternetShortcut]\nURL=javascript:alert(1)\n").unwrap();
        assert!(shortcut_target(&bad).is_none());
        assert!(shortcut_target(&d.path().join("page.html")).is_none());
    }
}
