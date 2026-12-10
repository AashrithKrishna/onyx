//! Step 13b: Boosts, Zap, site tweaks, social save and routing, on the `onyx-tweaks` crate.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-13.md` (Tasks 9 to 12).
//!
//! Every page gets a [`injector::TweakHost`] around its host (set after the security host, so
//! `boosts` stays after `security` in `features!`). A main-frame navigation installs the user
//! scripts for its URL before it commits.

pub mod editor;
pub mod editor_controls;
pub mod fn_target;
pub mod injector;
pub mod picker;
pub mod routing;
pub mod share_file;
pub mod social_save;
pub mod sponsorblock;
pub mod tweaks_page;
pub mod zap;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use objc2_app_kit::NSEventModifierFlags;
use onyx_engine::PageView;
use onyx_engine_webkit::{TweakScripts, WebKitPage};
use onyx_settings::Registry as Settings;
use onyx_tweaks::keys::{TweakKeys, register};
use onyx_tweaks::store::BoostStore;
use onyx_tweaks::tweakset::TweakSettings;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::{Feature, MenuItem};
use crate::features::window::{find, for_context, windows};

/// The content world the picker and its message handler live in. Boost scripts run in another
/// world with no handlers.
pub const PICKER_WORLD: &str = "OnyxBoostPicker";
/// The one message handler Boost code talks to the app through.
pub const HANDLER: &str = "onyxTweaks";

const NEW: &str = "boosts.new";
const ZAP: &str = "boosts.zap";
const SWITCH_BACK: &str = "routing.switch_back";

pub struct Boosts;

pub static FEATURE: Boosts = Boosts;

static KEYS: OnceLock<TweakKeys> = OnceLock::new();

thread_local! {
    static STORE: RefCell<Option<Rc<RefCell<BoostStore>>>> = const { RefCell::new(None) };
    /// Each live tab's script table, so a setting change can re-inject the shown page.
    static TABS: RefCell<HashMap<Uuid, TweakScripts>> = RefCell::default();
}

/// The Boost store, shared by every window (opened on first use).
pub fn store(cx: &AppContext) -> Rc<RefCell<BoostStore>> {
    STORE.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| {
                Rc::new(RefCell::new(BoostStore::open(cx.data_dir.join("boosts.json"))))
            })
            .clone()
    })
}

pub fn keys() -> &'static TweakKeys {
    KEYS.get().expect("tweak settings are registered before install")
}

/// What window `id` injects with: its settings and the shared Boosts.
struct WindowSource {
    window: u64,
}

impl injector::Source for WindowSource {
    fn settings(&self) -> (TweakSettings, bool, bool) {
        let Some(b) = find(self.window) else {
            return (TweakSettings::default(), false, false);
        };
        let settings = b.cx.settings.borrow();
        let mut s = keys().read(&settings);
        s.boosts = store(&b.cx).borrow().boosts().to_vec();
        s.lighter.embed_test_mode = crate::features::self_test::instant();
        let private = b.cx.controller.borrow().is_private();
        (s, settings.get(&keys().boosts_enabled), private)
    }
}

/// Routing's view of one window.
struct BrowserEnv(Rc<crate::features::window::Browser>);

impl routing::Env for BrowserEnv {
    fn current_space(&self) -> Uuid {
        self.0.controller.borrow().current_space()
    }
    fn space_name(&self, space: Uuid) -> String {
        let c = self.0.controller.borrow();
        c.tree().space(space).map(|s| s.name.clone()).unwrap_or_default()
    }
    fn switch_space(&self, space: Uuid) {
        if let Err(e) = self.0.controller.borrow_mut().switch_space(space) {
            eprintln!("onyx: couldn't switch space: {e}");
        }
    }
    fn new_tab(&self, url: &url::Url) {
        self.0.open_tab(url.clone());
    }
    fn toast(&self, text: &str) {
        self.0.toast(text);
    }
}

fn live_spaces(b: &crate::features::window::Browser) -> std::collections::HashSet<Uuid> {
    let c = b.controller.borrow();
    c.tree().ordered_spaces().iter().map(|s| s.id).collect()
}

/// The save button's download goes through the page, like any other.
struct PageDownloader(Rc<WebKitPage>);

impl social_save::Downloader for PageDownloader {
    fn download(&self, url: &url::Url) {
        social_save::expect(url);
        self.0.download_url(url);
    }
}

fn save_media(window: u64, tab: Uuid, body: &str) {
    let Some(b) = find(window) else { return };
    let Some(page) = b.pages.borrow().get(tab) else { return };
    let Some(url) = page.current_url() else { return };
    let sites = keys_sites(&b.cx);
    social_save::handle(body, &url, &sites, &PageDownloader(page));
}

fn keys_sites(cx: &AppContext) -> Vec<String> {
    cx.settings.borrow().get(&keys().social_sites)
}

