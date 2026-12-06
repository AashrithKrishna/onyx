//! The Settings Privacy page's cookie and website-data tables: a search field, a sort control,
//! a table of sites with real sizes, a detail line for the selected site and a confirmed
//! delete. The same widget serves the cache view with a different mode.

use std::cell::RefCell;
use onyx_core::fonts::Text;
use std::rc::Rc;

use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSControlTextEditingDelegate, NSPopUpButton, NSScrollView,
    NSSearchField, NSStackView, NSTableColumn, NSTableRowView, NSTableView, NSTableViewDataSource,
    NSTableViewDelegate, NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSInteger, NSNotification, NSRect, NSString};
use onyx_engine_webkit::caps::data;
use onyx_privacy::clear::{
    CacheScope, ClearScope, CookieFacts, CookieScope, DataKind, StoreChoice, is_expired, risk,
    site_matches, CookieRisk, ALL_KINDS,
};
use onyx_privacy::sizes::{SiteUsage, Sort, group_by_site, human, registrable, search, sorted};

use super::clear_ui;
use crate::features::spaces::data_stores;
use crate::features::window::browser;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Cookies,
    /// Cached files and site storage (everything that is not a cookie).
    Cache,
}

impl Mode {
    fn kinds(self) -> Vec<DataKind> {
        match self {
            Mode::Cookies => vec![DataKind::Cookies],
            Mode::Cache => ALL_KINDS.iter().copied().filter(|k| *k != DataKind::Cookies).collect(),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Mode::Cookies => "Cookies",
            Mode::Cache => "Cached data",
        }
    }
    fn scope(self, host: String) -> ClearScope {
        match self {
            Mode::Cookies => ClearScope::Cookies(CookieScope::ThisSite(host)),
            Mode::Cache => ClearScope::Cache(CacheScope::ThisSite(host)),
        }
    }
}

/// The cells of one table row: site, count or kinds, size.
pub fn row_cells(mode: Mode, u: &SiteUsage) -> [String; 3] {
    let middle = match mode {
        Mode::Cookies => u.cookies.to_string(),
        Mode::Cache => u.kinds.len().to_string(),
    };
    let size = match (u.bytes, u.partial) {
        (Some(_), true) => format!("At least {}", human(u.bytes)),
        _ => human(u.bytes),
    };
    [u.host.clone(), middle, size]
}

/// The cookies that belong to `host` (the site and its subdomains).
pub fn cookies_for_site<'a>(all: &'a [CookieFacts], host: &str) -> Vec<&'a CookieFacts> {
    all.iter().filter(|c| site_matches(&c.domain, host)).collect()
}

/// One cookie as a line of the detail pane: name, domain, size, expiry, flags, risk.
pub fn cookie_detail(c: &CookieFacts, now: f64) -> String {
    let expiry = match (c.session, c.expires) {
        (true, _) | (false, None) => "session".to_owned(),
        (false, Some(_)) if is_expired(c, now) => "expired".to_owned(),
        (false, Some(e)) => format!("in {} days", ((e - now) / 86_400.0).ceil().max(0.0)),
    };
    let same_site = c.same_site.map_or("not set".to_owned(), |s| format!("{s:?}").to_lowercase());
    let risk = match risk(c) {
        CookieRisk::Low => "low",
        CookieRisk::Medium => "medium",
        CookieRisk::High => "high",
    };
    format!(
        "{} on {}: {}, expires {}, secure {}, HTTP only {}, same site {}, risk {}",
        c.name,
        c.domain,
        human(Some(c.size)),
        expiry,
        if c.secure { "yes" } else { "no" },
        if c.http_only { "yes" } else { "no" },
        same_site,
        risk
    )
}

