//! The sidebar: the top row (traffic lights' room, back, forward, reload), the address pill,
//! favourites, the space's name, the Pinned and Tabs outline, "New tab", and the space buttons.

use onyx_core::fonts::{Text, Weight};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSAutoresizingMaskOptions, NSBezierPath, NSButton,
    NSCellImagePosition, NSColor, NSControl, NSControlTextEditingDelegate, NSDragOperation,
    NSDraggingInfo, NSEvent, NSEventModifierFlags, NSFont, NSImage, NSImageView, NSLayoutAttribute,
    NSLineBreakMode, NSMenu, NSOutlineView, NSOutlineViewDataSource, NSOutlineViewDelegate,
    NSPasteboardItem, NSPasteboardWriting, NSScrollView, NSStackView, NSStackViewGravity,
    NSTableCellView, NSTableColumn, NSTableRowView, NSTableViewDelegate, NSTableViewStyle,
    NSTextField, NSTextFieldDelegate, NSTrackingArea, NSTrackingAreaOptions,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{
    NSArray, NSIndexSet, NSInteger, NSNotification, NSPoint, NSRect, NSSize, NSString, ns_string,
};
use onyx_browser::Controller;
use onyx_core::model::{Item, Parent};
use onyx_core::tree::TabTree;
use uuid::Uuid;

use objc2_app_kit::NSUserInterfaceItemIdentification as _;

use crate::context::Typography;
use crate::features::FEATURES;
use crate::features::favicons::Favicons;
use crate::features::window::colored;
use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;

mod extras;
pub(crate) mod hover_box;
pub(crate) mod toolbar_order;

const PINNED: &str = "pinned";
const TABS: &str = "tabs";
/// Rows of the outline that are not tabs, in Nook's order: the divider with "Clear", the
/// "Tabs" heading, the "New tab" row, then the tabs themselves (under [`TABS`], whose own
/// heading row is a hairline).
const CLEAR: &str = "clear";
const TABS_LABEL: &str = "tabs-label";
const NEW_TAB: &str = "new-tab";

fn is_pseudo(key: &str) -> bool {
    matches!(key, CLEAR | TABS_LABEL | NEW_TAB)
}
pub(crate) const DRAG_TYPE: &str = "io.github.aashrithkrishna.onyx.item";
const URL_TYPE: &str = "public.url";
const URL_NAME_TYPE: &str = "public.url-name";
const TEXT_TYPE: &str = "public.utf8-plain-text";

