//! The Spaces section: every space side by side as a column of its tabs. Rows drag between
//! columns (and to and from the sidebar) with the sidebar's pasteboard type; the row menu's
//! "Move to space" is the keyboard path.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSUserInterfaceItemIdentification,
    NSAccessibility, NSAccessibilityGroupRole, NSButton, NSCellImagePosition, NSDragOperation, NSImageView, NSLayoutAttribute, NSLineBreakMode, NSMenu,
    NSStackViewGravity, NSTableCellView, NSTableColumn, NSTableView,
    NSTableViewStyle, NSView,
};
use objc2_foundation::{NSArray, NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use onyx_core::model::{Item, Parent};
use uuid::Uuid;

use super::style::{self, ink, light, shade};
use super::target::Target;
use super::text::column_label;
use crate::context::AppContext;

pub const DRAG_TYPE: &str = "io.github.aashrithkrishna.onyx.item";
const COLUMN_WIDTH: f64 = 300.0;

/// One space's column: the rows shown (pinned first, then tabs) and its table.
pub struct Column {
    pub space: Uuid,
    pub name: String,
    pub rows: Vec<Uuid>,
    pub pinned: usize,
    pub table: Retained<NSTableView>,
}

pub struct Spaces {
    pub view: Retained<NSView>,
    stack: Retained<objc2_app_kit::NSStackView>,
    add: Retained<NSView>,
    pub columns: RefCell<Vec<Column>>,
}

impl Spaces {
    pub fn new(mtm: MainThreadMarker, target: &Target) -> Spaces {
        let stack = style::hstack(mtm, 14.0);
        stack.setAlignment(NSLayoutAttribute::CenterY);
        stack.setEdgeInsets(NSEdgeInsets {
            top: 20.0,
            left: 20.0,
            bottom: 20.0,
            right: 20.0,
        });
        let scroll = crate::features::sidebar::PlainScroll::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasHorizontalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&stack));
        let clip = scroll.contentView();
        stack.setTranslatesAutoresizingMaskIntoConstraints(false);
        stack
            .topAnchor()
            .constraintEqualToAnchor(&clip.topAnchor())
            .setActive(true);
        stack
            .leadingAnchor()
            .constraintEqualToAnchor(&clip.leadingAnchor())
            .setActive(true);
        stack
            .heightAnchor()
            .constraintEqualToAnchor(&clip.heightAnchor())
            .setActive(true);

        let target_obj: &AnyObject = target;
        let plus = style::symbol("plus").expect("SF Symbol exists");
        // SAFETY: `Target` implements `newSpace:` and lives as long as the Library.
        let add = unsafe {
            NSButton::buttonWithImage_target_action(&plus, Some(target_obj), Some(sel!(newSpace:)), mtm)
        };
        add.setBordered(false);
        add.setContentTintColor(Some(&ink(1.0)));
        add.setAccessibilityLabel(Some(&NSString::from_str("New space")));
        add.setToolTip(Some(&NSString::from_str("New space")));
        // The mockup's near-black 38 pt disc.
        let disc = style::rounded(mtm, 19.0, &style::hex(0x0b0d0e, 1.0), None);
        disc.setContentView(Some(&add));
        let add: Retained<NSView> = Retained::into_super(disc);
        add.setTranslatesAutoresizingMaskIntoConstraints(false);
        add.widthAnchor().constraintEqualToConstant(38.0).setActive(true);
        add.heightAnchor().constraintEqualToConstant(38.0).setActive(true);
        Spaces {
            view: Retained::into_super(Retained::into_super(scroll)),
            stack,
            add,
            columns: RefCell::default(),
        }
    }

    /// Rebuilds every column from the tree.
    pub fn reload(&self, cx: &AppContext, target: &Target, scroll_to_end: bool) {
        let mtm = cx.mtm;
        for v in self.stack.arrangedSubviews() {
            self.stack.removeView(&v);
        }
        let c = cx.controller.borrow();
        let tree = c.tree();
        let spaces = tree.ordered_spaces();
        let current = c.current_space();
        let mut columns = Vec::new();
        for (i, space) in spaces.iter().enumerate() {
            let pinned: Vec<Uuid> = tree
                .children(&Parent::Pinned { space_id: space.id })
                .iter()
                .map(|i| i.id)
                .collect();
            let tabs = tree
                .children(&Parent::Tabs { space_id: space.id })
                .into_iter()
                .map(|i| i.id);
            let mut rows = pinned.clone();
            rows.extend(tabs);
            let table = table(mtm, target, space.id, &space.name);
            let column = column_view(
                cx,
                target,
                ColumnLook {
                    index: i,
                    count: spaces.len(),
                    name: &space.name,
                    icon: space.icon_value(),
                    current: space.id == current,
                },
                &table,
            );
            self.stack
                .addView_inGravity(&column, NSStackViewGravity::Leading);
            column
                .heightAnchor()
                .constraintEqualToAnchor_constant(&self.stack.heightAnchor(), -40.0)
                .setActive(true);
            columns.push(Column {
                space: space.id,
                name: space.name.clone(),
                rows,
                pinned: pinned.len(),
                table,
            });
        }
        drop(c);
        self.stack
            .addView_inGravity(&self.add, NSStackViewGravity::Leading);
        *self.columns.borrow_mut() = columns;
        for col in self.columns.borrow().iter() {
            col.table.reloadData();
        }
        if scroll_to_end {
            self.stack.layoutSubtreeIfNeeded();
            self.add.scrollRectToVisible(self.add.bounds());
        }
    }

    pub fn column_of(&self, table: &NSTableView) -> Option<usize> {
        self.columns
            .borrow()
            .iter()
            .position(|c| std::ptr::eq(&*c.table, table))
    }

    /// The row cell: favicon (or folder) and title; the selected tab reads brighter.
    pub fn cell(&self, cx: &AppContext, table: &NSTableView, row: usize) -> Option<Retained<NSView>> {
        let mtm = cx.mtm;
        let i = self.column_of(table)?;
        let id = *self.columns.borrow()[i].rows.get(row)?;
        let c = cx.controller.borrow();
        let item = c.tree().item(id)?;
        let selected = c.selected() == Some(id);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(COLUMN_WIDTH - 16.0, 30.0));
        let cell = NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), frame);
        let favicon = match item.url() {
            Some(url) if !item.is_folder() => {
                crate::features::window::browser().map(|b| b.favicons().row_icon(url, 16.0))
            }
            _ => None,
        };
        let icon = favicon.or_else(|| style::symbol(if item.is_folder() { "folder" } else { "globe" }));
        if let Some(icon) = icon {
            let image = NSImageView::imageViewWithImage(&icon, mtm);
            image.setContentTintColor(Some(&ink(0.75)));
            image.setFrame(NSRect::new(NSPoint::new(8.0, 7.0), NSSize::new(16.0, 16.0)));
            cell.addSubview(&image);
        }
        let title = row_title(item, c.tree());
        let font = cx.typography.font(Text::Body, Weight::Regular);
        let text = style::label(mtm, &title, &font, &ink(if selected { 1.0 } else { 0.85 }));
        text.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        text.setFrame(NSRect::new(
            NSPoint::new(32.0, 7.0),
            NSSize::new(COLUMN_WIDTH - 56.0, 17.0),
        ));
        cell.addSubview(&text);
        let kind = if item.is_folder() { "folder" } else { "tab" };
        cell.setAccessibilityLabel(Some(&NSString::from_str(&format!("{title}, {kind}"))));
        Some(Retained::into_super(cell))
    }

    /// Builds the row menu: Open, then "Move to space" with every other space.
    pub fn fill_menu(&self, cx: &AppContext, target: &Target, menu: &NSMenu, table: &NSTableView) {
        let Some(i) = self.column_of(table) else { return };
        let columns = self.columns.borrow();
        let row = super::menu_row(table);
        let Some(&id) = row.and_then(|r| columns[i].rows.get(r)) else {
            return;
        };
        let mtm = cx.mtm;
        let c = cx.controller.borrow();
        if c.tree().item(id).is_some_and(|i| !i.is_folder()) {
            super::menu_item(mtm, menu, target, "Open", sel!(openRow:), &format!("space|{id}"));
        }
        let sub = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Move to space"));
        for other in columns.iter().filter(|c| c.space != columns[i].space) {
            super::menu_item(
                mtm,
                &sub,
                target,
                &other.name,
                sel!(moveToSpace:),
                &format!("{id}|{}", other.space),
            );
        }
        let holder = super::menu_item(mtm, menu, target, "Move to space", sel!(noop:), "");
        holder.setSubmenu(Some(&sub));
        holder.setEnabled(columns.len() > 1);
    }
}

