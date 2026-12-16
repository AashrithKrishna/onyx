//! Step 5c: the swipe-left Library.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-5c.md`. Look: mockup section 3.
//!
//! A full-window overlay above the browser with a rail (History, Archive, Spaces, Downloads,
//! Boosts, Site rules) and the chosen section beside it. Cmd-Shift-L and "Show or hide Library"
//! toggle it; Esc and Back close it. Step 5b's pager drives a swipe with [`drag`] and
//! [`release`]; the decision rule and rubber band come from `onyx_core::library`.
//!
//! Rule: the Library never lists a private window's tabs or history. It reads only
//! `AppContext.controller` (the persistent one); a private controller keeps no archive
//! (`private_close_is_not_archived`) and private visits never reach `history.db`.
//! TODO(step 4): when private windows get their own controller in the app, never pass it here.

mod archive;
pub(crate) mod bookmarks;
mod boosts;
mod downloads;
mod history;
mod search;
mod media;
mod site_rules;
mod spaces;
mod style;
mod target;
mod text;

use std::cell::{Cell, RefCell};
use onyx_core::fonts::{Text, Weight};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, Message, sel};
use objc2_app_kit::{
    NSAppearanceCustomization,
    NSUserInterfaceItemIdentification,
    NSAccessibility, NSAccessibilityRadioButtonRole, NSAccessibilityTabGroupRole,
    NSAnimatablePropertyContainer, NSAnimationContext, NSAppearance, NSAppearanceNameDarkAqua,
    NSAutoresizingMaskOptions, NSBox, NSButton, NSCellImagePosition, NSEvent,
    NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSStackViewGravity, NSTableView,
    NSView, NSWorkspace,
};
use objc2_foundation::{NSIndexSet, NSPoint, NSString};
use onyx_browser::Event;
use onyx_core::library::{CloseCommand, CloseGesture, LibraryTab, opens, shown};
use onyx_core::pager::ScrollInput;
use uuid::Uuid;

use crate::context::{AppContext, context};
use crate::features::{Feature, MenuItem, WindowEvent};
use archive::ArchiveList;
use history::History;
use spaces::Spaces;
use style::{ink, shade};
use target::{Backdrop, Target};

pub struct Library;

pub static FEATURE: Library = Library;

const TOGGLE: &str = "library.toggle";
const RAIL_WIDTH: f64 = 96.0;
/// Where the Library-wide search field sits, and (plus its height) where the sections start.
const SEARCH_TOP: f64 = 14.0;
const DURATION: f64 = 0.25;

thread_local! {
    /// One Library per window, by window number: a second window (private, synced, Little)
    /// must not take over the first one's Library.
    static PANELS: RefCell<std::collections::HashMap<isize, Rc<Panel>>> = RefCell::new(std::collections::HashMap::new());
}

thread_local! {
    /// Where each window's Library goes in its content view (an empty hidden view, so the Library
    /// keeps its place in the stacking order when it is only built later), by window number.
    static SLOTS: RefCell<std::collections::HashMap<isize, Retained<NSView>>> = RefCell::new(std::collections::HashMap::new());
    /// The section the Library was showing when it was last thrown away.
    static LAST_TAB: Cell<LibraryTab> = const { Cell::new(LibraryTab::Spaces) };
    /// The Library has been pulled out by a swipe: that user keeps it built, so the next pull
    /// never waits for it.
    static PULLED: Cell<bool> = const { Cell::new(false) };
}

thread_local! {
    /// How many held scroll events the self-test's vertical swipe handed back to the list.
    static REPLAYED: Cell<usize> = const { Cell::new(0) };
}

/// Held scroll events replayed to the lists so far (for the self-test).
pub fn replayed() -> usize {
    REPLAYED.with(Cell::get)
}

/// The front window's Library if it has been built (any window's, if none is in front). The
/// Library is built the first time it is wanted: see [`ensure_panel`].
fn panel() -> Option<Rc<Panel>> {
    let front = crate::features::window::browser().map(|b| b.window.windowNumber());
    PANELS.with(|p| {
        let p = p.borrow();
        match front {
            Some(n) => p.get(&n).cloned(),
            None => p.values().next().cloned(),
        }
    })
}

/// The front window's Library, built now if this is the first time it is wanted.
fn ensure_panel() -> Option<Rc<Panel>> {
    if let Some(p) = panel() {
        return Some(p);
    }
    let b = crate::features::window::browser()?;
    let number = b.window.windowNumber();
    let slot = SLOTS.with(|s| s.borrow_mut().remove(&number))?;
    let p = Panel::new(&b.cx, &slot);
    slot.removeFromSuperview();
    PANELS.with(|m| m.borrow_mut().insert(number, p.clone()));
    Some(p)
}

