//! The sidebar's step 4 parts, as in mockup section 1: the favourites tile grid on top, the
//! space header (icon tile, name, profile), the bottom bar (space buttons, downloads, new
//! space), and the space, profile and row menus. Every control sends a command string to
//! [`run`]: buttons carry it as their identifier, menu items as their represented object.

use crate::features::sidebar::hover_box::HoverBox;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::AnyThread;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityCustomAction, NSAlert, NSAlertFirstButtonReturn,
    NSButton, NSColor, NSDragOperation, NSDraggingInfo, NSFont, NSImage, NSImageScaling,
    NSLayoutAttribute, NSLineBreakMode, NSMenu, NSMenuItem, NSPopUpButton, NSScrollView, NSStackView,
    NSStackViewDistribution, NSStackViewGravity, NSTextField, NSUserInterfaceItemIdentification,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_browser::Controller;
use onyx_browser::controller::sections::CloseOutcome;
use onyx_core::icon::{Glyph, Icon, Rgb};
use onyx_core::model::{Item, Parent};
use uuid::Uuid;

use super::icons;
use super::picker::IconPicker;
use crate::features::favicons::Favicons;
use crate::features::sidebar::DRAG_TYPE;
use crate::features::window::look::{color, rounded_box};
use crate::features::window::theme_look::Tone;
use crate::features::window::{Browser, browser, colored};

const TILE_HEIGHT: f64 = 46.0;
const TILE_GAP: f64 = 7.0;
const COLUMNS: usize = 3;
const SPACE_BUTTON: f64 = 28.0;

/// The sidebar views step 4 fills on every reload.
pub struct Parts<'a> {
    pub favorites: &'a NSStackView,
    pub header: &'a NSStackView,
    pub bottom: &'a NSStackView,
    pub name_font: Retained<NSFont>,
    pub small_font: Retained<NSFont>,
}

fn icons_dir() -> PathBuf {
    icons::icons_dir(&crate::data_dir())
}

/// VoiceOver label of a space button: "Work, space 2 of 3, current".
pub fn space_label(name: &str, index: usize, count: usize, current: bool) -> String {
    let base = format!("{name}, space {} of {count}", index + 1);
    if current { format!("{base}, current") } else { base }
}

fn clear(stack: &NSStackView) {
    for v in stack.arrangedSubviews().iter() {
        v.removeFromSuperview();
    }
}

/// A borderless button that runs `cmd`.
pub(crate) fn command_button(mtm: MainThreadMarker, image: &NSImage, cmd: &str, label: &str) -> Retained<NSButton> {
    // SAFETY: `Target` implements `run:` and lives for the whole app (thread-local).
    let b = unsafe {
        NSButton::buttonWithImage_target_action(image, Some(target(mtm).as_ref()), Some(sel!(run:)), mtm)
    };
    b.setBordered(false);
    b.setIdentifier(Some(&NSString::from_str(cmd)));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b
}

/// The menu a right-click on `view` shows.
fn set_menu(view: &NSView, menu: &NSMenu) {
    // SAFETY: the view keeps the menu; its items target `Target`, which never goes away.
    unsafe { view.setMenu(Some(menu)) };
}

fn symbol(name: &str, label: &str) -> Retained<NSImage> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(label)),
    )
    .expect("SF Symbol exists")
}

/// Pins `inner` to `outer`'s edges.
fn pin(inner: &NSView, outer: &NSView) {
    inner.setTranslatesAutoresizingMaskIntoConstraints(false);
    outer.addSubview(inner);
    for (a, b) in [
        (inner.leadingAnchor(), outer.leadingAnchor()),
        (inner.trailingAnchor(), outer.trailingAnchor()),
    ] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }
    for (a, b) in [(inner.topAnchor(), outer.topAnchor()), (inner.bottomAnchor(), outer.bottomAnchor())] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }
}

/// The favourites grid and the header (the sidebar fills the bottom bar with [`render_bottom`]).
pub fn render_top(mtm: MainThreadMarker, c: &Controller, parts: &Parts, favicons: &Favicons) {
    let private = c.is_private();
    let tree = c.tree();
    let space = c.current_space();
    let dir = icons_dir();

    // Favourites: rows of three tiles.
    clear(parts.favorites);
    let (favorites, more) = if private { (Vec::new(), 0) } else { c.visible_favorites() };
    if !favorites.is_empty() || more > 0 {
        let grid = NSStackView::new(mtm);
        grid.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        grid.setSpacing(TILE_GAP);
        grid.setAccessibilityElement(true);
        grid.setAccessibilityRole(Some(ns_string!("AXList")));
        grid.setAccessibilityLabel(Some(ns_string!("Favourites")));
        let mut tiles: Vec<Retained<NSView>> = favorites
            .iter()
            .map(|item| favorite_tile(mtm, c, item, c.selected() == Some(item.id), favicons))
            .collect();
        if more > 0 {
            tiles.push(more_tile(mtm, more));
        }
        let columns = if crate::features::sidebar::slim() { 1 } else { COLUMNS };
        for chunk in tiles.chunks(columns) {
            let row = NSStackView::new(mtm);
            row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
            row.setDistribution(NSStackViewDistribution::FillEqually);
            row.setSpacing(TILE_GAP);
            for t in chunk {
                row.addArrangedSubview(t);
            }
            // Empty cells keep the last row's tiles a third wide.
            for _ in chunk.len()..columns {
                row.addArrangedSubview(&NSView::new(mtm));
            }
            grid.addArrangedSubview(&row);
            row.widthAnchor().constraintEqualToAnchor(&grid.widthAnchor()).setActive(true);
        }
        let drop = DropView::new(mtm, "fav-add:", "");
        drop.registerForDraggedTypes(&NSArray::from_retained_slice(&[NSString::from_str(DRAG_TYPE), url_type()]));
        pin(&grid, &drop);
        parts.favorites.addArrangedSubview(&drop);
        drop.widthAnchor()
            .constraintEqualToAnchor_constant(&parts.favorites.widthAnchor(), -8.0)
            .setActive(true);
    }
    if favorites.is_empty() && more == 0 && !private {
        // Nook's empty state: a hint that doubles as the place to drop the first favourite.
        let star = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("star"),
            None,
        )
        .expect("SF Symbol exists");
        let icon = objc2_app_kit::NSImageView::imageViewWithImage(&star, mtm);
        icon.setContentTintColor(Some(&color(Tone::Ink3)));
        let hint = NSTextField::labelWithString(ns_string!("Drop tabs here for favourites"), mtm);
        hint.setFont(Some(&parts.small_font));
        hint.setTextColor(Some(&color(Tone::Ink3)));
        hint.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        hint.setContentCompressionResistancePriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        let row = NSStackView::new(mtm);
        row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        row.setSpacing(8.0);
        row.setEdgeInsets(objc2_foundation::NSEdgeInsets { top: 0.0, left: 12.0, bottom: 0.0, right: 12.0 });
        row.addArrangedSubview(&icon);
        if !crate::features::sidebar::slim() {
            row.addArrangedSubview(&hint);
        }
        let hollow = rounded_box(mtm, &color(Tone::Glass), 11.0, NSSize::ZERO);
        hollow.setContentView(Some(&row));
        hollow.heightAnchor().constraintEqualToConstant(TILE_HEIGHT - 8.0).setActive(true);
        hollow.setAccessibilityElement(true);
        hollow.setAccessibilityLabel(Some(ns_string!("Favourites: drag a tab here to add one")));
        let drop = DropView::new(mtm, "fav-add:", "");
        drop.registerForDraggedTypes(&NSArray::from_retained_slice(&[NSString::from_str(DRAG_TYPE), url_type()]));
        pin(&hollow, &drop);
        parts.favorites.addArrangedSubview(&drop);
        drop.widthAnchor()
            .constraintEqualToAnchor_constant(&parts.favorites.widthAnchor(), -8.0)
            .setActive(true);
        parts.favorites.setHidden(false);
    } else {
        parts.favorites.setHidden(favorites.is_empty() && more == 0);
    }

    // Header: icon tile, space name, profile name.
    clear(parts.header);
    if let Some(record) = tree.space(space) {
        let icon = record.icon_value();
        let image = icons::image(&icon, 14.0, &dir, false);
        let b = command_button(mtm, &image, &format!("space-menu:{space}"), &format!("{}, space options", record.name));
        b.setContentTintColor(Some(&color(Tone::Ink)));
        b.setImageScaling(NSImageScaling::ScaleNone);
        let tile = rounded_box(mtm, &color(Tone::Glass2), 7.0, NSSize::ZERO);
        tile.setContentView(Some(&b));
        for a in [tile.widthAnchor(), tile.heightAnchor()] {
            a.constraintEqualToConstant(22.0).setActive(true);
        }
        if private {
            b.setEnabled(false);
        } else {
            set_menu(&b, &space_menu(mtm, c, space));
        }
        let name = NSTextField::labelWithString(&NSString::from_str(&record.name), mtm);
        name.setFont(Some(&parts.name_font));
        name.setTextColor(Some(&color(Tone::Ink)));
        name.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        name.setContentCompressionResistancePriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        parts.header.setSpacing(8.0);
        parts.header.addView_inGravity(&tile, NSStackViewGravity::Leading);
        if !crate::features::sidebar::slim() {
            parts.header.addView_inGravity(&name, NSStackViewGravity::Leading);
        }
        // The profile shows only when it adds something: several profiles exist and its name is
        // not just the space's own.
        let several = tree.profiles().len() > 1;
        if let Some(profile) = tree
            .profile_of_space(space)
            .filter(|p| !private && several && !p.name.eq_ignore_ascii_case(&record.name) && !crate::features::sidebar::slim())
        {
            // SAFETY: `Target` implements `run:` and lives for the whole app.
            let p = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str(&profile.name),
                    Some(target(mtm).as_ref()),
                    Some(sel!(run:)),
                    mtm,
                )
            };
            p.setBordered(false);
            // A long profile name truncates instead of widening the sidebar.
            p.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            p.setContentCompressionResistancePriority_forOrientation(
                250.0,
                objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
            );
            p.setAttributedTitle(&colored(&profile.name, &parts.small_font, &color(Tone::Ink3)));
            p.setIdentifier(Some(&NSString::from_str(&format!("profile-menu:{}", profile.id))));
            p.setAccessibilityLabel(Some(&NSString::from_str(&format!("Profile {}, options", profile.name))));
            set_menu(&p, &profile_menu(mtm, profile.id));
            parts.header.addView_inGravity(&p, NSStackViewGravity::Trailing);
        }
    }

}

/// The "More" (…) button at the end of the sidebar's top row: hidden until something drops out.
pub(crate) fn more_button(mtm: MainThreadMarker) -> Retained<NSButton> {
    let b = command_button(mtm, &symbol("ellipsis", "More"), "more", "More");
    b.setContentTintColor(Some(&color(Tone::Ink2)));
    for a in [b.widthAnchor(), b.heightAnchor()] {
        a.constraintEqualToConstant(crate::features::sidebar::hover_box::BUTTON).setActive(true);
    }
    b
}