/// The web address on a pasteboard that is not one of our own tab drags: a dragged link, or
/// text that is just an address.
pub(crate) fn dropped_url(pb: &objc2_app_kit::NSPasteboard) -> Option<url::Url> {
    if pb.stringForType(&NSString::from_str(DRAG_TYPE)).is_some() {
        return None;
    }
    [URL_TYPE, TEXT_TYPE]
        .iter()
        .filter_map(|t| pb.stringForType(&NSString::from_str(t)))
        .find_map(|s| url::Url::parse(s.to_string().trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
}
/// Whether a toolbar item takes no room: hidden, or a stack with nothing showing in it.
fn collapsed(item: &NSView) -> bool {
    item.isHidden()
        || item
            .downcast_ref::<NSStackView>()
            .is_some_and(|s| s.subviews().iter().all(|v| v.isHidden()))
}
const GROUP_HEIGHT: f64 = 26.0;
/// A row's width in the slim sidebar (its 72 pt less the outline's insets).
const SLIM_ROW_WIDTH: f64 = 56.0;
/// The row height now: the theme's override, with its density.
fn row_height() -> f64 {
    crate::features::window::theme_look::look().row_height
}
/// Where a row's 16 pt icon and title sit, centred in the row.
fn y() -> f64 {
    (row_height() - 16.0) / 2.0
}
/// The hover moon button's identifier prefix (the sidebar command it runs).
const SLEEP_CMD: &str = "sleep:";
/// The asleep or frozen badge's identifier prefix.
const STATUS_BADGE: &str = "tab-status-badge:";
/// The trailing slot a button takes in a row.
const SLOT: f64 = 22.0;
/// The titlebar's height: the top row's buttons line up with the traffic lights.
const TOP_ROW: f64 = 30.0;

thread_local! {
    /// The sidebar shows icons only (the "both" layout, where the strip lists the tabs).
    static SLIM: Cell<bool> = const { Cell::new(false) };
}

/// Whether the sidebar is the slim, icons-only one.
pub(crate) fn slim() -> bool {
    SLIM.with(Cell::get)
}

/// Turns the slim sidebar on or off; true when that changed it.
pub(crate) fn set_slim(on: bool) -> bool {
    SLIM.with(|s| s.replace(on)) != on
}

pub struct Sidebar {
    view: Retained<NSStackView>,
    top: Retained<NSStackView>,
    /// Width of the room at the top row's left kept for the window buttons.
    lights_room: Retained<objc2_app_kit::NSLayoutConstraint>,
    header: Retained<NSStackView>,
    spaces: Retained<NSStackView>,
    favorites: Retained<NSStackView>,
    outline: Retained<Outline>,
    source: Retained<Source>,
    /// The "More" (…) button that holds what the narrow top row had to drop.
    more: Retained<NSView>,
    refreshing: Cell<bool>,
    /// The overflow item last chosen: shown in the row (so its popover has somewhere to open)
    /// until the menu is next used.
    promoted: RefCell<Option<Retained<NSView>>>,
    /// The dropped buttons as the menu last listed them, with the item each belongs to.
    dropped: RefCell<Vec<(Retained<NSView>, Retained<NSButton>)>>,
    /// The features' items in the top row, each in a wrapper this sidebar hides when the row is
    /// too narrow (the item itself stays the feature's to hide and show).
    items: RefCell<Vec<(Retained<NSStackView>, Retained<NSView>)>>,
    /// The feature id each of `items` was added under (`""` for a test's).
    item_ids: RefCell<Vec<&'static str>>,
    /// Back, forward and reload, each in its hover box.
    navs: RefCell<Vec<(&'static str, Retained<NSView>)>>,
    /// Toolbar buttons the user hid in Customize (`toolbar_order::EDITABLE` ids).
    user_hidden: RefCell<Vec<&'static str>>,
    /// The horizontal tab strip (shown by the window in the horizontal and "both" layouts).
    strip: crate::features::tab_strip::TabStrip,
}

impl Sidebar {
    /// `nav` goes in the top row, right of the traffic lights; `pill` (the address) below it.
    pub fn new(
        mtm: MainThreadMarker,
        controller: Rc<RefCell<Controller>>,
        _typography: &Typography,
        favicons: Rc<Favicons>,
        nav: &[&NSView],
        pill: &NSView,
    ) -> Sidebar {
        let strip =
            crate::features::tab_strip::TabStrip::new(mtm, controller.clone(), favicons.clone());
        let source = Source::new(mtm, controller, favicons);
        let top = NSStackView::new(mtm);
        top.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        top.setSpacing(2.0);
        // A real item, not an edge inset: the row's insets did not hold once its items no longer
        // fit, and Back slid under the window buttons.
        let room = NSView::new(mtm);
        room.setTranslatesAutoresizingMaskIntoConstraints(false);
        let lights_room = room.widthAnchor().constraintEqualToConstant(0.0);
        lights_room.setActive(true);
        top.addView_inGravity(&room, NSStackViewGravity::Leading);
        top.setVisibilityPriority_forView(1000.0, &room);
        let mut navs: Vec<(&'static str, Retained<NSView>)> = Vec::new();
        for (n, v) in nav.iter().enumerate() {
            // Nook's size, with a hover highlight behind each.
            let boxed = hover_box::HoverBox::wrap(mtm, v);
            if let Some(id) = ["back", "forward", "reload"].get(n) {
                navs.push((id, Retained::into_super(boxed.clone())));
            }
            top.addView_inGravity(&boxed, NSStackViewGravity::Trailing);
            // Back, forward and reload stay however narrow the sidebar is.
            top.setVisibilityPriority_forView(1000.0, &boxed);
        }
        // The "More" button ends the row: shown only when something dropped out of it.
        let more: Retained<NSView> = Retained::into_super(hover_box::HoverBox::wrap(
            mtm,
            &crate::features::spaces::bar::more_button(mtm),
        ));
        more.setHidden(true);
        top.addView_inGravity(&more, NSStackViewGravity::Trailing);
        top.setVisibilityPriority_forView(1000.0, &more);
        // A narrow sidebar drops the features' items (lowest priority first), never clips one.
        top.setClippingResistancePriority_forOrientation(
            250.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        top.heightAnchor()
            .constraintEqualToConstant(TOP_ROW)
            .setActive(true);

        let favorites = NSStackView::new(mtm);
        favorites.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        favorites.setAlignment(NSLayoutAttribute::Leading);
        favorites.setSpacing(0.0);

        let outline = Outline::new(mtm);
        let column =
            NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), ns_string!("main"));
        outline.addTableColumn(&column);
        // SAFETY: the column was just added to this outline view.
        unsafe { outline.setOutlineTableColumn(Some(&column)) };
        outline.setHeaderView(None);
        // Plain, on a clear background: the row views draw the mockup's hover and selection.
        outline.setStyle(NSTableViewStyle::Plain);
        outline.setBackgroundColor(&NSColor::clearColor());
        outline.setIntercellSpacing(NSSize::new(0.0, 0.0));
        outline.setIndentationPerLevel(12.0);
        outline.setFloatsGroupRows(false);
        // Cmd-click and Shift-click select several rows for the bulk menu.
        outline.setAllowsMultipleSelection(true);
        outline.setAccessibilityLabel(Some(ns_string!("Tabs")));
        let drag_type = NSString::from_str(DRAG_TYPE);
        // A link or URL text dropped from elsewhere opens as a tab.
        outline.registerForDraggedTypes(&NSArray::from_retained_slice(&[
            drag_type,
            NSString::from_str(URL_TYPE),
            NSString::from_str(TEXT_TYPE),
        ]));
        outline.setDraggingSourceOperationMask_forLocal(NSDragOperation::Move, true);
        // Out in other apps a tab is a link.
        outline.setDraggingSourceOperationMask_forLocal(
            NSDragOperation::Copy | NSDragOperation::Link,
            false,
        );
        // Hover cards: the source hears mouse moves over the rows.
        // SAFETY: tracking areas hold their owner weakly; the sidebar keeps `source` alive as
        // long as the outline view.
        let tracking = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseMoved
                    | NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveInKeyWindow
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(&*source as &AnyObject),
                None,
            )
        };
        outline.addTrackingArea(&tracking);
        *source.ivars().outline.borrow_mut() = Some(Retained::into_super(outline.clone()));
        // SAFETY: data source and delegate are weak; `Source` lives as long as the sidebar.
        unsafe {
            outline.setDataSource(Some(ProtocolObject::from_ref(&*source)));
            outline.setDelegate(Some(ProtocolObject::from_ref(&*source)));
        }
        let scroll = PlainScroll::new(mtm);
        scroll.setDocumentView(Some(&outline));
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setContentHuggingPriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Vertical,
        );
        // The tab list keeps some height however many sections sit below it.
        scroll
            .heightAnchor()
            .constraintGreaterThanOrEqualToConstant(96.0)
            .setActive(true);

        source.make_scroll_button(&scroll);
        let spaces = NSStackView::new(mtm);
        spaces.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        spaces.setSpacing(2.0);
        let view = NSStackView::new(mtm);
        view.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        view.setAlignment(NSLayoutAttribute::Leading);
        view.setSpacing(0.0);
        // Rows sit 12 pt from the window's edge, as in the mockup; the right gap is the divider.
        view.setEdgeInsets(objc2_foundation::NSEdgeInsets {
            top: 0.0,
            left: 12.0,
            bottom: 10.0,
            right: 4.0,
        });
        // Inset so the name lines up with the rows' icons.
        let header = NSStackView::new(mtm);
        header.setEdgeInsets(objc2_foundation::NSEdgeInsets {
            top: 0.0,
            left: 6.0,
            bottom: 0.0,
            right: 6.0,
        });
        let order: [(&NSView, f64); 6] = [
            (&top, 8.0),
            (pill, 14.0),
            (&favorites, 12.0),
            (&header, 6.0),
            (&scroll, 10.0),
            (&spaces, 0.0),
        ];
        for (v, after) in order {
            view.addView_inGravity(v, NSStackViewGravity::Top);
            view.setCustomSpacing_afterView(after, v);
            v.widthAnchor()
                .constraintEqualToAnchor_constant(&view.widthAnchor(), -16.0)
                .setActive(true);
        }
        view.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(268.0, 800.0),
        ));
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );

        Sidebar {
            view,
            top,
            lights_room,
            header,
            spaces,
            favorites,
            outline,
            source,
            more,
            refreshing: Cell::new(false),
            promoted: RefCell::new(None),
            dropped: RefCell::new(Vec::new()),
            items: RefCell::new(Vec::new()),
            item_ids: RefCell::new(Vec::new()),
            navs: RefCell::new(navs),
            user_hidden: RefCell::new(Vec::new()),
            strip,
        }
    }

    pub(crate) fn strip(&self) -> &crate::features::tab_strip::TabStrip {
        &self.strip
    }

    /// Whether the outline lists the loose tabs; the rows change when it does.
    pub(crate) fn set_tabs_listed(&self, on: bool) {
        if self.source.ivars().tabs_listed.replace(on) != on {
            self.reload_outline();
        }
    }

    pub fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.view.clone())
    }

    /// The space header (icon tile, name, profile): menus and the icon picker open from it.
    pub(crate) fn header_view(&self) -> Retained<NSView> {
        Retained::into_super(self.header.clone())
    }

    pub(crate) fn favorites_view(&self) -> Retained<NSView> {
        Retained::into_super(self.favorites.clone())
    }

    /// A view added to the stack with a frame (translating its autoresizing mask) leaves
    /// frame-derived constants on the stack, such as its width when added (268 pt), which hold
    /// the sidebar wider than it is set. The stack lays out by constraints, so every direct
    /// child is made constraint-based.
    pub(crate) fn drop_frame_constraints(&self) {
        for v in self.view.subviews().iter() {
            if v.translatesAutoresizingMaskIntoConstraints() {
                v.setTranslatesAutoresizingMaskIntoConstraints(false);
            }
        }
    }

    /// Re-checks every window's top row twice a second: a feature showing a button it had hidden
    /// does not tell the row, and its slot was given back.
    pub(crate) fn watch_collapsed_items() {
        thread_local! { static ON: Cell<bool> = const { Cell::new(false) }; }
        if ON.with(|o| o.replace(true)) {
            return;
        }
        fn tick() {
            for b in crate::features::window::windows() {
                b.sidebar.refresh_overflow();
            }
            crate::later(500, tick);
        }
        crate::later(500, tick);
    }

    /// The row's width or its items changed: hides the last items that do not fit (never one the
    /// feature hid itself) and shows "More" exactly when one was hidden.
    pub(crate) fn refresh_overflow(&self) {
        if self.refreshing.replace(true) {
            return;
        }
        let spacing = self.top.spacing();
        let avail = self.top.frame().size.width;
        // The window buttons' room, then back, forward and reload (always there).
        let hidden_ids = self.user_hidden.borrow().clone();
        let fixed: f64 = self
            .top
            .arrangedSubviews()
            .iter()
            .take(1)
            .map(|v| v.frame().size.width + spacing)
            .sum::<f64>()
            + self
                .navs
                .borrow()
                .iter()
                // A button hidden in Customize takes no room, whichever view of it is hidden.
                .filter(|(id, v)| !v.isHidden() && !hidden_ids.contains(id))
                // Its natural width: the stack may stretch a button over the row's spare room.
                .map(|(_, v)| v.fittingSize().width + spacing)
                .sum::<f64>();
        let item_ids = self.item_ids.borrow().clone();
        let user_hidden = |i: usize| {
            item_ids.get(i).is_some_and(|id| {
                toolbar_order::editable_id(id).is_some_and(|e| hidden_ids.contains(&e))
            })
        };
        let more_slot = self.more.frame().size.width.max(hover_box::BUTTON) + spacing;
        let items = self.items.borrow();
        let promoted = self.promoted.borrow().clone();
        // An item the feature shows takes its natural width; one it hides takes none.
        let widths: Vec<f64> = items
            .iter()
            .enumerate()
            .map(|(i, (wrap, item))| {
                if collapsed(item) || user_hidden(i) {
                    0.0
                } else {
                    wrap.fittingSize().width + spacing
                }
            })
            .collect();
        let fits = |budget: f64| -> Vec<bool> {
            let mut left = budget;
            if let Some(p) = &promoted
                && let Some(i) = items
                    .iter()
                    .position(|(w, _)| std::ptr::eq(&**w as &NSView, &**p))
            {
                left -= widths[i];
            }
            items
                .iter()
                .zip(&widths)
                .map(|((w, _), width)| {
                    if promoted
                        .as_ref()
                        .is_some_and(|p| std::ptr::eq(&**w as &NSView, &**p))
                    {
                        return true;
                    }
                    let ok = *width <= left;
                    if ok {
                        left -= width;
                    }
                    ok
                })
                .collect()
        };
        let mut show = fits(avail - fixed);
        let any_dropped = |show: &[bool]| show.iter().zip(&widths).any(|(s, w)| !s && *w > 0.0);
        if any_dropped(&show) {
            show = fits(avail - fixed - more_slot);
        }
        let dropped = any_dropped(&show);
        for (i, ((wrap, _), show)) in items.iter().zip(&show).enumerate() {
            // An item its feature hid, or an empty one (no extensions), gives its slot back, so
            // the buttons that show sit evenly.
            let show = *show && !user_hidden(i) && !collapsed(&items[i].1);
            if wrap.isHidden() == show {
                wrap.setHidden(!show);
            }
        }
        if self.more.isHidden() == dropped {
            self.more.setHidden(!dropped);
        }
        self.refreshing.set(false);
    }

    /// The visible buttons of the items the row dropped, each with its wrapper.
    fn dropped_buttons(&self) -> Vec<(Retained<NSView>, Retained<NSButton>)> {
        fn buttons(
            owner: &Retained<NSView>,
            v: &NSView,
            out: &mut Vec<(Retained<NSView>, Retained<NSButton>)>,
        ) {
            if v.isHidden() {
                return;
            }
            if let Some(b) = v.downcast_ref::<NSButton>() {
                out.push((owner.clone(), objc2::Message::retain(b)));
                return;
            }
            for s in v.subviews().iter() {
                buttons(owner, &s, out);
            }
        }
        let mut out = Vec::new();
        let hidden_ids = self.user_hidden.borrow().clone();
        for (i, (wrap, item)) in self.items.borrow().iter().enumerate() {
            let kept_off = self.item_ids.borrow().get(i).is_some_and(|id| {
                toolbar_order::editable_id(id).is_some_and(|e| hidden_ids.contains(&e))
            });
            if wrap.isHidden() && !kept_off {
                let owner: Retained<NSView> = Retained::into_super(wrap.clone());
                buttons(&owner, item, &mut out);
            }
        }
        out
    }

    /// What "More" lists, as (title, icon), and remembers the buttons for [`Self::choose_overflow`].
    pub(crate) fn overflow_entries(
        &self,
    ) -> Vec<(String, Option<Retained<objc2_app_kit::NSImage>>)> {
        // The item chosen last time goes back to its slot (and out of the row if it must).
        if self.promoted.borrow_mut().take().is_some() {
            self.refresh_overflow();
        }
        let dropped = self.dropped_buttons();
        let entries = dropped
            .iter()
            .map(|(_, b)| {
                let label = b
                    .accessibilityLabel()
                    .map(|l| l.to_string())
                    .filter(|l| !l.is_empty())
                    .or_else(|| b.toolTip().map(|t| t.to_string()))
                    .unwrap_or_else(|| b.title().to_string());
                (label, b.image())
            })
            .collect();
        *self.dropped.borrow_mut() = dropped;
        entries
    }

    /// "More" was pressed: its menu drops down from the button.
    pub(crate) fn show_more(&self) {
        let mtm = self.source.mtm();
        // A feature may have shown or hidden an item since the last frame change.
        self.refresh_overflow();
        let entries = self.overflow_entries();
        if entries.is_empty() {
            self.more.setHidden(true);
            return;
        }
        let menu = crate::features::spaces::bar::overflow_menu(mtm, &entries);
        let at = NSPoint::new(0.0, self.more.bounds().size.height);
        crate::features::window::pop_up_at(&menu, at, &self.more);
    }

    /// The `n`th listed item was chosen: it takes a slot in the row (so a popover anchored to
    /// it can open) and is clicked.
    pub(crate) fn choose_overflow(&self, n: usize) {
        let Some((owner, button)) = self.dropped.borrow().get(n).cloned() else {
            return;
        };
        // Shown in the row for as long as it is promoted (the next time "More" opens).
        *self.promoted.borrow_mut() = Some(owner);
        self.refresh_overflow();
        self.top.layoutSubtreeIfNeeded();
        // SAFETY: the button's own click action, on the main thread.
        unsafe { button.performClick(None) };
    }

    /// Test hook: the outline's rows, top to bottom, by key (a tab's id, or a heading's name).
    /// Picks every row in the tab list (the sidebar menu's "Select all tabs").
    pub(crate) fn select_all_rows(&self) {
        // SAFETY: -[NSTableView selectAll:] with a nil sender, on the main thread.
        unsafe { self.outline.selectAll(None) };
    }

    pub(crate) fn outline_keys(&self) -> Vec<String> {
        (0..self.outline.numberOfRows())
            .filter_map(|r| self.outline.itemAtRow(r))
            .map(|i| key_of(&i))
            .collect()
    }

    /// Test hook: whether "More" shows.
    pub(crate) fn more_shown(&self) -> bool {
        !self.more.isHidden()
    }

    /// Test hook: whether the item chosen from "More" now sits in the window.
    pub(crate) fn promoted_in_window(&self) -> bool {
        self.promoted
            .borrow()
            .as_ref()
            .is_some_and(|v| v.window().is_some())
    }

    /// The row of back, forward, reload and the features' items.
    /// The bottom bar: the spaces strip, downloads and new space.
    pub(crate) fn bottom_row(&self) -> Retained<NSStackView> {
        self.spaces.clone()
    }

    /// The items of the rows picked with Cmd or Shift click (one row picked is not a set).
    pub(crate) fn picked_ids(&self) -> Vec<Uuid> {
        self.outline.selected_ids()
    }

    /// Picks the rows of `ids` as Cmd or Shift click would (for the self-test, which sends no
    /// mouse events).
    pub(crate) fn pick(&self, ids: &[Uuid]) {
        let set = objc2_foundation::NSMutableIndexSet::new();
        for id in ids {
            let key = self.source.key(&id.to_string());
            // SAFETY: the item is one this data source returned.
            let row = unsafe { self.outline.rowForItem(Some(&key)) };
            if row >= 0 {
                set.addIndex(row as usize);
            }
        }
        self.outline
            .selectRowIndexes_byExtendingSelection(&set, false);
    }

    /// Starts renaming tab or folder `id` in its row.
    pub(crate) fn begin_rename(&self, id: Uuid) -> bool {
        self.source.begin_rename(id)
    }

    pub(crate) fn top_row(&self) -> Retained<NSStackView> {
        self.top.clone()
    }

    /// Room kept at the top row's left for the window buttons (0 when they are not over it).
    pub(crate) fn set_lights_inset(&self, inset: f64) {
        // The stack's own spacing follows the room, so the room is the gap less one spacing.
        let width = (inset - self.top.spacing()).max(0.0);
        if (self.lights_room.constant() - width).abs() < 0.5 {
            return;
        }
        self.lights_room.setConstant(width);
        // What fits beside the buttons changed.
        self.refresh_overflow();
    }

    fn pin_width(&self, v: &NSView) {
        v.widthAnchor()
            .constraintEqualToAnchor_constant(&self.view.widthAnchor(), -16.0)
            .setActive(true);
    }

    /// The `sidebar_toolbar` layout takes the navigation row and the address pill out for a toolbar
    /// over the page; a spacer keeps the traffic lights' room.
    pub(crate) fn move_top_out(&self, pill: &NSView) {
        self.view.removeView(&self.top);
        self.view.removeView(pill);
        let spacer = NSView::new(self.source.mtm());
        spacer.setIdentifier(Some(ns_string!("toolbar-spacer")));
        spacer
            .heightAnchor()
            .constraintEqualToConstant(TOP_ROW)
            .setActive(true);
        self.view
            .insertView_atIndex_inGravity(&spacer, 0, NSStackViewGravity::Top);
        self.view.setCustomSpacing_afterView(8.0, &spacer);
        self.pin_width(&spacer);
    }

    /// Undoes [`Self::move_top_out`].
    pub(crate) fn move_top_in(&self, pill: &NSView) {
        for v in self.view.views().iter() {
            if v.identifier()
                .is_some_and(|i| i.to_string() == "toolbar-spacer")
            {
                self.view.removeView(&v);
            }
        }
        let top: &NSView = &self.top;
        for (n, (v, after)) in [(top, 8.0), (pill, 14.0)].into_iter().enumerate() {
            self.view
                .insertView_atIndex_inGravity(v, n, NSStackViewGravity::Top);
            self.view.setCustomSpacing_afterView(after, v);
            self.pin_width(v);
        }
    }

    /// A feature's toolbar item, in the top row after reload (before "More"). It sits in a
    /// wrapper so a narrow row can hide it without touching the feature's own hidden state.
    pub fn add_nav_item(&self, item: &NSView) {
        self.add_nav_item_as("", item);
    }

    /// [`Self::add_nav_item`] for the feature item `id` (what Customize can show, hide and move).
    pub fn add_nav_item_as(&self, id: &'static str, item: &NSView) {
        let mtm = self.source.mtm();
        item.setTranslatesAutoresizingMaskIntoConstraints(false);
        let wrap = NSStackView::new(mtm);
        wrap.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        wrap.setSpacing(0.0);
        wrap.setTranslatesAutoresizingMaskIntoConstraints(false);
        wrap.addArrangedSubview(&hover_box::HoverBox::wrap(self.source.mtm(), item));
        wrap.setPostsFrameChangedNotifications(true);
        // The trailing gravity's index, before "More": the window-button room is in the leading
        // gravity, so it does not count.
        let at = self.top.arrangedSubviews().count().saturating_sub(2);
        self.top
            .insertView_atIndex_inGravity(&wrap, at, NSStackViewGravity::Trailing);
        self.items
            .borrow_mut()
            .push((wrap, objc2::Message::retain(item)));
        self.item_ids.borrow_mut().push(id);
    }

    /// The wrappers of the features' items, so the window can watch them change size.
    pub(crate) fn nav_wrappers(&self) -> Vec<Retained<NSStackView>> {
        self.items.borrow().iter().map(|(w, _)| w.clone()).collect()
    }

    /// Takes a feature's toolbar item out of the top row again (a test adds its own).
    pub(crate) fn remove_nav_item(&self, item: &NSView) {
        let found = {
            let mut items = self.items.borrow_mut();
            items
                .iter()
                .position(|(_, i)| std::ptr::eq(&**i, item))
                .map(|n| {
                    self.item_ids.borrow_mut().remove(n);
                    items.remove(n)
                })
        };
        if let Some((wrap, _)) = found {
            self.top.removeView(&wrap);
        }
        self.refresh_overflow();
    }

    /// A feature's section, below the tabs and above the space buttons.
    pub fn add_section(&self, section: &NSView) {
        // A frame-based section would pin the sidebar's width to the one it had when added.
        section.setTranslatesAutoresizingMaskIntoConstraints(false);
        // The last view is the space buttons.
        let before_new_tab = self.view.views().count() - 1;
        self.view
            .insertView_atIndex_inGravity(section, before_new_tab, NSStackViewGravity::Top);
        // Same inset as the rows (12 pt left, and the right gap), and room below it, so the
        // tab list above scrolls clear of the section instead of running under it.
        section
            .widthAnchor()
            .constraintEqualToAnchor_constant(&self.view.widthAnchor(), -16.0)
            .setActive(true);
        self.view.setCustomSpacing_afterView(8.0, section);
    }

    /// Redraws everything from the controller and restores expansion and selection.
    /// Debug builds: moves the row hover to `row` (-1 for none), as the mouse would.
    #[cfg(debug_assertions)]
    pub fn debug_hover(&self, row: NSInteger) {
        self.source.highlight(&self.outline, row);
    }

    /// Debug builds: for each outline row that has a close button, whether it is visible.
    #[cfg(debug_assertions)]
    pub fn debug_close_buttons(&self) -> Vec<(NSInteger, bool)> {
        (0..self.outline.numberOfRows())
            .filter_map(|row| {
                let cell = self
                    .outline
                    .viewAtColumn_row_makeIfNecessary(0, row, true)?;
                cell.subviews()
                    .iter()
                    .find(|v| {
                        v.identifier().is_some_and(|i| {
                            i.to_string().starts_with("box:") && i.to_string().contains("close:")
                        })
                    })
                    .map(|v| (row, !v.isHidden()))
            })
            .collect()
    }

    /// Self-test hook: puts the row hover on tab `id`, as the pointer would.
    pub fn hover_tab(&self, id: Uuid) -> bool {
        let key = self.source.key(&id.to_string());
        // SAFETY: the item is one this data source returned.
        let row = unsafe { self.outline.rowForItem(Some(&key)) };
        self.source.highlight(&self.outline, row);
        row >= 0
    }

    /// Self-test hook: takes the row hover away.
    pub fn unhover(&self) {
        self.source.highlight(&self.outline, -1);
    }

    /// Self-test hook: where the visible close button and status badge of `id`'s row are (left
    /// and right edges).
    pub fn row_icons(&self, id: Uuid) -> Option<((f64, f64), (f64, f64))> {
        let key = self.source.key(&id.to_string());
        // SAFETY: the item is one this data source returned.
        let row = unsafe { self.outline.rowForItem(Some(&key)) };
        let cell = self
            .outline
            .viewAtColumn_row_makeIfNecessary(0, row, false)?;
        let at = |part: &str| {
            cell.subviews()
                .iter()
                .find(|v| {
                    !v.isHidden() && v.identifier().is_some_and(|i| i.to_string().contains(part))
                })
                .map(|v| {
                    (
                        v.frame().origin.x,
                        v.frame().origin.x + v.frame().size.width,
                    )
                })
        };
        Some((at("close:")?, at(STATUS_BADGE)?))
    }

    pub fn reload(&self) {
        self.reload_with(true);
    }

    /// The favourites grid and the header alone (a swipe's switch does this, the outline and
    /// the space buttons each in a turn of their own).
    pub fn reload_top(&self) {
        self.reload_parts(true, false, false);
    }

    /// Redraws one tab's row alone (its status badge changed).
    pub fn reload_row(&self, id: Uuid) {
        let key = self.source.key(&id.to_string());
        // SAFETY: the item is one this data source returned.
        let row = unsafe { self.outline.rowForItem(Some(&key)) };
        if row >= 0 {
            self.outline.reloadDataForRowIndexes_columnIndexes(
                &NSIndexSet::indexSetWithIndex(row as usize),
                &NSIndexSet::indexSetWithIndex(0),
            );
            // The new cell starts without its close button: the pointer may still be on it.
            if self.source.ivars().hovered.get() == row {
                self.source.ivars().hovered.set(-1);
                self.source.highlight(&self.outline, row);
            }
        }
    }

    /// Moves the selection highlight to `new` (a click on a tab) without redrawing any row: a
    /// row's cell costs 5 to 35 ms to rebuild, so the caller redraws the old and new rows in a
    /// later turn. False when `new` has no row in the outline: the caller reloads it all.
    pub fn move_selection(&self, new: Uuid) -> bool {
        let key = self.source.key(&new.to_string());
        // SAFETY: the item is one this data source returned.
        let row = unsafe { self.outline.rowForItem(Some(&key)) };
        if row < 0 || self.source.ivars().renaming.get().is_some() {
            return false;
        }
        let ivars = self.source.ivars();
        // The selection change is ours: the delegate must not select the tab again.
        ivars.reloading.set(true);
        self.outline.selectRowIndexes_byExtendingSelection(
            &NSIndexSet::indexSetWithIndex(row as usize),
            false,
        );
        ivars.reloading.set(false);
        true
    }

    /// The tab outline alone.
    pub fn reload_outline(&self) {
        self.reload_parts(false, true, false);
    }

    /// Redraws the bottom bar (the space buttons) alone.
    pub fn reload_bottom(&self) {
        let ivars = self.source.ivars();
        let controller = ivars.controller.borrow();
        crate::features::spaces::bar::render_bottom(
            self.source.mtm(),
            &controller,
            &self.bar_parts(),
        );
    }

    fn bar_parts(&self) -> crate::features::spaces::bar::Parts<'_> {
        crate::features::spaces::bar::Parts {
            favorites: &self.favorites,
            header: &self.header,
            bottom: &self.spaces,
            name_font: sidebar_font(Weight::Medium),
            small_font: sidebar_font(Weight::Regular),
        }
    }

    fn reload_with(&self, bottom: bool) {
        self.reload_parts(true, true, bottom);
        self.adopt_fonts();
    }

    /// Controls the rebuild made without a font take the type scale (see `fonts::restyle`).
    fn adopt_fonts(&self) {
        let system = objc2_app_kit::NSFont::systemFontOfSize(13.0)
            .familyName()
            .map(|n| n.to_string())
            .unwrap_or_default();
        crate::features::fonts::restyle::adopt_view(
            self.source.mtm(),
            &self.view,
            &crate::context::Typography.settings(),
            &system,
        );
    }

    fn reload_parts(&self, top: bool, outline: bool, bottom: bool) {
        // Not the rows while one is being renamed in place: the edit would go with its field.
        let editing = self.source.ivars().renaming.get().is_some();
        let outline = outline && !editing;
        let mtm = self.source.mtm();
        let ivars = self.source.ivars();
        let controller = ivars.controller.borrow();
        let tree = controller.tree();
        let device = controller.device();
        let space = controller.current_space();
        // Favourites grid, space header and bottom bar (step 4, `features/spaces`).
        let parts = self.bar_parts();
        if top {
            crate::features::spaces::bar::render_top(mtm, &controller, &parts, &ivars.favicons);
        }
        if bottom {
            crate::features::spaces::bar::render_bottom(mtm, &controller, &parts);
        }
        if !outline {
            return;
        }
        self.strip.reload();
        ivars.reloading.set(true);
        let hovered = self.source.row_id(&self.outline, ivars.hovered.replace(-1));

        // Outline: sections stay open; folders follow `device.open_folders`.
        self.outline.reloadData();
        for key in [PINNED, TABS] {
            let section = self.source.key(key);
            // SAFETY: the item is one this data source returned.
            unsafe { self.outline.expandItem(Some(&section)) };
            let parent = self.source.parent_of(key, space);
            self.expand_open(tree, &parent, &device.open_folders);
        }
        let row = controller.selected().map_or(-1, |id| {
            let key = self.source.key(&id.to_string());
            // SAFETY: as above.
            unsafe { self.outline.rowForItem(Some(&key)) }
        });
        if row >= 0 {
            self.outline.selectRowIndexes_byExtendingSelection(
                &NSIndexSet::indexSetWithIndex(row as usize),
                false,
            );
        } else {
            // SAFETY: `None` is a valid sender.
            unsafe { self.outline.deselectAll(None) };
        }
        ivars.reloading.set(false);
        drop(controller);
        self.source.hover_again(&self.outline, hovered);
        self.source.update_scroll_button();
        self.drop_frame_constraints();
    }

    fn expand_open(&self, tree: &TabTree, parent: &Parent, open: &HashSet<Uuid>) {
        for child in tree.children(parent) {
            if open.contains(&child.id) {
                let key = self.source.key(&child.id.to_string());
                // SAFETY: the item is one this data source returned.
                unsafe { self.outline.expandItem(Some(&key)) };
                self.expand_open(tree, &Parent::Folder { item_id: child.id }, open);
            }
        }
    }
}

