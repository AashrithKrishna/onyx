//! The History section: search, a "when" filter, Zen's sorts, day or site groups, row actions
//! and clear by range (asks first).

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSUserInterfaceItemIdentification,
    NSAccessibility, NSAlert, NSAlertStyle, NSImageView, NSLineBreakMode, NSMenu, NSPopUpButton,
    NSSearchField, NSStackViewGravity, NSTableCellView, NSTableColumn, NSTableView,
    NSTableViewStyle, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSTimeZone};
use onyx_history::{
    ClearRange, HistoryDb, HistoryQuery, HistoryRow, HistorySort, When, group_by_day,
    group_by_site, url_utils::host_of,
};

use super::style::{self, ink};
use super::target::Target;
use super::text::{alert_title, clock, day_title};
use crate::context::AppContext;

// shortcut: one page of rows, queried on the main thread; add paging and a worker query when
// someone's history makes the section slow.
const LIMIT: usize = 300;
const WHEN: [(&str, When); 4] = [
    ("Today", When::Today),
    ("Last 7 days", When::Week),
    ("Last 30 days", When::Month),
    ("Any time", When::All),
];
const SORT: [(&str, HistorySort); 4] = [
    ("Date", HistorySort::Date),
    ("Site", HistorySort::Site),
    ("Most visited", HistorySort::MostVisited),
    ("Last visited", HistorySort::LastVisited),
];

pub enum Row {
    Header(String),
    Page(HistoryRow),
}

pub struct History {
    pub view: Retained<NSView>,
    pub search: Retained<NSSearchField>,
    when: Retained<NSPopUpButton>,
    sort: Retained<NSPopUpButton>,
    pub table: Retained<NSTableView>,
    empty: Retained<objc2_app_kit::NSTextField>,
    pub rows: RefCell<Vec<Row>>,
    db: RefCell<Option<HistoryDb>>,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn utc_offset() -> i32 {
    NSTimeZone::localTimeZone().secondsFromGMT() as i32
}

impl History {
    pub fn new(cx: &AppContext, target: &Target) -> History {
        let mtm = cx.mtm;
        let target_obj: &AnyObject = target;
        let search = NSSearchField::new(mtm);
        search.setPlaceholderString(Some(&NSString::from_str("Search history")));
        search.setAccessibilityLabel(Some(&NSString::from_str("Search history")));
        // SAFETY: `Target` implements the action selectors and lives as long as the Library.
        unsafe {
            search.setTarget(Some(target_obj));
            search.setAction(Some(sel!(historyChanged:)));
        }
        search
            .widthAnchor()
            .constraintGreaterThanOrEqualToConstant(200.0)
            .setActive(true);
        let popup = |items: &[&str], label: &str, pulls: bool, action| {
            // SAFETY: as above.
            let p = unsafe {
                let p = NSPopUpButton::initWithFrame_pullsDown(
                    NSPopUpButton::alloc(mtm),
                    NSRect::ZERO,
                    pulls,
                );
                p.setTarget(Some(target_obj));
                p.setAction(Some(action));
                p
            };
            for item in items {
                p.addItemWithTitle(&NSString::from_str(item));
            }
            p.setAccessibilityLabel(Some(&NSString::from_str(label)));
            p
        };
        let when = popup(
            &WHEN.map(|w| w.0),
            "When",
            false,
            sel!(historyChanged:),
        );
        when.selectItemAtIndex(3);
        let sort = popup(&SORT.map(|s| s.0), "Sort by", false, sel!(historyChanged:));
        // A pull-down shows its first item as the button title.
        let mut clear_items = vec!["Clear"];
        clear_items.extend(ClearRange::ALL.iter().map(ClearRange::label));
        let clear = popup(&clear_items, "Clear history", true, sel!(clearHistory:));

        let bar = style::hstack(mtm, 8.0);
        bar.addView_inGravity(&search, NSStackViewGravity::Leading);
        bar.addView_inGravity(&when, NSStackViewGravity::Trailing);
        bar.addView_inGravity(&sort, NSStackViewGravity::Trailing);
        bar.addView_inGravity(&clear, NSStackViewGravity::Trailing);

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
        table.setIdentifier(Some(&NSString::from_str("history")));
        table.setAccessibilityLabel(Some(&NSString::from_str("History")));
        super::attach(mtm, &table, target);
        let scroll = crate::features::sidebar::PlainScroll::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&table));