/// The menu behind "More": each dropped item with its icon; `more-item:N` runs the Nth.
pub(crate) fn overflow_menu(mtm: MainThreadMarker, entries: &[(String, Option<Retained<NSImage>>)]) -> Retained<NSMenu> {
    let m = menu(mtm);
    for (n, (title, image)) in entries.iter().enumerate() {
        let i = item(mtm, &m, title, &format!("more-item:{n}"));
        i.setImage(image.as_deref());
    }
    m
}

/// Scrolls the spaces strip in `row` (the bottom bar) so its `index`th item is visible.
pub(crate) fn scroll_into_view(row: &NSStackView, index: usize) {
    for v in row.arrangedSubviews().iter() {
        let Some(scroll) = v.downcast_ref::<NSScrollView>() else { continue };
        let Some(strip) = scroll.documentView() else { continue };
        if let Some(item) = strip.subviews().iter().nth(index) {
            item.scrollRectToVisible(item.bounds());
        }
    }
}

/// The bottom bar of [`render`] alone: previous, the spaces, next; then downloads and new
/// space on the right. A space switch redraws it in a turn after the rest.
pub fn render_bottom(mtm: MainThreadMarker, c: &Controller, parts: &Parts) {
    let private = c.is_private();
    let tree = c.tree();
    let space = c.current_space();
    let dir = icons_dir();
    let spaces = tree.ordered_spaces();
    // The same spaces as last time (a switch only moves the highlight): keep the buttons and
    // change which one is lit, rather than building them all again (9 ms of a swipe's switch).
    let key = format!(
        "{private}|{}",
        spaces
            .iter()
            // (The profile is in it too: each button's menu is built from it.)
            .map(|s| format!("{}={}={}={:?}", s.id, s.name, s.icon, tree.store_of(s.id)))
            .collect::<Vec<_>>().join("|")
    );
    let reuse = BOTTOM.with(|b| {
        b.borrow().as_ref().is_some_and(|(k, entries)| {
            *k == key
                && parts.bottom.views().count() > 0
                // SAFETY: a getter on the main thread.
                && entries.iter().all(|e| unsafe { e.chip.superview() }.is_some())
        })
    });
    if reuse {
        BOTTOM.with(|b| {
            let b = b.borrow();
            let Some((_, entries)) = b.as_ref() else { return };
            for (i, e) in entries.iter().enumerate() {
                let on = e.id == space;
                let fill = if on { color(Tone::Glass2) } else { NSColor::clearColor() };
                e.chip.setFillColor(&fill);
                e.button.setContentTintColor(Some(&color(if on { Tone::Ink } else { Tone::Ink2 })));
                e.button.setAccessibilityLabel(Some(&NSString::from_str(&space_label(&e.name, i, entries.len(), on))));
            }
        });
        let at = spaces.iter().position(|s| s.id == space).map_or(0, |i| i + 1);
        DispatchQueue::main().exec_async(move || {
            if let Some(b) = browser() {
                scroll_into_view(&b.sidebar.bottom_row(), at);
            }
        });
        return;
    }
    clear(parts.bottom);
    let mut built: Vec<BottomEntry> = Vec::new();
    // (Each button is the box's whole face: its size stays, with the top row's hover highlight.)
    let bar_button = |name: &str, cmd: &str, label: &str| {
        let b = command_button(mtm, &symbol(name, label), cmd, label);
        b.setContentTintColor(Some(&color(Tone::Ink2)));
        (HoverBox::wrap_sized(mtm, &b, SPACE_BUTTON), b)
    };
    if !private && spaces.len() > 1 {
        // Previous, the spaces and next sit in a strip that scrolls sideways when they do not
        // fit, so the bar never clips and never widens the sidebar; downloads and new space
        // stay in view beside it.
        let strip = NSStackView::new(mtm);
        strip.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        strip.setSpacing(2.0);
        strip.setTranslatesAutoresizingMaskIntoConstraints(false);
        strip.addView_inGravity(&bar_button("chevron.left", "prev", "Previous space").0, NSStackViewGravity::Leading);
        for (i, s) in spaces.iter().enumerate() {
            let on = s.id == space;
            let image = icons::image(&s.icon_value(), 15.0, &dir, false);
            // A tile, so the space can be dragged to a new place along the bar.
            let b = super::tiles::TileButton::new(mtm, &image, &target(mtm), &format!("space:{}", s.id), &space_label(&s.name, i, spaces.len(), on));
            b.setContentTintColor(Some(&color(if on { Tone::Ink } else { Tone::Ink2 })));
            b.setToolTip(Some(&NSString::from_str(&s.name)));
            set_menu(&b, &space_menu(mtm, c, s.id));
            let fill = if on { color(Tone::Glass2) } else { NSColor::clearColor() };
            let chip = rounded_box(mtm, &fill, 8.0, NSSize::ZERO);
            chip.setContentView(Some(&b));
            let drop = DropView::new(mtm, &format!("drop-space:{}:", s.id), &format!("space:{}", s.id));
            drop.registerForDraggedTypes(&NSArray::from_retained_slice(&[
                NSString::from_str(DRAG_TYPE),
                NSString::from_str(super::tiles::SPACE_TYPE),
            ]));
            pin(&HoverBox::wrap_sized(mtm, &chip, SPACE_BUTTON), &drop);
            for a in [drop.widthAnchor(), drop.heightAnchor()] {
                a.constraintEqualToConstant(SPACE_BUTTON).setActive(true);
            }
            strip.addView_inGravity(&drop, NSStackViewGravity::Leading);
            built.push(BottomEntry { id: s.id, name: s.name.clone(), chip, button: Retained::into_super(b) });
        }
        strip.addView_inGravity(&bar_button("chevron.right", "next", "Next space").0, NSStackViewGravity::Leading);
        let scroll = crate::features::sidebar::PlainScroll::new(mtm);
        scroll.setHasHorizontalScroller(false);
        scroll.setHasVerticalScroller(false);
        scroll.setDrawsBackground(false);
        scroll.setAutomaticallyAdjustsContentInsets(false);
        scroll.setDocumentView(Some(&strip));
        scroll.setAccessibilityLabel(Some(ns_string!("Spaces")));
        let clip = scroll.contentView();
        strip.leadingAnchor().constraintEqualToAnchor(&clip.leadingAnchor()).setActive(true);
        strip.topAnchor().constraintEqualToAnchor(&clip.topAnchor()).setActive(true);
        strip.bottomAnchor().constraintEqualToAnchor(&clip.bottomAnchor()).setActive(true);
        scroll.heightAnchor().constraintEqualToConstant(SPACE_BUTTON).setActive(true);
        // Wants the strip's whole width, gives it up before anything else does.
        let want = scroll.widthAnchor().constraintEqualToAnchor(&strip.widthAnchor());
        want.setPriority(49.0);
        want.setActive(true);
        scroll.setContentCompressionResistancePriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        scroll.setContentHuggingPriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        parts.bottom.addView_inGravity(&scroll, NSStackViewGravity::Leading);
        // The current space is always in view: scrolled to after the first layout.
        let at = spaces.iter().position(|s| s.id == space).map_or(0, |i| i + 1);
        DispatchQueue::main().exec_async(move || {
            if let Some(b) = browser() {
                scroll_into_view(&b.sidebar.bottom_row(), at);
            }
        });
    }
    let (downloads_box, downloads) = bar_button("arrow.down.circle", "downloads", "Downloads");
    // The ring and count of what is downloading sit on this button.
    crate::features::downloads::bar::attach(mtm, parts.bottom, &downloads);
    parts.bottom.addView_inGravity(&downloads_box, NSStackViewGravity::Trailing);
    if !private {
        parts.bottom.addView_inGravity(&bar_button("plus", "new-space", "New space").0, NSStackViewGravity::Trailing);
    }
    BOTTOM.with(|b| *b.borrow_mut() = Some((key, built)));
}

/// One space's button in the bottom bar, kept to move the highlight without a rebuild.
struct BottomEntry {
    id: Uuid,
    name: String,
    chip: Retained<objc2_app_kit::NSBox>,
    button: Retained<NSButton>,
}

thread_local! {
    /// What the bottom bar was last built from, and its space buttons.
    static BOTTOM: RefCell<Option<(String, Vec<BottomEntry>)>> = const { RefCell::new(None) };
}

fn favorite_tile(mtm: MainThreadMarker, c: &Controller, item: &Item, on: bool, favicons: &Favicons) -> Retained<NSView> {
    let title = match (super::super::pinned_names::display_name(c, item), item.display_title()) {
        (Some(name), _) => name,
        (None, "") => item.url().map_or("Untitled".to_string(), |u| u.to_string()),
        (None, t) => t.to_string(),
    };
    let image = match (super::item_icon(c, item, 22.0), item.url()) {
        (Some(own), _) => own,
        (None, Some(u)) => favicons.row_icon(u, 22.0),
        (None, None) => symbol("globe", &title),
    };
    let b = super::tiles::TileButton::new(mtm, &image, &target(mtm), &format!("select:{}", item.id), &title);
    b.setContentTintColor(Some(&color(Tone::Ink)));
    b.setToolTip(Some(&NSString::from_str(&title)));
    set_menu(&b, &row_menu(mtm, item.id));
    let id = item.id;
    let handler = RcBlock::new(move || -> objc2::runtime::Bool {
        run(&format!("fav-remove:{id}"));
        objc2::runtime::Bool::YES
    });
    let action = NSAccessibilityCustomAction::initWithName_handler(
        NSAccessibilityCustomAction::alloc(),
        ns_string!("Remove from favourites"),
        Some(&handler),
    );
    b.setAccessibilityCustomActions(Some(&NSArray::from_retained_slice(&[action])));
    // An open page gets a close box on hover: it unloads the page, the favourite stays.
    if browser().is_some_and(|w| w.is_awake(item.id)) {
        let x = command_button(mtm, &symbol("xmark", "Close tab"), &format!("close-fav:{}", item.id), "Close tab");
        x.setContentTintColor(Some(&color(Tone::Ink2)));
        x.setToolTip(Some(ns_string!("Close tab")));
        b.set_close(&HoverBox::wrap_sized(mtm, &x, 20.0));
    }
    let fill = color(if on { Tone::Glass2 } else { Tone::Glass });
    let tile = rounded_box(mtm, &fill, 11.0, NSSize::ZERO);
    tile.setContentView(Some(&b));
    tile.heightAnchor().constraintEqualToConstant(TILE_HEIGHT).setActive(true);
    Retained::into_super(tile)
}

