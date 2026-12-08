//! The Objective-C side of the Library: one target for its controls, the data source and
//! delegate of its tables and menus, and the gradient backdrop view.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSButton, NSControlTextEditingDelegate, NSDragOperation, NSDraggingInfo, NSGradient, NSMenu, NSMenuDelegate, NSMenuItem,
    NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting, NSPopUpButton,
    NSTableColumn, NSTableView, NSTableViewDataSource, NSTableViewDelegate,
    NSTableViewDropOperation, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSInteger, NSRect, NSString, NSURL};
use uuid::Uuid;

use super::spaces::DRAG_TYPE;
use super::style::{GRADIENT, hex};
use super::text::drop_after;
use super::{Kind, kind_of, panel};
use crate::context::context;

define_class!(
    /// The Library's backdrop: the mockup's teal gradient, corner to corner.
    // SAFETY: NSView may be subclassed; this class has no ivars and no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxLibraryBackdrop"]
    pub struct Backdrop;

    impl Backdrop {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let colors = NSArray::from_retained_slice(&GRADIENT.map(|c| hex(c, 1.0)));
            if let Some(g) = NSGradient::initWithColors(NSGradient::alloc(), &colors) {
                // CSS 145deg runs top-left to bottom-right; AppKit angles count up from the x axis.
                g.drawInRect_angle(self.bounds(), -55.0);
            }
        }

        /// Clicks on the backdrop stop here instead of reaching the browser underneath.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &objc2_app_kit::NSEvent) {}
    }
);

impl Backdrop {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: NSRect::ZERO] }
    }
}