/// Throws a shut Library away (unless it was pulled out by a swipe: see `PULLED`): its views,
/// tables and row data held tens of MB while hidden. It is built again the next time it is wanted (see [`ensure_panel`]), on the section it last
/// showed, and its place in the window's stacking order is kept.
fn drop_panel(p: &Panel) {
    if PULLED.with(Cell::get) {
        return;
    }
    let Some(host) = p.host() else { return };
    let Some(window) = p.root.window() else { return };
    let number = window.windowNumber();
    LAST_TAB.with(|t| t.set(p.tab.get()));
    let slot = NSView::new(MainThreadMarker::from(&*p.root));
    slot.setHidden(true);
    host.addSubview_positioned_relativeTo(&slot, objc2_app_kit::NSWindowOrderingMode::Above, Some(&p.root));
    // Before the views leave the window: these find their lists by their window.
    downloads::forget(&window);
    media::forget(&window);
    bookmarks::forget(&window);
    boosts::forget(&window);
    site_rules::forget(&window);
    p.root.removeFromSuperview();
    SLOTS.with(|m| m.borrow_mut().insert(number, slot));
    PANELS.with(|m| m.borrow_mut().remove(&number));
}

// MARK: - What other features call (5b's pager, menus)

pub fn is_open() -> bool {
    panel().is_some_and(|p| p.open.get())
}

/// Opens on `tab`, or on the section shown last.
pub fn open(tab: Option<LibraryTab>) {
    if let Some(p) = ensure_panel() {
        if let Some(tab) = tab {
            p.show_tab(tab);
        }
        p.reload();
        p.settle(true, 0.0);
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            crate::features::fonts::restyle::adopt_all(mtm);
        }
    }
}

/// Closes the Library and switches to `space`: the pager's own animated switch runs as the
/// Library slides away.
pub fn go_to_space(cx: &AppContext, space: Uuid) {
    close();
    let _ = cx.controller.borrow_mut().switch_space(space);
}

/// Self-test hook: a click on the empty part of space column `index` (the table's own action
/// with no row under the pointer). Answers the column's space.
pub fn test_click_empty(index: usize) -> Option<Uuid> {
    let p = ensure_panel()?;
    // Copied out first: the click switches spaces, which may rebuild the columns.
    let (table, space) = {
        let cols = p.spaces.columns.borrow();
        let col = cols.get(index)?;
        (col.table.clone(), col.space)
    };
    // SAFETY: the table's own action and target, as a click on empty space sends them.
    unsafe { table.sendAction_to(table.action(), table.target().as_deref()) };
    Some(space)
}

pub fn close() {
    if let Some(p) = panel() {
        p.settle(false, 0.0);
    }
    if let Some(b) = crate::features::window::browser() {
        b.focus_page();
    }
}

/// Self-test hook: types `query` into the Library-wide search and answers with what it found
/// (section, title), and whether the results (not the section) are what shows.
pub fn test_search(query: &str) -> Option<(Vec<(LibraryTab, String)>, bool)> {
    let p = ensure_panel()?;
    p.search.field.setStringValue(&NSString::from_str(query));
    p.search.refresh();
    let hits = search::last_hits().into_iter().map(|h| (h.tab, h.title)).collect();
    let showing = !p.search.results.isHidden()
        && p.bodies.iter().all(|(_, v)| v.isHidden());
    Some((hits, showing))
}

/// Self-test hook: whether the Library-wide search has text, and the section shown.
pub fn test_search_state() -> Option<(bool, LibraryTab)> {
    panel().map(|p| (p.search.is_active(), p.tab.get()))
}

/// Picks the Media section's type filter (the self-test's way to an empty state).
pub fn select_media_filter(index: isize) {
    if let Some(cx) = context() {
        media::select_filter(&cx, index);
    }
}