/// "+N": the favourites past the limit, as a menu.
fn more_tile(mtm: MainThreadMarker, more: usize) -> Retained<NSView> {
    let label = format!("{more} more favourites");
    // SAFETY: `Target` implements `run:` and lives for the whole app.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(&format!("+{more}")),
            Some(target(mtm).as_ref()),
            Some(sel!(run:)),
            mtm,
        )
    };
    b.setBordered(false);
    b.setIdentifier(Some(ns_string!("more-favorites")));
    b.setAccessibilityLabel(Some(&NSString::from_str(&label)));
    b.setContentTintColor(Some(&color(Tone::Ink2)));
    let tile = rounded_box(mtm, &color(Tone::Glass), 11.0, NSSize::ZERO);
    tile.setContentView(Some(&b));
    tile.heightAnchor().constraintEqualToConstant(TILE_HEIGHT).setActive(true);
    Retained::into_super(tile)
}

// MARK: - Menus

pub(crate) fn item(mtm: MainThreadMarker, menu: &NSMenu, title: &str, cmd: &str) -> Retained<NSMenuItem> {
    // SAFETY: `Target` implements `run:`; it reads the represented object back as an NSString.
    let i = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(sel!(run:)),
            ns_string!(""),
        )
    };
    // SAFETY: menu item targets are weak; `Target` lives for the whole app.
    unsafe {
        i.setTarget(Some(target(mtm).as_ref()));
        i.setRepresentedObject(Some(&NSString::from_str(cmd) as &AnyObject));
    }
    menu.addItem(&i);
    i
}

fn submenu(mtm: MainThreadMarker, menu: &NSMenu, title: &str) -> Retained<NSMenu> {
    let sub = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    let i = NSMenuItem::new(mtm);
    i.setTitle(&NSString::from_str(title));
    i.setSubmenu(Some(&sub));
    menu.addItem(&i);
    sub
}

pub(crate) fn menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let m = NSMenu::new(mtm);
    m.setAutoenablesItems(false);
    m
}

/// "Move to space ▸": every other space, with its icon.
fn move_to_space(mtm: MainThreadMarker, c: &Controller, m: &NSMenu, id: Uuid) {
    let here = c.tree().space_id_of(id);
    let others: Vec<_> = c.tree().ordered_spaces().into_iter().filter(|s| Some(s.id) != here).collect();
    if others.is_empty() {
        return;
    }
    let sub = submenu(mtm, m, "Move to space");
    for s in others {
        let i = item(mtm, &sub, &s.name, &format!("move:{id}:{}", s.id));
        i.setImage(Some(&icons::image(&s.icon_value(), 16.0, &icons_dir(), true)));
    }
}

/// Which of `ids` "Pin" (`pin`) or "Unpin" acts on: only the loose tabs to pin, only the
/// pinned tabs to unpin, as the menu's counts say.
pub(crate) fn pin_targets(tree: &onyx_core::tree::TabTree, ids: &[Uuid], pin: bool) -> Vec<Uuid> {
    ids.iter()
        .copied()
        .filter(|&id| {
            let section = tree.section_of(id);
            let is_tab = tree.item(id).is_some_and(|i| !i.is_folder());
            is_tab
                && if pin {
                    matches!(section, Some(Parent::Tabs { .. }))
                } else {
                    matches!(section, Some(Parent::Pinned { .. }))
                }
        })
        .collect()
}

/// The menu for a picked set of rows: what applies to all of them.
pub fn multi_menu(mtm: MainThreadMarker, ids: &[Uuid]) -> Retained<NSMenu> {
    let m = menu(mtm);
    let Some(b) = browser() else { return m };
    let c = b.controller.borrow();
    let tabs: Vec<Uuid> = ids.iter().copied().filter(|&i| c.tree().item(i).is_some_and(|i| !i.is_folder())).collect();
    let joined = |v: &[Uuid]| v.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",");
    let all = joined(ids);
    let tabs_joined = joined(&tabs);
    let n = ids.len();
    let loose = tabs.iter().filter(|&&t| matches!(c.tree().section_of(t), Some(Parent::Tabs { .. }))).count();
    let pinned = tabs.iter().filter(|&&t| matches!(c.tree().section_of(t), Some(Parent::Pinned { .. }))).count();
    if !tabs.is_empty() {
        item(mtm, &m, &format!("Copy {} links", tabs.len()), &format!("copy-links:{tabs_joined}"));
        item(mtm, &m, "Copy links as Markdown", &format!("copy-md-many:{tabs_joined}"));
        m.addItem(&NSMenuItem::separatorItem(mtm));
    }
    if !c.is_private() {
        if loose > 0 {
            item(mtm, &m, &format!("Pin {loose} tabs"), &format!("pin-many:{tabs_joined}"));
        }
        if pinned > 0 {
            item(mtm, &m, &format!("Unpin {pinned} tabs"), &format!("unpin-many:{tabs_joined}"));
        }
        let here = c.tree().space_id_of(ids[0]);
        let others: Vec<_> = c.tree().ordered_spaces().into_iter().filter(|s| Some(s.id) != here).collect();
        if !others.is_empty() {
            let sub = submenu(mtm, &m, "Move to space");
            for s in others {
                let i = item(mtm, &sub, &s.name, &format!("move-many:{}:{all}", s.id));
                i.setImage(Some(&icons::image(&s.icon_value(), 16.0, &icons_dir(), true)));
            }
        }
    }
    to_folder(mtm, &c, &m, ids);
    if !tabs.is_empty() {
        item(mtm, &m, &format!("Put {} tabs to sleep", tabs.len()), &format!("sleep-many:{tabs_joined}"));
    }
    m.addItem(&NSMenuItem::separatorItem(mtm));
    item(mtm, &m, &format!("Close {n} items"), &format!("close-many:{all}"));
    m
}

/// "Change icon…", and "Reset icon" while the item has its own.
fn icon_items(mtm: MainThreadMarker, m: &NSMenu, id: Uuid, custom: bool) {
    item(mtm, m, "Change icon…", &format!("item-icon:{id}"));
    if custom {
        item(mtm, m, "Reset icon", &format!("reset-icon:{id}"));
    }
}

/// "Add to folder ▸" (every folder of the items' space, nested ones indented) and "New folder
/// with this tab". `ids` are what the menu acts on; the command carries them comma-joined.
pub(crate) fn to_folder(mtm: MainThreadMarker, c: &Controller, m: &NSMenu, ids: &[Uuid]) {
    let Some(&first) = ids.first() else { return };
    let Some(space) = c.tree().space_id_of(first) else { return };
    let joined = ids.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",");
    let skip: std::collections::HashSet<Uuid> = ids.iter().flat_map(|&i| c.tree().subtree(i)).collect();
    let folders: Vec<_> = c
        .tree()
        .items
        .iter()
        .filter(|f| f.deleted_at.is_none() && f.is_folder() && f.live.is_none() && !skip.contains(&f.id))
        .filter(|f| c.tree().space_id_of(f.id) == Some(space))
        .collect();
    if !folders.is_empty() {
        let sub = submenu(mtm, m, "Add to folder");
        for f in folders {
            item(mtm, &sub, f.display_title(), &format!("to-folder:{}:{joined}", f.id));
        }
    }
    let title = if ids.len() > 1 { "New folder with these tabs" } else { "New folder with this tab" };
    item(mtm, m, title, &format!("folder-with:{joined}"));
}

/// One item per profile (the space's own ticked); picking one sets the space's profile.
fn profile_items(mtm: MainThreadMarker, sub: &NSMenu, c: &Controller, space: Uuid) {
    let mine = c.tree().store_of(space);
    for p in c.tree().profiles() {
        let i = item(mtm, sub, &p.name, &format!("profile:{space}:{}", p.id));
        i.setImage(Some(&icons::image(&p.icon, 16.0, &icons_dir(), true)));
        i.setState(if Some(p.id) == mine { 1 } else { 0 });
    }
}

fn space_menu(mtm: MainThreadMarker, c: &Controller, space: Uuid) -> Retained<NSMenu> {
    let m = menu(mtm);
    item(mtm, &m, "Rename…", &format!("rename-space:{space}"));
    item(mtm, &m, "Change icon…", &format!("space-icon:{space}"));
    let sub = submenu(mtm, &m, "Profile");
    profile_items(mtm, &sub, c, space);
    sub.addItem(&NSMenuItem::separatorItem(mtm));
    item(mtm, &sub, "New profile with separate logins…", &format!("new-profile:{space}"));
    item(mtm, &sub, "Manage profiles…", "profiles");
    item(mtm, &m, "Put this space's tabs to sleep", &format!("unload-space:{space}"));
    let keep = c.tree().space(space).is_some_and(|s| s.keep_awake);
    let i = item(mtm, &m, "Keep this space awake", &format!("keep-awake:{space}"));
    i.setState(if keep { 1 } else { 0 });
    let order: Vec<Uuid> = c.tree().ordered_spaces().iter().map(|s| s.id).collect();
    for (title, verb, left) in [("Move left", "space-left", true), ("Move right", "space-right", false)] {
        let i = item(mtm, &m, title, &format!("{verb}:{space}"));
        i.setEnabled(super::tiles::step_after(&order, space, left).is_some());
    }
    if c.tree().ordered_spaces().len() > 1 {
        item(mtm, &m, "Unload other spaces", &format!("unload-others:{space}"));
        let sub = submenu(mtm, &m, "Move all tabs to");
        for s in c.tree().ordered_spaces().into_iter().filter(|s| s.id != space) {
            let i = item(mtm, &sub, &s.name, &format!("move-all:{space}:{}", s.id));
            i.setImage(Some(&icons::image(&s.icon_value(), 16.0, &icons_dir(), true)));
        }
    }
    // Items other features add (the theme editor's "Edit theme…").
    if let Some(cx) = crate::context::context() {
        for f in crate::features::FEATURES {
            f.space_menu(&cx, space, &m);
        }
    }
    m.addItem(&NSMenuItem::separatorItem(mtm));
    let delete = item(mtm, &m, "Delete space", &format!("delete-space:{space}"));
    delete.setEnabled(c.tree().ordered_spaces().len() > 1);
    m
}

/// "Tab layout ▸": vertical sidebar, horizontal tabs or both, the current one ticked. On the
/// sidebar's and the tab strip's menus.
pub(crate) fn layout_menu(mtm: MainThreadMarker, m: &NSMenu) {
    let now = crate::context::context()
        .map(|cx| crate::features::window::layout::read(&cx.settings.borrow()).tabs)
        .unwrap_or_default();
    let sub = submenu(mtm, m, "Tab layout");
    for t in onyx_core::layout::TabLayout::ALL {
        let i = item(mtm, &sub, t.title(), &format!("layout-tabs:{}", t.as_setting()));
        i.setState(if t == now { 1 } else { 0 });
    }
}