/// Installs the scripts for the shown page's current URL again, and updates its live style.
fn reinject(cx: &AppContext) {
    let Some(b) = for_context(cx) else { return };
    let (Some(tab), Some(page)) = (b.shown(), b.shown_page()) else {
        return;
    };
    let Some(scripts) = TABS.with(|t| t.borrow().get(&tab).cloned()) else {
        return;
    };
    let Some(url) = page.current_url() else { return };
    let (s, enabled, private) = injector::Source::settings(&WindowSource { window: b.id });
    let set = injector::compute(&url, &s, enabled, private);
    let specs: Vec<_> = set.injections.iter().map(injector::spec_for).collect();
    scripts.set(&specs);
    // The page is already showing: update its Boost style now. Scripts wait for the next load
    // (running one twice could do harm).
    let live = match set.injections.iter().find(|i| i.id == "boost-style") {
        Some(i) => injector::style_script(&i.source),
        None => injector::STYLE_REMOVE.to_string(),
    };
    page.eval_in_world(&live, Some(injector::STYLE_WORLD), Box::new(|_| {}));
}

impl Feature for Boosts {
    fn register_settings(&self, settings: &mut Settings) {
        let _ = KEYS.set(register(settings));
    }

    fn install(&self, cx: &AppContext) {
        if let Some(b) = for_context(cx) {
            picker::install_bar(b.id, cx.mtm, &cx.content);
        }
        if crate::features::settings_ui::is_main(cx) {
            crate::features::settings_ui::contribute(
                onyx_settings::Tab::Tweaks,
                Box::new(tweaks_page::body),
            );
        }
    }

    fn page_created(&self, cx: &AppContext, tab: Uuid, page: &WebKitPage) {
        let Some(b) = for_context(cx) else { return };
        let scripts = page.tweak_scripts();
        TABS.with(|t| {
            let mut t = t.borrow_mut();
            // Forget tabs that no window has any more.
            t.retain(|id, _| windows().iter().any(|w| w.pages.borrow().get(*id).is_some()));
            t.insert(tab, scripts.clone());
        });
        let window = b.id;
        page.install_message_handler(
            HANDLER,
            PICKER_WORLD,
            Rc::new(move |host| picker::host_ok(window, tab, host)),
            Rc::new(move |body| picker::on_message(window, tab, &body)),
        );
        page.install_message_handler(
            social_save::HANDLER,
            social_save::WORLD,
            Rc::new(|_| true),
            Rc::new(move |body| save_media(window, tab, &body)),
        );
        page.install_message_handler(
            onyx_tweaks::sponsorblock::HANDLER,
            onyx_tweaks::sponsorblock::WORLD,
            Rc::new(onyx_tweaks::sponsorblock::is_youtube_host),
            Rc::new(move |body| sponsorblock::on_message(window, tab, &body)),
        );
        page.set_host(Rc::new(injector::TweakHost {
            inner: page.current_host(),
            scripts,
            source: Rc::new(WindowSource { window: b.id }),
            redirect: injector::OnceRedirect::default(),
            window,
        }));
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        let item = |title: &str, key: &str, mods: NSEventModifierFlags, action| MenuItem {
            menu: "Navigate",
            title: title.into(),
            key: key.into(),
            modifiers: mods,
            action,
        };
        vec![
            item(
                "New Boost for this site",
                "b",
                NSEventModifierFlags::Command | NSEventModifierFlags::Option,
                NEW,
            ),
            item("Zap elements", "", NSEventModifierFlags::empty(), ZAP),
            item("Switch back", "", NSEventModifierFlags::empty(), SWITCH_BACK),
        ]
    }

    fn on_new_tab_request(&self, cx: &AppContext, url: &url::Url) -> bool {
        let Some(b) = for_context(cx) else {
            return false;
        };
        let table = routing::load(&cx.data_dir);
        if table.rules.is_empty() {
            return false;
        }
        let private = cx.controller.borrow().is_private();
        let current = cx.controller.borrow().current_space();
        let Some(to) = routing::target(&table, url, current, cx.controller.borrow().recent_space(), &live_spaces(&b), private) else {
            return false;
        };
        routing::open_in(&BrowserEnv(b), url, to);
        true
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        match action {
            NEW => editor::new_for_page(cx),
            ZAP => {
                // Zap needs a Boost to hold the zaps: open the editor on the page's, then pick.
                editor::new_for_page(cx);
                if let (Some(b), Some(ed)) = (for_context(cx), editor::current()) {
                    picker::start(b.id, ed.boost(), zap::Kind::Zap);
                }
            }
            SWITCH_BACK => {
                if let Some(b) = for_context(cx) {
                    let live = live_spaces(&b);
                    routing::switch_back(&BrowserEnv(b), &live);
                }
            }
            a if injector::is_tweak_change(a) => reinject(cx),
            _ => return false,
        }
        true
    }
}
