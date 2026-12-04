//! The sidebar: space header, favourites, the Pinned and Tabs outline, and a "New tab" row.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSButton, NSControlTextEditingDelegate,
    NSDragOperation, NSDraggingInfo, NSEvent, NSFont, NSImage, NSImageView, NSLayoutAttribute,
    NSLineBreakMode, NSOutlineView, NSOutlineViewDataSource, NSOutlineViewDelegate,
    NSPasteboardItem, NSPasteboardWriting, NSPopUpButton, NSScrollView, NSStackView,
    NSStackViewGravity, NSTableCellView, NSTableColumn, NSTableViewDelegate, NSTableViewStyle,
    NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{
    NSArray, NSIndexSet, NSInteger, NSNotification, NSPoint, NSRect, NSSize, NSString, ns_string,
};
use onyx_browser::Controller;
use onyx_core::model::{Item, Parent};
use onyx_core::tree::TabTree;
use uuid::Uuid;

use crate::context::Typography;
use crate::features::favicons::Favicons;

const PINNED: &str = "pinned";
const TABS: &str = "tabs";
const DRAG_TYPE: &str = "io.github.aashrithkrishna.onyx.item";
const ROW_SIZE: f64 = 13.0;

pub struct Sidebar {
    view: Retained<NSStackView>,
    name: Retained<NSTextField>,
    spaces: Retained<NSPopUpButton>,
    favorites: Retained<NSStackView>,
    outline: Retained<NSOutlineView>,
    source: Retained<Source>,
}

impl Sidebar {
    pub fn new(
        mtm: MainThreadMarker,
        controller: Rc<RefCell<Controller>>,
        typography: &Typography,
        favicons: Rc<Favicons>,
    ) -> Sidebar {
        let source = Source::new(mtm, controller, typography.font(ROW_SIZE, false), favicons);
        let target: &AnyObject = &source;

        let name = NSTextField::labelWithString(ns_string!(""), mtm);
        name.setFont(Some(&typography.font(15.0, true)));
        name.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        // SAFETY: `Source` implements the action selectors and lives as long as the sidebar.
        let spaces = unsafe {
            let p = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                NSRect::ZERO,
                false,
            );
            p.setTarget(Some(target));
            p.setAction(Some(sel!(spaceChosen:)));
            p
        };
        spaces.setAccessibilityLabel(Some(ns_string!("Space")));
        let header = NSStackView::new(mtm);
        header.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        header.addView_inGravity(&name, NSStackViewGravity::Leading);
        header.addView_inGravity(&spaces, NSStackViewGravity::Trailing);

        let favorites = NSStackView::new(mtm);
        favorites.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        favorites.setAlignment(NSLayoutAttribute::Leading);
        favorites.setSpacing(2.0);