/// Right-click on the sidebar's empty space (Zen's sidebar menu).
pub fn blank_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let m = menu(mtm);
    let Some(b) = browser() else { return m };
    let c = b.controller.borrow();
    let space = c.current_space();
    let compact = crate::context::context()
        .and_then(|cx| cx.settings.borrow().value_json("compact.enabled").and_then(|v| v.as_bool()))
        .unwrap_or(false);
    let sub = submenu(mtm, &m, "Compact mode");
    item(mtm, &sub, if compact { "Turn off compact mode" } else { "Turn on compact mode" }, "palette:toggle-compact-mode");
    m.addItem(&NSMenuItem::separatorItem(mtm));
    item(mtm, &m, "New tab", "palette:new-tab");
    if !c.is_private() {
        item(mtm, &m, "New folder", "palette:new-folder");
        // "New live folder" and "Edit theme…" come from their features, as in the space menu.
        if let Some(cx) = crate::context::context() {
            for f in crate::features::FEATURES {
                f.space_menu(&cx, space, &m);
            }
        }
        let sub = submenu(mtm, &m, "Set profile");
        profile_items(mtm, &sub, &c, space);
        sub.addItem(&NSMenuItem::separatorItem(mtm));
        item(mtm, &sub, "New profile with separate logins…", &format!("new-profile:{space}"));
        item(mtm, &sub, "Manage profiles…", "profiles");
    }
    m.addItem(&NSMenuItem::separatorItem(mtm));
    let has_tab = c.selected().is_some();
    item(mtm, &m, "Reload selected tab", "palette:reload-tab").setEnabled(has_tab);
    item(mtm, &m, "Bookmark selected tab…", "palette:add-bookmark").setEnabled(has_tab && !c.is_private());
    item(mtm, &m, "Select all tabs", "select-all-tabs");
    item(mtm, &m, "Reopen closed tab", "palette:reopen-closed-tab");
    m.addItem(&NSMenuItem::separatorItem(mtm));
    let right = crate::context::context()
        .and_then(|cx| cx.settings.borrow().value_json("layout.sidebar_right").and_then(|v| v.as_bool()))
        .unwrap_or(false);
    item(mtm, &m, "Tabs on the right", "palette:toggle-tabs-on-right").setState(if right { 1 } else { 0 });
    layout_menu(mtm, &m);
    m
}

/// The tab strip's space switcher: every space, the current one ticked, and "New space".
fn spaces_menu(mtm: MainThreadMarker, c: &Controller) -> Retained<NSMenu> {
    let m = menu(mtm);
    let current = c.current_space();
    for s in c.tree().ordered_spaces() {
        let i = item(mtm, &m, &s.name, &format!("space:{}", s.id));
        i.setImage(Some(&icons::image(&s.icon_value(), 16.0, &icons_dir(), false)));
        i.setState(if s.id == current { 1 } else { 0 });
    }
    if !c.is_private() {
        m.addItem(&NSMenuItem::separatorItem(mtm));
        item(mtm, &m, "New space", "new-space");
    }
    m
}

/// The space menu, for the self-test's check of its items.
pub fn space_menu_for_test(mtm: MainThreadMarker, space: Uuid) -> Retained<NSMenu> {
    let b = browser().expect("window");
    let c = b.controller.borrow();
    space_menu(mtm, &c, space)
}

pub fn profile_menu_for_test(mtm: MainThreadMarker) -> Retained<NSMenu> {
    profile_menu(mtm, Uuid::nil())
}

fn profile_menu(mtm: MainThreadMarker, store: Uuid) -> Retained<NSMenu> {
    let m = menu(mtm);
    item(mtm, &m, "New profile…", "new-profile");
    m.addItem(&NSMenuItem::separatorItem(mtm));
    item(mtm, &m, "Rename profile…", &format!("rename-profile:{store}"));
    item(mtm, &m, "Change profile icon…", &format!("profile-icon:{store}"));
    item(mtm, &m, "Manage profiles…", "profiles");
    m
}

/// Which split items a tab's menu offers: "Split with current tab" for another tab that is not
/// already in the current tab's split, "Remove from split" for a tab that is in one.
pub fn split_choices(selected: Option<Uuid>, tab: Uuid, tab_group: Option<Uuid>, selected_group: Option<Uuid>) -> (bool, bool) {
    let split_with = selected.is_some_and(|s| s != tab) && (tab_group.is_none() || tab_group != selected_group);
    (split_with, tab_group.is_some())
}

/// The context menu of a sidebar row or favourite tile.
pub fn row_menu(mtm: MainThreadMarker, id: Uuid) -> Retained<NSMenu> {
    let m = menu(mtm);
    let Some(b) = browser() else { return m };
    let c = b.controller.borrow();
    let Some(it) = c.tree().item(id) else { return m };
    let private = c.is_private();
    let section = c.tree().section_of(id);
    if !it.is_folder() {
        item(mtm, &m, "Reload tab", &format!("reload-tab:{id}"));
        item(mtm, &m, "Duplicate tab", &format!("duplicate:{id}"));
        item(mtm, &m, "Rename tab", &format!("rename:{id}"));
        icon_items(mtm, &m, id, it.custom_icon.is_some());
        // A sleeping tab makes no sound, but a mute the user chose stays until they undo it.
        let live = b
            .pages
            .borrow()
            .get(id)
            .and_then(|p| onyx_engine_webkit::private::is_audio_muted(p.web_view()));
        // A sleeping tab can be muted too: the mute is remembered and applied when it wakes.
        let muted = live.unwrap_or_else(|| crate::features::options::remembered_muted(id));
        let title = if muted { "Unmute tab" } else { "Mute tab" };
        item(mtm, &m, title, &format!("mute:{id}"));
        m.addItem(&NSMenuItem::separatorItem(mtm));
    }
    if it.is_folder() {
        item(mtm, &m, "New subfolder", &format!("new-folder:{id}"));
        item(mtm, &m, "Unpack folder", &format!("unpack:{id}"));
        if !private {
            item(mtm, &m, "Convert to space", &format!("to-space:{id}"));
        }
        item(mtm, &m, "Rename folder", &format!("rename:{id}"));
        icon_items(mtm, &m, id, it.custom_icon.is_some());
        m.addItem(&NSMenuItem::separatorItem(mtm));
        item(mtm, &m, "Sort tabs A to Z", &format!("sort-folder:{id}"));
        if !c.tabs_in_folder(id).is_empty() {
            item(mtm, &m, "Put tabs in this folder to sleep", &format!("unload-folder:{id}"));
        }
        item(mtm, &m, "Expand all folders", "expand-all");
        item(mtm, &m, "Collapse all folders", "collapse-all");
    } else {
        match section {
            Some(Parent::Favorites { .. } | Parent::Pinned { .. }) => {
                item(mtm, &m, "Reset to pinned page", &format!("reset:{id}"));
                item(mtm, &m, "Edit pinned URL…", &format!("edit-url:{id}"));
                item(mtm, &m, "Replace with current URL", &format!("replace-home:{id}"));
                item(mtm, &m, "Open in new tab", &format!("open-new:{id}"));
                if b.is_awake(id) {
                    item(mtm, &m, "Close tab", &format!("close-fav:{id}"));
                }
                if matches!(section, Some(Parent::Favorites { .. })) {
                    item(mtm, &m, "Remove from favourites", &format!("fav-remove:{id}"));
                } else {
                    item(mtm, &m, "Unpin", &format!("unpin:{id}"));
                }
            }
            _ => {
                if !private {
                    item(mtm, &m, "Add to favourites", &format!("fav-add:{id}"));
                }
                item(mtm, &m, "Pin tab", &format!("pin:{id}"));
            }
        }
    }
    if !it.is_folder() {
        let group = |t| c.device().group_of(t).map(|g| g.id);
        let (split_with, remove) = split_choices(c.selected(), id, group(id), c.selected().and_then(group));
        if split_with {
            item(mtm, &m, "Open in split view on the left", &format!("split-left:{id}"));
            item(mtm, &m, "Open in split view on the right", &format!("split-with:{id}"));
        }
        if remove {
            item(mtm, &m, "Remove from split", &format!("unsplit:{id}"));
        }
    }
    if !it.is_folder() {
        if it.url().is_some() {
            item(mtm, &m, "Copy link", &format!("copy-link:{id}"));
            item(mtm, &m, "Copy link as Markdown", &format!("copy-md:{id}"));
            item(mtm, &m, "Share…", &format!("share-tab:{id}"));
        }
        to_folder(mtm, &c, &m, &[id]);
        let can_sleep = b.can_sleep(id);
        let others = !b.pages.borrow().sleepable().is_empty();
        if can_sleep || others {
            m.addItem(&NSMenuItem::separatorItem(mtm));
        }
        if can_sleep {
            item(mtm, &m, "Put tab to sleep", &format!("sleep:{id}"));
        }
        if others {
            item(mtm, &m, "Put other tabs to sleep", "sleep-others");
        }
    }
    if !private {
        move_to_space(mtm, &c, &m, id);
    }
    let in_list = !it.is_folder() && matches!(section, Some(Parent::Tabs { .. }));
    if in_list && !private {
        item(mtm, &m, "Move to new window", &format!("new-window:{id}"));
    }
    let targets = if in_list { crate::features::shell::recent::move_targets(&b) } else { Vec::new() };
    if !targets.is_empty() {
        let sub = submenu(mtm, &m, "Move to window");
        for w in targets {
            let title = w.window.title().to_string();
            item(mtm, &sub, &title, &format!("to-window:{id}:{}", w.id));
        }
    }
    // Items other features add (live folders' "Refresh").
    if let Some(cx) = crate::context::context() {
        for f in crate::features::FEATURES {
            f.item_menu(&cx, id, &m);
        }
    }
    m.addItem(&NSMenuItem::separatorItem(mtm));
    if !it.is_folder() {
        if !c.other_tabs(id).is_empty() {
            item(mtm, &m, "Close other tabs", &format!("close-others:{id}"));
        }
        if !c.tabs_above(id).is_empty() {
            item(mtm, &m, "Close tabs above", &format!("close-above:{id}"));
        }
        if !c.tabs_below(id).is_empty() {
            item(mtm, &m, "Close tabs below", &format!("close-below:{id}"));
        }
    }
    item(mtm, &m, "Close", &format!("close:{id}"));
    m
}

// MARK: - Commands

/// "Unload space": every tab of `space` (pinned tabs, favourites and folders' tabs too), except
/// `shown`, which stays so the page area never goes blank.
fn tabs_to_unload(tree: &onyx_core::tree::TabTree, space: Uuid, shown: Option<Uuid>) -> Vec<Uuid> {
    tree.items
        .iter()
        .filter(|i| i.deleted_at.is_none() && !i.is_folder() && Some(i.id) != shown)
        .filter(|i| tree.space_id_of(i.id) == Some(space))
        .map(|i| i.id)
        .collect()
}

fn uuid(s: Option<&str>) -> Option<Uuid> {
    s.and_then(|s| Uuid::parse_str(s).ok())
}

fn report<T>(what: &str, r: Result<T, onyx_core::model::TreeError>) {
    if let Err(e) = r {
        eprintln!("onyx: couldn't {what}: {e}");
        // The user asked for it, so say it didn't happen.
        if let Some(b) = browser() {
            b.toast(&format!("Couldn't {what}: {e}"));
        }
    }
}

