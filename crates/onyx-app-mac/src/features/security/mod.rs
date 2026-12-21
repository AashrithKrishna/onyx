//! Step 7: ad blocker wiring and the security surface.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-7.md`.
//!
//! Every page, in every profile, space and private window, gets the shared rule lists and a
//! [`host::TabHost`]. Certificate errors show [`interstitial::Interstitial`] over the page;
//! camera, microphone and risky downloads ask through [`prompts`]; "Site settings…" opens
//! [`site_settings`].

pub mod host;
pub mod interstitial;
pub mod prompts;
pub mod protection;
pub mod site_settings;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

use objc2_app_kit::NSEventModifierFlags;
use onyx_browser::Event;
use onyx_engine::{CertErrorKind, PageEvent, PageView};
use onyx_engine_webkit::WebKitPage;
use onyx_security::certs::interstitial_copy;
use onyx_security::keys::{Keys, register};
use onyx_security::nav::{NavPolicy, NavSettings};
use onyx_security::permissions::{SitePermission, site_key};
use onyx_settings::Registry as Settings;
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::{Browser, find, windows};
use crate::features::{Feature, MenuItem};
use host::{Env, Scope, Shield, TabHost};
use interstitial::Interstitial;
use prompts::CaptureAnswer;
use protection::protection;
use site_settings::SiteState;

pub struct Security;

pub static FEATURE: Security = Security;

static KEYS: OnceLock<Keys> = OnceLock::new();

const SITE_SETTINGS: &str = "security.site_settings";

/// One window's part: its interstitial and the certificate errors of its tabs.
struct WindowState {
    id: u64,
    scope: Scope,
    persist: bool,
    env: Rc<dyn Env>,
    interstitial: Interstitial,
    cert_errors: RefCell<HashMap<Uuid, (Url, CertErrorKind)>>,
}

thread_local! {
    static SHIELD: RefCell<Option<Rc<Shield>>> = const { RefCell::new(None) };
    static WINDOWS: RefCell<HashMap<u64, Rc<WindowState>>> = RefCell::default();
}

pub(crate) fn shield() -> Option<Rc<Shield>> {
    SHIELD.with(|s| s.borrow().clone())
}

fn browser_for(cx: &AppContext) -> Option<Rc<Browser>> {
    windows().into_iter().find(|b| std::ptr::eq(&*b.cx, cx))
}

fn state_for(cx: &AppContext) -> Option<Rc<WindowState>> {
    let id = browser_for(cx)?.id;
    WINDOWS.with(|w| w.borrow().get(&id).cloned())
}

/// The settings `nav_settings` reads.
fn is_nav_key(key: &str) -> bool {
    matches!(
        key,
        "adblock.enabled"
            | "adblock.allowlist"
            | "page.lighter_sites"
            | "page.lighter_off_sites"
            | "memory.saving_level"
            | "privacy.strip_tracking_params"
            | "privacy.skip_redirects"
    )
}

/// The saved autoplay choice as the engine's policy.
fn autoplay_default(s: &Settings) -> onyx_engine::Autoplay {
    match s.value_json("privacy.autoplay_default").and_then(|v| v.as_str().map(str::to_owned)).as_deref() {
        Some("no_sound") => onyx_engine::Autoplay::StopMediaWithSound,
        Some("never") => onyx_engine::Autoplay::Never,
        _ => onyx_engine::Autoplay::AllowAll,
    }
}

/// Gives sites with no answer of their own the Settings choice (the next page load uses it).
fn sync_autoplay(cx: &AppContext) {
    if let Some(shield) = shield() {
        shield.perms.borrow_mut().set_default_autoplay(autoplay_default(&cx.settings.borrow()));
    }
}

fn nav_settings(s: &Settings) -> NavSettings {
    let k = KEYS.get().expect("security settings are registered before install");
    NavSettings {
        strip_params: s.get(&k.strip_tracking_params),
        skip_redirects: s.get(&k.skip_redirects),
        blocking: s.get(&k.adblock_enabled),
        allowlist: s.get(&k.adblock_allowlist),
        lighter: s.get(&k.lighter_sites),
        auto_lighter: s.value_json("memory.saving_level").and_then(|v| v.as_str().map(str::to_owned)).as_deref() == Some("maximum"),
        lighter_off: s.get(&k.lighter_off_sites),
    }
}