struct ColumnLook<'a> {
    index: usize,
    count: usize,
    name: &'a str,
    icon: onyx_core::icon::Icon,
    current: bool,
}

fn table(mtm: MainThreadMarker, target: &Target, space: Uuid, name: &str) -> Retained<NSTableView> {
    let table = NSTableView::new(mtm);
    let column = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &NSString::from_str("main"));
    column.setWidth(COLUMN_WIDTH - 16.0);
    table.addTableColumn(&column);
    table.setHeaderView(None);
    table.setStyle(NSTableViewStyle::Plain);
    table.setBackgroundColor(&objc2_app_kit::NSColor::clearColor());
    table.setRowHeight(30.0);
    table.setIntercellSpacing(NSSize::new(0.0, 2.0));
    table.setIdentifier(Some(&NSString::from_str(&format!("space:{space}"))));
    table.setAccessibilityLabel(Some(&NSString::from_str(&format!("Tabs in {name}"))));
    let drag = NSString::from_str(DRAG_TYPE);
    table.registerForDraggedTypes(&NSArray::from_retained_slice(&[drag]));
    table.setDraggingSourceOperationMask_forLocal(NSDragOperation::Move, true);
    table.setDraggingSourceOperationMask_forLocal(NSDragOperation::Move, false);
    super::attach(mtm, &table, target);
    // SAFETY: the target implements `columnClicked:` and outlives the tables.
    unsafe { table.setAction(Some(sel!(columnClicked:))) };
    table
}