/// Runs a sidebar command in the front window.
pub fn run(cmd: &str) {
    let Some(b) = browser() else { return };
    // A web address dropped on the favourites grid (it holds colons, so before the split).
    if let Some(dropped) = cmd.strip_prefix("fav-url:") {
        let (url, title) = dropped.split_once('\n').unwrap_or((dropped, ""));
        match url::Url::parse(url) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => {
                report("add a favourite", b.controller.borrow_mut().add_favorite(url, title));
            }
            _ => eprintln!("onyx: only web addresses can be favourites"),
        }
        return;
    }
    if let Some(id) = cmd.strip_prefix("palette:") {
        // Run after the menu closes, as if chosen in the command bar.
        let id = id.to_owned();
        DispatchQueue::main().exec_async(move || {
            crate::features::command_bar::run_palette(&id);
        });
        return;
    }
    if let Some(layout) = cmd.strip_prefix("layout-tabs:") {
        if let Some(cx) = crate::context::context() {
            crate::features::settings_ui::set(&cx, "layout.tabs", layout.into());
        }
        return;
    }
    if cmd == "profile-switcher" {
        let m = menu(b.window.mtm());
        {
            let c = b.controller.borrow();
            profile_items(b.window.mtm(), &m, &c, c.current_space());
        }
        m.addItem(&NSMenuItem::separatorItem(b.window.mtm()));
        item(b.window.mtm(), &m, "New profile…", "new-profile");
        // The menu runs its own loop: nothing may hold the controller while it's open.
        pop_up(&m, &b.sidebar.header_view());
        return;
    }
    if cmd == "spaces-menu" {
        let m = spaces_menu(b.window.mtm(), &b.controller.borrow());
        pop_up(&m, &b.sidebar.strip().switcher());
        return;
    }
    if cmd == "select-all-tabs" {
        b.sidebar.select_all_rows();
        return;
    }
    let mtm = b.window.mtm();
    let mut parts = cmd.split(':');
    let verb = parts.next().unwrap_or_default();
    let a = uuid(parts.next());
    let second = uuid(parts.next());
    let ctl = &b.controller;
    match (verb, a) {
        ("select", Some(id)) => report("select that favourite", ctl.borrow_mut().select(id)),
        ("space", Some(id)) => report("switch space", ctl.borrow_mut().switch_space(id)),
        ("prev", _) => report("switch space", ctl.borrow_mut().next_space(false)),
        ("next", _) => report("switch space", ctl.borrow_mut().next_space(true)),
        ("new-space", _) => new_space(&b),
        ("profiles", _) => super::profiles::show(&b),
        // Nook's "Clear": the loose tabs go to the archive, where they can be reopened.
        ("clear-tabs", _) => {
            let ids = crate::features::sidebar::clearable_tabs(&ctl.borrow());
            super::bulk::close_many(&b, ids);
        }
        ("more", _) => b.sidebar.show_more(),
        ("more-item", _) => {
            if let Some(n) = cmd.strip_prefix("more-item:").and_then(|n| n.parse::<usize>().ok()) {
                b.sidebar.choose_overflow(n);
            }
        }
        // The list of recent downloads, opening upward from the button (never Finder).
        ("downloads", _) => crate::features::downloads::toggle_from_bar(b.id),
        ("more-favorites", _) => {
            let m = menu(mtm);
            let c = ctl.borrow();
            let prefs = c.prefs();
            if let Some(home) = c.tree().favorites_home(c.current_space(), prefs.favorites_shared) {
                for f in c.tree().favorites(home).into_iter().skip(prefs.favorites_max) {
                    item(mtm, &m, f.display_title(), &format!("select:{}", f.id));
                }
            }
            drop(c);
            pop_up(&m, &b.sidebar.favorites_view());
        }
        ("space-menu", Some(id)) => {
            let m = space_menu(mtm, &ctl.borrow(), id);
            pop_up(&m, &b.sidebar.header_view());
        }
        ("profile-menu", Some(store)) => pop_up(&profile_menu(mtm, store), &b.sidebar.header_view()),
        ("rename-space", Some(id)) => {
            let name = ctl.borrow().tree().space(id).map(|s| s.name.clone()).unwrap_or_default();
            let c = ctl.clone();
            ask_text(&b, "Rename space", &name, "Rename", Box::new(move |n| {
                report("rename the space", c.borrow_mut().update_space(id, Some(&n), None, None));
            }));
        }
        ("space-icon", Some(id)) => {
            let Some(icon) = ctl.borrow().tree().space(id).map(|s| s.icon_value()) else { return };
            let c = ctl.clone();
            IconPicker::show(mtm, &b.sidebar.header_view(), icon, "Space icon", true, icons_dir(), Box::new(move |i| {
                let (wire, hex) = (i.glyph.to_wire(), i.colour.to_hex());
                report("change the icon", c.borrow_mut().update_space(id, None, Some(&wire), Some(&hex)));
            }));
        }
        ("profile", Some(space)) => report("change profile", ctl.borrow_mut().set_profile(space, second, None)),
        ("new-profile", Some(space)) => {
            let c = ctl.clone();
            ask_text(&b, "New profile with separate logins", "", "Create", Box::new(move |n| {
                report("make a profile", c.borrow_mut().set_profile(space, None, Some(&n)));
            }));
        }
        ("new-profile", None) => new_profile(&b),
        ("keep-awake", Some(id)) => {
            let keep = !ctl.borrow().tree().space(id).is_some_and(|s| s.keep_awake);
            report("keep the space awake", ctl.borrow_mut().set_space_keep_awake(id, keep));
        }
        ("unload-space", Some(id)) => {
            let ids = {
                let c = ctl.borrow();
                tabs_to_unload(c.tree(), id, c.selected())
            };
            b.sleep(ids);
        }
        ("unload-others", Some(keep)) => {
            let ids = {
                let c = ctl.borrow();
                let shown = c.selected();
                c.tree().ordered_spaces().into_iter().filter(|s| s.id != keep).flat_map(|s| tabs_to_unload(c.tree(), s.id, shown)).collect()
            };
            b.sleep(ids);
        }
        ("move-all", Some(from)) => {
            if let Some(to) = second {
                let name = ctl.borrow().tree().space(to).map(|s| s.name.clone()).unwrap_or_default();
                let moved = ctl.borrow_mut().move_all_tabs_to_space(from, to);
                match moved {
                    Ok(0) => b.toast("There are no tabs to move."),
                    Ok(n) => b.toast(&format!("Moved {n} {} to {name}.", if n == 1 { "item" } else { "items" })),
                    Err(e) => report("move the tabs", Err::<(), _>(e)),
                }
            }
        }
        ("space-left", Some(id)) | ("space-right", Some(id)) => {
            let order: Vec<Uuid> = ctl.borrow().tree().ordered_spaces().iter().map(|s| s.id).collect();
            if let Some(after) = super::tiles::step_after(&order, id, verb == "space-left") {
                report("move the space", ctl.borrow_mut().move_space(id, after));
            }
        }
        // A space dragged onto another takes its place.
        ("move-space", Some(id)) => {
            let order: Vec<Uuid> = ctl.borrow().tree().ordered_spaces().iter().map(|s| s.id).collect();
            if let Some(after) = second.and_then(|on| super::tiles::reorder_after(&order, id, on)) {
                report("move the space", ctl.borrow_mut().move_space(id, after));
            }
        }
        ("delete-space", Some(id)) => report("delete the space", ctl.borrow_mut().delete_space(id)),
        ("rename-profile", Some(store)) => {
            let name = ctl.borrow().tree().profiles().into_iter().find(|p| p.id == store).map(|p| p.name).unwrap_or_default();
            let c = ctl.clone();
            ask_text(&b, "Rename profile", &name, "Rename", Box::new(move |n| {
                report("rename the profile", c.borrow_mut().update_profile(store, Some(&n), None));
            }));
        }
        ("profile-icon", Some(store)) => {
            let Some(p) = ctl.borrow().tree().profiles().into_iter().find(|p| p.id == store) else { return };
            let c = ctl.clone();
            IconPicker::show(mtm, &b.sidebar.header_view(), p.icon, "Profile icon", false, icons_dir(), Box::new(move |i| {
                report("change the profile icon", c.borrow_mut().update_profile(store, None, Some(&i.glyph.to_wire())));
            }));
        }
        ("move", Some(item)) | ("drop-space", Some(item)) => {
            // "move:<item>:<space>" from menus, "drop-space:<space>:<items>" from drops (a
            // dragged selection brings several, comma-joined).
            if verb == "move" {
                if let Some(space) = second {
                    report("move it to that space", ctl.borrow_mut().move_to_space(item, space));
                }
            } else {
                for moved in ids_in(cmd) {
                    report("move it to that space", ctl.borrow_mut().move_to_space(moved, item));
                }
            }
        }
        // A picked set of rows (Cmd or Shift click): the ids ride at the end, comma-joined.
        ("close-many", _) => {
            let ids = ids_in(cmd);
            super::bulk::close_many(&b, ids);
        }
        ("move-many", Some(space)) => {
            for id in ids_in(cmd) {
                report("move it to that space", ctl.borrow_mut().move_to_space(id, space));
            }
        }
        ("pin-many", _) | ("unpin-many", _) => {
            let space = ctl.borrow().current_space();
            let section = if verb == "pin-many" { Parent::Pinned { space_id: space } } else { Parent::Tabs { space_id: space } };
            let targets = pin_targets(ctl.borrow().tree(), &ids_in(cmd), verb == "pin-many");
            for id in targets {
                report("move it", ctl.borrow_mut().move_item(id, section.clone(), None));
            }
        }
        ("sleep-many", _) => {
            let shown = ctl.borrow().selected();
            b.sleep(ids_in(cmd).into_iter().filter(|t| Some(*t) != shown).collect());
        }
        ("copy-links", _) | ("copy-md-many", _) => {
            let lines: Vec<String> = ids_in(cmd)
                .into_iter()
                .filter_map(|id| {
                    let url = live_url(&b, id)?;
                    Some(if verb == "copy-links" {
                        url
                    } else {
                        let title = ctl.borrow().tree().item(id).map(|i| i.display_title().to_string()).unwrap_or_default();
                        onyx_browser::controller::bulk::markdown_link(&title, &url)
                    })
                })
                .collect();
            if !lines.is_empty() {
                copy_text(&lines.join("\n"));
            }
        }
        ("fav-drop", Some(id)) => {
            let (home, order) = {
                let c = ctl.borrow();
                let home = c.tree().favorites_home(c.current_space(), c.prefs().favorites_shared);
                let order: Vec<Uuid> = home.map(|h| c.tree().favorites(h).iter().map(|f| f.id).collect()).unwrap_or_default();
                (home, order)
            };
            if !order.contains(&id) {
                // A sidebar row dropped on the grid becomes a favourite.
                report("add a favourite", ctl.borrow_mut().make_favorite(id));
            } else if let (Some(home), Some(after)) = (home, second.and_then(|on| super::tiles::reorder_after(&order, id, on))) {
                report("reorder the favourites", ctl.borrow_mut().move_item(id, Parent::Favorites { space_id: home }, after));
            }
        }
        ("fav-add", Some(id)) => report("add a favourite", ctl.borrow_mut().make_favorite(id)),
        ("fav-remove", Some(id)) => report("remove the favourite", ctl.borrow_mut().remove_favorite(id)),
        ("pin", Some(id)) => {
            let space = ctl.borrow().current_space();
            report("pin the tab", ctl.borrow_mut().move_item(id, Parent::Pinned { space_id: space }, None));
        }
        ("unpin", Some(id)) => {
            let space = ctl.borrow().current_space();
            report("unpin the tab", ctl.borrow_mut().move_item(id, Parent::Tabs { space_id: space }, None));
        }
        ("reset", Some(id)) => {
            let outcomes = ctl.borrow_mut().reset_pinned(id);
            b.perform_close_outcomes(outcomes);
        }
        ("edit-url", Some(id)) => {
            let url = ctl.borrow().tree().item(id).and_then(|i| i.url().map(|u| u.to_string())).unwrap_or_default();
            let c = ctl.clone();
            ask_text(&b, "Edit pinned URL", &url, "Save", Box::new(move |s| {
                use onyx_core::url_input::Navigation;
                match crate::features::window::interpret_typed(&s) {
                    Navigation::Go(u) => report("change the pinned URL", c.borrow_mut().set_home_url(id, u)),
                    _ => eprintln!("onyx: not a web address: {s:?}"),
                }
            }));
        }
        ("replace-home", Some(id)) => report("replace the pinned URL", ctl.borrow_mut().replace_home_with_current(id)),
        ("open-new", Some(id)) => {
            let made = ctl.borrow_mut().open_pinned_in_new_tab(id);
            if let Ok(new) = made {
                report("select the new tab", ctl.borrow_mut().select(new));
            }
        }
        ("new-folder", Some(id)) => report("make a folder", ctl.borrow_mut().create_folder("New folder", Parent::Folder { item_id: id }).map(|_| ())),
        ("unpack", Some(id)) => report("unpack the folder", ctl.borrow_mut().unpack_folder(id)),
        ("to-space", Some(id)) => report("turn the folder into a space", ctl.borrow_mut().folder_to_space(id).map(|_| ())),
        ("rename", Some(id)) => {
            // In the row, like Vivaldi and Nook; the sheet only when the row is not on screen.
            if !b.sidebar.begin_rename(id) {
                let title = ctl.borrow().tree().item(id).map(|i| i.display_title().to_string()).unwrap_or_default();
                let c = ctl.clone();
                ask_text(&b, "Rename", &title, "Rename", Box::new(move |t| {
                    report("rename", c.borrow_mut().rename(id, &t));
                }));
            }
        }
        ("split-left", Some(id)) => {
            crate::features::split_view::split::split_with_on(&b.cx, id, onyx_core::split::Side::Left)
        }
        ("split-with", Some(id)) => crate::features::split_view::split::split_with(&b.cx, id),
        ("unsplit", Some(id)) => crate::features::split_view::split::remove_from_split(&b.cx, id),
        ("close", Some(id)) => report("close it", ctl.borrow_mut().close(id)),
        // A favourite's page unloads and the favourite stays (the one on screen steps aside first).
        ("close-fav", Some(id)) => {
            if ctl.borrow().selected() == Some(id) {
                ctl.borrow_mut().select_other_than(id);
            }
            b.perform_close_outcomes(vec![CloseOutcome::Unload(id)]);
        }
        ("reload-tab", Some(id)) => {
            use onyx_engine::PageView;
            let page = b.pages.borrow().get(id);
            match page {
                Some(page) => page.reload(),
                // A sleeping tab wakes and loads in the background; the tab you are on stays.
                None => {
                    let _ = b.page_for(id);
                }
            }
        }
        ("duplicate", Some(id)) => report("duplicate the tab", ctl.borrow_mut().duplicate(id).map(|_| ())),
        ("mute", Some(id)) => {
            let page = b.pages.borrow().get(id);
            crate::features::options::toggle_tab_mute(id, page.as_ref().map(|p| p.web_view()));
        }
        ("close-others", Some(id)) => {
            let ids = ctl.borrow().other_tabs(id);
            if ctl.borrow().selected() != Some(id) {
                report("select the tab", ctl.borrow_mut().select(id));
            }
            super::bulk::close_many(&b, ids);
        }
        ("close-above", Some(id)) => {
            let ids = ctl.borrow().tabs_above(id);
            super::bulk::close_many(&b, ids);
        }
        ("item-icon", Some(id)) => {
            let Some(it) = ctl.borrow().tree().item(id).cloned() else { return };
            let colour = ctl
                .borrow()
                .tree()
                .space_id_of(id)
                .and_then(|s| ctl.borrow().tree().space(s).map(|s| s.icon_value().colour))
                .or_else(|| Rgb::from_hex(onyx_core::icon::DEFAULT_HEX))
                .expect("default hex parses");
            let current = Icon { glyph: Glyph::parse(it.custom_icon.as_deref().unwrap_or("")), colour };
            let c = ctl.clone();
            let title = if it.is_folder() { "Folder icon" } else { "Tab icon" };
            IconPicker::show(mtm, &b.sidebar.header_view(), current, title, false, icons_dir(), Box::new(move |i| {
                report("change the icon", c.borrow_mut().set_item_icon(id, Some(&i.glyph.to_wire())));
            }));
        }
        ("reset-icon", Some(id)) => report("reset the icon", ctl.borrow_mut().set_item_icon(id, None)),
        ("sort-folder", Some(id)) => report("sort the folder", ctl.borrow_mut().sort_folder(id)),
        ("unload-folder", Some(id)) => {
            let ids = {
                let c = ctl.borrow();
                let shown = c.selected();
                c.tabs_in_folder(id).into_iter().filter(|t| Some(*t) != shown).collect()
            };
            b.sleep(ids);
        }
        ("expand-all", _) => ctl.borrow_mut().set_all_folders_open(true),
        ("collapse-all", _) => ctl.borrow_mut().set_all_folders_open(false),
        ("to-folder", Some(folder)) => {
            let ids = ids_in(cmd);
            report("add to the folder", ctl.borrow_mut().move_into_folder(&ids, folder));
        }
        ("folder-with", _) => {
            let ids = ids_in(cmd);
            report("make a folder", ctl.borrow_mut().folder_with(&ids, "New folder").map(|_| ()));
        }
        ("copy-md", Some(id)) => {
            let (title, url) = {
                let c = ctl.borrow();
                let open = c.device().open_pages.get(&id);
                let item = c.tree().item(id);
                let title = open.map(|p| p.title.clone()).or_else(|| item.map(|i| i.display_title().to_string()));
                (title.unwrap_or_default(), live_url(&b, id))
            };
            if let Some(url) = url {
                copy_text(&onyx_browser::controller::bulk::markdown_link(&title, &url));
            }
        }
        ("share-tab", Some(id)) => {
            let url = live_url(&b, id).and_then(|u| url::Url::parse(&u).ok());
            crate::features::privacy::share::share_url(&b, url.as_ref());
        }
        ("close-below", Some(id)) => {
            let ids = ctl.borrow().tabs_below(id);
            super::bulk::close_many(&b, ids);
        }
        ("to-window", Some(id)) => {
            if let Some(to) = cmd.rsplit(':').next().and_then(|s| s.parse::<u64>().ok()) {
                crate::features::shell::recent::move_tab(b.id, to, id);
            }
        }
        ("new-window", _) => move_tabs_to_new_window(&b, &ids_in(cmd), None),
        ("sleep", Some(id)) if b.can_sleep(id) => b.sleep_tab(id),
        ("sleep-others", _) => b.sleep_others(),
        ("copy-link", Some(id)) => {
            if let Some(url) = live_url(&b, id) {
                copy_text(&url);
            }
        }
        _ => eprintln!("onyx: unknown sidebar command {cmd}"),
    }
}

