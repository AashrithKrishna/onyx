//! Step 13b: Boosts, Zap, site tweaks, social save and routing, on the `onyx-tweaks` crate.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-13.md` (Tasks 9 to 12).
//!
//! Every page gets a [`injector::TweakHost`] around its host (set after the security host, so
//! `boosts` stays after `security` in `features!`). A main-frame navigation installs the user
//! scripts for its URL before it commits.

pub mod injector;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use onyx_engine::PageView;
use onyx_engine_webkit::{TweakScripts, WebKitPage};
use onyx_settings::Registry as Settings;
use onyx_tweaks::keys::{TweakKeys, register};
use onyx_tweaks::store::BoostStore;
use onyx_tweaks::tweakset::TweakSettings;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::Feature;
use crate::features::window::{find, for_context, windows};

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
        let private = b.cx.controller.borrow().is_private();
        (s, settings.get(&keys().boosts_enabled), private)
    }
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

    fn page_created(&self, cx: &AppContext, tab: Uuid, page: &WebKitPage) {
        let Some(b) = for_context(cx) else { return };
        let scripts = page.tweak_scripts();
        TABS.with(|t| {
            let mut t = t.borrow_mut();
            // Forget tabs that no window has any more.
            t.retain(|id, _| windows().iter().any(|w| w.pages.borrow().get(*id).is_some()));
            t.insert(tab, scripts.clone());
        });
        page.set_host(Rc::new(injector::TweakHost {
            inner: page.current_host(),
            scripts,
            source: Rc::new(WindowSource { window: b.id }),
            redirect: injector::OnceRedirect::default(),
        }));
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if injector::is_tweak_change(action) {
            reinject(cx);
        }
        false
    }
}
