//! Step 8: extensions (Bitwarden in every space).
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-8.md` (Task 8).
//!
//! Every tab's web view gets its profile store's extension controller
//! (`onyx_extensions_mac::controllers`), so an extension installed once runs in every space and
//! profile with its own storage per profile. Private windows get none unless "Extensions in
//! private windows" is on; then each gets a throwaway controller. Onyx never reads or stores
//! passwords: Bitwarden keeps its vault itself.

mod install;
pub(crate) mod manager;
mod tabs;
pub(crate) mod toolbar;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::NSView;
use objc2_web_kit::{
    WKWebExtensionAction, WKWebExtensionController, WKWebExtensionTabChangedProperties,
    WKWebExtensionWindow, WKWebViewConfiguration, WKWebsiteDataStore,
};
use onyx_browser::Event;
use onyx_engine::PageEvent;
use onyx_extensions_mac::controllers::Controllers;
use onyx_extensions_mac::port::{self, Ui};
use onyx_settings::{Key, Registry as Settings};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::Feature;
use crate::features::window::{Browser, WindowKind, windows};

pub struct Extensions;

pub static FEATURE: Extensions = Extensions;

static PRIVATE_KEY: OnceLock<Key<bool>> = OnceLock::new();

thread_local! {
    static CONTROLLERS: RefCell<Option<Controllers>> = const { RefCell::new(None) };
    /// Private windows that got a controller, to drop it when the window goes.
    static PRIVATE: RefCell<HashSet<u64>> = RefCell::default();
}

/// Installs the Web Store extensions `ids` (id, name) after one confirmation; see `install`.
pub(crate) fn install_many(ids: Vec<(String, String)>, done: Rc<dyn Fn(Vec<String>, usize)>) {
    install::install_many(ids, done);
}

/// The app's controllers, made on first use from `data_dir`.
fn controllers(cx: &AppContext) -> Controllers {
    CONTROLLERS.with(|c| {
        c.borrow_mut()
            .get_or_insert_with(|| {
                let made = Controllers::new(cx.mtm, cx.data_dir.clone());
                made.set_on_change(Rc::new(|| {
                    toolbar::refresh();
                    crate::features::settings_ui::window::refresh();
                }));
                port::set_ui(Rc::new(AppUi));
                made
            })
            .clone()
    })
}

pub(crate) fn existing() -> Option<Controllers> {
    CONTROLLERS.with(|c| c.borrow().clone())
}

/// Whether the user let extensions into private windows.
fn private_allowed(cx: &AppContext) -> bool {
    PRIVATE_KEY.get().is_some_and(|k| cx.settings.borrow().get(k))
}

/// Whether window `b` runs extensions at all.
fn runs_extensions(b: &Browser) -> bool {
    match b.kind {
        WindowKind::Normal => true,
        WindowKind::Private(_) => private_allowed(&b.cx),
    }
}

/// The controller window `b`'s current space uses, when its shown tab has no page yet.
fn controller_for_window(b: &Browser) -> Option<Retained<WKWebExtensionController>> {
    let c = controllers(&b.cx);
    match b.kind {
        WindowKind::Normal => {
            let space = b.controller.borrow().current_space();
            Some(c.controller_for(&crate::features::spaces::store_for(b, space)))
        }
        WindowKind::Private(n) if private_allowed(&b.cx) => {
            let store = crate::features::spaces::data_stores()
                .get(&onyx_engine_webkit::StoreChoice::Private(n));
            Some(c.controller_for_private(n, &store))
        }
        WindowKind::Private(_) => None,
    }
}

struct AppUi;

impl Ui for AppUi {
    fn present_popup(&self, action: &WKWebExtensionAction) -> bool {
        toolbar::present_popup(action)
    }

    fn windows(
        &self,
        controller: &WKWebExtensionController,
    ) -> Vec<Retained<ProtocolObject<dyn WKWebExtensionWindow>>> {
        tabs::windows_for(controller)
    }
}

/// Drops the controllers of private windows that closed, and tab objects whose page is gone.
fn prune() {
    tabs::prune();
    let open: HashSet<u64> = windows()
        .iter()
        .filter_map(|b| match b.kind {
            WindowKind::Private(n) => Some(n),
            WindowKind::Normal => None,
        })
        .collect();
    let gone: Vec<u64> = PRIVATE.with(|p| p.borrow().difference(&open).copied().collect());
    if let Some(c) = existing() {
        for n in gone {
            c.drop_private(n);
            PRIVATE.with(|p| p.borrow_mut().remove(&n));
        }
    }
}

impl Feature for Extensions {
    fn register_settings(&self, settings: &mut Settings) {
        let _ = PRIVATE_KEY.set(settings.register(
            "extensions.private_windows",
            false,
            "Extensions in private windows",
            &["extensions", "private", "incognito", "bitwarden", "password"],
        ));
    }

    fn install(&self, cx: &AppContext) {
        // Parse the installed packages early, so the first tab's page finds them loaded.
        controllers(cx);
        if crate::features::settings_ui::is_main(cx) {
            crate::features::settings_ui::contribute(
                onyx_settings::Tab::Extensions,
                Box::new(|cx| manager::body(cx.mtm)),
            );
        }
    }

    fn toolbar_items(&self, cx: &AppContext) -> Vec<(&'static str, Retained<NSView>)> {
        if cx.controller.borrow().is_private() && !private_allowed(cx) {
            return Vec::new();
        }
        vec![("extensions", toolbar::make(cx))]
    }

    fn configure_page(&self, b: &Browser, tab: Uuid, config: &WKWebViewConfiguration) {
        // SAFETY: getter on the main thread; the page area set the store first.
        let store = unsafe { config.websiteDataStore() };
        let Some(controller) = controller_of(b, &store) else {
            return;
        };
        // SAFETY: setter on the main thread, before the web view is made.
        unsafe { config.setWebExtensionController(Some(&controller)) };
        tabs::opened(b, tab, &controller);
    }

    fn configure_spare(&self, b: &Browser, config: &WKWebViewConfiguration) {
        // SAFETY: getter on the main thread; the page area set the store first.
        let store = unsafe { config.websiteDataStore() };
        if let Some(controller) = controller_of(b, &store) {
            // SAFETY: setter on the main thread, before the web view is made.
            unsafe { config.setWebExtensionController(Some(&controller)) };
        }
    }

    fn spare_adopted(&self, b: &Browser, tab: Uuid, store: &WKWebsiteDataStore) {
        if let Some(controller) = controller_of(b, store) {
            tabs::opened(b, tab, &controller);
        }
    }

    fn on_page_event(&self, _cx: &AppContext, tab: Uuid, event: &PageEvent) {
        let changed = match event {
            PageEvent::UrlChanged(_) => {
                install::refresh();
                WKWebExtensionTabChangedProperties::URL
            }
            PageEvent::TitleChanged(_) => WKWebExtensionTabChangedProperties::Title,
            PageEvent::LoadStarted | PageEvent::LoadFinished => {
                WKWebExtensionTabChangedProperties::Loading
            }
            _ => return,
        };
        tabs::changed(tab, changed);
    }

    fn on_controller_event(&self, _cx: &AppContext, event: &Event) {
        match event {
            Event::SelectionChanged(_) | Event::SpaceChanged(_) => {
                for b in windows() {
                    tabs::activated(b.id);
                }
                install::refresh();
            }
            Event::TreeChanged | Event::StoreChanged { .. } => prune(),
            _ => {}
        }
    }
}

/// The extension controller a page of window `b` in `store` belongs to (none for a private
/// window that may not use extensions).
fn controller_of(b: &Browser, store: &WKWebsiteDataStore) -> Option<Retained<WKWebExtensionController>> {
    let c = controllers(&b.cx);
    match b.kind {
        WindowKind::Normal => Some(c.controller_for(store)),
        WindowKind::Private(n) if private_allowed(&b.cx) => {
            PRIVATE.with(|p| p.borrow_mut().insert(n));
            Some(c.controller_for_private(n, store))
        }
        WindowKind::Private(_) => None,
    }
}