/// The page the tab is on (a pinned tab or favourite may have left its home URL), else its URL.
fn live_url(b: &Browser, id: Uuid) -> Option<String> {
    let ctl = &b.controller;
    let live = b.page_url(id).or_else(|| ctl.borrow().device().open_pages.get(&id).map(|p| p.url.clone()));
    live.map(|u| u.to_string())
        .or_else(|| ctl.borrow().tree().item(id).and_then(|i| i.url().map(|u| u.to_string())))
}

fn copy_text(text: &str) {
    let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: NSPasteboardTypeString is a static AppKit constant.
    pb.setString_forType(&NSString::from_str(text), unsafe { objc2_app_kit::NSPasteboardTypeString });
}

/// The comma-joined item ids that end a command ("to-folder:<folder>:<a>,<b>", "folder-with:<a>,<b>").
fn ids_in(cmd: &str) -> Vec<Uuid> {
    cmd.rsplit(':').next().unwrap_or_default().split(',').filter_map(|s| Uuid::parse_str(s).ok()).collect()
}

/// Closes each tab (they go to the archive, so Reopen closed tab brings them back).
pub(super) fn close_all(ctl: &Rc<RefCell<Controller>>, ids: Vec<Uuid>) {
    for id in ids {
        // A tab that went with its folder is already closed.
        if ctl.borrow().tree().item(id).is_some() {
            report("close it", ctl.borrow_mut().close(id));
        }
    }
}

/// "Move to new window": the tabs, with their live pages, leave this window for one new window
/// with its own tab list (an unsynced window), whose top-left corner goes to `at` when given.
/// The tabs are closed here, so they can be reopened. Only loose tabs go; a private window's
/// never leave it.
pub(crate) fn move_tabs_to_new_window(src: &Rc<Browser>, ids: &[Uuid], at: Option<NSPoint>) {
    if src.controller.borrow().is_private() {
        return;
    }
    if loose_tabs(src, ids).is_empty() {
        return;
    }
    let Some(dst) = crate::features::window::open_window(crate::features::window::SyncKind::Unsynced, None) else {
        return src.toast("Couldn't open a new window.");
    };
    move_tabs_into(src, &dst, ids);
    if let Some(p) = at {
        dst.window.setFrameTopLeftPoint(p);
    }
    dst.window.makeKeyAndOrderFront(None);
}

/// Moves the loose tabs among `ids` from `src` into `dst` with their live pages, and closes
/// them in `src`. The caller checks that the windows may exchange tabs.
pub(crate) fn move_tabs_into(src: &Rc<Browser>, dst: &Rc<Browser>, ids: &[Uuid]) {
    let tabs = loose_tabs(src, ids);
    for (id, url, title) in tabs {
        let page = src.release_page(id);
        let tab = {
            let mut c = dst.controller.borrow_mut();
            c.new_tab(url.clone(), &title, onyx_core::model::SidebarSection::Tabs).ok().and_then(|()| c.selected())
        };
        if let (Some(tab), Some(page)) = (tab, page) {
            dst.adopt_moved_page(tab, page, url);
        }
        report("close the moved tab", src.controller.borrow_mut().close(id));
    }
}