/// The window side of every tab's host.
struct WindowEnv {
    id: u64,
    data_dir: PathBuf,
    started: Instant,
}

impl Env for WindowEnv {
    fn selected_tab(&self) -> Option<Uuid> {
        find(self.id).and_then(|b| b.controller.borrow().selected())
    }
    fn ask_capture(&self, title: &str, detail: &str, reply: Box<dyn FnOnce(CaptureAnswer)>) {
        match find(self.id) {
            Some(b) => prompts::ask_capture(&crate::features::window::sheet::window_for(&b.window), title, detail, reply),
            None => reply(CaptureAnswer {
                allow: false,
                remember: false,
            }),
        }
    }
    fn confirm_download(&self, title: &str, detail: &str, reply: Box<dyn FnOnce(bool)>) {
        match find(self.id) {
            Some(b) => prompts::confirm_download(&crate::features::window::sheet::window_for(&b.window), title, detail, reply),
            None => reply(false),
        }
    }
    fn allow_more_downloads(&self, host: &str, reply: Box<dyn FnOnce(bool)>) {
        match find(self.id) {
            Some(b) => prompts::allow_more_downloads(&crate::features::window::sheet::window_for(&b.window), host, reply),
            None => reply(false),
        }
    }
    fn downloads_dir(&self) -> PathBuf {
        match find(self.id) {
            Some(b) => crate::features::options::downloads_dir(&b.cx),
            None => crate::features::options::model::default_downloads(&self.data_dir),
        }
    }
    fn choose_destination(
        &self,
        file: &str,
        dir: &Path,
        reply: Box<dyn FnOnce(Option<PathBuf>)>,
    ) {
        match find(self.id) {
            Some(b) if crate::features::options::ask_where_to_save(&b.cx) => {
                prompts::choose_destination(&crate::features::window::sheet::window_for(&b.window), file, dir, reply)
            }
            _ => reply(Some(onyx_security::downloads::unique_destination(file, dir))),
        }
    }
    fn handoff_download(
        &self,
        req: &onyx_engine::DownloadRequest,
        sanitized_name: &str,
        dir: &Path,
        private: bool,
        reply: Box<dyn FnOnce(bool)>,
    ) {
        crate::features::downloads::external::try_handoff(
            self.id,
            req,
            sanitized_name,
            dir,
            private,
            reply,
        );
    }
    fn fast_download(
        &self,
        req: &onyx_engine::DownloadRequest,
        path: &Path,
        private: bool,
        done: Box<dyn FnOnce(Result<std::path::PathBuf, String>)>,
        reply: Box<dyn FnOnce(bool)>,
    ) {
        crate::features::downloads::fast::try_fast(req, path, private, done, reply);
    }
    fn notify(&self, text: &str) {
        if let Some(b) = find(self.id) {
            b.toast(text);
        }
    }
    fn cosmetic(&self, url: &Url, reply: Box<dyn FnOnce(Option<String>)>) {
        match find(self.id) {
            Some(b) => protection(b.cx.mtm, &self.data_dir).cosmetic_script(url, reply),
            None => reply(None),
        }
    }
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
}

fn technical_line(kind: CertErrorKind, url: &Url) -> String {
    let what = match kind {
        CertErrorKind::Untrusted => "not trusted",
        CertErrorKind::UnknownRoot => "issued by an unknown authority",
        CertErrorKind::Expired => "expired",
        CertErrorKind::NotYetValid => "not valid yet",
    };
    let host = url.host_str().unwrap_or_default();
    let port = url.port_or_known_default().unwrap_or(443);
    format!("The certificate for {host}:{port} is {what}.")
}

impl WindowState {
    /// Shows the interstitial if `tab` is selected and has a certificate error, else hides it.
    fn refresh(self: &Rc<Self>, tab: Option<Uuid>) {
        let error = tab.and_then(|t| Some((t, self.cert_errors.borrow().get(&t)?.clone())));
        let (Some((tab, (url, kind))), Some(shield)) = (error, shield()) else {
            return self.interstitial.hide();
        };
        let host = url.host_str().unwrap_or_default().to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        let copy = interstitial_copy(kind, &host, shield.can_bypass(&host));
        let (me, me2) = (self.clone(), self.clone());
        self.interstitial.show(
            copy,
            &technical_line(kind, &url),
            Box::new(move || {
                me.cert_errors.borrow_mut().remove(&tab);
                me.interstitial.hide();
                let page = find(me.id).and_then(|b| b.pages.borrow().get(tab));
                if let Some(page) = page {
                    // SAFETY: property getter on the main thread.
                    if unsafe { page.web_view().canGoBack() } {
                        page.go_back();
                    } else if let Ok(blank) = Url::parse("about:blank") {
                        page.load(&blank);
                    }
                }
            }),
            Box::new(move || {
                shield.allow_cert(me2.scope, &host, port);
                me2.cert_errors.borrow_mut().remove(&tab);
                me2.interstitial.hide();
                let page = find(me2.id).and_then(|b| b.pages.borrow().get(tab));
                if let Some(page) = page {
                    page.reload_after_exception();
                }
            }),
        );
    }
}