/// The small accent dot of a tab that opened in the background and was not selected yet.
pub(crate) fn unread_dot(mtm: MainThreadMarker, x: f64, y: f64) -> Retained<NSImageView> {
    let dot = NSImageView::imageViewWithImage(&symbol("circle.fill"), mtm);
    dot.setContentTintColor(Some(&crate::features::window::look::accent()));
    dot.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(8.0, 8.0)));
    dot.setAccessibilityElement(false);
    dot
}

/// What dragging tab `id` carries: its id (for reordering), and with Option held, its link
/// with its title for other apps (the Desktop, Mail, Notes). Without Option a drop outside
/// every window tears the tab off into a new window, as in Safari and Chrome.
pub(crate) fn tab_pasteboard_item(c: &Controller, id: Uuid) -> Retained<NSPasteboardItem> {
    let link = objc2_app_kit::NSEvent::modifierFlags_class()
        .contains(objc2_app_kit::NSEventModifierFlags::Option);
    tab_pasteboard_item_with(c, id, link)
}

pub(crate) fn tab_pasteboard_item_with(
    c: &Controller,
    id: Uuid,
    link: bool,
) -> Retained<NSPasteboardItem> {
    let p = NSPasteboardItem::new();
    p.setString_forType(
        &NSString::from_str(&id.to_string()),
        &NSString::from_str(DRAG_TYPE),
    );
    if let Some(it) = c.tree().item(id).filter(|i| link && !i.is_folder())
        && let Some(url) = it.url()
    {
        for (ty, v) in [
            (URL_TYPE, url.as_str()),
            (TEXT_TYPE, url.as_str()),
            (URL_NAME_TYPE, &row_title(c, it)),
        ] {
            p.setString_forType(&NSString::from_str(v), &NSString::from_str(ty));
        }
    }
    p
}