/// The loose tabs among `ids` (address, title) a window may move: tabs in the Tabs section.
fn loose_tabs(src: &Browser, ids: &[Uuid]) -> Vec<(Uuid, url::Url, String)> {
    {
        let c = src.controller.borrow();
        ids.iter()
            .filter(|&&id| {
                c.tree().item(id).is_some_and(|i| !i.is_folder())
                    && matches!(c.tree().section_of(id), Some(Parent::Tabs { .. }))
            })
            .filter_map(|&id| {
                let item = c.tree().item(id);
                let open = c.device().open_pages.get(&id);
                let url = src
                    .page_url(id)
                    .or_else(|| open.map(|p| p.url.clone()))
                    .or_else(|| item.and_then(|i| i.url().cloned()))?;
                let title = open.map(|p| p.title.clone()).or_else(|| item.map(|i| i.display_title().to_string()));
                Some((id, url, title.unwrap_or_default()))
            })
            .collect()
    }
}

pub(crate) fn pop_up(menu: &NSMenu, view: &NSView) {
    crate::features::window::pop_up_at(menu, NSPoint::new(0.0, view.bounds().size.height + 4.0), view);
}

/// A sheet with one text field; `on_ok` gets the trimmed, non-empty text.
fn ask_text(b: &Browser, message: &str, initial: &str, ok: &str, on_ok: Box<dyn Fn(String)>) {
    let mtm = b.window.mtm();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    alert.addButtonWithTitle(&NSString::from_str(ok));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    let field = NSTextField::textFieldWithString(&NSString::from_str(initial), mtm);
    field.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(260.0, 24.0)));
    field.setAccessibilityLabel(Some(&NSString::from_str(message)));
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    let handler = RcBlock::new(move |response: isize| {
        let text = field.stringValue().to_string().trim().to_string();
        if response == NSAlertFirstButtonReturn && !text.is_empty() {
            on_ok(text);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&b.window, Some(&handler));
}

thread_local! {
    /// Self-test only: the name and "new space" answer `new_profile` uses instead of asking.
    static TEST_PROFILE_ANSWER: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
}

/// Answers the next `new_profile` without asking (self-test).
pub fn answer_new_profile(name: &str, new_space: bool) {
    TEST_PROFILE_ANSWER.with(|a| *a.borrow_mut() = Some((name.to_string(), new_space)));
}

/// Makes a profile named `name`: on a new space (the default) or on the current space.
fn make_profile(c: &Rc<RefCell<Controller>>, name: &str, new_space: bool) {
    let mut c = c.borrow_mut();
    if !new_space {
        let space = c.current_space();
        return report("make a profile", c.set_profile(space, None, Some(name)));
    }
    let made = c.new_space(name, "circle", "#7C7C7C", true).and_then(|id| match c.tree().store_of(id) {
        Some(store) => c.update_profile(store, Some(name), None),
        None => Ok(()),
    });
    report("make a profile", made);
}

/// "New profile…": asks for a name, then whether the current space takes it or a new space does.
pub fn new_profile(b: &Browser) {
    if let Some((name, new_space)) = TEST_PROFILE_ANSWER.with(|a| a.borrow_mut().take()) {
        return make_profile(&b.controller, &name, new_space);
    }
    ask_text(b, "New profile", "", "Next", Box::new(|name| {
        // After this alert has closed, so the second one can open.
        crate::later(0, move || {
            let Some(b) = browser() else { return };
            let alert = NSAlert::new(b.window.mtm());
            alert.setMessageText(ns_string!("Where should the new profile go?"));
            alert.setInformativeText(ns_string!("A profile keeps its own logins and cookies."));
            for t in ["New space with this profile", "Use for this space", "Cancel"] {
                alert.addButtonWithTitle(&NSString::from_str(t));
            }
            let c = b.controller.clone();
            let handler = RcBlock::new(move |r: isize| {
                if r == NSAlertFirstButtonReturn || r == objc2_app_kit::NSAlertSecondButtonReturn {
                    make_profile(&c, &name, r == NSAlertFirstButtonReturn);
                }
            });
            alert.beginSheetModalForWindow_completionHandler(&b.window, Some(&handler));
        });
    }));
}

/// The icon chosen so far, and the button that shows it.
type NewSpace = (Rc<RefCell<Icon>>, Retained<NSButton>);

thread_local! {
    /// The new-space sheet's chosen icon and its button, while the sheet is open.
    static NEW_SPACE: RefCell<Option<NewSpace>> = const { RefCell::new(None) };
}

/// A new-space sheet, built but not yet shown.
struct Built {
    alert: Retained<NSAlert>,
    name: Retained<NSTextField>,
    choose: Retained<NSButton>,
    logins: Retained<NSPopUpButton>,
    icon: Rc<RefCell<Icon>>,
}

thread_local! {
    /// A sheet built ahead (building one takes tens of milliseconds, which a pull past the last
    /// space would otherwise spend in the middle of its settle); a fresh one is made after each use.
    static PREBUILT: RefCell<Option<Built>> = const { RefCell::new(None) };
}

/// The current space's profile name and accent, which the sheet offers.
fn sheet_defaults(b: &Browser) -> (String, Rgb) {
    let c = b.controller.borrow();
    let space = c.current_space();
    let accent = c.tree().space(space).map(|s| s.icon_value().colour);
    (
        c.tree().profile_of_space(space).map(|p| p.name).unwrap_or_default(),
        accent
            .or_else(|| Rgb::from_hex(onyx_core::icon::DEFAULT_HEX))
            .expect("default hex parses"),
    )
}

/// A new-space sheet partly built (it is made in four small steps, each in a run-loop turn).
#[derive(Default)]
struct Partial {
    step: u8,
    icon: Option<Rc<RefCell<Icon>>>,
    alert: Option<Retained<NSAlert>>,
    name: Option<Retained<NSTextField>>,
    choose: Option<Retained<NSButton>>,
    logins: Option<Retained<NSPopUpButton>>,
    note: Option<Retained<NSTextField>>,
}

thread_local! {
    static PARTIAL: RefCell<Option<Partial>> = const { RefCell::new(None) };
}

/// Builds the new-space sheet ahead of time, one small step per call, in turns of its own
/// (building it whole took 35–70 ms, which a swipe could run into). Steps wait while the pager
/// is not quiet; a call with a sheet waiting does nothing.
pub fn prepare_new_space() {
    if PREBUILT.with(|p| p.borrow().is_some()) {
        return;
    }
    let Some(b) = browser() else { return };
    if b.controller.borrow().is_private() {
        return;
    }
    if !crate::features::pager::is_quiet() {
        crate::later(150, prepare_new_space);
        return;
    }
    let mut partial = PARTIAL.with(|p| p.borrow_mut().take()).unwrap_or_default();
    if let Some(built) = build_step(&b, &mut partial) {
        PREBUILT.with(|p| *p.borrow_mut() = Some(built));
        return;
    }
    PARTIAL.with(|p| *p.borrow_mut() = Some(partial));
    crate::later(4, prepare_new_space);
}

/// One step of building the sheet; the sheet when that was the last.
fn build_step(b: &Browser, p: &mut Partial) -> Option<Built> {
    let mtm = b.window.mtm();
    match p.step {
        0 => {
            let (_, colour) = sheet_defaults(b);
            p.icon = Some(Rc::new(RefCell::new(Icon { glyph: Glyph::Dot, colour })));
            let alert = NSAlert::new(mtm);
            alert.setMessageText(ns_string!("New space"));
            alert.addButtonWithTitle(ns_string!("Create"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            p.alert = Some(alert);
        }
        1 => {
            let icon = p.icon.as_ref()?;
            let name = NSTextField::textFieldWithString(ns_string!(""), mtm);
            name.setPlaceholderString(Some(ns_string!("Name")));
            name.setAccessibilityLabel(Some(ns_string!("Space name")));
            let choose = command_button(mtm, &icons::image(&icon.borrow(), 22.0, &icons_dir(), true), "new-space-icon", "Space icon");
            choose.setTitle(ns_string!("  Choose icon…"));
            choose.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeading);
            p.name = Some(name);
            p.choose = Some(choose);
        }
        2 => {
            let (profile, _) = sheet_defaults(b);
            let logins = NSPopUpButton::new(mtm);
            logins.addItemWithTitle(&NSString::from_str(&format!("Same as {profile}")));
            logins.addItemWithTitle(ns_string!("Separate logins"));
            logins.setAccessibilityLabel(Some(ns_string!("Logins")));
            let note = NSTextField::wrappingLabelWithString(
                ns_string!("Separate logins keep cookies and sign-ins apart, and use more memory."),
                mtm,
            );
            note.setTextColor(Some(&NSColor::secondaryLabelColor()));
            note.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Caption, onyx_core::fonts::Weight::Regular)));
            p.logins = Some(logins);
            p.note = Some(note);
        }
        _ => {
            let (alert, name, choose, logins, note, icon) = (
                p.alert.take()?,
                p.name.take()?,
                p.choose.take()?,
                p.logins.take()?,
                p.note.take()?,
                p.icon.take()?,
            );
            let stack = NSStackView::new(mtm);
            stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
            stack.setAlignment(NSLayoutAttribute::Leading);
            stack.setSpacing(8.0);
            for v in [&*name as &NSView, &choose, &logins, &note] {
                stack.addArrangedSubview(v);
                v.widthAnchor().constraintEqualToConstant(260.0).setActive(true);
            }
            stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(260.0, 130.0)));
            alert.setAccessoryView(Some(&stack));
            alert.window().setInitialFirstResponder(Some(&name));
            return Some(Built { alert, name, choose, logins, icon });
        }
    }
    p.step += 1;
    None
}

/// The whole sheet at once (the user asked for it now).
fn build_new_space(b: &Browser) -> Built {
    let mut p = PARTIAL.with(|p| p.borrow_mut().take()).unwrap_or_default();
    loop {
        if let Some(built) = build_step(b, &mut p) {
            return built;
        }
    }
}

/// The new-space sheet: name, icon, and which logins the space uses.
fn new_space(b: &Browser) {
    let built = PREBUILT.with(|p| p.borrow_mut().take()).unwrap_or_else(|| build_new_space(b));
    let Built { alert, name, choose, logins, icon } = built;
    // A sheet built ahead was made for whichever space was current then.
    let (profile, colour) = sheet_defaults(b);
    name.setStringValue(ns_string!(""));
    logins.selectItemAtIndex(0);
    if let Some(item) = logins.itemAtIndex(0) {
        item.setTitle(&NSString::from_str(&format!("Same as {profile}")));
    }
    *icon.borrow_mut() = Icon { glyph: Glyph::Dot, colour };
    choose.setImage(Some(&icons::image(&icon.borrow(), 22.0, &icons_dir(), true)));
    NEW_SPACE.with(|n| *n.borrow_mut() = Some((icon.clone(), choose.clone())));

    let controller = b.controller.clone();
    let handler = RcBlock::new(move |response: isize| {
        NEW_SPACE.with(|n| n.borrow_mut().take());
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let typed = name.stringValue().to_string();
        let title = match typed.trim() {
            "" => "New space",
            t => t,
        };
        let i = icon.borrow().clone();
        let separate = logins.indexOfSelectedItem() == 1;
        report(
            "make a space",
            controller.borrow_mut().new_space(title, &i.glyph.to_wire(), &i.colour.to_hex(), separate).map(|_| ()),
        );
    });
    alert.beginSheetModalForWindow_completionHandler(&b.window, Some(&handler));
    // The next one is built in a moment, off the critical path.
    crate::later(2000, prepare_new_space);
}