/// "No website data.", or the site count and the total size ("at least" when partial).
pub fn totals_text(sites: &[SiteUsage]) -> String {
    if sites.is_empty() {
        return "No website data.".to_owned();
    }
    let known: u64 = sites.iter().filter_map(|u| u.bytes).sum();
    let all_known = sites.iter().all(|u| u.bytes.is_some() && !u.partial);
    let any_known = sites.iter().any(|u| u.bytes.is_some());
    let size = match (any_known, all_known) {
        (false, _) => "size unknown".to_owned(),
        (true, true) => human(Some(known)),
        (true, false) => format!("at least {}", human(Some(known))),
    };
    format!("{} site{}, {size}", sites.len(), if sites.len() == 1 { "" } else { "s" })
}

/// Sites from raw records and cookies for a mode. Cookie sizes are name plus value bytes.
pub fn build_sites(mode: Mode, records: &[onyx_privacy::sizes::DataRecordFacts], cookies: &[CookieFacts]) -> Vec<SiteUsage> {
    let mut sites = group_by_site(records);
    if mode == Mode::Cookies {
        for c in cookies {
            let host = registrable(&c.domain);
            let u = match sites.iter_mut().find(|u| u.host == host) {
                Some(u) => u,
                None => {
                    sites.push(SiteUsage {
                        host,
                        cookies: 0,
                        bytes: Some(0),
                        partial: false,
                        kinds: [DataKind::Cookies].into(),
                    });
                    sites.last_mut().expect("just pushed")
                }
            };
            u.cookies += 1;
            // The cookie jar's own sizes are real, and replace WebKit's per-record number.
            u.bytes = Some(if u.cookies == 1 { 0 } else { u.bytes.unwrap_or(0) } + c.size);
            u.partial = false;
        }
        sites.retain(|u| u.cookies > 0);
    }
    sites
}

#[derive(Default)]
struct Ivars {
    mode: Option<Mode>,
    sites: RefCell<Vec<SiteUsage>>,
    shown: RefCell<Vec<SiteUsage>>,
    cookies: RefCell<Vec<CookieFacts>>,
    controls: RefCell<Option<Controls>>,
}

struct Controls {
    search: Retained<NSSearchField>,
    sort: Retained<NSPopUpButton>,
    table: Retained<NSTableView>,
    detail: Retained<NSTextField>,
    status: Retained<NSTextField>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSiteData"]
    #[ivars = Ivars]
    struct SiteData;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for SiteData {}
    // SAFETY: no methods are implemented.
    unsafe impl NSControlTextEditingDelegate for SiteData {}

    // SAFETY: the signatures match NSTableViewDataSource.
    unsafe impl NSTableViewDataSource for SiteData {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn rows(&self, _t: &NSTableView) -> NSInteger {
            self.ivars().shown.borrow().len() as NSInteger
        }

        #[unsafe(method_id(tableView:objectValueForTableColumn:row:))]
        fn value(&self, _t: &NSTableView, col: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<AnyObject>> {
            self.object_value(col, row)
        }
    }

    // SAFETY: the signature matches NSTableViewDelegate.
    unsafe impl NSTableViewDelegate for SiteData {
        #[unsafe(method_id(tableView:rowViewForRow:))]
        fn row_view(&self, _t: &NSTableView, _row: NSInteger) -> Option<Retained<NSTableRowView>> {
            Some(Retained::into_super(crate::features::settings_ui::style::RowView::new(self.mtm())))
        }

        #[unsafe(method(tableViewSelectionDidChange:))]
        fn selection_changed(&self, _n: &NSNotification) {
            self.show_detail();
        }
    }

    impl SiteData {
        #[unsafe(method(filterChanged:))]
        fn filter_changed(&self, _sender: Option<&AnyObject>) {
            self.refilter();
        }

        #[unsafe(method(deleteSelected:))]
        fn delete_selected(&self, _sender: Option<&AnyObject>) {
            self.delete();
        }