define_class!(
    /// Target, table data source and delegate, and menu delegate for the whole Library.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxLibraryTarget"]
    pub struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    // SAFETY: no methods are implemented.
    unsafe impl NSControlTextEditingDelegate for Target {}

    // SAFETY: the method signatures match NSTableViewDataSource.
    unsafe impl NSTableViewDataSource for Target {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn number_of_rows(&self, table: &NSTableView) -> NSInteger {
            let Some(p) = panel() else { return 0 };
            (match kind_of(table) {
                Kind::Space => p
                    .spaces
                    .column_of(table)
                    .map_or(0, |i| p.spaces.columns.borrow()[i].rows.len()),
                Kind::History => p.history.rows.borrow().len(),
                Kind::Archive => p.archive.rows.borrow().len(),
                Kind::Other => 0,
            }) as NSInteger
        }

        #[unsafe(method_id(tableView:pasteboardWriterForRow:))]
        fn pasteboard_writer(
            &self,
            table: &NSTableView,
            row: NSInteger,
        ) -> Option<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
            writer(table, row)
        }

        #[unsafe(method(tableView:validateDrop:proposedRow:proposedDropOperation:))]
        fn validate_drop(
            &self,
            table: &NSTableView,
            info: &ProtocolObject<dyn NSDraggingInfo>,
            row: NSInteger,
            _op: NSTableViewDropOperation,
        ) -> NSDragOperation {
            if dragged(info).is_none() || kind_of(table) != Kind::Space {
                return NSDragOperation::None;
            }
            // Rows take drops between them, never onto them.
            table.setDropRow_dropOperation(row, NSTableViewDropOperation::Above);
            NSDragOperation::Move
        }

        #[unsafe(method(tableView:acceptDrop:row:dropOperation:))]
        fn accept_drop(
            &self,
            table: &NSTableView,
            info: &ProtocolObject<dyn NSDraggingInfo>,
            row: NSInteger,
            _op: NSTableViewDropOperation,
        ) -> bool {
            accept(table, info, row)
        }
    }

    // SAFETY: the method signatures match NSTableViewDelegate.
    unsafe impl NSTableViewDelegate for Target {
        #[unsafe(method_id(tableView:viewForTableColumn:row:))]
        fn view_for(
            &self,
            table: &NSTableView,
            _column: Option<&NSTableColumn>,
            row: NSInteger,
        ) -> Option<Retained<NSView>> {
            cell(table, row as usize)
        }

        #[unsafe(method(tableView:isGroupRow:))]
        fn is_group_row(&self, table: &NSTableView, row: NSInteger) -> bool {
            kind_of(table) == Kind::History
                && panel().is_some_and(|p| p.history.is_header(row as usize))
        }

        #[unsafe(method(tableView:shouldSelectRow:))]
        fn should_select(&self, table: &NSTableView, row: NSInteger) -> bool {
            !(kind_of(table) == Kind::History
                && panel().is_some_and(|p| p.history.is_header(row as usize)))
        }
    }

    // SAFETY: the method signature matches NSMenuDelegate.
    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            menu.removeAllItems();
            let (Some(p), Some(cx)) = (panel(), context()) else { return };
            let Some(table) = p.table_for_menu(menu) else { return };
            match kind_of(&table) {
                Kind::Space => p.spaces.fill_menu(&cx, self, menu, &table),
                Kind::History => p.history.fill_menu(&cx, self, menu),
                Kind::Archive => p.archive.fill_menu(&cx, self, menu),
                Kind::Other => {}
            }
        }
    }

    impl Target {
        #[unsafe(method(railClicked:))]
        fn rail_clicked(&self, sender: Option<&AnyObject>) {
            let Some(b) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            if let Some(&tab) = onyx_core::library::LibraryTab::ALL.get(b.tag() as usize) {
                super::select(tab);
            }
        }

        #[unsafe(method(back:))]
        fn back(&self, _sender: Option<&AnyObject>) {
            super::close();
        }

        #[unsafe(method(newSpace:))]
        fn new_space(&self, _sender: Option<&AnyObject>) {
            let (Some(p), Some(cx)) = (panel(), context()) else { return };
            let n = cx.controller.borrow().tree().ordered_spaces().len() + 1;
            let made = cx.controller.borrow_mut().new_space(&format!("Space {n}"), "circle", "#7C7C7C", false);
            match made {
                Ok(_) => p.spaces.reload(&cx, self, true),
                Err(e) => eprintln!("onyx: couldn't make a space: {e}"),
            }
        }

        #[unsafe(method(columnHeader:))]
        fn column_header(&self, sender: Option<&AnyObject>) {
            let (Some(p), Some(cx)) = (panel(), context()) else { return };
            let Some(b) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            let space = p.spaces.columns.borrow().get(b.tag() as usize).map(|c| c.space);
            if let Some(space) = space {
                super::go_to_space(&cx, space);
            }
        }

        /// A click on a space column's table: an empty part (no row) goes to that space.
        #[unsafe(method(columnClicked:))]
        fn column_clicked(&self, sender: Option<&AnyObject>) {
            let (Some(p), Some(cx)) = (panel(), context()) else { return };
            let Some(t) = sender.and_then(|s| s.downcast_ref::<NSTableView>()) else { return };
            if t.clickedRow() >= 0 {
                return;
            }
            let space = p.spaces.column_of(t).map(|i| p.spaces.columns.borrow()[i].space);
            if let Some(space) = space {
                super::go_to_space(&cx, space);
            }
        }

        #[unsafe(method(rowDoubleClicked:))]
        fn row_double_clicked(&self, sender: Option<&AnyObject>) {
            let Some(table) = sender.and_then(|s| s.downcast_ref::<NSTableView>()) else { return };
            if let Some(p) = panel() {
                p.open_row(table, table.clickedRow());
            }
        }

        #[unsafe(method(historyChanged:))]
        fn history_changed(&self, _sender: Option<&AnyObject>) {
            if let (Some(p), Some(cx)) = (panel(), context()) {
                p.history.reload(&cx);
            }
        }

        #[unsafe(method(clearHistory:))]
        fn clear_history(&self, sender: Option<&AnyObject>) {
            let Some(popup) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) else {
                return;
            };
            if let (Some(p), Some(cx)) = (panel(), context()) {
                p.history.clear(&cx, popup.indexOfSelectedItem());
            }
        }

        #[unsafe(method(showDownloads:))]
        fn show_downloads(&self, _sender: Option<&AnyObject>) {
            if let Some(path) = crate::features::options::downloads_dir_now() {
                let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }

        #[unsafe(method(openRow:))]
        fn open_row_item(&self, sender: Option<&AnyObject>) {
            if let (Some(p), Some(key)) = (panel(), represented(sender)) {
                p.activate(&key);
            }
        }

        #[unsafe(method(moveToSpace:))]
        fn move_to_space(&self, sender: Option<&AnyObject>) {
            let (Some(cx), Some(key)) = (context(), represented(sender)) else { return };
            let mut ids = key.split('|').filter_map(|s| Uuid::parse_str(s).ok());
            if let (Some(item), Some(space)) = (ids.next(), ids.next())
                && let Err(e) = cx.controller.borrow_mut().move_to_space(item, space)
            {
                eprintln!("onyx: can't move that tab: {e}");
            }
        }

        #[unsafe(method(copyLink:))]
        fn copy_link(&self, sender: Option<&AnyObject>) {
            if let Some(url) = represented(sender) {
                let board = NSPasteboard::generalPasteboard();
                board.clearContents();
                // SAFETY: reading an immutable AppKit constant.
                board.setString_forType(&NSString::from_str(&url), unsafe { NSPasteboardTypeString });
            }
        }

        #[unsafe(method(deletePage:))]
        fn delete_page(&self, sender: Option<&AnyObject>) {
            if let (Some(p), Some(cx), Some(url)) = (panel(), context(), represented(sender)) {
                p.history.delete_page(&cx, &url);
            }
        }

        #[unsafe(method(forgetSite:))]
        fn forget_site(&self, sender: Option<&AnyObject>) {
            if let (Some(p), Some(cx), Some(host)) = (panel(), context(), represented(sender)) {
                p.history.forget_site(&cx, &host);
            }
        }

        #[unsafe(method(removeArchived:))]
        fn remove_archived(&self, sender: Option<&AnyObject>) {
            let (Some(cx), Some(key)) = (context(), represented(sender)) else { return };
            if let Ok(id) = Uuid::parse_str(&key) {
                cx.controller.borrow_mut().remove_archived(id);
            }
        }

        #[unsafe(method(noop:))]
        fn noop(&self, _sender: Option<&AnyObject>) {}
    }
);