        let empty = style::label(mtm, "", &cx.typography.font(Text::Body, Weight::Regular), &ink(0.75));
        let view = NSView::new(mtm);
        for v in [&*bar as &NSView, &scroll, &empty] {
            view.addSubview(v);
            v.setTranslatesAutoresizingMaskIntoConstraints(false);
        }
        let pad = 24.0;
        bar.leadingAnchor()
            .constraintEqualToAnchor_constant(&view.leadingAnchor(), pad)
            .setActive(true);
        bar.trailingAnchor()
            .constraintEqualToAnchor_constant(&view.trailingAnchor(), -pad)
            .setActive(true);
        bar.topAnchor()
            .constraintEqualToAnchor_constant(&view.topAnchor(), 20.0)
            .setActive(true);
        scroll
            .leadingAnchor()
            .constraintEqualToAnchor_constant(&view.leadingAnchor(), pad - 8.0)
            .setActive(true);
        scroll
            .trailingAnchor()
            .constraintEqualToAnchor_constant(&view.trailingAnchor(), -pad)
            .setActive(true);
        scroll
            .topAnchor()
            .constraintEqualToAnchor_constant(&bar.bottomAnchor(), 14.0)
            .setActive(true);
        scroll
            .bottomAnchor()
            .constraintEqualToAnchor(&view.bottomAnchor())
            .setActive(true);
        empty
            .centerXAnchor()
            .constraintEqualToAnchor(&view.centerXAnchor())
            .setActive(true);
        empty
            .centerYAnchor()
            .constraintEqualToAnchor(&view.centerYAnchor())
            .setActive(true);
        History {
            view,
            search,
            when,
            sort,
            table,
            empty,
            rows: RefCell::default(),
            db: RefCell::default(),
        }
    }

    /// Opens `History/history.db` on first use. Visits are recorded by the command bar (step 6).
    fn with_db<T>(&self, cx: &AppContext, f: impl FnOnce(&mut HistoryDb) -> T) -> Option<T> {
        let mut db = self.db.borrow_mut();
        if db.is_none() {
            let path = cx.data_dir.join("History").join("history.db");
            match HistoryDb::open(&path, "default") {
                Ok(opened) => *db = Some(opened),
                Err(e) => eprintln!("onyx: can't open history: {e}"),
            }
        }
        db.as_mut().map(f)
    }

    /// The pages matching `search`, most recent first, for the Library-wide search.
    pub fn search_rows(&self, cx: &AppContext, search: &str, limit: usize) -> Vec<HistoryRow> {
        let q = HistoryQuery {
            search: search.to_owned(),
            when: When::All,
            sort: HistorySort::LastVisited,
            limit,
            offset: 0,
        };
        let (now, off) = (now(), utc_offset());
        self.with_db(cx, |db| db.query(&q, now, off).unwrap_or_default())
            .unwrap_or_default()
    }

    pub fn reload(&self, cx: &AppContext) {
        let sort = SORT[self.sort.indexOfSelectedItem().clamp(0, 3) as usize].1;
        let q = HistoryQuery {
            search: self.search.stringValue().to_string(),
            when: WHEN[self.when.indexOfSelectedItem().clamp(0, 3) as usize].1,
            sort,
            limit: LIMIT,
            offset: 0,
        };
        let (now, off) = (now(), utc_offset());
        let found = self.with_db(cx, |db| db.query(&q, now, off));
        let mut rows = Vec::new();
        let message = match &found {
            None => "History can't be opened by this version of Onyx.",
            Some(Err(_)) => "History couldn't be read.",
            Some(Ok(r)) if r.is_empty() && q.search.trim().is_empty() => "No history yet.",
            Some(Ok(r)) if r.is_empty() => "Nothing matches your search.",
            Some(Ok(_)) => "",
        };
        if let Some(Ok(found)) = found {
            match sort {
                HistorySort::Date => {
                    for (day, pages) in group_by_day(&found, off) {
                        rows.push(Row::Header(day_title(day, now, off)));
                        rows.extend(pages.into_iter().cloned().map(Row::Page));
                    }
                }
                HistorySort::Site => {
                    for (host, pages) in group_by_site(&found) {
                        rows.push(Row::Header(host));
                        rows.extend(pages.into_iter().cloned().map(Row::Page));
                    }
                }
                _ => rows.extend(found.into_iter().map(Row::Page)),
            }
        }
        *self.rows.borrow_mut() = rows;
        self.empty.setStringValue(&NSString::from_str(message));
        self.empty.setHidden(message.is_empty());
        self.table.reloadData();
    }

    /// Media pages for the Media section, over this section's connection.
    pub fn media(
        &self,
        cx: &AppContext,
        kind: Option<onyx_history::MediaKind>,
        limit: usize,
    ) -> Option<Vec<onyx_history::MediaItem>> {
        self.with_db(cx, |db| db.media(kind, limit)).and_then(Result::ok)
    }

    pub fn page(&self, row: usize) -> Option<HistoryRow> {
        match self.rows.borrow().get(row) {
            Some(Row::Page(p)) => Some(p.clone()),
            _ => None,
        }
    }

    pub fn is_header(&self, row: usize) -> bool {
        matches!(self.rows.borrow().get(row), Some(Row::Header(_)))
    }

    pub fn cell(&self, cx: &AppContext, row: usize) -> Option<Retained<NSView>> {
        let mtm = cx.mtm;
        let rows = self.rows.borrow();
        match rows.get(row)? {
            Row::Header(title) => {
                let t = style::label(mtm, title, &cx.typography.font(Text::Label, Weight::Bold), &ink(0.6));
                t.setAccessibilityLabel(Some(&NSString::from_str(title)));
                Some(Retained::into_super(Retained::into_super(t)))
            }
            Row::Page(p) => {
                let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(500.0, 40.0));
                let cell = NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), frame);
                let icon = url::Url::parse(&p.url)
                    .ok()
                    .and_then(|u| style::site_icon(cx, &u, 16.0))
                    .or_else(|| style::symbol("globe"));
                if let Some(icon) = icon {
                    let image = NSImageView::imageViewWithImage(&icon, mtm);
                    image.setContentTintColor(Some(&ink(0.75)));
                    image.setFrame(NSRect::new(NSPoint::new(8.0, 12.0), NSSize::new(16.0, 16.0)));
                    cell.addSubview(&image);
                }
                let host = host_of(&p.url).unwrap_or_default();
                let title = if p.title.is_empty() { &host } else { &p.title };
                let t = style::label(mtm, title, &cx.typography.font(Text::Body, Weight::Regular), &ink(1.0));
                let detail = format!("{host} · {}", clock(p.last_visit, utc_offset()));
                let d = style::label(mtm, &detail, &cx.typography.font(Text::Caption, Weight::Regular), &ink(0.6));
                for (view, y, h) in [(&t, 20.0, 17.0), (&d, 4.0, 14.0)] {
                    view.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
                    view.setFrame(NSRect::new(NSPoint::new(34.0, y), NSSize::new(460.0, h)));
                    view.setAutoresizingMask(
                        objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable,
                    );
                    cell.addSubview(view);
                }
                cell.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                    "{title}, {detail}"
                ))));
                Some(Retained::into_super(cell))
            }
        }
    }

    pub fn fill_menu(&self, cx: &AppContext, target: &Target, menu: &NSMenu) {
        let Some(row) = super::menu_row(&self.table) else {
            return;
        };
        let Some(page) = self.page(row) else { return };
        let mtm = cx.mtm;
        let url = &page.url;
        super::menu_item(mtm, menu, target, "Open", sel!(openRow:), &format!("history|{url}"));
        super::menu_item(mtm, menu, target, "Copy link", sel!(copyLink:), url);
        super::menu_item(mtm, menu, target, "Delete page", sel!(deletePage:), url);
        if let Some(host) = host_of(url) {
            super::menu_item(
                mtm,
                menu,
                target,
                "Forget about this site",
                sel!(forgetSite:),
                &host,
            );
        }
    }

    pub fn delete_page(&self, cx: &AppContext, url: &str) {
        self.with_db(cx, |db| db.delete_url(url));
        tidy();
        self.reload(cx);
    }

    pub fn forget_site(&self, cx: &AppContext, host: &str) {
        let host = host.to_owned();
        ask(
            cx.mtm,
            &format!("Forget about {host}?"),
            "Every page from this site and its subdomains is removed from history and search. Open tabs stay open.",
            "Forget",
            Box::new(move |history, cx| {
                history.with_db(cx, |db| db.delete_host(&host));
                tidy();
                history.reload(cx);
            }),
        );
    }

    /// `index` counts the pull-down's items; 0 is its "Clear" title.
    pub fn clear(&self, cx: &AppContext, index: isize) {
        let Some(&range) = ClearRange::ALL.get((index - 1).max(0) as usize).filter(|_| index > 0)
        else {
            return;
        };
        ask(
            cx.mtm,
            &alert_title(range),
            "Pages you visited in this time are removed from history and search. Open tabs stay open.",
            "Clear",
            Box::new(move |history, cx| {
                let (now, off) = (now(), utc_offset());
                if let Some(Err(e)) = history.with_db(cx, |db| db.clear(range, now, off)) {
                    eprintln!("onyx: clearing history failed: {e}");
                }
                tidy();
                history.reload(cx);
            }),
        );
    }
}

/// The history worker wipes the rest of what was read on the deleted pages.
fn tidy() {
    if let Some(h) = crate::features::command_bar::history_service() {
        h.tidy();
    }
}

/// A warning sheet with `confirm` and "Cancel"; `then` runs on the history list when confirmed.
type Confirmed = Box<dyn FnOnce(&History, &AppContext)>;

fn ask(mtm: MainThreadMarker, title: &str, message: &str, confirm: &str, then: Confirmed) {
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(message));
    alert.addButtonWithTitle(&NSString::from_str(confirm));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    crate::features::window::sheet::alert(&alert, mtm, move |response| {
        // NSAlertFirstButtonReturn.
        if response != 1000 {
            return;
        }
        if let (Some(cx), Some(panel)) = (crate::context::context(), super::panel()) {
            then(&panel.history, &cx);
        }
    });
}