/// A site icon arrived: redraws the open Library once, however many icons come at once.
pub fn icons_arrived() {
    thread_local! {
        static QUEUED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if QUEUED.with(|q| q.replace(true)) {
        return;
    }
    dispatch2::DispatchQueue::main().exec_async(|| {
        QUEUED.with(|q| q.set(false));
        if let Some(p) = panel().filter(|p| p.open.get()) {
            p.reload();
        }
    });
}

/// Redraws the Downloads section (the downloads list changed).
pub fn reload_downloads() {
    // Closed, it is rebuilt when it opens.
    if is_open() {
        downloads::reload();
    }
}

pub fn toggle() {
    if is_open() { close() } else { open(None) }
}

pub fn select(tab: LibraryTab) {
    if let Some(p) = ensure_panel() {
        p.show_tab(tab);
        p.reload();
        p.focus();
    }
}

/// Builds the Library's content now, while the fingers are up, so the first pull past the
/// first space (which shows it) does not stall the swipe. A no-op while it is open or moving.
pub fn prewarm() {
    if let Some(p) = ensure_panel().filter(|p| {
        !p.open.get() && !p.dragging.get() && !p.warm.get() && crate::features::pager::is_quiet()
    }) {
        p.reload();
        p.warm.set(true);
    }
}

/// A swipe in progress: `distance` is how far out the Library is (0 shut, the window's width
/// open), measured from shut. The Library follows the fingers, rubber-banding past open.
pub fn drag(distance: f64) {
    PULLED.with(|c| c.set(true));
    if let Some(p) = ensure_panel() {
        // Open already, its content is built: a swipe shut must not rebuild the lists.
        if !p.dragging.replace(true) && !p.warm.replace(false) && !p.open.get() {
            p.reload();
        }
        p.place(shown(Some(distance), p.open.get(), p.width()));
    }
}

/// The swipe ended with `velocity` (points a second, positive toward open): settle open or shut
/// by Nook's rule. Also call this with 0 velocity when a swipe is cancelled or the window
/// stops being key mid-swipe, so the Library never stays half out.
pub fn release(distance: f64, velocity: f64) {
    if let Some(p) = panel() {
        p.dragging.set(false);
        let ends_open = opens(distance, velocity, p.width(), p.open.get());
        p.settle(ends_open, velocity);
    }
}

// MARK: - The feature

impl Feature for Library {
    fn install(&self, cx: &AppContext) {
        // Only the Library's place in the window now; its views are built when first wanted.
        let slot = NSView::new(cx.mtm);
        slot.setHidden(true);
        cx.window.contentView().expect("the window has a content view").addSubview(&slot);
        SLOTS.with(|m| m.borrow_mut().insert(cx.window.windowNumber(), slot));
        // Debug builds only: `ONYX_OPEN_LIBRARY=spaces` (or `history`, …) opens it at launch,
        // so the look can be checked without driving the keyboard.
        #[cfg(debug_assertions)]
        if let Ok(name) = std::env::var("ONYX_OPEN_LIBRARY") {
            let tab = serde_json::from_value(serde_json::Value::String(name)).ok();
            dispatch2::DispatchQueue::main().exec_async(move || open(tab));
        }
    }

    fn on_window_event(&self, cx: &AppContext, event: WindowEvent) {
        if event == WindowEvent::WillClose {
            use crate::features::window::{persists, windows};
            // The last normal window stays in the window list when closed (a URL sent to a
            // closed Onyx lands in it), so its Library must stay too.
            let me = windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx));
            let stays = me.is_some_and(|me| {
                persists(me.kind) && !windows().iter().any(|w| persists(w.kind) && !std::ptr::eq(&**w, &*me))
            });
            if !stays {
                PANELS.with(|m| m.borrow_mut().remove(&cx.window.windowNumber()));
                SLOTS.with(|m| m.borrow_mut().remove(&cx.window.windowNumber()));
                downloads::forget(&cx.window);
                media::forget(&cx.window);
                bookmarks::forget(&cx.window);
            }
        }
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "Navigate",
            title: "Show or hide Library".into(),
            key: "l".into(),
            modifiers: NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
            action: TOGGLE,
        }]
    }

    fn on_action(&self, _cx: &AppContext, action: &str) -> bool {
        let ours = action == TOGGLE;
        if ours {
            toggle();
        }
        ours
    }

    fn on_event(&self, cx: &AppContext, event: &NSEvent) -> bool {
        match event.r#type() {
            NSEventType::ScrollWheel => panel().is_some_and(|p| p.scroll(cx, event)),
            // Only this window's keys: Esc in Settings must not close the Library.
            NSEventType::KeyDown
                if is_open() && event.window(cx.mtm).is_some_and(|w| std::ptr::eq(&*w, &*cx.window)) =>
                panel().is_some_and(|p| p.key_down(cx, event)),
            _ => false,
        }
    }

    fn on_controller_event(&self, _cx: &AppContext, event: &Event) {
        if matches!(event, Event::SaveFailed(_)) {
            return;
        }
        let Some(p) = panel() else { return };
        // What was built ahead for a pull is out of date now.
        p.warm.set(false);
        if p.open.get() {
            // Open, it follows the model, but not inside the turn of a swipe's switch: events
            // that come close together rebuild it once, a moment later.
            let generation = p.reload_gen.get() + 1;
            p.reload_gen.set(generation);
            crate::later(30, move || {
                if let Some(p) = panel().filter(|p| p.reload_gen.get() == generation && p.open.get()) {
                    p.reload();
                }
            });
        }
    }
}

// MARK: - The panel

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Space,
    History,
    Archive,
    Other,
}

fn kind_of(table: &NSTableView) -> Kind {
    let id = table.identifier().map(|s| s.to_string()).unwrap_or_default();
    match id.as_str() {
        "history" => Kind::History,
        "archive" => Kind::Archive,
        s if s.starts_with("space:") => Kind::Space,
        _ => Kind::Other,
    }
}