fn symbol(name: &str) -> Retained<NSImage> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
        .expect("SF Symbol exists")
}

thread_local! {
    static RELOAD_QUEUED: Cell<bool> = const { Cell::new(false) };
}

/// Redraws every sidebar once on the next main-queue turn, however many icons arrive meanwhile.
pub(crate) fn reload_soon() {
    if RELOAD_QUEUED.with(|q| q.replace(true)) {
        return;
    }
    dispatch2::DispatchQueue::main().exec_async(|| {
        RELOAD_QUEUED.with(|q| q.set(false));
        for b in crate::features::window::windows() {
            b.sidebar.reload();
        }
    });
}

/// The hidden-until-hover "Put tab to sleep" button at a row's trailing end.
fn moon_button(mtm: MainThreadMarker, id: Uuid, slots_in: f64) -> Retained<hover_box::HoverBox> {
    // SAFETY: the sidebar Target implements `run:` and lives for the whole app (targets are weak).
    let b = unsafe {
        NSButton::buttonWithImage_target_action(
            &symbol("moon.zzz"),
            Some(crate::features::spaces::bar::target(mtm).as_ref()),
            Some(sel!(run:)),
            mtm,
        )
    };
    b.setBordered(false);
    b.setContentTintColor(Some(&color(Tone::Ink2)));
    b.setIdentifier(Some(&NSString::from_str(&format!("{SLEEP_CMD}{id}"))));
    b.setToolTip(Some(&NSString::from_str("Put tab to sleep")));
    b.setAccessibilityLabel(Some(&NSString::from_str("Put tab to sleep")));
    b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
    let boxed = hover_box::HoverBox::framed(
        mtm,
        &b,
        NSRect::new(
            NSPoint::new(200.0 - SLOT * (1.0 + slots_in), y() - 2.0),
            NSSize::new(20.0, 20.0),
        ),
    );
    boxed.setIdentifier(Some(&NSString::from_str(&format!(
        "box:hover:{SLEEP_CMD}{id}"
    ))));
    boxed.setHidden(true);
    boxed
}

/// The close button at a tab row's trailing end: always there when `always`, else hidden until
/// the row is hovered.
fn close_button(mtm: MainThreadMarker, id: Uuid, always: bool) -> Retained<hover_box::HoverBox> {
    // SAFETY: the sidebar Target implements `run:` and lives for the whole app (targets are weak).
    let b = unsafe {
        NSButton::buttonWithImage_target_action(
            &symbol("xmark"),
            Some(crate::features::spaces::bar::target(mtm).as_ref()),
            Some(sel!(run:)),
            mtm,
        )
    };
    b.setBordered(false);
    b.setContentTintColor(Some(&color(Tone::Ink2)));
    b.setIdentifier(Some(&NSString::from_str(&format!("close:{id}"))));
    b.setToolTip(Some(&NSString::from_str("Close tab")));
    b.setAccessibilityLabel(Some(&NSString::from_str("Close tab")));
    b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
    let boxed = hover_box::HoverBox::framed(
        mtm,
        &b,
        NSRect::new(
            NSPoint::new(200.0 - SLOT, y() - 2.0),
            NSSize::new(20.0, 20.0),
        ),
    );
    let hover = if always { "" } else { "hover:" };
    boxed.setIdentifier(Some(&NSString::from_str(&format!("box:{hover}close:{id}"))));
    boxed.setHidden(!always);
    boxed
}

/// `tabs.close_button`: whether a row's close button stays visible.
fn close_always() -> bool {
    crate::context::context().is_some_and(|cx| {
        cx.settings
            .borrow()
            .value_json("tabs.close_button")
            .and_then(|v| v.as_str().map(|s| s == "always"))
            == Some(true)
    })
}

/// Shows or hides a row's hover controls (the moon and a hover-only close button). While they
/// show, the row's trailing badge steps aside and the title ends before them, so nothing overlaps.
fn show_moon(outline: &NSOutlineView, row: NSInteger, on: bool) {
    let Some(cell) = outline
        .viewAtColumn_row_makeIfNecessary(0, row, on)
        .and_then(|v| v.downcast::<NSTableCellView>().ok())
    else {
        return;
    };
    let named = |v: &NSView, prefix: &str| {
        v.identifier()
            .is_some_and(|i| i.to_string().starts_with(prefix))
    };
    let is_close = |v: &NSView| named(v, "box:close:") || named(v, "box:hover:close:");
    let hover_only = |v: &NSView| named(v, "box:hover:");
    let views = cell.subviews();
    if !views.iter().any(|v| hover_only(&v)) {
        return;
    }
    // SAFETY: weak outlets read on the main thread; `cell` keeps both views alive.
    let (text, image) = unsafe { (cell.textField(), cell.imageView()) };
    let same = |a: &NSView, b: &NSView| std::ptr::eq(a, b);
    let mut end = cell.bounds().size.width;
    for v in views.iter() {
        let own = text.as_deref().is_some_and(|t| same(t, &v))
            || image.as_deref().is_some_and(|i| same(i, &v));
        if own {
            continue;
        }
        if hover_only(&v) {
            v.setHidden(!on);
        } else if !is_close(&v) && !named(&v, STATUS_BADGE) {
            // A trailing badge or mark steps aside while the hover controls show (the sleep
            // badge has a place of its own beside them).
            v.setHidden(on);
        }
        if !v.isHidden() {
            end = end.min(v.frame().origin.x);
        }
    }
    if let Some(t) = text {
        let mut f = t.frame();
        f.size.width = (end - f.origin.x - 4.0).max(20.0);
        t.setFrame(f);
    }
}

/// The title a row shows: a pinned tab's short name, else the display title, else the URL.
pub(crate) fn row_title(c: &onyx_browser::Controller, item: &Item) -> String {
    if let Some(name) = crate::features::pinned_names::display_name(c, item) {
        return name;
    }
    match (item.display_title(), item.url()) {
        // A tab that never got a title shows its site, not the whole address.
        ("", Some(url)) => url
            .host_str()
            .map_or_else(|| url.to_string(), str::to_owned),
        ("", None) => "Untitled".to_string(),
        (t, _) => t.to_string(),
    }
}

/// VoiceOver label for a row.
fn row_label(item: &Item, tree: &TabTree, title: &str) -> String {
    if item.is_folder() {
        let n = tree.children(&Parent::Folder { item_id: item.id }).len();
        format!("{title}, folder, {n} items")
    } else {
        format!("{title}, tab")
    }
}

pub struct SourceIvars {
    controller: Rc<RefCell<Controller>>,
    favicons: Rc<Favicons>,
    outline: RefCell<Option<Retained<NSOutlineView>>>,
    /// Section labels.
    /// The row under the mouse, -1 for none.
    hovered: Cell<NSInteger>,
    /// The divider's "Clear" button (when something can be cleared), shown while the pointer is
    /// over the tab list.
    clear_button: RefCell<Option<Retained<NSButton>>>,
    pointer_inside: Cell<bool>,
    /// The floating "scroll to selected tab" button, and the observers that keep it current.
    scroll_button: RefCell<Option<Retained<NSButton>>>,
    observers: RefCell<Vec<crate::features::window::layout::DragObserver>>,
    /// One NSString per key, so items keep their identity across reloads.
    // shortcut: never shrinks (one short string per item ever shown); prune on reload if it matters.
    keys: RefCell<HashMap<String, Retained<NSString>>>,
    /// Set while `reload` drives the outline, so its callbacks don't write back.
    reloading: Cell<bool>,
    /// The row being renamed in place, and whether Esc was pressed.
    renaming: Cell<Option<Uuid>>,
    cancelled: Cell<bool>,
    /// Whether the outline lists the loose tabs (not in "both": the strip does).
    tabs_listed: Cell<bool>,
}

