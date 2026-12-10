//! Step 13a: the Privacy menu and clear-data UI, protections (HTTPS first, fingerprinting),
//! find in page, per-site zoom, error and blocked pages, the basic-auth sheet, screenshots,
//! share, print and the back/forward history menu.
//!
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-13.md` (Tasks 5 to 8).
//!
//! Website data is cleared only when the user picks a menu item and confirms the alert; no
//! code here lists, deletes or migrates data on its own.

pub mod adlists;
pub mod auth_sheet;
pub mod blocked_page;
pub mod cache_view;
pub mod capture;
pub mod clear_ui;
pub mod cookie_view;
pub mod error_page;
pub mod find_bar;
pub mod keychain;
pub mod menu;
pub mod nav_menu;
pub mod page_files;
pub mod protections;
pub mod reader;
pub mod region;
pub mod share;
pub mod tools;
pub mod web_prefs;
pub mod zoom_popup;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSAlert, NSAlertSecondButtonReturn, NSEvent, NSEventModifierFlags, NSEventType, NSView};
use objc2_foundation::NSString;
use onyx_engine::caps::{PageFind, PageHistory, PageZoom};
use onyx_engine::{PageEvent, PageView};
use onyx_privacy::zoom::ZoomStore;
use zoom_popup::Change;
use onyx_engine_webkit::WebKitPage;
use onyx_privacy::clear::{ClearScope, StoreChoice};
use onyx_privacy::https::HttpsFirst;
use onyx_settings::{Info, Key, Registry as Settings, Tab, Widget};
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::{Browser, windows};
use crate::features::{Feature, MenuItem};
use protections::{HttpsHost, Shared};

pub struct Privacy;

pub static FEATURE: Privacy = Privacy;

/// The settings keys this feature owns.
pub struct Keys {
    pub https_first: Key<bool>,
    pub warn_http: Key<bool>,
    pub fingerprint: Key<bool>,
    pub remember_basic_auth: Key<bool>,
    pub zoom_default: Key<f64>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

pub fn register(r: &mut Settings) -> Keys {
    let keys = Keys {
        https_first: r.register(
            "privacy.https_first",
            true,
            "Open sites over HTTPS first",
            &["https", "secure", "encrypted", "upgrade"],
        ),
        warn_http: r.register(
            "privacy.warn_http",
            false,
            "Warn before opening a site without HTTPS",
            &["http", "insecure", "warning"],
        ),
        fingerprint: r.register(
            "privacy.fingerprint_protection",
            true,
            "Fingerprinting protection",
            &["fingerprint", "tracking", "privacy"],
        ),
        remember_basic_auth: r.register(
            "privacy.remember_basic_auth",
            false,
            "Tick \"Remember in Keychain\" by default",
            &["password", "keychain", "basic auth", "sign in"],
        ),
        zoom_default: r.register(
            "zoom.default",
            1.0,
            "Default page zoom",
            &["zoom", "text size", "page size"],
        ),
    };
    let switch = |tab, help| Info { tab, widget: Widget::Switch, help, applied: true };
    r.describe("privacy.https_first", switch(Tab::Privacy, "Tries the secure address first and falls back once if the site does not answer."));
    r.describe("privacy.warn_http", switch(Tab::Privacy, "Asks before opening a page that is not encrypted."));
    // Hidden (shown only on Advanced) where this macOS cannot do it.
    r.describe(
        "privacy.fingerprint_protection",
        Info {
            applied: onyx_engine_webkit::caps::auth::fingerprint_protection_available(),
            ..switch(Tab::Privacy, "Uses WebKit's tracking and fingerprinting protection for pages you open.")
        },
    );
    r.describe("privacy.remember_basic_auth", switch(Tab::Privacy, "Sign-in sheets for sites that ask for a user name and password start with Remember ticked."));
    r.describe("zoom.default", Info { tab: Tab::Privacy, widget: Widget::Stepper { min: 0.5, max: 2.0, step: 0.1 }, help: "", applied: true });
    keys
}

fn keys() -> &'static Keys {
    KEYS.get().expect("privacy settings are registered before install")
}

/// One window's find bar and zoom button.
pub struct WindowUi {
    pub error: error_page::ErrorUi,
    pub blocked: blocked_page::BlockedUi,
    pub find: find_bar::FindUi,
    pub zoom: zoom_popup::ZoomUi,
    pub share: share::ShareUi,
    pub nav: nav_menu::NavUi,
}

thread_local! {
    static UI: RefCell<std::collections::HashMap<u64, Rc<WindowUi>>> = RefCell::default();
    static ZOOM: RefCell<Option<ZoomStore>> = const { RefCell::new(None) };
    static KEYCHAIN: Rc<keychain::KeychainStore> = Rc::new(keychain::KeychainStore::new());
    static KEYCHAIN_WARNED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HTTPS: Shared = Rc::new(RefCell::new(HttpsFirst::new(true, false)));
    static CONTRIBUTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Window `id`'s history menus.
pub(crate) fn nav_ui(id: u64) -> Option<Rc<WindowUi>> {
    UI.with(|u| u.borrow().get(&id).cloned())
}

/// Runs `f` with window `id`'s UI, if it has one.
pub(crate) fn with_ui(id: u64, f: impl FnOnce(&Rc<WindowUi>)) {
    let ui = UI.with(|u| u.borrow().get(&id).cloned());
    if let Some(ui) = ui {
        f(&ui);
    }
}

fn ui_for(cx: &AppContext) -> Option<Rc<WindowUi>> {
    let id = browser_for(cx)?.id;
    UI.with(|u| u.borrow().get(&id).cloned())
}

/// Window `id`'s shown page as a find target.
pub(crate) fn shown_page_of(id: u64) -> Option<Rc<dyn PageFind>> {
    let page = crate::features::window::find(id)?.shown_page()?;
    Some(page)
}

/// Runs `f` on the zoom store (opened at install).
fn with_zoom<T>(f: impl FnOnce(&mut ZoomStore) -> T) -> Option<T> {
    ZOOM.with(|z| z.borrow_mut().as_mut().map(f))
}

/// The sites with a saved page zoom, for Settings > Websites.
pub(crate) fn saved_zoom_sites() -> Vec<(String, f64)> {
    with_zoom(|z| z.sites()).unwrap_or_default()
}

/// Forgets one site's saved zoom; open tabs keep their level until they load again.
pub(crate) fn forget_zoom_site(host: &str) {
    with_zoom(|z| {
        z.forget(host);
        let _ = z.flush();
    });
}

fn is_private(cx: &AppContext) -> bool {
    cx.controller.borrow().is_private()
}

/// Puts the saved zoom level on `page` for its current address and refreshes the button.
fn apply_zoom(cx: &AppContext, tab: Uuid, page: &WebKitPage) {
    let Some(host) = page.current_url().and_then(|u| u.host_str().map(str::to_owned)) else { return };
    let private = is_private(cx);
    let Some((level, default)) = with_zoom(|z| (zoom_popup::apply_saved(z, page, &host, private), z.default_level())) else {
        return;
    };
    if cx.controller.borrow().selected() == Some(tab) {
        with_ui(browser_for(cx).map_or(0, |b| b.id), |ui| ui.zoom.refresh(level, default));
    }
}

fn zoom_action(cx: &AppContext, change: Change) {
    let (Some(page), Some(ui)) = (shown_page(cx), ui_for(cx)) else { return };
    let Some(host) = page.current_url().and_then(|u| u.host_str().map(str::to_owned)) else { return };
    let private = is_private(cx);
    if change == Change::Reset {
        tools::reset_pinch(&page);
    }
    let done = with_zoom(|z| (zoom_popup::change_zoom(z, &*page, &host, change, private), z.default_level()));
    if let Some((level, default)) = done {
        ui.zoom.refresh(level, default);
    }
}

/// The error and blocked pages' buttons.
fn notice_action(cx: &AppContext, action: &str) -> Option<bool> {
    let ui = ui_for(cx)?;
    let selected = cx.controller.borrow().selected();
    let page = shown_page(cx);
    match action {
        error_page::RETRY => {
            let url = ui.error.failed_url(selected)?;
            if let Some(t) = selected {
                ui.error.store.borrow_mut().clear(t);
            }
            ui.error.refresh(selected);
            page?.load(&url);
        }
        blocked_page::GO_BACK => {
            if let Some(t) = selected {
                ui.blocked.store.borrow_mut().remove(&t);
            }
            ui.blocked.refresh(selected);
            let page = page?;
            // SAFETY: property getter on the main thread.
            if unsafe { page.web_view().canGoBack() } {
                page.go_back();
            } else if let Ok(blank) = Url::parse("about:blank") {
                page.load(&blank);
            }
        }
        blocked_page::ALLOW => {
            let url = ui.blocked.blocked_url(selected)?;
            if let Some(host) = url.host_str() {
                crate::features::security::allow_site(cx, host);
            }
            if let Some(t) = selected {
                ui.blocked.store.borrow_mut().remove(&t);
            }
            ui.blocked.refresh(selected);
            page?.load(&url);
        }
        _ => return None,
    }
    Some(true)
}

/// A failed load: the blocked page for the ad blocker's stop, else the error page.
fn show_failure(cx: &AppContext, tab: Uuid, url: Option<Url>, reason: &str) {
    let (Some(ui), Some(page)) = (ui_for(cx), page_of(cx, tab)) else { return };
    let Some((domain, code)) = page.last_load_error() else { return };
    let attempted = url.clone().or_else(|| page.current_url());
    let selected = cx.controller.borrow().selected();
    if blocked_page::is_blocked(&domain, code) {
        if let Some(u) = attempted {
            ui.blocked.store.borrow_mut().insert(tab, u);
            ui.blocked.refresh(selected);
        }
        return;
    }
    let attempted = attempted.or_else(|| Url::parse("about:blank").ok());
    if let Some(a) = attempted
        && ui.error.store.borrow_mut().record(tab, &domain, code, url, a, reason)
    {
        ui.error.refresh(selected);
    }
}

/// A tab started or committed a load: its failure page goes away.
fn clear_failure(cx: &AppContext, tab: Uuid) {
    let Some(ui) = ui_for(cx) else { return };
    let (a, b) = (ui.error.store.borrow_mut().clear(tab), ui.blocked.store.borrow_mut().remove(&tab).is_some());
    if a || b {
        let selected = cx.controller.borrow().selected();
        ui.error.refresh(selected);
        ui.blocked.refresh(selected);
    }
}

fn find_action(cx: &AppContext, action: &str) {
    let Some(ui) = ui_for(cx) else { return };
    let page = shown_page(cx);
    if action == find_bar::FIND_CLOSE {
        ui.find.close(page.as_deref().map(|p| p as &dyn PageFind));
        return;
    }
    let (Some(page), Some(tab)) = (page, cx.controller.borrow().selected()) else { return };
    if ui.find.is_open() && action != find_bar::FIND {
        let target: Rc<dyn PageFind> = page;
        ui.find.step(action == find_bar::FIND_PREVIOUS, target, ui.clone());
    } else {
        ui.find.open(tab);
    }
}

/// Self-test hook: treat loopback as an ordinary site for HTTPS-first (see `HttpsFirst`).
pub(crate) fn test_https_loopback(on: bool) {
    https().borrow_mut().set_loopback_for_test(on);
}

fn https() -> Shared {
    HTTPS.with(|h| h.clone())
}

fn browser_for(cx: &AppContext) -> Option<Rc<Browser>> {
    windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx))
}

/// The page of tab `tab` in `cx`'s window.
fn page_of(cx: &AppContext, tab: Uuid) -> Option<Rc<WebKitPage>> {
    browser_for(cx)?.pages.borrow().get(tab)
}

fn shown_page(cx: &AppContext) -> Option<Rc<WebKitPage>> {
    browser_for(cx)?.shown_page()
}

/// Reads the protection settings into the shared HTTPS-first state.
fn refresh_options(cx: &AppContext) {
    let (k, s) = (keys(), cx.settings.borrow());
    https().borrow_mut().set_options(s.get(&k.https_first), s.get(&k.warn_http));
}

/// Applies the fingerprinting setting to every page of every window.
fn apply_fingerprint_everywhere(cx: &AppContext) {
    let on = cx.settings.borrow().get(&keys().fingerprint);
    for b in windows() {
        let pages = b.pages.borrow();
        for id in pages.ids() {
            if let Some(p) = pages.get(id) {
                p.set_fingerprint_protection(on);
            }
        }
    }
}

/// A sheet asking whether to load `url` over plain http, with the safe button first. Continue
/// loads the page and stops the warnings for that host this session.
fn http_sheet(window_id: u64, tab: Uuid, url: &Url, title: &str, detail: &str, buttons: [&str; 2]) {
    let Some(b) = crate::features::window::find(window_id) else { return };
    let alert = NSAlert::new(b.cx.mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(detail));
    // The first button is the default: the safe one.
    for t in buttons {
        alert.addButtonWithTitle(&NSString::from_str(t));
    }
    let url = url.clone();
    let handler = RcBlock::new(move |response: isize| {
        if response != NSAlertSecondButtonReturn {
            return;
        }
        let Some(b) = crate::features::window::find(window_id) else { return };
        if let Some(host) = url.host_str() {
            https().borrow_mut().trust_http(host);
        }
        // Not inside the `if let`: its borrow of the pages would last through `load`, whose
        // events borrow them again.
        let page = b.pages.borrow().get(tab);
        if let Some(page) = page {
            page.load(&url);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(
        &crate::features::window::sheet::window_for(&b.window),
        Some(&handler),
    );
}

/// "This page isn't encrypted. Continue?" (the Warn setting, for a host without an https twin).
fn warn_sheet(window_id: u64, tab: Uuid, url: &Url) {
    http_sheet(window_id, tab, url, protections::WARN_TITLE, protections::WARN_DETAIL, protections::WARN_BUTTONS);
}

/// The https try failed: say so and offer plain http.
fn fallback_sheet(window_id: u64, tab: Uuid, url: &Url) {
    let detail = protections::fallback_detail(url.host_str().unwrap_or("this site"));
    http_sheet(window_id, tab, url, protections::FALLBACK_TITLE, &detail, protections::FALLBACK_BUTTONS);
}

impl Feature for Privacy {
    fn register_settings(&self, settings: &mut Settings) {
        let _ = KEYS.set(register(settings));
        tools::register(settings);
        web_prefs::register(settings);
    }

    fn install(&self, cx: &AppContext) {
        tools::install_menu_handler();
        refresh_options(cx);
        ZOOM.with(|z| {
            let mut z = z.borrow_mut();
            let store = z.get_or_insert_with(|| ZoomStore::open(&cx.data_dir.join("zoom.json")));
            store.set_default(cx.settings.borrow().get(&keys().zoom_default));
        });
        if let Some(b) = browser_for(cx) {
            let ui = WindowUi {
                error: error_page::ErrorUi::new(cx, b.id),
                blocked: blocked_page::BlockedUi::new(cx, b.id),
                find: find_bar::FindUi::new(cx, b.id), zoom: zoom_popup::ZoomUi::new(cx.mtm, b.id),
                share: share::ShareUi::new(cx.mtm, b.id),
                nav: nav_menu::NavUi::new(cx.mtm, b.id),
            };
            ui.nav.attach(&b);
            UI.with(|u| u.borrow_mut().insert(b.id, Rc::new(ui)));
        }
        // The Settings window is one per app: contribute the tables once.
        if !CONTRIBUTED.with(|c| c.replace(true)) {
            use crate::features::settings_ui::contribute;
            contribute(Tab::Privacy, Box::new(|cx| cookie_view::body(cx.mtm, cookie_view::Mode::Cookies)));
            contribute(Tab::Privacy, Box::new(|cx| cache_view::view(cx.mtm)));
            contribute(Tab::AdBlocker, Box::new(adlists::body));
        }
    }

    fn overlays(&self, cx: &AppContext) -> Vec<Retained<NSView>> {
        // Back to front: the error and blocked pages cover the page, the find bar floats over both.
        ui_for(cx)
            .map(|ui| {
                vec![
                    ui.error.notice.view.clone(),
                    ui.blocked.notice.view.clone(),
                    Retained::into_super(ui.find.container.clone()),
                ]
            })
            .unwrap_or_default()
    }

    fn toolbar_items(&self, cx: &AppContext) -> Vec<(&'static str, Retained<NSView>)> {
        ui_for(cx)
            .map(|ui| {
                vec![
                    ("onyx.zoom", Retained::into_super(Retained::into_super(ui.zoom.button.clone()))),
                    ("onyx.share", Retained::into_super(Retained::into_super(ui.share.button.clone()))),
                ]
            })
            .unwrap_or_default()
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        let cmd = NSEventModifierFlags::Command;
        let mut items: Vec<MenuItem> = find_bar::SHORTCUTS
            .iter()
            .map(|&(action, title, key, shift)| MenuItem {
                menu: "Edit",
                title: title.to_owned(),
                key: key.to_owned(),
                modifiers: if shift { cmd | NSEventModifierFlags::Shift } else { cmd },
                action,
            })
            .collect();
        items.extend(capture::MENU.iter().map(|&(action, title, key, _)| MenuItem {
            menu: "File",
            title: title.to_owned(),
            key: key.to_owned(),
            modifiers: if key.is_empty() { NSEventModifierFlags::empty() } else { cmd },
            action,
        }));
        items.extend([(nav_menu::SHOW_BACK, "Show back history"), (nav_menu::SHOW_FORWARD, "Show forward history")].map(|(action, title)| MenuItem {
            menu: "Navigate",
            title: title.to_owned(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action,
        }));
        items.extend(zoom_popup::SHORTCUTS.iter().map(|&(action, title, key)| MenuItem {
            menu: "View",
            title: title.to_owned(),
            key: key.to_owned(),
            modifiers: cmd,
            action,
        }));
        items.extend(tools::menu_items());
        items.extend(menu::menu_spec().into_iter().map(|s| MenuItem {
            menu: menu::MENU,
            title: s.title.to_owned(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action: s.action,
        }));
        items
    }

    fn on_event(&self, cx: &AppContext, event: &NSEvent) -> bool {
        // Esc closes the find bar even when the page, not the bar's field, has focus.
        const ESC: u16 = 53;
        let is_esc = event.r#type() == NSEventType::KeyDown && event.keyCode() == ESC;
        let open = is_esc && ui_for(cx).is_some_and(|ui| ui.find.is_open());
        let ours = open && event.window(cx.mtm).is_some_and(|w| std::ptr::eq(&*w, &*cx.window));
        if ours {
            crate::features::dispatch_action(cx, find_bar::FIND_CLOSE);
        }
        ours
    }

    fn on_controller_event(&self, cx: &AppContext, event: &onyx_browser::Event) {
        let onyx_browser::Event::SelectionChanged(selected) = event else { return };
        let Some(ui) = ui_for(cx) else { return };
        if ui.find.session.borrow_mut().on_tab_changed(*selected) {
            ui.find.hide();
        }
        ui.error.refresh(*selected);
        ui.blocked.refresh(*selected);
        ui.share.refresh(shown_page(cx).and_then(|p| p.current_url()).as_ref());
        if let Some(p) = shown_page(cx) {
            let default = with_zoom(|z| z.default_level()).unwrap_or(1.0);
            ui.zoom.refresh(p.zoom(), default);
        }
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action.starts_with("settings.changed:adblock.list.") {
            crate::features::security::protection::lists_changed(
                cx.mtm,
                &cx.data_dir,
                &onyx_security::keys::disabled_lists(&cx.settings.borrow()),
            );
            adlists::refresh();
            return false;
        }
        if action.starts_with("settings.changed:page.") || action.starts_with("settings.changed:privacy.do_not_track") || action.starts_with("settings.changed:privacy.global_privacy_control") {
            tools::apply_everywhere(cx);
            web_prefs::apply_everywhere(cx);
            return false;
        }
        if action == page_files::SAVE_PAGE || action == page_files::VIEW_SOURCE {
            if let Some(b) = browser_for(cx) {
                if action == page_files::SAVE_PAGE {
                    page_files::save_page(&b);
                } else {
                    page_files::view_source(&b);
                }
            }
            return true;
        }
        if action == region::REGION {
            if let Some(b) = browser_for(cx) {
                region::start(&b);
            }
            return true;
        }
        if action == reader::READER {
            if let Some(b) = browser_for(cx) {
                reader::toggle(&b);
            }
            return true;
        }
        if action == tools::FIND_SELECTION {
            tools::find_selection(cx);
            return true;
        }
        if action == "settings.changed:zoom.default" {
            let d = cx.settings.borrow().get(&keys().zoom_default);
            with_zoom(|z| z.set_default(d));
            return false;
        }
        if let Some(which) = capture::capture_for(action) {
            if let Some(b) = browser_for(cx) {
                capture::run(&b, which);
            }
            return true;
        }
        if let Some(offset) = nav_menu::go_offset(action) {
            if let Some(p) = shown_page(cx) {
                p.go_to(offset);
            }
            return true;
        }
        if action == nav_menu::SHOW_BACK || action == nav_menu::SHOW_FORWARD {
            if let Some(b) = browser_for(cx) {
                let dir = if action == nav_menu::SHOW_BACK { onyx_privacy::nav_menu::Dir::Back } else { onyx_privacy::nav_menu::Dir::Forward };
                nav_menu::popup(&b, dir);
            }
            return true;
        }
        if let Some(handled) = notice_action(cx, action) {
            return handled;
        }
        match action {
            find_bar::FIND | find_bar::FIND_NEXT | find_bar::FIND_PREVIOUS | find_bar::FIND_CLOSE => {
                find_action(cx, action);
                return true;
            }
            zoom_popup::ZOOM_IN | zoom_popup::ZOOM_OUT | zoom_popup::ZOOM_RESET => {
                zoom_action(
                    cx,
                    match action {
                        zoom_popup::ZOOM_IN => Change::In,
                        zoom_popup::ZOOM_OUT => Change::Out,
                        _ => Change::Reset,
                    },
                );
                return true;
            }
            zoom_popup::ZOOM_POPOVER => {
                if let Some(ui) = ui_for(cx) {
                    ui.zoom.toggle_popover();
                }
                return true;
            }
            _ => {}
        }
        if action.starts_with("settings.changed:privacy.") {
            refresh_options(cx);
            apply_fingerprint_everywhere(cx);
            return false;
        }
        // The menu seam has no validation hook, so a disabled item says why when chosen.
        if let Some(spec) = menu::menu_spec().into_iter().find(|s| s.action == action) {
            let site = browser_for(cx).and_then(|b| clear_ui::current_site(&b));
            let fingerprint = onyx_engine_webkit::caps::auth::fingerprint_protection_available()
                && cx.settings.borrow().get(&keys().fingerprint);
            if !menu::enabled(&spec, site.as_deref(), fingerprint) {
                if let Some(b) = browser_for(cx) {
                    b.toast(match spec.needs {
                        menu::Needs::Fingerprint => "Fingerprinting protection isn't on for this page.",
                        _ => "Open a website first.",
                    });
                }
                return true;
            }
        }
        if action == menu::RELOAD_STANDARD {
            if let Some(p) = shown_page(cx) {
                p.reload_without_fingerprint_protection();
            }
            return true;
        }
        let Some((id, every)) = menu::parse_clear(action) else { return false };
        let Some(b) = browser_for(cx) else { return true };
        let site = clear_ui::current_site(&b);
        let Some(scope) = ClearScope::parse(id, site.as_deref()) else {
            b.toast("Open a website first.");
            return true;
        };
        let choice = if every { StoreChoice::EveryProfile } else { StoreChoice::CurrentProfile };
        let reload = scope == ClearScope::CookiesAndRefresh;
        let page = shown_page(cx);
        clear_ui::run(
            &b,
            scope,
            choice,
            Box::new(move |_| {
                if let (true, Some(p)) = (reload, page) {
                    p.reload();
                }
            }),
        );
        true
    }

    fn page_created(&self, cx: &AppContext, tab: Uuid, page: &WebKitPage) {
        let Some(b) = browser_for(cx) else { return };
        let window_id = b.id;
        // Wrap the host the security feature set (features run in order, security first).
        let host = HttpsHost {
            inner: page.host(),
            state: https(),
            warn: Rc::new(move |url| warn_sheet(window_id, tab, url)),
            agent: Rc::new(move |url| {
                if let Some(b) = crate::features::window::find(window_id)
                    && let Some(p) = b.pages.borrow().get(tab)
                {
                    web_prefs::apply_agent(&b.cx, &p, url);
                }
            }),
        };
        page.set_host(Rc::new(host));
        page.set_fingerprint_protection(cx.settings.borrow().get(&keys().fingerprint));
        tools::page_created(cx, tab, page);
        web_prefs::page_created(cx, tab, page);
        let private = is_private(cx);
        page.set_auth_host(Rc::new(auth_sheet::SheetAuth {
            window: window_id,
            private,
            // A profile's logins stay in that profile; a private window saves none at all.
            profile: Box::new(move || {
                crate::features::window::find(window_id)
                    .filter(|_| !private)
                    .map(|b| {
                        let c = b.controller.borrow();
                        let tree = c.tree();
                        let space = tree.space_id_of(tab).unwrap_or_else(|| c.current_space());
                        tree.store_of(space).unwrap_or(space)
                    })
                    .unwrap_or_default()
            }),
            remember_default: Box::new(|| {
                crate::context::context().is_some_and(|cx| cx.settings.borrow().get(&keys().remember_basic_auth))
            }),
            store: KEYCHAIN.with(|k| k.clone()),
            warn: Rc::new(move || {
                // Once per run: a missing or locked Keychain would otherwise nag.
                if !KEYCHAIN_WARNED.with(|w| w.replace(true))
                    && let Some(b) = crate::features::window::find(window_id)
                {
                    b.toast("Couldn't save to Keychain.");
                }
            }),
        }));
    }

    fn on_quit(&self, cx: &AppContext) {
        web_prefs::clear_on_quit(cx);
    }

    fn on_tab_closed(&self, _cx: &AppContext, tab: Uuid) {
        tools::on_tab_closed(tab);
        web_prefs::on_tab_closed(tab);
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        match event {
            PageEvent::LoadFailed { url, reason } => {
                // An https try that failed: the page shows why, and a sheet offers plain http.
                // Only a TLS failure or a refused secure port offers plain http; offline, DNS and
                // timeout errors just show the error page.
                let tls = page_of(cx, tab)
                    .and_then(|p| p.last_load_error())
                    .is_some_and(|(domain, code)| protections::offers_http(&domain, code));
                if let (Some(failed), Some(b)) = (url, browser_for(cx)) {
                    if tls {
                        if let Some(http) = protections::failed_upgrade(&https(), failed) {
                            fallback_sheet(b.id, tab, &http);
                        }
                    } else if let Some(host) = failed.host_str() {
                        // Not the site's doing: it stays upgradable and is not marked failed.
                        https().borrow_mut().upgrade_ok(host);
                    }
                }
                show_failure(cx, tab, url.clone(), reason);
            }
            PageEvent::LoadStarted => clear_failure(cx, tab),
            PageEvent::UrlChanged(url) => {
                if cx.controller.borrow().selected() == Some(tab)
                    && let Some(ui) = ui_for(cx)
                {
                    ui.share.refresh(Some(url));
                }
                if let Some(page) = page_of(cx, tab) {
                    apply_zoom(cx, tab, &page);
                    tools::on_url(cx, &page, url);
                }
                if let Some(ui) = ui_for(cx)
                    && ui.find.session.borrow_mut().on_navigation(tab)
                {
                    ui.find.hide();
                }
            }
            PageEvent::LoadFinished => {
                clear_failure(cx, tab);
                let host = page_of(cx, tab)
                    .and_then(|p| p.current_url())
                    .and_then(|u| u.host_str().map(str::to_owned));
                if let Some(h) = host {
                    https().borrow_mut().upgrade_ok(&h);
                    reader::auto_open(cx, tab, &h);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_keys_registered_with_defaults() {
        let mut r = Settings::default();
        // The keys the security feature registers must not clash with ours.
        onyx_security::keys::register(&mut r);
        let k = register(&mut r);
        assert!(r.get(&k.https_first) && !r.get(&k.warn_http) && r.get(&k.fingerprint));
        assert!(!r.get(&k.remember_basic_auth));
        assert_eq!(r.get(&k.zoom_default), 1.0);
        assert_eq!(r.entries().len(), 5 + 6 + 5);
        for key in ["privacy.https_first", "privacy.warn_http", "privacy.remember_basic_auth", "zoom.default"] {
            assert_eq!(r.info(key).tab, Tab::Privacy, "{key}");
        }
    }

    #[test]
    fn keys_are_searchable() {
        let mut r = Settings::default();
        register(&mut r);
        assert!(r.search("https").contains(&"privacy.https_first"));
        assert!(r.search("zoom").contains(&"zoom.default"));
    }
}