/// `list` with `host` (normalised like every site key) added once.
pub(crate) fn allowlist_with(mut list: Vec<String>, host: &str) -> Vec<String> {
    let host = site_key(host);
    if !list.contains(&host) {
        list.push(host);
    }
    list
}

/// Turns the ad blocker off for `host` and saves it (the blocked page's "Allow this site").
pub(crate) fn allow_site(cx: &AppContext, host: &str) {
    let (Some(k), Some(shield)) = (KEYS.get(), shield()) else { return };
    {
        let mut settings = cx.settings.borrow_mut();
        let list = allowlist_with(settings.get(&k.adblock_allowlist), host);
        settings.set(&k.adblock_allowlist, list);
    }
    // A private window's choice lasts for the session only.
    if !cx.controller.borrow().is_private() {
        crate::features::settings_ui::commit(cx, &["adblock.allowlist"], &[]);
    }
    shield.set_nav(nav_settings(&cx.settings.borrow()));
}

/// Whether the shield opens `url` in the lighter mode now (the self-test reads it).
pub(crate) fn lighter_for(url: &Url) -> bool {
    shield().is_some_and(|s| s.lighter(url))
}

/// Whether pages of `host` open in the lighter mode now (the user's choice or the Maximum level's).
fn lighter_now(cx: &AppContext, host: &str) -> bool {
    let Ok(url) = Url::parse(&format!("https://{host}/")) else { return false };
    NavPolicy::new(nav_settings(&cx.settings.borrow())).lighter(&url)
}

/// Saves the lighter-mode choice for `host` (a private window's lasts for the session only).
fn set_lighter_for(cx: &AppContext, host: &str, on: bool) {
    let k = KEYS.get().expect("registered");
    let auto = nav_settings(&cx.settings.borrow()).auto_lighter;
    {
        let mut settings = cx.settings.borrow_mut();
        let (mut lighter, mut off) = (settings.get(&k.lighter_sites), settings.get(&k.lighter_off_sites));
        onyx_security::nav::set_lighter(&mut lighter, &mut off, host, on, auto);
        settings.set(&k.lighter_sites, lighter);
        settings.set(&k.lighter_off_sites, off);
    }
    if !cx.controller.borrow().is_private() {
        crate::features::settings_ui::commit(cx, &["page.lighter_sites", "page.lighter_off_sites"], &[]);
    }
}

/// What the padlock menu's switches show for window `cx`'s page: (host, ad blocker on, lighter
/// mode on). `None` for a page that is not on the web.
pub(crate) fn site_switches(cx: &AppContext) -> Option<(String, bool, bool)> {
    let url = browser_for(cx)?.current.borrow().clone()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = site_key(url.host_str()?);
    let allowlist = nav_settings(&cx.settings.borrow()).allowlist;
    let lighter = lighter_now(cx, &host);
    Some((host.clone(), onyx_adblock::allowlist_covering(&host, &allowlist).is_none(), lighter))
}

/// The padlock menu's "Ad blocker on this site" (`ad_blocker`) or "Lighter mode" switch: saved,
/// applied to the next load and the page reloaded.
pub(crate) fn set_site_switch(cx: &AppContext, host: &str, ad_blocker: bool, on: bool) {
    let (Some(b), Some(shield)) = (browser_for(cx), shield()) else { return };
    if ad_blocker {
        let k = KEYS.get().expect("registered");
        let mut list: Vec<String> = cx.settings.borrow().get(&k.adblock_allowlist);
        onyx_security::nav::remove_covering(&mut list, host);
        if !on {
            list.push(host.to_owned());
        }
        cx.settings.borrow_mut().set(&k.adblock_allowlist, list);
        if !cx.controller.borrow().is_private() {
            crate::features::settings_ui::commit(cx, &["adblock.allowlist"], &[]);
        }
    } else {
        set_lighter_for(cx, host, on);
    }
    shield.set_nav(nav_settings(&cx.settings.borrow()));
    if let Some(page) = b.shown_page() {
        page.reload();
    }
}