define_class!(
    /// The outline's data source and delegate, and the target for sidebar controls.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSidebarSource"]
    #[ivars = SourceIvars]
    pub struct Source;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Source {}

    // SAFETY: the two delegate methods have the signatures AppKit calls them with.
    unsafe impl NSControlTextEditingDelegate for Source {
        /// Esc while renaming in place puts the old title back.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn do_command(
            &self,
            _control: &NSControl,
            _text_view: &AnyObject,
            command: objc2::runtime::Sel,
        ) -> bool {
            if command == sel!(cancelOperation:) {
                self.ivars().cancelled.set(true);
            }
            false
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn end_editing(&self, n: &NSNotification) {
            let field = n
                .object()
                .and_then(|o| o.downcast::<NSTextField>().ok());
            self.finish_rename(field);
        }
    }

    // SAFETY: no methods are implemented.
    unsafe impl NSTextFieldDelegate for Source {}

    // SAFETY: no methods are implemented.
    unsafe impl NSTableViewDelegate for Source {}

    // SAFETY: the method signatures match NSOutlineViewDataSource.
    unsafe impl NSOutlineViewDataSource for Source {
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn number_of_children(&self, _o: &NSOutlineView, item: Option<&AnyObject>) -> NSInteger {
            match item {
                None => extras::top_rows(extras::shown("layout.show_new_tab_button"), self.ivars().tabs_listed.get()).len() as NSInteger,
                Some(item) => self.children(&key_of(item)).len() as NSInteger,
            }
        }

        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(
            &self,
            _o: &NSOutlineView,
            index: NSInteger,
            item: Option<&AnyObject>,
        ) -> Retained<AnyObject> {
            let key = match item {
                None => extras::top_rows(extras::shown("layout.show_new_tab_button"), self.ivars().tabs_listed.get())[index as usize]
                    .to_string(),
                Some(item) => self
                    .children(&key_of(item))
                    .get(index as usize)
                    .map(Uuid::to_string)
                    .unwrap_or_default(),
            };
            Retained::into_super(Retained::into_super(self.key(&key)))
        }

        #[unsafe(method(outlineView:isItemExpandable:))]
        fn is_expandable(&self, _o: &NSOutlineView, item: &AnyObject) -> bool {
            match uuid_of(item) {
                None => !is_pseudo(&key_of(item)),
                Some(id) => {
                    let c = self.ivars().controller.borrow();
                    c.tree().item(id).is_some_and(Item::is_folder) || c.tree().has_children(id)
                }
            }
        }

        #[unsafe(method_id(outlineView:pasteboardWriterForItem:))]
        fn pasteboard_writer(
            &self,
            _o: &NSOutlineView,
            item: &AnyObject,
        ) -> Option<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
            self.writer(item)
        }

        #[unsafe(method(outlineView:validateDrop:proposedItem:proposedChildIndex:))]
        fn validate_drop(
            &self,
            _o: &NSOutlineView,
            info: &ProtocolObject<dyn NSDraggingInfo>,
            item: Option<&AnyObject>,
            index: NSInteger,
        ) -> NSDragOperation {
            // Resting at the sidebar's edge switches space (step 4).
            crate::features::spaces::edge::drag_over(info.draggingLocation());
            if self.drop_target(info, item, index).is_some() {
                NSDragOperation::Move
            } else if self.url_target(info, item, index).is_some() {
                NSDragOperation::Copy
            } else {
                NSDragOperation::None
            }
        }

        /// A drag from the tab list ended: let go over the desktop, the tabs get a window.
        #[unsafe(method(outlineView:draggingSession:endedAtPoint:operation:))]
        fn drag_ended(
            &self,
            o: &NSOutlineView,
            _session: &AnyObject,
            point: NSPoint,
            operation: NSDragOperation,
        ) {
            let Some(b) = self.browser() else { return };
            let ids = o
                .downcast_ref::<Outline>()
                .map(Outline::selected_ids)
                .unwrap_or_default();
            crate::features::spaces::tear::on_drag_end(&b, &ids, point, operation);
        }

        #[unsafe(method(outlineView:acceptDrop:item:childIndex:))]
        fn accept_drop(
            &self,
            _o: &NSOutlineView,
            info: &ProtocolObject<dyn NSDraggingInfo>,
            item: Option<&AnyObject>,
            index: NSInteger,
        ) -> bool {
            self.accept(info, item, index)
        }
    }

    // SAFETY: the method signatures match NSOutlineViewDelegate.
    unsafe impl NSOutlineViewDelegate for Source {
        #[unsafe(method_id(outlineView:viewForTableColumn:item:))]
        fn view_for(
            &self,
            _o: &NSOutlineView,
            _column: Option<&NSTableColumn>,
            item: &AnyObject,
        ) -> Option<Retained<NSView>> {
            self.cell(item)
        }

        #[unsafe(method_id(outlineView:rowViewForItem:))]
        fn row_view_for(&self, _o: &NSOutlineView, _item: &AnyObject) -> Retained<RowView> {
            RowView::new(self.mtm())
        }

        #[unsafe(method(outlineView:heightOfRowByItem:))]
        fn row_height(&self, _o: &NSOutlineView, item: &AnyObject) -> f64 {
            match key_of(item).as_str() {
                // The tabs' own heading row is only the anchor of their children.
                TABS => 1.0,
                NEW_TAB => row_height(),
                _ if uuid_of(item).is_some() => row_height(),
                _ => GROUP_HEIGHT,
            }
        }

        #[unsafe(method(outlineView:isGroupItem:))]
        fn is_group(&self, _o: &NSOutlineView, item: &AnyObject) -> bool {
            // "New tab" is a plain row (its hover fill is a tab row's), not a heading.
            uuid_of(item).is_none() && key_of(item) != NEW_TAB
        }

        #[unsafe(method(outlineView:shouldShowOutlineCellForItem:))]
        fn shows_disclosure(&self, _o: &NSOutlineView, item: &AnyObject) -> bool {
            uuid_of(item).is_some()
        }

        #[unsafe(method(outlineView:shouldSelectItem:))]
        fn should_select(&self, _o: &NSOutlineView, item: &AnyObject) -> bool {
            uuid_of(item).is_some()
        }

        #[unsafe(method(outlineView:shouldExpandItem:))]
        fn should_expand(&self, _o: &NSOutlineView, item: &AnyObject) -> bool {
            self.record_open(item, true);
            true
        }

        #[unsafe(method(outlineView:shouldCollapseItem:))]
        fn should_collapse(&self, _o: &NSOutlineView, item: &AnyObject) -> bool {
            // Sections stay open.
            uuid_of(item).is_some() && {
                self.record_open(item, false);
                true
            }
        }

        #[unsafe(method(outlineViewSelectionDidChange:))]
        fn selection_did_change(&self, notification: &NSNotification) {
            if self.ivars().reloading.get() {
                return;
            }
            let Some(outline) = notification
                .object()
                .and_then(|o| o.downcast::<NSOutlineView>().ok())
            else {
                return;
            };
            // Several rows picked (Cmd or Shift click): they only wait for the bulk menu.
            if outline.numberOfSelectedRows() > 1 {
                return;
            }
            let id = outline.itemAtRow(outline.selectedRow()).and_then(|i| uuid_of(&i));
            crate::features::intent::pointer_left();
            if let Some(b) = crate::features::window::browser() {
                b.hover_end();
            }
            if let Some(id) = id
                && let Some(b) = self.browser()
            {
                let flags = NSApplication::sharedApplication(self.mtm())
                    .currentEvent()
                    .map_or(NSEventModifierFlags::empty(), |e| e.modifierFlags());
                if FEATURES.iter().any(|f| f.on_sidebar_click(&b.cx, id, flags)) {
                    return;
                }
            }
            if let Some(id) = id {
                // Folders aren't selectable tabs; `select` refuses them.
                let picked = self.ivars().controller.borrow_mut().select(id).is_ok();
                // The keyboard goes to the page, as in Safari and Chrome: otherwise F, Space or
                // the arrows go to the sidebar (YouTube's F did nothing). After the click ends.
                // Only for a click: arrow keys and VoiceOver keep moving through the sidebar.
                let clicked = NSApplication::sharedApplication(self.mtm()).currentEvent().is_some_and(|e| {
                    matches!(
                        e.r#type(),
                        objc2_app_kit::NSEventType::LeftMouseDown | objc2_app_kit::NSEventType::LeftMouseUp
                    )
                });
                if picked && clicked && let Some(b) = self.browser() {
                    let me = b.id;
                    crate::later(0, move || {
                        if let Some(b) = crate::features::window::find(me)
                            && b.field.currentEditor().is_none()
                            && let Some(page) = b.shown_page()
                        {
                            b.window.makeFirstResponder(Some(&page.ns_view()));
                        }
                    });
                }
            }
        }
    }

    impl Source {
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.hover(event);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.ivars().pointer_inside.set(true);
            self.show_clear();
            self.hover(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().pointer_inside.set(false);
            self.show_clear();
            if let Some(outline) = self.ivars().outline.borrow().clone() {
                self.highlight(&outline, -1);
            }
            if let Some(b) = crate::features::window::browser() {
                b.hover_end();
            }
        }

        /// The speaker mark on a row: mutes or unmutes that tab's page.
        #[unsafe(method(muteTab:))]
        fn mute_tab(&self, sender: Option<&AnyObject>) {
            let id = sender
                .and_then(|s| s.downcast_ref::<NSButton>())
                .and_then(|b| b.identifier())
                .and_then(|i| i.to_string().strip_prefix("mute:").map(str::to_owned))
                .and_then(|s| Uuid::parse_str(&s).ok());
            if let (Some(id), Some(b)) = (id, self.browser()) {
                let page = b.pages.borrow().get(id);
                crate::features::options::toggle_tab_mute(id, page.as_ref().map(|p| p.web_view()));
                crate::features::layout::tab_status::poll();
                reload_soon();
            }
        }

        #[unsafe(method(scrollToSelected:))]
        fn scroll_selected_action(&self, _sender: Option<&AnyObject>) {
            self.scroll_to_selected();
        }

        #[unsafe(method(newTab:))]
        fn new_tab(&self, _sender: Option<&AnyObject>) {
            open_new_tab_bar();
        }
    }
);

/// The "+ New tab" row: the floating command bar, the same as Cmd-T.
pub(crate) fn open_new_tab_bar() {
    if crate::features::window::browser()
        .is_some_and(|b| crate::features::new_tab_intent(b.context()))
    {
        return;
    }
    crate::features::command_bar::open_bar();
}