        #[unsafe(method(reloadData:))]
        fn reload_data(&self, _sender: Option<&AnyObject>) {
            self.load();
        }
    }
);

impl SiteData {
    fn object_value(&self, col: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<AnyObject>> {
        let id = col?.identifier().to_string();
        let text = self.cell(&id, row)?;
        Some(Retained::into_super(Retained::into_super(NSString::from_str(&text))))
    }

    fn cell(&self, column: &str, row: NSInteger) -> Option<String> {
        let mode = self.ivars().mode?;
        let shown = self.ivars().shown.borrow();
        let cells = row_cells(mode, shown.get(usize::try_from(row).ok()?)?);
        let i = match column {
            "site" => 0,
            "count" => 1,
            _ => 2,
        };
        Some(cells[i].clone())
    }

    fn selected_host(&self) -> Option<String> {
        let c = self.ivars().controls.borrow();
        let row = usize::try_from(c.as_ref()?.table.selectedRow()).ok()?;
        self.ivars().shown.borrow().get(row).map(|u| u.host.clone())
    }

    fn refilter(&self) {
        let c = self.ivars().controls.borrow();
        let Some(c) = c.as_ref() else { return };
        let q = c.search.stringValue().to_string();
        let sort = match c.sort.indexOfSelectedItem() {
            1 => (Sort::Size, false),
            2 => (Sort::Cookies, false),
            _ => (Sort::Name, true),
        };
        let found = search(&self.ivars().sites.borrow(), &q);
        let list = sorted(found, sort.0, sort.1);
        c.status.setStringValue(&NSString::from_str(&totals_text(&list)));
        *self.ivars().shown.borrow_mut() = list;
        c.table.reloadData();
        self.show_detail();
    }

    fn show_detail(&self) {
        let c = self.ivars().controls.borrow();
        let Some(c) = c.as_ref() else { return };
        let text = match (self.selected_host(), self.ivars().mode) {
            (Some(host), Some(Mode::Cookies)) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64());
                let cookies = self.ivars().cookies.borrow();
                cookies_for_site(&cookies, &host)
                    .iter()
                    .take(8)
                    .map(|c| cookie_detail(c, now))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            (Some(host), Some(Mode::Cache)) => {
                let sites = self.ivars().sites.borrow();
                sites
                    .iter()
                    .find(|u| u.host == host)
                    .map(|u| format!("{host}: {}", u.kinds.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>().join(", ")))
                    .unwrap_or_default()
            }
            _ => String::new(),
        };
        c.detail.setStringValue(&NSString::from_str(&text));
    }

    /// Fetches the current profile's records (and cookies) and fills the table.
    fn load(&self) {
        let (Some(mode), Some(b)) = (self.ivars().mode, browser()) else { return };
        if let Some(c) = self.ivars().controls.borrow().as_ref() {
            c.status.setStringValue(&NSString::from_str("Loading…"));
        }
        let store = data_stores().get(&clear_ui::current_store(&b));
        let me: Retained<SiteData> = self.retain();
        let jar = store.clone();
        data::fetch_records(
            &store,
            &mode.kinds(),
            Box::new(move |records| {
                let finish = move |cookies: Vec<CookieFacts>| {
                    *me.ivars().sites.borrow_mut() = build_sites(mode, &records, &cookies);
                    *me.ivars().cookies.borrow_mut() = cookies;
                    me.refilter();
                };
                if mode == Mode::Cookies {
                    data::cookies(&jar, None, Box::new(finish));
                } else {
                    finish(Vec::new());
                }
            }),
        );
    }