fn column_view(
    cx: &AppContext,
    target: &Target,
    look: ColumnLook,
    table: &NSTableView,
) -> Retained<NSView> {
    let mtm = cx.mtm;
    // The current space is lifted (a faint fill and a 1 pt line); the others sit in shade.
    let (fill, line) = if look.current {
        (light(0.07), Some(light(0.14)))
    } else {
        (shade(0.22), None)
    };
    let boxed = style::rounded(mtm, 14.0, &fill, line.as_deref());
    let stack = style::vstack(mtm, 4.0);
    stack.setEdgeInsets(NSEdgeInsets {
        top: 10.0,
        left: 8.0,
        bottom: 10.0,
        right: 8.0,
    });
    let target_obj: &AnyObject = target;
    let title = NSString::from_str(look.name);
    // SAFETY: `Target` implements `columnHeader:` and lives as long as the Library.
    let header = unsafe {
        NSButton::buttonWithTitle_target_action(&title, Some(target_obj), Some(sel!(columnHeader:)), mtm)
    };
    header.setBordered(false);
    header.setTag(look.index as isize);
    header.setFont(Some(&cx.typography.font(Text::Body, Weight::Bold)));
    header.setContentTintColor(Some(&ink(1.0)));
    // The space's own icon, as the sidebar header draws it (a coloured dot when it has none).
    let dir = crate::features::spaces::icons::icons_dir(&crate::data_dir());
    // The default dot sits on a tile in its colour, so it reads on the column's dark fill.
    let tile = matches!(look.icon.glyph, onyx_core::icon::Glyph::Dot);
    header.setImage(Some(&crate::features::spaces::icons::image(&look.icon, 16.0, &dir, tile)));
    header.setImagePosition(NSCellImagePosition::ImageLeading);
    header.setImageHugsTitle(true);
    header.setAccessibilityLabel(Some(&NSString::from_str(&format!("Switch to {}", look.name))));
    stack.addView_inGravity(&header, NSStackViewGravity::Top);
    stack.setCustomSpacing_afterView(8.0, &header);

    let scroll = crate::features::sidebar::PlainScroll::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDocumentView(Some(table));
    stack.addView_inGravity(&scroll, NSStackViewGravity::Top);
    scroll
        .widthAnchor()
        .constraintEqualToConstant(COLUMN_WIDTH - 16.0)
        .setActive(true);
    // Lets the table fill the column's height.
    scroll.setContentHuggingPriority_forOrientation(
        1.0,
        objc2_app_kit::NSLayoutConstraintOrientation::Vertical,
    );

    boxed.setContentView(Some(&stack));
    let view: Retained<NSView> = Retained::into_super(boxed);
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    view.widthAnchor()
        .constraintEqualToConstant(COLUMN_WIDTH)
        .setActive(true);
    view.setAccessibilityElement(true);
    // SAFETY: reading an immutable AppKit constant.
    view.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
    view.setAccessibilityLabel(Some(&NSString::from_str(&column_label(
        look.index, look.count, look.name,
    ))));
    view
}

/// The column row's text: the tab title, or a folder's name with its tab count.
fn row_title(item: &Item, tree: &onyx_core::tree::TabTree) -> String {
    let title = item.display_title();
    if item.is_folder() {
        let n = tree.children(&Parent::Folder { item_id: item.id }).len();
        let name = if title.is_empty() { "Folder" } else { title };
        return format!("{name} ({n})");
    }
    if title.is_empty() {
        item.url()
            .and_then(|u| u.host_str())
            .unwrap_or("New tab")
            .to_string()
    } else {
        title.to_string()
    }
}