/// The new-space sheet's icon button.
fn new_space_icon(mtm: MainThreadMarker) {
    let Some((icon, button)) = NEW_SPACE.with(|n| n.borrow().clone()) else { return };
    let current = icon.borrow().clone();
    let anchor = button.clone();
    IconPicker::show(mtm, &anchor, current, "Space icon", true, icons_dir(), Box::new(move |i| {
        button.setImage(Some(&icons::image(&i, 22.0, &icons_dir(), true)));
        *icon.borrow_mut() = i;
    }));
}

impl Browser {
    /// Carries out what a pinned close or reset decided: unload pages, reload home URLs.
    pub(crate) fn perform_close_outcomes(&self, outcomes: Vec<CloseOutcome>) {
        let id = self.id;
        // After the controller's own events (queued first), so the selection has moved on.
        DispatchQueue::main().exec_async(move || {
            let Some(me) = crate::features::window::find(id) else { return };
            for o in outcomes {
                match o {
                    CloseOutcome::Unload(id) => me.sleep(vec![id]),
                    CloseOutcome::Reset(id) => {
                        let home = me.controller.borrow().tree().item(id).and_then(|i| i.url().cloned());
                        if let (Some(page), Some(url)) = (me.pages.borrow().get(id), home) {
                            use onyx_engine::PageView;
                            page.load(&url);
                        }
                    }
                    CloseOutcome::Closed | CloseOutcome::Nothing => {}
                }
            }
        });
    }
}

// MARK: - Target and drop view

define_class!(
    /// Target of every step 4 sidebar button and menu item.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSpacesTarget"]
    pub struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(run:))]
        fn run_sender(&self, sender: Option<&AnyObject>) {
            let cmd = sender.and_then(|s| {
                if let Some(i) = s.downcast_ref::<NSMenuItem>() {
                    i.representedObject().and_then(|o| o.downcast::<NSString>().ok()).map(|s| s.to_string())
                } else {
                    s.downcast_ref::<NSButton>().and_then(|b| b.identifier()).map(|s| s.to_string())
                }
            });
            match cmd.as_deref() {
                Some("new-space-icon") => new_space_icon(self.mtm()),
                Some(cmd) => {
                    let cmd = cmd.to_string();
                    // Out of the click: commands borrow the controller, which the sidebar may hold.
                    DispatchQueue::main().exec_async(move || run(&cmd));
                }
                None => {}
            }
        }
    }
);

thread_local! {
    static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) };
    /// Bumped on every drag enter and exit, so only the latest hover switches space.
    static HOVER: Cell<u64> = const { Cell::new(0) };
}

pub(crate) fn target(mtm: MainThreadMarker) -> Retained<Target> {
    TARGET.with(|t| {
        t.borrow_mut()
            .get_or_insert_with(|| {
                // SAFETY: NSObject's `init`.
                unsafe { msg_send![Target::alloc(mtm), init] }
            })
            .clone()
    })
}

pub struct DropIvars {
    /// The command run on a drop, with the dragged item's id appended.
    on_drop: String,
    /// The command run when a drag rests here for the switch delay ("" for none).
    on_hover: String,
}

define_class!(
    /// Takes sidebar rows dropped on it (space buttons, the favourites grid).
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDropView"]
    #[ivars = DropIvars]
    pub struct DropView;

    impl DropView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if dragged_space(info).is_some() {
                return NSDragOperation::Move;
            }
            let generation = HOVER.with(|h| {
                h.set(h.get() + 1);
                h.get()
            });
            let hover = self.ivars().on_hover.clone();
            if !hover.is_empty() {
                let delay = browser().map_or(500, |b| b.controller.borrow().prefs().drag_switch_delay_ms);
                let when = DispatchTime::try_from(Duration::from_millis(delay)).unwrap_or(DispatchTime::NOW);
                let _ = DispatchQueue::main().after(when, move || {
                    if HOVER.with(Cell::get) == generation {
                        run(&hover);
                    }
                });
            }
            if dragged_item(info).is_none() { NSDragOperation::Copy } else { NSDragOperation::Move }
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _info: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            HOVER.with(|h| h.set(h.get() + 1));
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            HOVER.with(|h| h.set(h.get() + 1));
            let grid = self.ivars().on_drop == "fav-add:";
            if let (Some(dragged), Some(on)) = (dragged_space(info), self.ivars().on_drop.strip_prefix("drop-space:")) {
                let cmd = format!("move-space:{dragged}:{on}");
                DispatchQueue::main().exec_async(move || run(&cmd));
                return Bool::YES;
            }
            let cmd = match dragged_item(info) {
                // Onto another favourite: take its place.
                Some(id) if grid => {
                    let on = super::tiles::tile_at(self, info.draggingLocation()).map(|t| t.to_string());
                    format!("fav-drop:{id}:{}", on.unwrap_or_default())
                }
                Some(id) => {
                    let all = dragged_ids(info);
                    let joined = if all.len() > 1 {
                        all.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",")
                    } else {
                        id.to_string()
                    };
                    format!("{}{joined}", self.ivars().on_drop)
                }
                None if grid => {
                    let pb = info.draggingPasteboard();
                    let Some(url) = pb.stringForType(&url_type()) else { return Bool::NO };
                    let title = pb.stringForType(ns_string!("public.url-name")).map(|t| t.to_string()).unwrap_or_default();
                    let mut url = url.to_string();
                    // The title rides after a newline: URLs can't hold one.
                    if !title.is_empty() {
                        url = format!("{url}\n{title}");
                    }
                    format!("fav-url:{url}")
                }
                None => return Bool::NO,
            };
            DispatchQueue::main().exec_async(move || run(&cmd));
            Bool::YES
        }
    }
);

/// Every sidebar row being dragged (a picked set drags together), in order.
pub(crate) fn dragged_ids(info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<Uuid> {
    let ty = NSString::from_str(DRAG_TYPE);
    info.draggingPasteboard()
        .pasteboardItems()
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.stringForType(&ty).and_then(|s| Uuid::parse_str(&s.to_string()).ok()))
                .collect()
        })
        .unwrap_or_default()
}

/// The space being dragged along the space bar, if it is one of ours.
fn dragged_space(info: &ProtocolObject<dyn NSDraggingInfo>) -> Option<Uuid> {
    info.draggingPasteboard()
        .stringForType(&NSString::from_str(super::tiles::SPACE_TYPE))
        .and_then(|s| Uuid::parse_str(&s.to_string()).ok())
}

/// The sidebar row or favourite being dragged, if it is one of ours.
fn dragged_item(info: &ProtocolObject<dyn NSDraggingInfo>) -> Option<Uuid> {
    info.draggingPasteboard()
        .stringForType(&NSString::from_str(DRAG_TYPE))
        .and_then(|s| Uuid::parse_str(&s.to_string()).ok())
}

/// `NSPasteboardTypeURL`: a web address dragged from another app or a page.
fn url_type() -> Retained<NSString> {
    NSString::from_str("public.url")
}

impl DropView {
    fn new(mtm: MainThreadMarker, on_drop: &str, on_hover: &str) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DropIvars {
            on_drop: on_drop.to_string(),
            on_hover: on_hover.to_string(),
        });
        // SAFETY: NSView's `init`.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.registerForDraggedTypes(&NSArray::from_retained_slice(&[NSString::from_str(DRAG_TYPE)]));
        this
    }
}

#[cfg(test)]
mod tests {
    use super::{space_label, split_choices, tabs_to_unload};
    use onyx_browser::Controller;
    use onyx_core::model::{Parent, SidebarSection};
    use onyx_core::swift_codable::now;
    use url::Url;

    #[test]
    fn split_menu_items_follow_the_current_split() {
        let (sel, tab, g, other) = (Some(uuid::Uuid::new_v4()), uuid::Uuid::new_v4(), uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        // A loose tab: can split with the current one, nothing to remove.
        assert_eq!(split_choices(sel, tab, None, None), (true, false));
        // Already in the current tab's split: only remove.
        assert_eq!(split_choices(sel, tab, Some(g), Some(g)), (false, true));
        // In another split: can join the current one, or leave its own.
        assert_eq!(split_choices(sel, tab, Some(g), Some(other)), (true, true));
        // The current tab itself, or no tab shown: never "split with".
        assert_eq!(split_choices(sel, sel.unwrap(), None, None), (false, false));
        assert_eq!(split_choices(None, tab, None, None), (false, false));
    }

    #[test]
    fn unload_space_takes_every_tab_of_that_space_but_the_shown_one() {
        let mut c = Controller::new_private(now());
        let a = c.current_space();
        let tab = |c: &mut Controller, n: u8| {
            let url = Url::parse(&format!("https://example.com/{n}")).unwrap();
            c.new_tab(url, "", SidebarSection::Tabs).unwrap();
            c.selected().unwrap()
        };
        let folder = c.create_folder("F", Parent::Tabs { space_id: a }).unwrap();
        let in_folder = tab(&mut c, 1);
        c.move_item(in_folder, Parent::Folder { item_id: folder }, None).unwrap();
        let pinned = tab(&mut c, 2);
        c.move_item(pinned, Parent::Pinned { space_id: a }, None).unwrap();
        let shown = tab(&mut c, 3);
        let b = c.new_space("B", "", "#112233", false).unwrap();
        let mut got = tabs_to_unload(c.tree(), a, Some(shown));
        got.sort();
        let mut want = vec![in_folder, pinned];
        want.sort();
        assert_eq!(got, want);
        assert!(tabs_to_unload(c.tree(), b, None).is_empty());
    }

    #[test]
    fn pin_and_unpin_act_only_on_the_tabs_they_count() {
        let mut c = Controller::new_private(now());
        let a = c.current_space();
        let tab = |c: &mut Controller, n: u8| {
            c.new_tab(Url::parse(&format!("https://example.com/{n}")).unwrap(), "", SidebarSection::Tabs).unwrap();
            c.selected().unwrap()
        };
        let (loose, pinned) = (tab(&mut c, 1), tab(&mut c, 2));
        c.move_item(pinned, Parent::Pinned { space_id: a }, None).unwrap();
        let folder = c.create_folder("F", Parent::Tabs { space_id: a }).unwrap();
        let all = [loose, pinned, folder];
        assert_eq!(super::pin_targets(c.tree(), &all, true), vec![loose]);
        assert_eq!(super::pin_targets(c.tree(), &all, false), vec![pinned]);
    }

    #[test]
    fn space_label_reads_position() {
        assert_eq!(space_label("Work", 1, 3, true), "Work, space 2 of 3, current");
        assert_eq!(space_label("Home", 0, 3, false), "Home, space 1 of 3");
    }
}