    fn delete(&self) {
        let (Some(mode), Some(host), Some(b)) = (self.ivars().mode, self.selected_host(), browser()) else {
            return;
        };
        let me: Retained<SiteData> = self.retain();
        clear_ui::run(&b, mode.scope(host), StoreChoice::CurrentProfile, Box::new(move |_| me.load()));
    }
}

/// The body for one Settings tab: a card with the search and sort controls, the table, the
/// selected site's details and the delete button.
pub fn body(mtm: MainThreadMarker, mode: Mode) -> Retained<NSView> {
    use crate::features::settings_ui::style;
    use crate::features::settings_ui::window as sw;
    let this = SiteData::alloc(mtm).set_ivars(Ivars { mode: Some(mode), ..Ivars::default() });
    // SAFETY: NSObject's designated initialiser.
    let this: Retained<SiteData> = unsafe { msg_send![super(this), init] };
    let target: &AnyObject = &this;

    let search = NSSearchField::new(mtm);
    let noun = mode.label().to_lowercase();
    search.setPlaceholderString(Some(&NSString::from_str(&format!("Search {noun}"))));
    search.setAccessibilityLabel(Some(&NSString::from_str(&format!("Search sites with {noun}"))));
    style::style_field(&search);
    let sort = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    for t in ["Sort by name", "Sort by size", "Sort by cookies"] {
        sort.addItemWithTitle(&NSString::from_str(t));
    }
    sort.setAccessibilityLabel(Some(&NSString::from_str("Sort sites")));
    // SAFETY: `SiteData` implements the action selectors and outlives its buttons (see KEEP).
    let delete = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str("Delete for this site…"), Some(target), Some(sel!(deleteSelected:)), mtm)
    };
    delete.setAccessibilityLabel(Some(&NSString::from_str(&format!("Delete {noun} for the selected site"))));
    // SAFETY: as above.
    let refresh = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str("Refresh"), Some(target), Some(sel!(reloadData:)), mtm)
    };
    refresh.setAccessibilityLabel(Some(&NSString::from_str("Refresh the list")));
    // SAFETY: `SiteData` implements the selectors and the controls are retained by `Controls`.
    unsafe {
        search.setTarget(Some(target));
        search.setAction(Some(sel!(filterChanged:)));
        sort.setTarget(Some(target));
        sort.setAction(Some(sel!(filterChanged:)));
    }

    let table = NSTableView::new(mtm);
    let middle = if mode == Mode::Cookies { "Cookies" } else { "Kinds of data" };
    for (id, title, width) in [("site", "Site", 260.0), ("count", middle, 120.0), ("size", "Size", 130.0)] {
        let col = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &NSString::from_str(id));
        col.setWidth(width);
        col.headerCell().setStringValue(&NSString::from_str(title));
        table.addTableColumn(&col);
    }
    table.setAccessibilityLabel(Some(&NSString::from_str(&format!("Sites with {noun}"))));
    // SAFETY: `SiteData` implements both protocols and outlives the table (the view retains it
    // through the Settings page).
    unsafe {
        table.setDataSource(Some(objc2::runtime::ProtocolObject::from_ref(&*this)));
        table.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*this)));
    }
    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setDocumentView(Some(&table));
    style::style_table(&table, &scroll);
    scroll.heightAnchor().constraintEqualToConstant(224.0).setActive(true);

    // Column titles above the table, lined up with its columns (the table has no header of its
    // own: the system's is grey).
    let head = NSStackView::new(mtm);
    head.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    head.setSpacing(0.0);
    head.setEdgeInsets(objc2_foundation::NSEdgeInsets { top: 8.0, left: 12.0, bottom: 6.0, right: 0.0 });
    for (i, (title, width)) in [("Site", 0.0), (middle, 120.0), ("Size", 130.0)].into_iter().enumerate() {
        let l = sw::secondary(mtm, title, Text::Caption);
        l.setAccessibilityElement(false);
        if i > 0 {
            l.setAlignment(objc2_app_kit::NSTextAlignment::Right);
            l.widthAnchor().constraintEqualToConstant(width).setActive(true);
        }
        head.addArrangedSubview(&l);
    }

    let detail = sw::secondary(mtm, "", Text::Caption);
    detail.setAccessibilityLabel(Some(&NSString::from_str("Details for the selected site")));
    let status = sw::secondary(mtm, "Loading…", Text::Caption);
    status.setAccessibilityLabel(Some(&NSString::from_str("Total")));

    let controls = sw::simple_row(mtm, "Find a site", "", &[&search, &sort]);
    search.widthAnchor().constraintEqualToConstant(240.0).setActive(true);
    let table_row = NSStackView::new(mtm);
    table_row.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    table_row.setAlignment(objc2_app_kit::NSLayoutAttribute::Leading);
    table_row.setSpacing(0.0);
    table_row.addArrangedSubview(&head);
    table_row.addArrangedSubview(&scroll);
    for v in [&*head as &NSView, &scroll] {
        v.widthAnchor().constraintEqualToAnchor(&table_row.widthAnchor()).setActive(true);
    }
    let detail_row = sw::wide_row(mtm, &detail, 8.0, 8.0);
    let actions = sw::simple_row(mtm, "", "", &[&status, &refresh, &delete]);
    let rows = vec![controls, Retained::into_super(table_row), detail_row, actions];
    *this.ivars().controls.borrow_mut() = Some(Controls { search, sort, table: table.clone(), detail, status });
    // The stack holds the widget's only strong reference to its data source, through the table
    // delegate pointers being weak: keep `this` alive with the view.
    let keep: Rc<Retained<SiteData>> = Rc::new(this.clone());
    KEEP.with(|k| k.borrow_mut().push(keep));
    this.load();
    sw::titled_card(mtm, mode.label(), &rows)
}