impl Target {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

fn writer(table: &NSTableView, row: NSInteger) -> Option<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
    let p = panel()?;
    let i = p.spaces.column_of(table)?;
    let id = *p.spaces.columns.borrow()[i].rows.get(row as usize)?;
    let item = NSPasteboardItem::new();
    item.setString_forType(
        &NSString::from_str(&id.to_string()),
        &NSString::from_str(DRAG_TYPE),
    );
    Some(ProtocolObject::from_retained(item))
}

/// Drops a dragged item into a space column's Tabs section at the drop row.
fn accept(table: &NSTableView, info: &ProtocolObject<dyn NSDraggingInfo>, row: NSInteger) -> bool {
    let (Some(p), Some(cx), Some(id)) = (panel(), context(), dragged(info)) else {
        return false;
    };
    let Some(i) = p.spaces.column_of(table) else {
        return false;
    };
    let (space, after) = {
        let columns = p.spaces.columns.borrow();
        let col = &columns[i];
        // Pinned rows sit above the Tabs section; a drop among them lands at its top.
        let index = (row.max(0) as usize).saturating_sub(col.pinned);
        (col.space, drop_after(&col.rows[col.pinned..], index, id))
    };
    let parent = onyx_core::model::Parent::Tabs { space_id: space };
    let result = cx.controller.borrow_mut().move_item(id, parent, after);
    if let Err(e) = &result {
        eprintln!("onyx: can't move that tab there: {e}");
    }
    result.is_ok()
}

fn cell(table: &NSTableView, row: usize) -> Option<Retained<NSView>> {
    let (p, cx) = (panel()?, context()?);
    match kind_of(table) {
        Kind::Space => p.spaces.cell(&cx, table, row),
        Kind::History => p.history.cell(&cx, row),
        Kind::Archive => p.archive.cell(&cx, row),
        Kind::Other => None,
    }
}

fn dragged(info: &ProtocolObject<dyn NSDraggingInfo>) -> Option<Uuid> {
    info.draggingPasteboard()
        .stringForType(&NSString::from_str(DRAG_TYPE))
        .and_then(|s| Uuid::parse_str(&s.to_string()).ok())
}

/// The string a menu item carries in `representedObject`.
fn represented(sender: Option<&AnyObject>) -> Option<String> {
    let item = sender?.downcast_ref::<NSMenuItem>()?;
    let obj = item.representedObject()?;
    Some(obj.downcast_ref::<NSString>()?.to_string())
}