/// Hooks a Library table to the shared target: data, rows, double-click and the row menu.
fn attach(mtm: MainThreadMarker, table: &NSTableView, target: &Target) {
    // SAFETY: data source, delegate, target and menu delegate are weak; the panel keeps
    // `target` alive as long as the tables.
    unsafe {
        table.setDataSource(Some(ProtocolObject::from_ref(target)));
        table.setDelegate(Some(ProtocolObject::from_ref(target)));
        table.setTarget(Some(target as &AnyObject));
        table.setDoubleAction(Some(sel!(rowDoubleClicked:)));
    }
    let menu = NSMenu::new(mtm);
    menu.setDelegate(Some(ProtocolObject::from_ref(target)));
    // SAFETY: the table keeps the menu; its delegate is the long-lived target.
    unsafe { table.setMenu(Some(&menu)) };
}

/// The row a context menu is for: the clicked row, else (keyboard) the selected one.
fn menu_row(table: &NSTableView) -> Option<usize> {
    let row = table.clickedRow();
    let row = if row >= 0 { row } else { table.selectedRow() };
    (row >= 0).then_some(row as usize)
}

fn menu_item(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    target: &Target,
    title: &str,
    action: objc2::runtime::Sel,
    value: &str,
) -> Retained<NSMenuItem> {
    // SAFETY: `Target` implements every action passed here.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(""),
        )
    };
    // SAFETY: the target outlives the menu (menu targets are weak); the represented object
    // is an NSString read back by `Target`.
    unsafe {
        item.setTarget(Some(target as &AnyObject));
        item.setRepresentedObject(Some(&NSString::from_str(value) as &AnyObject));
    }
    menu.addItem(&item);
    item
}

struct Panel {
    root: Retained<Backdrop>,
    rail: Vec<(LibraryTab, Retained<NSBox>, Retained<NSButton>)>,
    bodies: Vec<(LibraryTab, Retained<NSView>)>,
    target: Retained<Target>,
    spaces: Spaces,
    history: History,
    archive: ArchiveList,
    search: search::Search,
    tab: Cell<LibraryTab>,
    open: Cell<bool>,
    dragging: Cell<bool>,
    /// Its content was built ahead of a pull past the first space and nothing has changed since.
    warm: Cell<bool>,
    /// Bumped by every model event, so only the newest delayed reload runs.
    reload_gen: Cell<u64>,
    /// Bumped on every settle, so only the newest animation's end hides the panel.
    generation: Cell<u64>,
    /// A sideways swipe over the open Library pulling it shut.
    closing: RefCell<CloseGesture>,
    /// That swipe's events kept back while its axis is open.
    held: RefCell<Vec<Retained<NSEvent>>>,
}