thread_local! {
    static KEEP: RefCell<Vec<Rc<Retained<SiteData>>>> = const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_privacy::clear::SameSite;
    use onyx_privacy::sizes::DataRecordFacts;

    fn cookie(name: &str, domain: &str, size: u64) -> CookieFacts {
        CookieFacts {
            name: name.into(),
            domain: domain.into(),
            secure: true,
            http_only: false,
            same_site: Some(SameSite::Lax),
            third_party: false,
            session: false,
            expires: Some(86_400.0 * 10.0),
            size,
        }
    }

    #[test]
    fn detail_view_rows_use_unknown_for_none() {
        let u = SiteUsage { host: "a.test".into(), cookies: 2, bytes: None, partial: false, kinds: Default::default() };
        assert_eq!(row_cells(Mode::Cookies, &u), ["a.test", "2", "Unknown"]);
        let p = SiteUsage { bytes: Some(1500), partial: true, ..u };
        assert_eq!(row_cells(Mode::Cache, &p)[2], "At least 1.5 KB");
    }

    #[test]
    fn delete_for_site_uses_site_matches() {
        let all = [cookie("a", "example.com", 1), cookie("b", ".example.com", 1), cookie("c", "x.example.com", 1), cookie("d", "notexample.com", 1)];
        let names: Vec<_> = cookies_for_site(&all, "example.com").iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
    }

    #[test]
    fn cookie_sites_use_real_cookie_sizes() {
        let records = [DataRecordFacts { name: "example.com".into(), kinds: [DataKind::Cookies].into(), bytes: None, cookies: 0 }];
        let sites = build_sites(Mode::Cookies, &records, &[cookie("a", "example.com", 10), cookie("b", ".www.example.com", 5), cookie("c", "other.test", 7)]);
        let e = sites.iter().find(|u| u.host == "example.com").unwrap();
        assert_eq!((e.cookies, e.bytes, e.partial), (2, Some(15), false));
        assert_eq!(sites.len(), 2);
    }

    #[test]
    fn totals_and_empty_text() {
        assert_eq!(totals_text(&[]), "No website data.");
        let u = |b, p| SiteUsage { host: "a".into(), cookies: 0, bytes: b, partial: p, kinds: Default::default() };
        assert_eq!(totals_text(&[u(Some(1000), false)]), "1 site, 1.0 KB");
        assert_eq!(totals_text(&[u(Some(1000), false), u(None, false)]), "2 sites, at least 1.0 KB");
        assert_eq!(totals_text(&[u(None, false)]), "1 site, size unknown");
    }

    #[test]
    fn cookie_detail_names_every_field() {
        let line = cookie_detail(&cookie("sid", "a.test", 1200), 0.0);
        for part in ["sid on a.test", "1.2 KB", "expires in 10 days", "secure yes", "HTTP only no", "same site lax", "risk low"] {
            assert!(line.contains(part), "{line}");
        }
    }
}