        let outline = NSOutlineView::new(mtm);
        let column =
            NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), ns_string!("main"));
        outline.addTableColumn(&column);
        // SAFETY: the column was just added to this outline view.
        unsafe { outline.setOutlineTableColumn(Some(&column)) };
        outline.setHeaderView(None);
        outline.setStyle(NSTableViewStyle::SourceList);
        outline.setFloatsGroupRows(false);
        outline.setAccessibilityLabel(Some(ns_string!("Tabs")));
        let drag_type = NSString::from_str(DRAG_TYPE);
        outline.registerForDraggedTypes(&NSArray::from_retained_slice(&[drag_type]));
        outline.setDraggingSourceOperationMask_forLocal(NSDragOperation::Move, true);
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
        *source.ivars().outline.borrow_mut() = Some(outline.clone());
        // SAFETY: data source and delegate are weak; `Source` lives as long as the sidebar.
        unsafe {
            outline.setDataSource(Some(ProtocolObject::from_ref(&*source)));
            outline.setDelegate(Some(ProtocolObject::from_ref(&*source)));
        }
        let scroll = NSScrollView::new(mtm);
        scroll.setDocumentView(Some(&outline));
        scroll.setHasVerticalScroller(true);
        scroll.setDrawsBackground(false);
        scroll.setContentHuggingPriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Vertical,
        );

        let plus =
            NSImage::imageWithSystemSymbolName_accessibilityDescription(ns_string!("plus"), None)
                .expect("SF Symbol exists");
        // SAFETY: as for the popup button.
        let new_tab = unsafe {
            NSButton::buttonWithTitle_image_target_action(
                ns_string!("New tab"),
                &plus,
                Some(target),
                Some(sel!(newTab:)),
                mtm,
            )
        };
        new_tab.setBordered(false);
        new_tab.setFont(Some(&typography.font(ROW_SIZE, false)));
        new_tab.setAccessibilityLabel(Some(ns_string!("New tab")));

        let view = NSStackView::new(mtm);
        view.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        view.setAlignment(NSLayoutAttribute::Leading);
        view.setSpacing(8.0);
        view.setEdgeInsets(objc2_foundation::NSEdgeInsets {
            top: 8.0,
            left: 8.0,
            bottom: 8.0,
            right: 8.0,
        });
        for v in [&*header as &NSView, &favorites, &scroll, &new_tab] {
            view.addView_inGravity(v, NSStackViewGravity::Top);
        }
        for v in [&*header as &NSView, &favorites, &scroll] {
            v.widthAnchor()
                .constraintEqualToAnchor_constant(&view.widthAnchor(), -16.0)
                .setActive(true);
        }
        view.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(260.0, 800.0),
        ));
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );

        Sidebar {
            view,
            name,
            spaces,
            favorites,
            outline,
            source,
        }
    }

    pub fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.view.clone())
    }

    /// A feature's section, below the tabs and above the "New tab" row.
    pub fn add_section(&self, section: &NSView) {
        let before_new_tab = self.view.views().count() - 1;
        self.view
            .insertView_atIndex_inGravity(section, before_new_tab, NSStackViewGravity::Top);
    }

    /// Redraws everything from the controller and restores expansion and selection.
    pub fn reload(&self) {
        let mtm = self.source.mtm();
        let ivars = self.source.ivars();
        let controller = ivars.controller.borrow();
        let tree = controller.tree();
        let device = controller.device();
        let space = controller.current_space();
        ivars.reloading.set(true);

        // Header and space picker.
        let spaces = tree.ordered_spaces();
        let current = tree.space(space).map_or("", |s| s.name.as_str());
        self.name.setStringValue(&NSString::from_str(current));
        self.spaces.removeAllItems();
        for s in &spaces {
            // Through the menu: the popup's own `addItemWithTitle` drops duplicate titles.
            if let Some(menu) = self.spaces.menu() {
                // SAFETY: no action; the popup's own target and action handle the choice.
                unsafe {
                    menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str(&s.name),
                        None,
                        ns_string!(""),
                    )
                };
            }
        }
        if let Some(i) = spaces.iter().position(|s| s.id == space) {
            self.spaces.selectItemAtIndex(i as NSInteger);
        }
        *ivars.spaces.borrow_mut() = spaces.iter().map(|s| s.id).collect();

        // Favourites: a vertical list until step 4's grid.
        for v in self.favorites.arrangedSubviews().iter() {
            v.removeFromSuperview();
        }
        let favorites = tree.favorites(space);
        for (i, item) in favorites.iter().enumerate() {
            let title = row_title(item);
            let globe = item
                .url()
                .and_then(|u| ivars.favicons.image(u))
                .unwrap_or_else(|| symbol("globe"));
            // SAFETY: `Source` implements `favoriteClicked:` and outlives the button.
            let b = unsafe {
                NSButton::buttonWithTitle_image_target_action(
                    &NSString::from_str(&title),
                    &globe,
                    Some(&*self.source as &AnyObject),
                    Some(sel!(favoriteClicked:)),
                    mtm,
                )
            };
            b.setBordered(false);
            b.setFont(Some(&ivars.font));
            b.setTag(i as NSInteger);
            b.setAccessibilityLabel(Some(&NSString::from_str(&format!("{title}, tab"))));
            self.favorites
                .addView_inGravity(&b, NSStackViewGravity::Top);
        }
        self.favorites.setHidden(favorites.is_empty());
        *ivars.favorites.borrow_mut() = favorites.iter().map(|i| i.id).collect();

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

fn symbol(name: &str) -> Retained<NSImage> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
        .expect("SF Symbol exists")
}

/// The title a row shows: the display title, else the URL.
fn row_title(item: &Item) -> String {
    match (item.display_title(), item.url()) {
        ("", Some(url)) => url.to_string(),
        ("", None) => "Untitled".to_string(),
        (t, _) => t.to_string(),
    }
}