impl Source {
    fn new(
        mtm: MainThreadMarker,
        controller: Rc<RefCell<Controller>>,
        favicons: Rc<Favicons>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SourceIvars {
            controller,
            favicons,
            outline: RefCell::default(),
            hovered: Cell::new(-1),
            clear_button: RefCell::new(None),
            pointer_inside: Cell::new(false),
            scroll_button: RefCell::default(),
            observers: RefCell::default(),
            keys: RefCell::default(),
            reloading: Cell::new(false),
            renaming: Cell::new(None),
            cancelled: Cell::new(false),
            tabs_listed: Cell::new(true),
        });
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    /// Tells the browser which tab row the mouse is over.
    fn hover(&self, event: &NSEvent) {
        let Some(outline) = self.ivars().outline.borrow().clone() else {
            return;
        };
        if !Self::exposed(&outline, event) {
            if let Some(b) = crate::features::window::browser() {
                b.hover_end();
            }
            return;
        }
        let point = outline.convertPoint_fromView(event.locationInWindow(), None);
        let row = outline.rowAtPoint(point);
        let is_item = row >= 0
            && outline
                .itemAtRow(row)
                .is_some_and(|i| uuid_of(&i).is_some() || key_of(&i) == NEW_TAB);
        self.highlight(&outline, if is_item { row } else { -1 });
        let id = (row >= 0)
            .then(|| outline.itemAtRow(row))
            .flatten()
            .and_then(|i| uuid_of(&i))
            .filter(|id| {
                let c = self.ivars().controller.borrow();
                c.tree().item(*id).is_some_and(|i| !i.is_folder())
            });
        if let Some(b) = crate::features::window::browser() {
            b.hover_row(id, &outline, outline.rectOfRow(row.max(0)));
            let rows = || {
                let range = outline.rowsInRect(outline.visibleRect());
                (range.location..range.location + range.length)
                    .filter_map(|r| {
                        let id = uuid_of(&*outline.itemAtRow(r as isize)?)?;
                        let f = outline.rectOfRow(r as isize);
                        Some(onyx_browser::intent::RowRect {
                            id,
                            x: f.origin.x,
                            y: f.origin.y,
                            w: f.size.width,
                            h: f.size.height,
                        })
                    })
                    .collect()
            };
            crate::features::intent::pointer(&b, point.x, point.y, id, rows);
        }
    }

    /// Whether the outline (or a part of it) is what the window shows at the mouse: a hidden
    /// sidebar or one under the Library is not.
    fn exposed(outline: &NSOutlineView, event: &NSEvent) -> bool {
        let Some(frame) = outline
            .window()
            .and_then(|w| w.contentView())
            // SAFETY: a plain getter, on the main thread.
            .and_then(|c| unsafe { c.superview() })
        else {
            return false;
        };
        let point = frame.convertPoint_fromView(event.locationInWindow(), None);
        frame
            .hitTest(point)
            .is_some_and(|v| std::ptr::eq(&*v, outline.as_ref()) || v.isDescendantOf(outline))
    }

    /// The tab or folder at `row`.
    fn row_id(&self, outline: &NSOutlineView, row: NSInteger) -> Option<Uuid> {
        (row >= 0)
            .then(|| outline.itemAtRow(row))
            .flatten()
            .and_then(|i| uuid_of(&i))
    }

    /// After a full redraw: the hover goes to the row under the pointer now (the next tab, after
    /// a close), so its close button never drops out from under the pointer. `was` is the row it
    /// was on, for a hover that did not come from the pointer.
    fn hover_again(&self, outline: &NSOutlineView, was: Option<Uuid>) {
        let row = if self.ivars().pointer_inside.get() {
            let Some(w) = outline.window() else { return };
            let p = outline.convertPoint_fromView(w.mouseLocationOutsideOfEventStream(), None);
            let row = outline.rowAtPoint(p);
            if self.row_id(outline, row).is_some() {
                row
            } else {
                -1
            }
        } else {
            let Some(id) = was else { return };
            let key = self.key(&id.to_string());
            // SAFETY: the item is one this data source returned.
            unsafe { outline.rowForItem(Some(&key)) }
        };
        self.highlight(outline, row);
    }

    /// Moves the hover background to `row` (-1: none).
    fn highlight(&self, outline: &NSOutlineView, row: NSInteger) {
        let old = self.ivars().hovered.replace(row);
        if old == row {
            return;
        }
        for (r, on) in [(old, false), (row, true)] {
            let view = (r >= 0 && r < outline.numberOfRows())
                // Right after a reload the row has no view yet.
                .then(|| outline.rowViewAtRow_makeIfNecessary(r, on))
                .flatten()
                .and_then(|v| v.downcast::<RowView>().ok());
            if let Some(v) = view {
                v.ivars().hovered.set(on);
                v.setNeedsDisplay(true);
                show_moon(outline, r, on);
            }
        }
    }