fn open_site_settings(cx: &AppContext) {
    let (Some(b), Some(state), Some(shield)) = (browser_for(cx), state_for(cx), shield()) else {
        return;
    };
    let url = b.current.borrow().clone();
    let Some(host) = url.as_ref().and_then(|u| u.host_str()).map(site_key) else {
        return crate::features::options::beep();
    };
    let allowlist = nav_settings(&cx.settings.borrow()).allowlist;
    let current = {
        let perms = shield.perms.borrow();
        SiteState {
            camera: perms.policy(&host, SitePermission::Camera),
            microphone: perms.policy(&host, SitePermission::Microphone),
            autoplay: perms.autoplay(&host),
            ad_blocking: onyx_adblock::allowlist_covering(&host, &allowlist).is_none(),
            lighter: lighter_now(cx, &host),
            popups: crate::features::privacy::tools::site_allows_popups(&b.cx, &host),
            dark: crate::features::privacy::web_prefs::site_dark(&b.cx, &host),
        }
    };
    let id = b.id;
    let title = host.clone();
    site_settings::present(
        &b.window,
        &title,
        current,
        b.cx.settings.borrow().get(&crate::features::privacy::web_prefs::keys().dark),
        Box::new(move |s| {
            let Some(b) = find(id) else { return };
            let persist = state.persist;
            {
                let mut perms = shield.perms.borrow_mut();
                // A private window never touches the saved record.
                if persist {
                    perms.reset(&host);
                }
                perms.set_policy(&host, SitePermission::Camera, s.camera, persist);
                perms.set_policy(&host, SitePermission::Microphone, s.microphone, persist);
                perms.set_autoplay(&host, s.autoplay, persist);
            }
            if persist {
                shield.flush_perms();
            }
            let k = KEYS.get().expect("registered");
            let cx = &b.cx;
            {
                let mut settings = cx.settings.borrow_mut();
                if s.ad_blocking != current.ad_blocking {
                    let mut list: Vec<String> = settings.get(&k.adblock_allowlist);
                    onyx_security::nav::remove_covering(&mut list, &host);
                    if !s.ad_blocking {
                        list.push(host.clone());
                    }
                    settings.set(&k.adblock_allowlist, list);
                }
            }
            if s.lighter != current.lighter {
                set_lighter_for(cx, &host, s.lighter);
            }
            // A private window's choice lasts for the session only.
            if persist {
                crate::features::settings_ui::commit(cx, &["adblock.allowlist"], &[]);
            }
            crate::features::privacy::tools::set_site_popups(cx, &host, s.popups);
            crate::features::privacy::web_prefs::set_site_dark(cx, &host, s.dark);
            shield.set_nav(nav_settings(&cx.settings.borrow()));
            if let Some(page) = b.shown_page() {
                page.reload();
            }
        }),
    );
}

impl Feature for Security {
    fn register_settings(&self, settings: &mut Settings) {
        let keys = register(settings);
        let _ = KEYS.set(keys);
    }

    fn install(&self, cx: &AppContext) {
        let Some(b) = browser_for(cx) else { return };
        let nav = nav_settings(&cx.settings.borrow());
        let lists = protection(cx.mtm, &cx.data_dir).lists.clone();
        lists.set_enabled(nav.blocking);
        SHIELD.with(|s| {
            let mut s = s.borrow_mut();
            match &*s {
                Some(shield) => shield.set_nav(nav),
                None => {
                    *s = Some(Rc::new(Shield::new(
                        cx.data_dir.join("site-permissions.json"),
                        nav,
                    )))
                }
            }
        });
        sync_autoplay(cx);
        let private = cx.controller.borrow().is_private();
        let state = Rc::new(WindowState {
            id: b.id,
            scope: private.then_some(b.id),
            persist: !private,
            env: Rc::new(WindowEnv {
                id: b.id,
                data_dir: cx.data_dir.clone(),
                started: Instant::now(),
            }),
            interstitial: Interstitial::new(cx.mtm),
            cert_errors: RefCell::default(),
        });
        WINDOWS.with(|w| w.borrow_mut().insert(b.id, state));
    }