/// VoiceOver label for a row.
fn row_label(item: &Item, tree: &TabTree) -> String {
    let title = row_title(item);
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
    font: Retained<NSFont>,
    /// One NSString per key, so items keep their identity across reloads.
    // shortcut: never shrinks (one short string per item ever shown); prune on reload if it matters.
    keys: RefCell<HashMap<String, Retained<NSString>>>,
    /// Set while `reload` drives the outline, so its callbacks don't write back.
    reloading: Cell<bool>,
    favorites: RefCell<Vec<Uuid>>,
    spaces: RefCell<Vec<Uuid>>,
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

    // SAFETY: no methods are implemented.
    unsafe impl NSControlTextEditingDelegate for Source {}

    // SAFETY: no methods are implemented.
    unsafe impl NSTableViewDelegate for Source {}

    // SAFETY: the method signatures match NSOutlineViewDataSource.
    unsafe impl NSOutlineViewDataSource for Source {
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn number_of_children(&self, _o: &NSOutlineView, item: Option<&AnyObject>) -> NSInteger {
            match item {
                None => 2,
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
                None => [PINNED, TABS][index as usize].to_string(),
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
                None => true,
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
            match self.drop_target(info, item, index) {
                Some(_) => NSDragOperation::Move,
                None => NSDragOperation::None,
            }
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

        #[unsafe(method(outlineView:isGroupItem:))]
        fn is_group(&self, _o: &NSOutlineView, item: &AnyObject) -> bool {
            uuid_of(item).is_none()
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
            let id = outline.itemAtRow(outline.selectedRow()).and_then(|i| uuid_of(&i));
            if let Some(b) = crate::features::window::browser() {
                b.hover_end();
            }
            if let Some(id) = id {
                // Folders aren't selectable tabs; `select` refuses them.
                let _ = self.ivars().controller.borrow_mut().select(id);
            }
        }
    }

    impl Source {
        #[unsafe(method(spaceChosen:))]
        fn space_chosen(&self, sender: Option<&AnyObject>) {
            let Some(popup) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) else {
                return;
            };
            let space = self.ivars().spaces.borrow().get(popup.indexOfSelectedItem() as usize).copied();
            if let Some(space) = space {
                let _ = self.ivars().controller.borrow_mut().switch_space(space);
            }
        }

        #[unsafe(method(favoriteClicked:))]
        fn favorite_clicked(&self, sender: Option<&AnyObject>) {
            let Some(button) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else {
                return;
            };
            let id = self.ivars().favorites.borrow().get(button.tag() as usize).copied();
            if let Some(id) = id {
                let _ = self.ivars().controller.borrow_mut().select(id);
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.hover(event);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.hover(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            if let Some(b) = crate::features::window::browser() {
                b.hover_end();
            }
        }

        #[unsafe(method(newTab:))]
        fn new_tab(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = crate::features::window::browser() {
                b.begin_new_tab();
            }
        }
    }
);

impl Source {
    fn new(
        mtm: MainThreadMarker,
        controller: Rc<RefCell<Controller>>,
        font: Retained<NSFont>,
        favicons: Rc<Favicons>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SourceIvars {
            controller,
            favicons,
            outline: RefCell::default(),
            font,
            keys: RefCell::default(),
            reloading: Cell::new(false),
            favorites: RefCell::default(),
            spaces: RefCell::default(),
        });
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    /// Tells the browser which tab row the mouse is over.
    fn hover(&self, event: &NSEvent) {
        let Some(outline) = self.ivars().outline.borrow().clone() else {
            return;
        };
        let point = outline.convertPoint_fromView(event.locationInWindow(), None);
        let row = outline.rowAtPoint(point);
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
        }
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
        let c = self.ivars().controller.borrow();
        let parent = self.parent_of(key, c.current_space());
        c.tree().children(&parent).iter().map(|i| i.id).collect()
    }

    fn writer(
        &self,
        item: &AnyObject,
    ) -> Option<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
        let id = uuid_of(item)?;
        let p = NSPasteboardItem::new();
        p.setString_forType(
            &NSString::from_str(&id.to_string()),
            &NSString::from_str(DRAG_TYPE),
        );
        Some(ProtocolObject::from_retained(p))
    }

    fn accept(
        &self,
        info: &ProtocolObject<dyn NSDraggingInfo>,
        item: Option<&AnyObject>,
        index: NSInteger,
    ) -> bool {
        let Some((dragged, parent, after)) = self.drop_target(info, item, index) else {
            return false;
        };
        let result = self
            .ivars()
            .controller
            .borrow_mut()
            .move_item(dragged, parent, after);
        if let Err(e) = &result {
            eprintln!("onyx: can't move that tab there: {e}");
        }
        result.is_ok()
    }

    fn cell(&self, item: &AnyObject) -> Option<Retained<NSView>> {
        let mtm = self.mtm();
        let Some(id) = uuid_of(item) else {
            let title = if key_of(item) == PINNED {
                "Pinned"
            } else {
                "Tabs"
            };
            let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
            return Some(Retained::into_super(Retained::into_super(label)));
        };
        let c = self.ivars().controller.borrow();
        let item = c.tree().item(id)?;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(200.0, 24.0));
        let cell = NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), frame);
        let icon = match item.url() {
            Some(url) if !item.is_folder() => self.ivars().favicons.image(url),
            _ => None,
        };
        let icon =
            icon.unwrap_or_else(|| symbol(if item.is_folder() { "folder" } else { "globe" }));
        let image = NSImageView::imageViewWithImage(&icon, mtm);
        image.setImageScaling(objc2_app_kit::NSImageScaling::ScaleProportionallyUpOrDown);
        image.setFrame(NSRect::new(NSPoint::new(2.0, 4.0), NSSize::new(16.0, 16.0)));
        let text = NSTextField::labelWithString(&NSString::from_str(&row_title(item)), mtm);
        text.setFont(Some(&self.ivars().font));
        text.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        text.setFrame(NSRect::new(
            NSPoint::new(22.0, 4.0),
            NSSize::new(176.0, 16.0),
        ));
        text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        cell.addSubview(&image);
        cell.addSubview(&text);
        // SAFETY: both are subviews of `cell`, which keeps them alive (the outlets are weak).
        unsafe {
            cell.setImageView(Some(&image));
            cell.setTextField(Some(&text));
        }
        cell.setAccessibilityLabel(Some(&NSString::from_str(&row_label(item, c.tree()))));
        Some(Retained::into_super(cell))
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

fn key_of(item: &AnyObject) -> String {
    item.downcast_ref::<NSString>()
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn uuid_of(item: &AnyObject) -> Option<Uuid> {
    Uuid::parse_str(&key_of(item)).ok()
}