impl Panel {
    /// Builds the Library and puts it into the window just above `slot`.
    fn new(cx: &AppContext, slot: &NSView) -> Rc<Panel> {
        let mtm = cx.mtm;
        let target = Target::new(mtm);
        let root = Backdrop::new(mtm);
        // Popups, search field and scrollers draw for a dark surface.
        // SAFETY: reading an immutable AppKit constant.
        let dark = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua });
        root.setAppearance(dark.as_deref());
        root.setAccessibilityElement(true);
        root.setAccessibilityLabel(Some(&NSString::from_str("Library")));
        root.setAccessibilityRole(Some(unsafe {
            // SAFETY: reading an immutable AppKit constant.
            objc2_app_kit::NSAccessibilityGroupRole
        }));

        // The rail: dark chips stacked in the middle, Back at the foot.
        let rail_box = style::rounded(mtm, 0.0, &shade(0.12), None);
        let rail_stack = style::vstack(mtm, 10.0);
        rail_stack.setAlignment(objc2_app_kit::NSLayoutAttribute::CenterX);
        rail_stack.setAccessibilityElement(true);
        // SAFETY: reading an immutable AppKit constant.
        rail_stack.setAccessibilityRole(Some(unsafe { NSAccessibilityTabGroupRole }));
        rail_stack.setAccessibilityLabel(Some(&NSString::from_str("Library sections")));
        let target_obj: &AnyObject = &target;
        let mut rail = Vec::new();
        for (i, tab) in LibraryTab::ALL.into_iter().enumerate() {
            let chip = style::rounded(mtm, 14.0, &shade(0.0), None);
            let image = style::symbol(rail_symbol(tab)).expect("SF Symbol exists");
            // SAFETY: `Target` implements `railClicked:` and lives as long as the panel.
            let button = unsafe {
                NSButton::buttonWithTitle_image_target_action(
                    &NSString::from_str(tab.title()),
                    &image,
                    Some(target_obj),
                    Some(sel!(railClicked:)),
                    mtm,
                )
            };
            button.setBordered(false);
            button.setImagePosition(NSCellImagePosition::ImageAbove);
            button.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
            button.setTag(i as isize);
            button.setSymbolConfiguration(Some(
                &objc2_app_kit::NSImageSymbolConfiguration::configurationWithPointSize_weight(
                    20.0, 0.0,
                ),
            ));
            // SAFETY: reading an immutable AppKit constant.
            button.setAccessibilityRole(Some(unsafe { NSAccessibilityRadioButtonRole }));
            button.setAccessibilityLabel(Some(&NSString::from_str(tab.title())));
            button.setToolTip(Some(&NSString::from_str(&format!(
                "{} (Command-{})",
                tab.title(),
                i + 1
            ))));
            chip.setContentView(Some(&button));
            chip.setTranslatesAutoresizingMaskIntoConstraints(false);
            chip.widthAnchor().constraintEqualToConstant(80.0).setActive(true);
            // No margin: the whole chip is the button, so its padding clicks too.
            chip.setContentViewMargins(objc2_foundation::NSSize::new(0.0, 0.0));
            chip.heightAnchor().constraintEqualToConstant(66.0).setActive(true);
            rail_stack.addView_inGravity(&chip, NSStackViewGravity::Center);
            rail.push((tab, chip, button));
        }
        let back_image = style::symbol("chevron.left").expect("SF Symbol exists");
        // SAFETY: as for the rail buttons.
        let back = unsafe {
            NSButton::buttonWithTitle_image_target_action(
                &NSString::from_str("Back"),
                &back_image,
                Some(target_obj),
                Some(sel!(back:)),
                mtm,
            )
        };
        back.setBordered(false);
        back.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
        back.setContentTintColor(Some(&ink(0.75)));
        back.setAccessibilityLabel(Some(&NSString::from_str("Back to browsing")));
        back.setToolTip(Some(&NSString::from_str("Back to browsing (Esc)")));

        let rail_view: Retained<NSView> = Retained::into_super(rail_box.clone());
        let body = NSView::new(mtm);
        for v in [&*rail_view, &body] {
            root.addSubview(v);
            v.setTranslatesAutoresizingMaskIntoConstraints(false);
        }
        rail_box.addSubview(&rail_stack);
        rail_box.addSubview(&back);
        for v in [&*rail_stack as &NSView, &back] {
            v.setTranslatesAutoresizingMaskIntoConstraints(false);
            v.centerXAnchor()
                .constraintEqualToAnchor(&rail_view.centerXAnchor())
                .setActive(true);
        }
        rail_stack
            .centerYAnchor()
            .constraintEqualToAnchor(&rail_view.centerYAnchor())
            .setActive(true);
        back.bottomAnchor()
            .constraintEqualToAnchor_constant(&rail_view.bottomAnchor(), -18.0)
            .setActive(true);
        rail_view
            .widthAnchor()
            .constraintEqualToConstant(RAIL_WIDTH)
            .setActive(true);
        for (a, b) in [
            (rail_view.topAnchor(), root.topAnchor()),
            (rail_view.bottomAnchor(), root.bottomAnchor()),
            (body.topAnchor(), root.topAnchor()),
            (body.bottomAnchor(), root.bottomAnchor()),
        ] {
            a.constraintEqualToAnchor(&b).setActive(true);
        }
        rail_view
            .leadingAnchor()
            .constraintEqualToAnchor(&root.leadingAnchor())
            .setActive(true);
        body.leadingAnchor()
            .constraintEqualToAnchor(&rail_view.trailingAnchor())
            .setActive(true);
        body.trailingAnchor()
            .constraintEqualToAnchor(&root.trailingAnchor())
            .setActive(true);

        let spaces = Spaces::new(mtm, &target);
        let history = History::new(cx, &target);
        let archive = ArchiveList::new(cx, &target);
        let search = search::Search::new(cx);
        body.addSubview(&search.field);
        body.addSubview(&search.results);
        search.field.setTranslatesAutoresizingMaskIntoConstraints(false);
        search.field.leadingAnchor().constraintEqualToAnchor_constant(&body.leadingAnchor(), 24.0).setActive(true);
        search.field.trailingAnchor().constraintEqualToAnchor_constant(&body.trailingAnchor(), -24.0).setActive(true);
        search.field.topAnchor().constraintEqualToAnchor_constant(&body.topAnchor(), SEARCH_TOP).setActive(true);
        let mut bodies = Vec::new();
        for tab in LibraryTab::ALL {
            let view = match tab {
                LibraryTab::Spaces => spaces.view.clone(),
                LibraryTab::History => history.view.clone(),
                LibraryTab::Archive => archive.view.clone(),
                LibraryTab::Media => media::view(cx),
                LibraryTab::Boosts => boosts::body(cx),
                LibraryTab::Downloads => downloads::body(cx, &target),
                LibraryTab::SiteRules => site_rules::body(cx),
                LibraryTab::Bookmarks => bookmarks::body(cx),
            };
            body.addSubview(&view);
            style::pin_under(&view, &body, SEARCH_TOP + 36.0);
            bodies.push((tab, view));
        }
        style::pin_under(&search.results, &body, SEARCH_TOP + 36.0);

        // Above the browser's split view, hidden until opened.
        let host = cx.window.contentView().expect("the window has a content view");
        root.setFrame(host.bounds());
        root.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        root.setHidden(true);
        host.addSubview_positioned_relativeTo(&root, objc2_app_kit::NSWindowOrderingMode::Above, Some(slot));

        let p = Rc::new(Panel {
            root,
            rail,
            bodies,
            target,
            spaces,
            history,
            archive,
            search,
            tab: Cell::new(LibraryTab::Spaces),
            open: Cell::new(false),
            dragging: Cell::new(false),
            warm: Cell::new(false),
            reload_gen: Cell::new(0),
            generation: Cell::new(0),
            closing: RefCell::new(CloseGesture::new()),
            held: RefCell::new(Vec::new()),
        });
        p.show_tab(LAST_TAB.with(Cell::get));
        p
    }

    fn host(&self) -> Option<Retained<NSView>> {
        // SAFETY: the window's content view outlives the panel added to it.
        unsafe { self.root.superview() }
    }

    fn width(&self) -> f64 {
        self.host()
            .map_or(self.root.frame().size.width, |s| s.bounds().size.width)
    }

    /// Shows `shown` points of the Library, sliding in from the leading edge.
    fn place(&self, shown: f64) {
        if let Some(host) = self.host() {
            self.root.setFrame(host.bounds());
        }
        self.root.setAlphaValue(1.0);
        self.root.setHidden(shown <= 0.0);
        self.root
            .setFrameOrigin(NSPoint::new(shown - self.width(), 0.0));
    }

    /// Animates to open or shut; `velocity` (points a second) shortens the run after a flick.
    fn settle(&self, open: bool, velocity: f64) {
        let was_open = self.open.replace(open);
        if open && let Some(b) = crate::features::window::browser() {
            b.hover_end();
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let w = self.width();
        if let Some(host) = self.host() {
            let mut frame = host.bounds();
            frame.origin.x = self.root.frame().origin.x;
            self.root.setFrame(frame);
        }
        if open && !was_open && !self.dragging.get() && self.root.isHidden() {
            self.root.setFrameOrigin(NSPoint::new(-w, 0.0));
        }
        self.root.setHidden(false);
        let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let end_x = if open { 0.0 } else { -w };
        let remaining = (end_x - self.root.frame().origin.x).abs();
        let duration = if reduce {
            0.15
        } else if velocity.abs() > 1.0 {
            (remaining / velocity.abs()).clamp(0.12, DURATION)
        } else {
            DURATION
        };
        if reduce {
            // A fade in place instead of a slide.
            self.root.setFrameOrigin(NSPoint::new(0.0, 0.0));
            if open {
                self.root.setAlphaValue(0.0);
            }
        }
        let root = self.root.retain();
        // The window this panel belongs to: the front window can change during the animation.
        let number = self.root.window().map(|w| w.windowNumber());
        let changes = RcBlock::new(move |ctx: std::ptr::NonNull<NSAnimationContext>| {
            // SAFETY: AppKit passes a live context for the duration of the block.
            let ctx = unsafe { ctx.as_ref() };
            ctx.setDuration(duration);
            let animator = root.animator();
            if reduce {
                animator.setAlphaValue(if open { 1.0 } else { 0.0 });
            } else {
                animator.setFrameOrigin(NSPoint::new(end_x, 0.0));
            }
        });
        let done = RcBlock::new(move || {
            let Some(p) = number.and_then(|n| PANELS.with(|m| m.borrow().get(&n).cloned())) else {
                return;
            };
            if p.generation.get() == generation && !p.open.get() {
                p.root.setHidden(true);
                p.root.setAlphaValue(1.0);
                drop_panel(&p);
            }
        });
        if crate::features::self_test::instant() {
            self.root.setFrameOrigin(NSPoint::new(end_x, 0.0));
            self.root.setAlphaValue(1.0);
            done.call(());
        } else {
            NSAnimationContext::runAnimationGroup_completionHandler(&changes, Some(&done));
        }
        if open && !was_open {
            self.focus();
        } else if !open && was_open {
            // Back to the page; the hidden Library must not keep keyboard focus.
            if let Some(cx) = context() {
                cx.window.makeFirstResponder(None);
            }
            if let Some(b) = crate::features::window::browser() {
                b.focus_page();
            }
        }
    }

    /// A scroll event while the Library is open: a sideways swipe pulls it shut under the
    /// fingers (and lands by Nook's rule, like the pull that opened it); a vertical one goes to
    /// the list under the pointer, after the first few points that tell the axis, which are
    /// held back so no scroll view latches onto a swipe that is ours.
    fn scroll(&self, cx: &AppContext, event: &NSEvent) -> bool {
        let ours = event
            .window(cx.mtm)
            .is_some_and(|w| std::ptr::eq(&*w, &*cx.window));
        let active = self.closing.borrow().is_active();
        if !ours || !(self.open.get() || active) {
            return false;
        }
        let (enabled, natural) = crate::features::pager::swipe_prefs(cx);
        if !enabled && !active {
            return false;
        }
        let input = ScrollInput {
            phase: crate::features::pager::phase_of_event(event.phase()),
            momentum: crate::features::pager::phase_of_event(event.momentumPhase()),
            dx: event.scrollingDeltaX(),
            dy: event.scrollingDeltaY(),
            precise: event.hasPreciseScrollingDeltas(),
            time: event.timestamp(),
        };
        let command = {
            let mut g = self.closing.borrow_mut();
            g.configure(self.width(), natural);
            g.handle(&input)
        };
        let swallowed = match command {
            CloseCommand::Pass | CloseCommand::Replay => false,
            CloseCommand::Hold | CloseCommand::Swallow => true,
            CloseCommand::Drag { distance } => {
                drag(distance);
                true
            }
            CloseCommand::Release { distance, velocity } => {
                release(distance, velocity);
                true
            }
        };
        if self.closing.borrow().is_holding() {
            self.held.borrow_mut().push(event.retain());
        } else if self.closing.borrow_mut().take_replay() {
            for held in std::mem::take(&mut *self.held.borrow_mut()) {
                // The self-test's events are not real ones: AppKit must not see them.
                if crate::features::self_test::instant() {
                    REPLAYED.with(|r| r.set(r.get() + 1));
                } else {
                    cx.window.sendEvent(&held);
                }
            }
        } else {
            self.held.borrow_mut().clear();
        }
        swallowed
    }

    fn show_tab(&self, tab: LibraryTab) {
        self.tab.set(tab);
        for (t, chip, button) in &self.rail {
            let on = *t == tab;
            chip.setFillColor(&shade(if on { 0.28 } else { 0.0 }));
            button.setContentTintColor(Some(&ink(if on { 1.0 } else { 0.75 })));
            button.setAccessibilitySelected(on);
        }
        for (t, view) in &self.bodies {
            view.setHidden(*t != tab);
        }
        // Going to a section ends a Library-wide search.
        if self.search.is_active() {
            self.search.clear();
        }
    }

    fn reload(&self) {
        let Some(cx) = context() else { return };
        match self.tab.get() {
            LibraryTab::Spaces => self.spaces.reload(&cx, &self.target, false),
            LibraryTab::History => self.history.reload(&cx),
            LibraryTab::Archive => self.archive.reload(&cx),
            LibraryTab::Media => media::reload(&cx),
            LibraryTab::Boosts => boosts::reload(&cx),
            LibraryTab::Downloads => downloads::reload(),
            LibraryTab::SiteRules => site_rules::reload(&cx),
            LibraryTab::Bookmarks => bookmarks::reload(&cx),
        }
    }

    /// Keyboard focus to the section: the current tab's row, the history search, the archive.
    fn focus(&self) {
        let Some(cx) = context() else { return };
        match self.tab.get() {
            LibraryTab::Spaces => {
                let current = cx.controller.borrow().current_space();
                let selected = cx.controller.borrow().selected();
                let columns = self.spaces.columns.borrow();
                if let Some(col) = columns.iter().find(|c| c.space == current) {
                    cx.window.makeFirstResponder(Some(&col.table));
                    let row = selected.and_then(|s| col.rows.iter().position(|r| *r == s));
                    if let Some(row) = row {
                        col.table
                            .selectRowIndexes_byExtendingSelection(&NSIndexSet::indexSetWithIndex(row), false);
                        col.table.scrollRowToVisible(row as isize);
                    }
                }
            }
            LibraryTab::History => {
                cx.window.makeFirstResponder(Some(&self.history.search));
            }
            LibraryTab::Archive => {
                cx.window.makeFirstResponder(Some(&self.archive.table));
            }
            _ => {
                cx.window.makeFirstResponder(None);
            }
        }
    }

    fn table_for_menu(&self, menu: &NSMenu) -> Option<Retained<NSTableView>> {
        let mut tables: Vec<Retained<NSTableView>> =
            self.spaces.columns.borrow().iter().map(|c| c.table.clone()).collect();
        tables.push(self.history.table.clone());
        tables.push(self.archive.table.clone());
        tables
            .into_iter()
            .find(|t| t.menu().is_some_and(|m| std::ptr::eq(&*m, menu)))
    }

    /// Return or double-click on a row.
    fn open_row(&self, table: &NSTableView, row: isize) {
        let Ok(row) = usize::try_from(row) else { return };
        let key = match kind_of(table) {
            Kind::Space => self.spaces.column_of(table).and_then(|i| {
                self.spaces.columns.borrow()[i]
                    .rows
                    .get(row)
                    .map(|id| format!("space|{id}"))
            }),
            Kind::History => self.history.page(row).map(|p| format!("history|{}", p.url)),
            Kind::Archive => self.archive.id(row).map(|id| format!("archive|{id}")),
            Kind::Other => None,
        };
        if let Some(key) = key {
            self.activate(&key);
        }
    }

    /// Opens what a row stands for, then closes the Library.
    fn activate(&self, key: &str) {
        let Some(cx) = context() else { return };
        let Some((kind, value)) = key.split_once('|') else { return };
        let done = match kind {
            "space" => Uuid::parse_str(value).is_ok_and(|id| {
                let mut c = cx.controller.borrow_mut();
                match c.select(id) {
                    Ok(()) => true,
                    // A folder: show its space.
                    Err(_) => c
                        .tree()
                        .space_id_of(id)
                        .is_some_and(|s| c.switch_space(s).is_ok()),
                }
            }),
            "archive" => Uuid::parse_str(value).is_ok_and(|id| {
                let restored = cx.controller.borrow_mut().restore_archived(id);
                restored.inspect_err(|e| eprintln!("onyx: can't restore that tab: {e}")).is_ok()
            }),
            "history" => match url::Url::parse(value) {
                Ok(url) => {
                    let open = {
                        let c = cx.controller.borrow();
                        let space = onyx_core::model::Parent::Tabs { space_id: c.current_space() };
                        c.tree()
                            .children(&space)
                            .iter()
                            .find(|i| i.url() == Some(&url))
                            .map(|i| i.id)
                    };
                    match open {
                        Some(id) => cx.controller.borrow_mut().select(id).is_ok(),
                        None => crate::features::window::browser()
                            .map(|b| b.open_tab(url))
                            .is_some(),
                    }
                }
                Err(_) => false,
            },
            _ => false,
        };
        if done {
            close();
        }
    }

    /// Keys while open: Esc closes, Cmd-1…6 pick a section, Return opens the focused row,
    /// Ctrl-Return opens its menu, Left and Right move between space columns.
    fn key_down(&self, cx: &AppContext, event: &NSEvent) -> bool {
        let mods = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
        let code = event.keyCode();
        let focused = cx
            .window
            .firstResponder()
            .and_then(|r| r.downcast::<NSTableView>().ok())
            .filter(|t| kind_of(t) != Kind::Other);
        match code {
            53 if mods.is_empty() => {
                if self.search.is_active() {
                    self.search.clear();
                } else {
                    close();
                }
                true
            }
            36 | 76 => {
                let Some(table) = focused else { return false };
                if mods == NSEventModifierFlags::Control {
                    let row = table.selectedRow().max(0);
                    if let Some(menu) = table.menu() {
                        let rect = table.rectOfRow(row);
                        crate::features::window::pop_up_at(
                            &menu,
                            NSPoint::new(rect.origin.x + 24.0, rect.origin.y + rect.size.height),
                            &table,
                        );
                    }
                } else {
                    self.open_row(&table, table.selectedRow());
                }
                true
            }
            // Arrow keys carry the Function and NumericPad flags.
            123 | 124
                if (mods - NSEventModifierFlags::Function - NSEventModifierFlags::NumericPad)
                    .is_empty() =>
            {
                let Some(table) = focused.filter(|t| kind_of(t) == Kind::Space) else {
                    return false;
                };
                let Some(i) = self.spaces.column_of(&table) else { return false };
                let columns = self.spaces.columns.borrow();
                let next = if code == 123 { i.checked_sub(1) } else { Some(i + 1) };
                let Some(col) = next.and_then(|n| columns.get(n)) else { return true };
                cx.window.makeFirstResponder(Some(&col.table));
                if !col.rows.is_empty() {
                    let row = (table.selectedRow().max(0) as usize).min(col.rows.len() - 1);
                    col.table
                        .selectRowIndexes_byExtendingSelection(&NSIndexSet::indexSetWithIndex(row), false);
                }
                true
            }
            _ if mods == NSEventModifierFlags::Command => {
                let digit = event
                    .charactersIgnoringModifiers()
                    .and_then(|s| s.to_string().parse::<usize>().ok());
                match digit.and_then(|d| d.checked_sub(1)).and_then(|d| LibraryTab::ALL.get(d)) {
                    Some(&tab) => {
                        select(tab);
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        }
    }
}

fn rail_symbol(tab: LibraryTab) -> &'static str {
    match tab {
        LibraryTab::History => "clock",
        LibraryTab::Archive => "archivebox",
        LibraryTab::Spaces => "square.split.2x1",
        LibraryTab::Downloads => "arrow.down.circle",
        LibraryTab::Media => "photo.on.rectangle",
        LibraryTab::Boosts => "wand.and.stars",
        LibraryTab::SiteRules => "arrow.triangle.branch",
        LibraryTab::Bookmarks => "bookmark",
    }
}

/// Self-test hook: whether the front window's Library is built now.
pub fn test_is_built() -> bool {
    panel().is_some()
}

/// Self-test hook: forgets that a swipe ever pulled the Library out, so a shut one is freed.
pub fn test_reset_pulled() {
    PULLED.with(|c| c.set(false));
}