    fn overlays(&self, cx: &AppContext) -> Vec<objc2::rc::Retained<objc2_app_kit::NSView>> {
        state_for(cx)
            .map(|s| vec![s.interstitial.view()])
            .unwrap_or_default()
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "Onyx",
            title: "Site settings…".into(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action: SITE_SETTINGS,
        }]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        // A change made in the Settings window reaches the navigation rules at once, not at the
        // next launch.
        if action == "settings.changed:privacy.autoplay_default" {
            sync_autoplay(cx);
            return false;
        }
        if action.strip_prefix("settings.changed:").is_some_and(is_nav_key) {
            if let Some(shield) = shield() {
                shield.set_nav(nav_settings(&cx.settings.borrow()));
            }
            return false;
        }
        if action != SITE_SETTINGS {
            return false;
        }
        open_site_settings(cx);
        true
    }

    fn page_created(&self, cx: &AppContext, tab: Uuid, page: &WebKitPage) {
        let (Some(state), Some(shield)) = (state_for(cx), shield()) else {
            return;
        };
        page.set_host(Rc::new(TabHost {
            tab,
            scope: state.scope,
            persist: state.persist,
            shield,
            env: state.env.clone(),
        }));
        page.use_rule_lists(protection(cx.mtm, &cx.data_dir).lists.clone());
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        let Some(state) = state_for(cx) else { return };
        let selected = cx.controller.borrow().selected();
        match event {
            PageEvent::CertificateError { url, kind } => {
                state
                    .cert_errors
                    .borrow_mut()
                    .insert(tab, (url.clone(), *kind));
                if selected == Some(tab) {
                    state.refresh(selected);
                }
            }
            PageEvent::LoadStarted => {
                let had = state.cert_errors.borrow_mut().remove(&tab).is_some();
                if had && selected == Some(tab) {
                    state.refresh(selected);
                }
            }
            _ => {}
        }
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        if let Event::SelectionChanged(selected) = event
            && let Some(state) = state_for(cx)
        {
            state.refresh(*selected);
            if let Some(shield) = shield() {
                shield.pump(&state.env);
            }
        }
    }

    fn on_tab_closed(&self, _cx: &AppContext, tab: Uuid) {
        if let Some(shield) = shield() {
            shield.tab_closed(tab);
        }
    }

    fn on_memory_pressure(&self, cx: &AppContext) {
        protection(cx.mtm, &cx.data_dir).drop_cosmetic();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn navigation_settings_changed_in_the_window_are_recognised() {
        for key in ["adblock.enabled", "adblock.allowlist", "privacy.strip_tracking_params", "privacy.skip_redirects"] {
            assert!(super::is_nav_key(key), "{key}");
        }
        assert!(!super::is_nav_key("adblock.lists"));
        assert!(!super::is_nav_key("privacy.https_first"));
    }

    use super::*;

    fn resource(name: &str) -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join(name),
        )
        .unwrap()
    }

    #[test]
    fn bundle_has_camera_and_microphone_strings() {
        let plist = resource("Info.plist");
        assert!(plist.contains("<key>NSCameraUsageDescription</key>"));
        assert!(plist.contains("<key>NSMicrophoneUsageDescription</key>"));
    }

    #[test]
    fn entitlements_file_lists_both_devices() {
        let e = resource("Onyx.entitlements");
        assert!(e.contains("com.apple.security.device.camera"));
        assert!(e.contains("com.apple.security.device.audio-input"));
    }

    #[test]
    fn cosmetic_marker_matches_the_engine() {
        assert_eq!(
            onyx_engine_webkit::blocking::COSMETIC_MARKER,
            onyx_adblock::CONFIG_MARKER
        );
    }

    #[test]
    fn security_keys_register_with_defaults() {
        let mut s = Settings::default();
        let k = register(&mut s);
        assert!(s.get(&k.adblock_enabled));
        assert!(s.get(&k.adblock_allowlist).is_empty());
    }

    #[test]
    fn technical_line_names_host_port_and_kind() {
        let u = Url::parse("https://a.test:8443/x").unwrap();
        assert_eq!(
            technical_line(CertErrorKind::Expired, &u),
            "The certificate for a.test:8443 is expired."
        );
    }
}
