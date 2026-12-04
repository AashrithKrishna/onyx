//! The Archive section (tabs closed from a Tabs section, restorable into their space) and the
//! empty states of Downloads, Boosts and Site rules until steps 7 and 13b fill them.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSUserInterfaceItemIdentification,
    NSAccessibility, NSButton, NSImageView, NSLineBreakMode, NSMenu, NSScrollView,
    NSTableCellView, NSTableColumn, NSTableView, NSTableViewStyle, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::archive::{ArchiveEntry, ArchiveReason};
use onyx_core::swift_codable::to_unix;
use uuid::Uuid;

use super::history::{now, utc_offset};
use super::style::{self, ink};
use super::target::Target;
use super::text::day_title;
use crate::context::AppContext;

pub struct ArchiveList {
    pub view: Retained<NSView>,
    pub table: Retained<NSTableView>,
    empty: Retained<NSView>,
    pub rows: std::cell::RefCell<Vec<ArchiveEntry>>,
}

impl ArchiveList {
    pub fn new(cx: &AppContext, target: &Target) -> ArchiveList {
        let mtm = cx.mtm;
        let table = NSTableView::new(mtm);
        let column = NSTableColumn::initWithIdentifier(
            NSTableColumn::alloc(mtm),
            &NSString::from_str("main"),
        );
        table.addTableColumn(&column);
        table.setHeaderView(None);
        table.setStyle(NSTableViewStyle::Plain);
        table.setBackgroundColor(&objc2_app_kit::NSColor::clearColor());
        table.setRowHeight(40.0);
        table.setIdentifier(Some(&NSString::from_str("archive")));
        table.setAccessibilityLabel(Some(&NSString::from_str("Archived tabs")));
        super::attach(mtm, &table, target);
        let scroll = NSScrollView::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&table));
        let view = NSView::new(mtm);
        view.addSubview(&scroll);
        style::pin(&scroll, &view, 16.0);
        let empty = style::empty_state(
            mtm,
            "archivebox",
            "Nothing archived",
            "Tabs you close show up here for 30 days.",
            (&cx.typography.font(15.0, true), &cx.typography.font(13.0, false)),
            None,
        );
        view.addSubview(&empty);
        style::pin(&empty, &view, 0.0);
        ArchiveList {
            view,
            table,
            empty,
            rows: Default::default(),
        }
    }

    pub fn reload(&self, cx: &AppContext) {
        let rows: Vec<ArchiveEntry> = cx
            .controller
            .borrow()
            .archive()
            .entries
            .iter()
            .rev()
            .cloned()
            .collect();
        self.empty.setHidden(!rows.is_empty());
        *self.rows.borrow_mut() = rows;
        self.table.reloadData();
    }

    pub fn id(&self, row: usize) -> Option<Uuid> {
        self.rows.borrow().get(row).map(|e| e.id)
    }

    pub fn cell(&self, cx: &AppContext, row: usize) -> Option<Retained<NSView>> {
        let mtm = cx.mtm;
        let rows = self.rows.borrow();
        let e = rows.get(row)?;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(500.0, 40.0));
        let cell = NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), frame);
        let icon = e
            .url
            .as_ref()
            .and_then(|u| crate::features::window::browser()?.favicons().image(u))
            .or_else(|| style::symbol(if e.url.is_none() { "folder" } else { "globe" }));
        if let Some(icon) = icon {
            let image = NSImageView::imageViewWithImage(&icon, mtm);
            image.setContentTintColor(Some(&ink(0.75)));
            image.setFrame(NSRect::new(NSPoint::new(8.0, 12.0), NSSize::new(16.0, 16.0)));
            cell.addSubview(&image);
        }
        let host = e.host.clone().unwrap_or_default();
        let title = if e.title.is_empty() { &host } else { &e.title };
        let reason = match e.reason {
            ArchiveReason::Closed => "Closed",
            ArchiveReason::Auto => "Idle",
        };
        let off = utc_offset();
        let at = to_unix(e.archived_at) as i64;
        let day = day_title(onyx_history::local_midnight(at, off), now(), off);
        let detail = [host.as_str(), reason, &day]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let t = style::label(mtm, title, &cx.typography.font(13.0, false), &ink(1.0));
        let d = style::label(mtm, &detail, &cx.typography.font(11.0, false), &ink(0.6));
        for (view, y, h) in [(&t, 20.0, 17.0), (&d, 4.0, 14.0)] {
            view.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            view.setFrame(NSRect::new(NSPoint::new(34.0, y), NSSize::new(460.0, h)));
            view.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable);
            cell.addSubview(view);
        }
        cell.setAccessibilityLabel(Some(&NSString::from_str(&format!("{title}, {detail}"))));
        Some(Retained::into_super(cell))
    }

    pub fn fill_menu(&self, cx: &AppContext, target: &Target, menu: &NSMenu) {
        let Some(id) = super::menu_row(&self.table).and_then(|r| self.id(r)) else {
            return;
        };
        let mtm = cx.mtm;
        super::menu_item(mtm, menu, target, "Restore", sel!(openRow:), &format!("archive|{id}"));
        super::menu_item(mtm, menu, target, "Remove from archive", sel!(removeArchived:), &id.to_string());
    }
}

/// Downloads, Boosts and Site rules: empty states for now.
pub fn placeholder(cx: &AppContext, target: &Target, tab: onyx_core::library::LibraryTab) -> Retained<NSView> {
    use onyx_core::library::LibraryTab;
    let mtm = cx.mtm;
    let fonts = (&*cx.typography.font(15.0, true), &*cx.typography.font(13.0, false));
    match tab {
        LibraryTab::Downloads => {
            let button = show_downloads(mtm, target);
            style::empty_state(
                mtm,
                "arrow.down.circle",
                "No downloads yet",
                "Downloads show up here.",
                fonts,
                Some(&button),
            )
        }
        LibraryTab::Boosts => style::empty_state(
            mtm,
            "wand.and.stars",
            "No boosts yet",
            "Boosts restyle a site the way you like. Make one from any page.",
            fonts,
            None,
        ),
        _ => style::empty_state(
            mtm,
            "arrow.triangle.branch",
            "No site rules yet",
            "Site rules open a site in the space you choose, wherever you click its links.",
            fonts,
            None,
        ),
    }
}

fn show_downloads(mtm: MainThreadMarker, target: &Target) -> Retained<NSView> {
    let target: &AnyObject = target;
    // SAFETY: `Target` implements `showDownloads:` and lives as long as the Library.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str("Show downloads folder"),
            Some(target),
            Some(sel!(showDownloads:)),
            mtm,
        )
    };
    Retained::into_super(Retained::into_super(b))
}