    /// Turns row `id`'s title into a text field to type over; false when the row is not shown.
    pub(crate) fn begin_rename(&self, id: Uuid) -> bool {
        let Some(outline) = self.ivars().outline.borrow().clone() else {
            return false;
        };
        let key = self.key(&id.to_string());
        // SAFETY: the item is one this data source returned.
        let row = unsafe { outline.rowForItem(Some(&key)) };
        if row < 0 {
            return false;
        }
        let Some(cell) = outline.viewAtColumn_row_makeIfNecessary(0, row, true) else {
            return false;
        };
        let Some(field) = cell
            .subviews()
            .iter()
            .find_map(|v| v.downcast_ref::<NSTextField>().map(objc2::Message::retain))
        else {
            return false;
        };
        let title = self
            .ivars()
            .controller
            .borrow()
            .tree()
            .item(id)
            .map(|i| i.display_title().to_string())
            .unwrap_or_default();
        self.ivars().renaming.set(Some(id));
        self.ivars().cancelled.set(false);
        field.setStringValue(&NSString::from_str(&title));
        field.setEditable(true);
        field.setSelectable(true);
        field.setAccessibilityLabel(Some(ns_string!("Rename")));
        // SAFETY: the delegate is weak; `Source` lives as long as the sidebar.
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(self))) };
        if let Some(w) = field.window() {
            w.makeFirstResponder(Some(&field));
        }
        true
    }

    /// The in-place field ended: store what was typed (empty brings the page's title back),
    /// unless Esc was pressed or nothing changed, then redraw the rows.
    fn finish_rename(&self, field: Option<Retained<NSTextField>>) {
        let Some(id) = self.ivars().renaming.take() else {
            return;
        };
        let cancelled = self.ivars().cancelled.replace(false);
        // What was typed, from the field that ended (the rows may have been rebuilt since).
        let typed = field
            .map(|f| f.stringValue().to_string())
            .unwrap_or_default();
        let current = self
            .ivars()
            .controller
            .borrow()
            .tree()
            .item(id)
            .map(|i| i.display_title().to_string())
            .unwrap_or_default();
        // The window whose sidebar this is, not whichever is key by the time this runs.
        let Some(window) = crate::features::window::windows()
            .into_iter()
            .find(|b| std::ptr::eq(&*b.sidebar.source, self))
            .map(|b| b.id)
        else {
            return;
        };
        // After the field editor has finished, so the redraw does not pull it away mid-event.
        dispatch2::DispatchQueue::main().exec_async(move || {
            let Some(b) = crate::features::window::find(window) else {
                return;
            };
            if !cancelled
                && typed.trim() != current
                && let Err(e) = b.controller.borrow_mut().rename(id, &typed)
            {
                eprintln!("onyx: couldn't rename: {e}");
            }
            // The rows skipped during the edit come back now.
            b.sidebar.reload();
        });
    }

    fn key(&self, key: &str) -> Retained<NSString> {
        self.ivars()
            .keys
            .borrow_mut()
            .entry(key.to_string())
            .or_insert_with(|| NSString::from_str(key))
            .clone()
    }

    fn parent_of(&self, key: &str, space_id: Uuid) -> Parent {
        match key {
            PINNED => Parent::Pinned { space_id },
            TABS => Parent::Tabs { space_id },
            id => Parent::Folder {
                item_id: Uuid::parse_str(id).unwrap_or_default(),
            },
        }
    }

    fn children(&self, key: &str) -> Vec<Uuid> {
        if is_pseudo(key) {
            return Vec::new();
        }
        let c = self.ivars().controller.borrow();
        let parent = self.parent_of(key, c.current_space());
        let ids = c.tree().children(&parent).iter().map(|i| i.id).collect();
        // A folder search (step 4) narrows the folder's rows.
        crate::features::spaces::search::filter(c.tree(), &parent, ids)
    }

    fn writer(
        &self,
        item: &AnyObject,
    ) -> Option<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
        let id = uuid_of(item)?;
        let p = tab_pasteboard_item(&self.ivars().controller.borrow(), id);
        Some(ProtocolObject::from_retained(p))
    }

    fn accept(
        &self,
        info: &ProtocolObject<dyn NSDraggingInfo>,
        item: Option<&AnyObject>,
        index: NSInteger,
    ) -> bool {
        let Some((dragged, parent, after)) = self.drop_target(info, item, index) else {
            let Some((url, parent, after)) = self.url_target(info, item, index) else {
                return false;
            };
            return self
                .ivars()
                .controller
                .borrow_mut()
                .open_url_at(url, parent, after)
                .is_ok();
        };
        let result = self
            .ivars()
            .controller
            .borrow_mut()
            .move_item(dragged, parent.clone(), after);
        if let Err(e) = &result {
            eprintln!("onyx: can't move that tab there: {e}");
        } else {
            crate::features::window::chrome::haptic();
        }
        // A dragged selection: the others follow the first, in order.
        let mut last = dragged;
        for next in crate::features::spaces::bar::dragged_ids(info)
            .into_iter()
            .skip(1)
        {
            if result.is_ok()
                && self
                    .ivars()
                    .controller
                    .borrow_mut()
                    .move_item(next, parent.clone(), Some(last))
                    .is_ok()
            {
                last = next;
            }
        }
        result.is_ok()
    }

    /// The hairline between the pinned tabs and the rest, with "Clear" at its right end.
    fn clear_cell(&self) -> Retained<NSView> {
        let mtm = self.mtm();
        let width = 200.0;
        let cell = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, GROUP_HEIGHT)),
        );
        cell.setAccessibilityElement(false);
        let clearable = extras::shown("layout.show_clear_tabs_button")
            && !clearable_tabs(&self.ivars().controller.borrow()).is_empty();
        let button_width = if clearable { 64.0 } else { 0.0 };
        let line = objc2_app_kit::NSBox::new(mtm);
        line.setBoxType(objc2_app_kit::NSBoxType::Separator);
        line.setFrame(NSRect::new(
            NSPoint::new(5.0, (GROUP_HEIGHT - 1.0) / 2.0),
            // Full width while "Clear" is hidden; it makes room when it shows.
            NSSize::new(width - 10.0, 1.0),
        ));
        line.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        cell.addSubview(&line);
        *self.ivars().clear_button.borrow_mut() = None;
        if clearable {
            // SAFETY: the sidebar Target implements `run:` and lives for the whole app.
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(
                    ns_string!(""),
                    Some(crate::features::spaces::bar::target(mtm).as_ref()),
                    Some(sel!(run:)),
                    mtm,
                )
            };
            b.setBordered(false);
            b.setImage(Some(&symbol("arrow.down")));
            b.setImagePosition(NSCellImagePosition::ImageLeading);
            b.setContentTintColor(Some(&color(Tone::Ink3)));
            b.setAttributedTitle(&colored(
                " Clear",
                &sidebar_font(Weight::Regular),
                &color(Tone::Ink3),
            ));
            b.setIdentifier(Some(ns_string!("clear-tabs")));
            b.setAccessibilityLabel(Some(ns_string!("Clear tabs")));
            b.setToolTip(Some(ns_string!(
                "Close the tabs in this space that are not pinned"
            )));
            b.setFrame(NSRect::new(
                NSPoint::new(width - 5.0 - button_width, 2.0),
                NSSize::new(button_width, GROUP_HEIGHT - 4.0),
            ));
            b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            b.setHidden(!self.ivars().pointer_inside.get());
            cell.addSubview(&b);
            *self.ivars().clear_button.borrow_mut() = Some(b);
        }
        cell
    }

    /// Shows "Clear" while the pointer is over the list.
    fn show_clear(&self) {
        if let Some(b) = self.ivars().clear_button.borrow().as_ref() {
            let shown = self.ivars().pointer_inside.get();
            b.setHidden(!shown);
            // SAFETY: a property getter, on the main thread.
            if let Some(cell) = unsafe { b.superview() }
                && let Some(line) = cell.subviews().iter().find_map(|v| {
                    v.downcast_ref::<objc2_app_kit::NSBox>()
                        .map(objc2::Message::retain)
                })
            {
                let mut f = line.frame();
                let room = if shown { b.frame().size.width } else { 0.0 };
                f.size.width = (cell.bounds().size.width - 10.0 - room).max(0.0);
                line.setFrame(f);
            }
        }
    }

    /// "+ New tab" as the first row of the tabs, laid out like a tab row.
    fn new_tab_cell(&self) -> Retained<NSView> {
        let mtm = self.mtm();
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(200.0, row_height()));
        let cell = NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), frame);
        let image = NSImageView::imageViewWithImage(&symbol("plus"), mtm);
        image.setImageScaling(objc2_app_kit::NSImageScaling::ScaleProportionallyUpOrDown);
        image.setContentTintColor(Some(&color(Tone::Ink2)));
        image.setFrame(NSRect::new(NSPoint::new(4.0, y()), NSSize::new(16.0, 16.0)));
        let text = NSTextField::labelWithString(ns_string!("New tab"), mtm);
        crate::context::Typography.set_role_font(
            &text,
            onyx_core::fonts::Role::TabTitle,
            Text::Body,
            Weight::Regular,
        );
        text.setTextColor(Some(&color(Tone::Ink2)));
        text.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        text.setContentCompressionResistancePriority_forOrientation(
            250.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        text.setFrame(NSRect::new(
            NSPoint::new(29.0, y()),
            NSSize::new(170.0, 16.0),
        ));
        text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        cell.addSubview(&image);
        cell.addSubview(&text);
        // The whole row is the button.
        let target: &AnyObject = self;
        // SAFETY: `Source` implements `newTab:` and lives as long as the sidebar.
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!(""),
                Some(target),
                Some(sel!(newTab:)),
                mtm,
            )
        };
        button.setBordered(false);
        button.setTransparent(true);
        button.setFrame(frame);
        button.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        button.setAccessibilityLabel(Some(ns_string!("New tab")));
        cell.addSubview(&button);
        cell.setAccessibilityElement(false);
        Retained::into_super(cell)
    }

    fn cell(&self, item: &AnyObject) -> Option<Retained<NSView>> {
        let mtm = self.mtm();
        let key = key_of(item);
        match key.as_str() {
            // The tabs' own heading row is only the anchor of their children.
            TABS => return Some(NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO)),
            CLEAR => return Some(self.clear_cell()),
            NEW_TAB => return Some(self.new_tab_cell()),
            _ => {}
        }
        let Some(id) = uuid_of(item) else {
            let title = if key == PINNED { "Pinned" } else { "Tabs" };
            let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
            label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            // Long titles truncate instead of widening the sidebar.
            label.setContentCompressionResistancePriority_forOrientation(
                250.0,
                objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
            );
            label.setFont(Some(&sidebar_font(Weight::Regular)));
            label.setTextColor(Some(&color(Tone::Ink3)));
            label.setHidden(slim());
            label.setFrame(NSRect::new(
                NSPoint::new(5.0, 4.0),
                NSSize::new(200.0, 16.0),
            ));
            let cell = NSView::initWithFrame(
                NSView::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(200.0, GROUP_HEIGHT)),
            );
            cell.addSubview(&label);
            cell.setAccessibilityElement(false);
            return Some(cell);
        };
        let c = self.ivars().controller.borrow();
        let item = c.tree().item(id)?;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(200.0, row_height()));
        let cell = NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), frame);
        let icon = match item.url() {
            Some(url) if !item.is_folder() => {
                let icon = self.ivars().favicons.image(url);
                if icon.is_none() {
                    self.ivars().favicons.warm(url, reload_soon);
                }
                Some(icon.unwrap_or_else(|| crate::features::favicons::monogram(url, 16.0)))
            }
            _ => None,
        };
        // An icon the user picked wins over the page's.
        let icon = crate::features::spaces::item_icon(&c, item, 16.0)
            .or(icon)
            .unwrap_or_else(|| symbol(if item.is_folder() { "folder" } else { "globe" }));
        let image = NSImageView::imageViewWithImage(&icon, mtm);
        image.setImageScaling(objc2_app_kit::NSImageScaling::ScaleProportionallyUpOrDown);
        image.setContentTintColor(Some(&color(Tone::Ink2)));
        image.setFrame(NSRect::new(NSPoint::new(4.0, y()), NSSize::new(16.0, 16.0)));
        let title = row_title(&c, item);
        let text = NSTextField::labelWithString(&NSString::from_str(&title), mtm);
        crate::context::Typography.set_role_font(
            &text,
            onyx_core::fonts::Role::TabTitle,
            Text::Body,
            Weight::Regular,
        );
        text.setTextColor(Some(&color(Tone::Ink)));
        text.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        // Long titles truncate instead of widening the sidebar.
        text.setContentCompressionResistancePriority_forOrientation(
            250.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        text.setFrame(NSRect::new(
            NSPoint::new(29.0, y()),
            NSSize::new(170.0, 16.0),
        ));
        text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        // A sleeping tab (no live page, not selected) is drawn faded, like Nook and Zen.
        let asleep = !item.is_folder()
            && c.selected() != Some(id)
            && self.browser().is_some_and(|b| !b.is_awake(id));
        if asleep {
            image.setAlphaValue(0.45);
            text.setAlphaValue(0.55);
        }
        cell.addSubview(&image);
        cell.addSubview(&text);
        if !item.is_folder() {
            crate::features::layout::tab_status::decorate(mtm, &cell, id, &image, self, y());
        }
        // An awake tab other than the selected one gets a moon button, shown on hover.
        // The sidebar reloads before the page area updates `shown` on a selection change, so the
        // shown tab is not checked here (the selected-tab test covers it); the click re-checks.
        let status = (!item.is_folder() && c.selected() != Some(id))
            .then(|| {
                self.browser()
                    .and_then(|b| crate::features::sleeper::status(id, b.is_awake(id)))
            })
            .flatten();
        // A frozen row shows its badge instead of the moon (hovering it wakes it).
        let awake_other = !item.is_folder()
            && !asleep
            && status.is_none()
            && c.selected() != Some(id)
            && self
                .browser()
                .is_some_and(|b| b.pages.borrow().sleepable_if_hidden(id));
        let close = !item.is_folder();
        if awake_other {
            cell.addSubview(&moon_button(mtm, id, if close { 1.0 } else { 0.0 }));
        }
        if close {
            let always = close_always();
            cell.addSubview(&close_button(mtm, id, always));
            if always {
                text.setFrame(NSRect::new(
                    NSPoint::new(29.0, y()),
                    NSSize::new(170.0 - SLOT, 16.0),
                ));
            }
        }
        // SAFETY: both are subviews of `cell`, which keeps them alive (the outlets are weak).
        unsafe {
            cell.setImageView(Some(&image));
            cell.setTextField(Some(&text));
        }
        let mut label = row_label(item, c.tree(), &title);
        let badge = crate::context::context().and_then(|cx| {
            crate::features::FEATURES
                .iter()
                .find_map(|f| f.row_badge(&cx, id))
        });
        if let Some((badge, spoken)) = badge {
            let b = NSTextField::labelWithString(&NSString::from_str(&badge), mtm);
            b.setFont(Some(&sidebar_font(Weight::Regular)));
            b.setTextColor(Some(&color(Tone::Ink2)));
            b.setAlignment(objc2_app_kit::NSTextAlignment::Right);
            b.setFrame(NSRect::new(
                NSPoint::new(200.0 - TRAILING - 30.0, y() + 1.0),
                NSSize::new(28.0, 14.0),
            ));
            b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            text.setFrame(NSRect::new(
                NSPoint::new(29.0, y()),
                NSSize::new(170.0 - TRAILING - 32.0, 16.0),
            ));
            cell.addSubview(&b);
            label = format!("{label}, {spoken}");
        } else if let Some((name, extra)) = self
            .browser()
            .and_then(|b| FEATURES.iter().find_map(|f| f.sidebar_row_badge(&b.cx, id)))
        {
            let mark = NSImageView::imageViewWithImage(&symbol(name), mtm);
            mark.setContentTintColor(Some(&color(Tone::Ink3)));
            mark.setFrame(NSRect::new(
                NSPoint::new(180.0, y() + 1.0),
                NSSize::new(14.0, 14.0),
            ));
            mark.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            mark.setAccessibilityElement(false);
            text.setFrame(NSRect::new(
                NSPoint::new(29.0, y()),
                NSSize::new(150.0, 16.0),
            ));
            cell.addSubview(&mark);
            label.push_str(&extra);
        }
        if let Some(st) = status {
            // Left of the close button's slot (and of any other mark), so the two never share a
            // place, and the title makes room.
            let mut f = text.frame();
            let x = (f.origin.x + f.size.width - 14.0).min(200.0 - SLOT - 18.0);
            let mark = NSImageView::imageViewWithImage(&symbol(st.symbol()), mtm);
            mark.setContentTintColor(Some(&color(Tone::Ink2)));
            mark.setFrame(NSRect::new(
                NSPoint::new(x, y() + 1.0),
                NSSize::new(14.0, 14.0),
            ));
            mark.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            mark.setIdentifier(Some(&NSString::from_str(&format!(
                "{STATUS_BADGE}{}",
                st.symbol()
            ))));
            mark.setAccessibilityElement(false);
            mark.setAccessibilityLabel(Some(&NSString::from_str(st.spoken())));
            mark.setToolTip(Some(&NSString::from_str(st.spoken())));
            f.size.width = x - 4.0 - f.origin.x;
            text.setFrame(f);
            cell.addSubview(&mark);
            label = format!("{label}, {}", st.spoken().to_lowercase());
        }
        if !item.is_folder() && c.is_unread(id) {
            cell.addSubview(&unread_dot(mtm, 15.0, y() + 9.0));
            label.push_str(", unread");
        }
        cell.setAccessibilityLabel(Some(&NSString::from_str(&label)));
        // A long title shows in full on hover, unless the hover card already tells it.
        let room = self
            .ivars()
            .outline
            .borrow()
            .as_ref()
            .map_or(170.0, |o| o.bounds().size.width)
            - 29.0
            - TRAILING;
        if !self.browser().is_some_and(|b| b.card_on()) && text.fittingSize().width > room {
            cell.setToolTip(Some(&NSString::from_str(&title)));
        }
        if slim() {
            // Icons only: the title, badges and buttons go, the icon is centred.
            for v in cell.subviews().iter() {
                if !std::ptr::eq(&*v, &*image as &NSView) {
                    v.setHidden(true);
                }
            }
            image.setFrame(NSRect::new(
                NSPoint::new((SLIM_ROW_WIDTH - 16.0) / 2.0, y()),
                NSSize::new(16.0, 16.0),
            ));
            image.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewMinXMargin
                    | NSAutoresizingMaskOptions::ViewMaxXMargin,
            );
        }
        Some(Retained::into_super(cell))
    }

    /// The window this sidebar belongs to.
    fn browser(&self) -> Option<std::rc::Rc<crate::features::window::Browser>> {
        crate::features::window::windows()
            .into_iter()
            .find(|b| std::rc::Rc::ptr_eq(&b.controller, &self.ivars().controller))
    }

    /// Saves a user's expand or collapse in `device.open_folders`.
    fn record_open(&self, item: &AnyObject, open: bool) {
        let Some(id) = uuid_of(item).filter(|_| !self.ivars().reloading.get()) else {
            return;
        };
        let mut c = self.ivars().controller.borrow_mut();
        if c.device().open_folders.contains(&id) != open {
            let _ = c.toggle_folder(id);
        }
    }

    /// A dropped link, and where its tab goes: (url, parent, after). Dropped on a folder it
    /// goes in; on another row it goes after it; below the rows it goes last.
    fn url_target(
        &self,
        info: &ProtocolObject<dyn NSDraggingInfo>,
        item: Option<&AnyObject>,
        index: NSInteger,
    ) -> Option<(url::Url, Parent, Option<Uuid>)> {
        let url = dropped_url(&info.draggingPasteboard())?;
        let c = self.ivars().controller.borrow();
        let tree = c.tree();
        let space = c.current_space();
        let tabs = Parent::Tabs { space_id: space };
        let last = |p: &Parent| tree.children(p).last().map(|i| i.id);
        let key = item.map(key_of);
        let (parent, after) = match key.as_deref() {
            None => (tabs.clone(), last(&tabs)),
            Some(k) if is_pseudo(k) => (tabs, None),
            Some(k) if index < 0 => {
                let row = tree.item(Uuid::parse_str(k).ok()?)?;
                if row.is_folder() {
                    (Parent::Folder { item_id: row.id }, None)
                } else {
                    (row.parent.clone(), Some(row.id))
                }
            }
            Some(k) => {
                let parent = self.parent_of(k, space);
                let siblings = tree.children(&parent);
                let after = siblings[..(index as usize).min(siblings.len())]
                    .last()
                    .map(|i| i.id);
                (parent, after)
            }
        };
        Some((url, parent, after))
    }

    /// The dragged item, and where it lands: (item, parent, after).
    fn drop_target(
        &self,
        info: &ProtocolObject<dyn NSDraggingInfo>,
        item: Option<&AnyObject>,
        index: NSInteger,
    ) -> Option<(Uuid, Parent, Option<Uuid>)> {
        let dragged = info
            .draggingPasteboard()
            .stringForType(&NSString::from_str(DRAG_TYPE))
            .and_then(|s| Uuid::parse_str(&s.to_string()).ok())?;
        let key = key_of(item?);
        if is_pseudo(&key) {
            return None;
        }
        let c = self.ivars().controller.borrow();
        let tree = c.tree();
        if index < 0 {
            // Dropped onto a row: only a folder takes it, as its first child.
            let folder = Uuid::parse_str(&key).ok()?;
            let ok = tree.item(folder).is_some_and(Item::is_folder) && folder != dragged;
            return ok.then_some((dragged, Parent::Folder { item_id: folder }, None));
        }
        let parent = self.parent_of(&key, c.current_space());
        let siblings = tree.children(&parent);
        let after = siblings[..(index as usize).min(siblings.len())]
            .iter()
            .rev()
            .map(|i| i.id)
            .find(|&id| id != dragged);
        Some((dragged, parent, after))
    }
}

