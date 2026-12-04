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
pub mod share_file;
pub mod zap;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2_app_kit::{NSEventModifierFlags, NSView};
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
        let window = b.id;
        page.install_message_handler(
            HANDLER,
            PICKER_WORLD,
            Rc::new(move |host| picker::host_ok(window, tab, host)),
            Rc::new(move |body| picker::on_message(window, tab, &body)),
        );
        page.set_host(Rc::new(injector::TweakHost {
            inner: page.current_host(),
            scripts,
            source: Rc::new(WindowSource { window: b.id }),
            redirect: injector::OnceRedirect::default(),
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
        ]
    }

    fn overlays(&self, cx: &AppContext) -> Vec<Retained<NSView>> {
        for_context(cx)
            .map(|b| vec![picker::bar_view(b.id, cx.mtm)])
            .unwrap_or_default()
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
            a if injector::is_tweak_change(a) => reinject(cx),
            _ => return false,
        }
        true
    }
}