/// The tabs "Clear" closes, as in Nook: the loose tabs of this space's Tabs section (never
/// pinned tabs, favourites or folders and what they hold), except the shown tab, the other
/// panes of its split, and the trail of tabs holding any of them.
pub(crate) fn clearable_tabs(c: &onyx_browser::Controller) -> Vec<Uuid> {
    let tree = c.tree();
    let keep: Vec<Uuid> = c.selected().into_iter().collect();
    let mut kept: HashSet<Uuid> = HashSet::new();
    for id in &keep {
        let mut top = *id;
        // A tab opened from another tab sits under it: the whole trail stays.
        while let Some(Parent::Folder { item_id }) = tree.item(top).map(|i| i.parent.clone()) {
            if tree.item(item_id).is_some_and(|h| !h.is_folder()) {
                top = item_id;
            } else {
                break;
            }
        }
        kept.insert(top);
    }
    let split = c.selected().and_then(|s| c.device().group_of(s).cloned());
    tree.children(&Parent::Tabs {
        space_id: c.current_space(),
    })
    .iter()
    .filter(|i| !i.is_folder() && !kept.contains(&i.id))
    .filter(|i| !split.as_ref().is_some_and(|g| g.contains(i.id)))
    .map(|i| i.id)
    .collect()
}

fn key_of(item: &AnyObject) -> String {
    item.downcast_ref::<NSString>()
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn uuid_of(item: &AnyObject) -> Option<Uuid> {
    Uuid::parse_str(&key_of(item)).ok()
}

pub struct RowIvars {
    hovered: Cell<bool>,
}

define_class!(
    /// A sidebar row: rounded hover and selection fills from the space's look.
    // SAFETY: NSTableRowView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSTableRowView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSidebarRow"]
    #[ivars = RowIvars]
    pub struct RowView;

    impl RowView {
        #[unsafe(method(drawBackgroundInRect:))]
        fn draw_background(&self, _dirty: NSRect) {
            if self.ivars().hovered.get() && !self.isSelected() && !self.isGroupRowStyle() {
                self.fill(Tone::Hover);
            }
        }

        #[unsafe(method(drawSelectionInRect:))]
        fn draw_selection(&self, _dirty: NSRect) {
            self.fill(Tone::Selected);
        }
    }
);

impl RowView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RowIvars {
            hovered: Cell::new(false),
        });
        // SAFETY: NSTableRowView's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    fn fill(&self, tone: Tone) {
        color(tone).setFill();
        let r = crate::features::window::theme_look::look().radius;
        // Inset so neighbouring rows' fills keep a gap between them.
        let b = self.bounds();
        let rect = NSRect::new(
            NSPoint::new(b.origin.x, b.origin.y + 2.0),
            NSSize::new(b.size.width, b.size.height - 4.0),
        );
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, r, r).fill();
    }
}

define_class!(
    /// The tab outline, laid out like the mockup: rows flush with the sidebar (only folders'
    /// children indent) and the folder disclosure arrow at the row's trailing end.
    // SAFETY: NSOutlineView may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSOutlineView))]
    #[name = "OnyxSidebarOutline"]
    pub struct Outline;

    impl Outline {
        #[unsafe(method(frameOfCellAtColumn:row:))]
        fn cell_frame(&self, column: NSInteger, row: NSInteger) -> NSRect {
            // SAFETY: forwards to NSOutlineView's implementation.
            let mut frame: NSRect =
                unsafe { msg_send![super(self), frameOfCellAtColumn: column, row: row] };
            // Level 0 is the Pinned and Tabs sections, level 1 their rows.
            let x = (self.levelForRow(row) - 1).max(0) as f64 * self.indentationPerLevel();
            frame.size.width = self.bounds().size.width - x - TRAILING;
            frame.origin.x = x;
            frame
        }

        #[unsafe(method(frameOfOutlineCellAtRow:))]
        fn disclosure_frame(&self, row: NSInteger) -> NSRect {
            // SAFETY: forwards to NSOutlineView's implementation.
            let mut frame: NSRect = unsafe { msg_send![super(self), frameOfOutlineCellAtRow: row] };
            frame.origin.x = self.bounds().size.width - TRAILING;
            frame
        }

        /// A double click on empty space below the rows opens a new tab.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            if event.clickCount() == 2 && self.rowAtPoint(at) < 0 {
                open_new_tab_bar();
                return;
            }
            // The click is about to complete: a sleeping tab starts loading behind its picture.
            let row = self.rowAtPoint(at);
            let id = (row >= 0).then(|| self.itemAtRow(row)).flatten().and_then(|i| uuid_of(&i));
            if let (Some(id), Some(b)) = (id, crate::features::window::browser()) {
                crate::features::intent::press(&b, id);
            }
            // SAFETY: forwards to NSOutlineView's implementation.
            let () = unsafe { msg_send![super(self), mouseDown: event] };
        }

        /// Right-click on a row: its tab, pinned, favourite or folder menu (step 4).
        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, event: &NSEvent) -> Option<Retained<NSMenu>> {
            let row = self.rowAtPoint(self.convertPoint_fromView(event.locationInWindow(), None));
            let id = (row >= 0).then(|| self.itemAtRow(row)).flatten().and_then(|i| uuid_of(&i));
            // A right-click inside a picked set of rows acts on all of them.
            let picked = self.selected_ids();
            if picked.len() > 1 && id.is_some_and(|id| picked.contains(&id)) {
                Some(crate::features::spaces::bar::multi_menu(self.mtm(), &picked))
            } else {
                // Empty space below the rows: Zen's sidebar menu.
                Some(id.map_or_else(
                    || crate::features::spaces::bar::blank_menu(self.mtm()),
                    |id| crate::features::spaces::bar::row_menu(self.mtm(), id),
                ))
            }
        }
    }
);

/// Room at the row's end for a folder's disclosure arrow.
const TRAILING: f64 = 22.0;

impl Outline {
    /// The items of the picked rows, top to bottom.
    pub(crate) fn selected_ids(&self) -> Vec<Uuid> {
        let rows = self.selectedRowIndexes();
        let mut out = Vec::new();
        let mut row = rows.firstIndex();
        while row != objc2_foundation::NSNotFound as usize {
            if let Some(id) = self.itemAtRow(row as NSInteger).and_then(|i| uuid_of(&i)) {
                out.push(id);
            }
            row = rows.indexGreaterThanIndex(row);
        }
        out
    }

    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSOutlineView's `init`.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

define_class!(
    /// A scroll view that is not "compatible with responsive scrolling". With it AppKit hands a
    /// gesture its `Began` to the view and then drives the rest off the main thread's event
    /// path, so the pager's `sendEvent` hook never sees a swipe that began over the tab list.
    // SAFETY: NSScrollView has no subclassing requirements; only a class method is overridden.
    #[unsafe(super(NSScrollView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPlainScrollView"]
    pub(crate) struct PlainScroll;

    impl PlainScroll {
        #[unsafe(method(isCompatibleWithResponsiveScrolling))]
        fn responsive() -> objc2::runtime::Bool {
            objc2::runtime::Bool::NO
        }
    }
);

impl PlainScroll {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSScrollView's designated `init`, on a freshly allocated instance.
        unsafe { msg_send![mtm.alloc::<Self>(), init] }
    }
}

/// The font of the sidebar's own text (section labels, the hint, "Clear", the space name), read
/// when it is drawn so it follows a font change: the tab rows' family and size.
fn sidebar_font(weight: Weight) -> Retained<NSFont> {
    crate::context::Typography.font_for(onyx_core::fonts::Role::TabTitle, Text::Body, weight)
}
