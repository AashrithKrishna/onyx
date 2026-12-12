//! Every part of the app, one folder each.
//!
//! RULE for adding or building a feature: touch only `features/<name>/` and, for a brand-new
//! feature, its ONE line in `features!` below. Every step 4–13 feature already has a stub
//! folder and line, so its builder edits only that folder. A feature plugs in through the
//! [`Feature`] hooks (the window, sidebar, menus, toolbar and app call them); it never edits
//! the core modules. If a feature needs a hook that does not exist yet, add it here as a
//! default no-op method plus its one call site, in a separate commit, and tell the other
//! builders.
//!
//! Core modules (`shell`, `window`, `sidebar`, `page_area`, `hover_preview`, `favicons`,
//! `sleeper`, `toasts`) are the step 0–3 app; they own the window and call the hooks.

use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSMenu, NSView};
use onyx_browser::Event;
use onyx_engine::PageEvent;
use onyx_engine_webkit::WebKitPage;
use onyx_settings::Registry as Settings;
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;

pub mod favicons;
pub mod hover_preview;
pub mod memory;
pub mod page_area;
pub mod shell;
pub mod sidebar;
pub mod sleeper;
pub mod toasts;
pub mod window;

/// A menu item a feature adds. Choosing it (or pressing its key) sends `action` to every
/// feature's [`Feature::on_action`].
pub struct MenuItem {
    /// The top-level menu, by title: "Onyx", "Edit", "Navigate", or a new one made on first use.
    pub menu: &'static str,
    pub title: String,
    /// Key equivalent, "" for none.
    pub key: String,
    pub modifiers: NSEventModifierFlags,
    pub action: &'static str,
}

/// What happened to a browser window (sent for every one, private included).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    /// Built and registered, before it is first shown.
    Opened,
    BecameKey,
    /// About to close; its pages are still in it.
    WillClose,
}

/// Whether the page area may wake or create a tab's page in a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageGate {
    #[default]
    Allow,
    /// Show the tab's snapshot and create no page (another window holds the live one).
    SnapshotOnly,
}

impl PageGate {
    /// `SnapshotOnly` if any feature says so.
    pub fn combine(gates: impl IntoIterator<Item = PageGate>) -> PageGate {
        gates
            .into_iter()
            .find(|g| *g == PageGate::SnapshotOnly)
            .unwrap_or_default()
    }
}

/// The one seam later steps plug into. Every method has a no-op default; implement only what
/// the feature needs. All hooks run on the main thread. Hooks are called in `features!` order.
pub trait Feature: Sync {
    /// Before saved settings load: register this feature's settings keys.
    fn register_settings(&self, _settings: &mut Settings) {}

    /// Once, after the window is built and before it is shown.
    fn install(&self, _cx: &AppContext) {}

    /// Menu items, added once after the built-in ones.
    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        Vec::new()
    }

    /// Toolbar items as (unique id, view). There is no toolbar: they sit in the sidebar's top
    /// row, after reload.
    fn toolbar_items(&self, _cx: &AppContext) -> Vec<(&'static str, Retained<NSView>)> {
        Vec::new()
    }

    /// Views added to the sidebar, below the tabs and above "New tab".
    fn sidebar_sections(&self, _cx: &AppContext) -> Vec<Retained<NSView>> {
        Vec::new()
    }

    /// Views laid over the page area (above the web view, cover and banners).
    fn overlays(&self, _cx: &AppContext) -> Vec<Retained<NSView>> {
        Vec::new()
    }

    /// Items for space `space`'s context menu (right-click on its button). Add them to `menu`.
    fn space_menu(&self, _cx: &AppContext, _space: Uuid, _menu: &NSMenu) {}

    /// Items for sidebar row `item`'s context menu (a tab or a folder). Add them to `menu`.
    fn item_menu(&self, _cx: &AppContext, _item: Uuid, _menu: &NSMenu) {}

    /// Short text at the end of sidebar row `item` (such as an unread count), and what VoiceOver
    /// reads after the row's label ("3 unread"). The first feature to return one wins.
    fn row_badge(&self, _cx: &AppContext, _item: Uuid) -> Option<(String, String)> {
        None
    }

    /// A menu item or another feature fired `action`. Return true if handled.
    fn on_action(&self, _cx: &AppContext, _action: &str) -> bool {
        false
    }

    /// Every event the app receives (keys, scrolls, swipes) before AppKit dispatches it.
    /// Return true to swallow it. Keep this cheap: it runs for every mouse move.
    fn on_event(&self, _cx: &AppContext, _event: &NSEvent) -> bool {
        false
    }

    /// Before tab `tab`'s web view is made in window `b`: adjust its configuration, whose data
    /// store is already set.
    fn configure_page(
        &self,
        _b: &window::Browser,
        _tab: Uuid,
        _config: &objc2_web_kit::WKWebViewConfiguration,
    ) {
    }

    /// A spare page (an empty web view made ahead of time, see `page_area`) is being built in
    /// window `b`, its data store already set: do the part of `configure_page` that does not
    /// depend on a tab.
    fn configure_spare(
        &self,
        _b: &window::Browser,
        _config: &objc2_web_kit::WKWebViewConfiguration,
    ) {
    }

    /// A spare page (see `configure_spare`) just became tab `tab`'s page: do the part of
    /// `configure_page` that needs the tab.
    fn spare_adopted(
        &self,
        _b: &window::Browser,
        _tab: Uuid,
        _store: &objc2_web_kit::WKWebsiteDataStore,
    ) {
    }

    /// Tab `tab`'s page was just made, before its first load or restore: give it a host,
    /// rule lists and the like here.
    fn page_created(&self, _cx: &AppContext, _tab: Uuid, _page: &WebKitPage) {}

    /// The page area is about to show tab `tab`. The first `Some` is shown instead of the tab's
    /// own web view, filling the page area (split view's container). The feature then places
    /// the pages itself, getting them with `Browser::page_for`.
    fn page_content(&self, _cx: &AppContext, _tab: Uuid) -> Option<Retained<NSView>> {
        None
    }

    /// A symbol for tab `tab`'s sidebar row, and the text appended to the row's VoiceOver label.
    fn sidebar_row_badge(&self, _cx: &AppContext, _tab: Uuid) -> Option<(&'static str, String)> {
        None
    }

    /// A click on tab `tab`'s sidebar row, before the sidebar selects it. True swallows it.
    fn on_sidebar_click(
        &self,
        _cx: &AppContext,
        _tab: Uuid,
        _modifiers: NSEventModifierFlags,
    ) -> bool {
        false
    }

    /// A page link or the system wants `url` in a new tab. Return true if this feature opened
    /// it (in another space, say); the window then opens nothing. The first feature to say yes
    /// wins.
    fn on_new_tab_request(&self, _cx: &AppContext, _url: &url::Url) -> bool {
        false
    }

    /// The user asked for a new tab (Cmd-T, the New tab button). Return true if this feature
    /// opened what the user wants itself; otherwise the command bar opens. The first yes wins.
    fn on_new_tab_intent(&self, _cx: &AppContext) -> bool {
        false
    }

    /// The system says memory is short: drop caches that can be rebuilt.
    fn on_memory_pressure(&self, _cx: &AppContext) {}

    /// An event from tab `tab`'s page, before the window handles it.
    fn on_page_event(&self, _cx: &AppContext, _tab: Uuid, _event: &PageEvent) {}

    /// A tab-tree, selection, space or save event, before the window handles it.
    fn on_controller_event(&self, _cx: &AppContext, _event: &Event) {}

    /// Web links (`http` and `https` only) that arrived from outside: another app, the command
    /// line or a later launch. Return true to take them; otherwise they open as new tabs.
    fn on_external_urls(&self, _cx: &AppContext, _urls: &[Url]) -> bool {
        false
    }

    /// A browser window opened, became key or is closing; `cx` is that window's context.
    fn on_window_event(&self, _cx: &AppContext, _event: WindowEvent) {}

    /// Asked before the window shows tab `tab`: may it wake or create the page here? A feature
    /// that moves a live page between windows may do the move here and answer `Allow`.
    fn page_gate(&self, _cx: &AppContext, _tab: Uuid) -> PageGate {
        PageGate::Allow
    }

    /// A tab's page was released because the tab closed (or its private window did).
    fn on_tab_closed(&self, _cx: &AppContext, _tab: Uuid) {}

    /// Onyx is quitting, after tabs are flushed.
    fn on_quit(&self, _cx: &AppContext) {}

    /// Once, after the first window is built, its saved tabs are showing and any links the app
    /// was launched with are open (`opened_urls`). Where a startup choice goes.
    fn on_launched(&self, _cx: &AppContext, _opened_urls: bool) {}

    /// The user asked to quit (Cmd-Q, Quit in the menu). Return false to keep Onyx running, after
    /// asking the user if that is what they want. Not asked when macOS is logging out, restarting or
    /// shutting down (the quit Apple Event's reason), nor for SIGTERM.
    fn should_quit(&self, _cx: &AppContext) -> bool {
        true
    }
}

/// `features! { a, b }` declares `pub mod a; pub mod b;` and lists `a::FEATURE, b::FEATURE`.
macro_rules! features {
    ($($name:ident),* $(,)?) => {
        $(pub mod $name;)*
        /// Every pluggable feature, in hook order.
        pub static FEATURES: &[&dyn Feature] = &[$(&$name::FEATURE),*];
    };
}

// One line per feature. Each folder exports `pub static FEATURE`.
features! {
    spaces,
    themes,
    pager,
    library,
    command_bar,
    security,
    extensions,
    split_view,
    settings_ui,
    import_tour,
    little_window,
    pdf,
    docs,
    privacy,
    ai,
    live,
    fonts,
    appicon,
    lookup,
    translate,
    devtools,
    pinned_names,
    boosts,
    media,
    downloads,
    crash_dialog,
    updates,
    about,
    ax_smoke,
    options,
    system,
    layout,
    tab_strip,
    customize,
    passwords,
    usage_trace,
    intent,
    impatience,
    active_restart,
    self_test,
}

/// Self-test: hands `event` to every feature as if tab `tab`'s page had sent it.
pub fn dispatch_page_event_for_test(cx: &AppContext, tab: Uuid, event: &PageEvent) {
    for f in FEATURES {
        f.on_page_event(cx, tab, event);
    }
}

/// Whether a feature opened `url` itself (see [`Feature::on_new_tab_request`]).
pub fn new_tab_request(cx: &AppContext, url: &url::Url) -> bool {
    FEATURES.iter().any(|f| f.on_new_tab_request(cx, url))
}

/// Whether a feature handled a request for a new tab (see [`Feature::on_new_tab_intent`]).
pub fn new_tab_intent(cx: &AppContext) -> bool {
    FEATURES.iter().any(|f| f.on_new_tab_intent(cx))
}

/// Sends `action` to the features until one handles it.
pub fn dispatch_action(cx: &AppContext, action: &str) -> bool {
    FEATURES.iter().any(|f| f.on_action(cx, action))
}

#[cfg(test)]
mod tests {
    use super::{FEATURES, Feature, PageGate};

    struct Bare;
    impl Feature for Bare {}

    #[test]
    fn window_hooks_default_to_no_op() {
        // The defaults need no override: a feature with none still compiles and is object-safe.
        let _: &dyn Feature = &Bare;
        assert_eq!(PageGate::default(), PageGate::Allow);
        assert_eq!(PageGate::combine([]), PageGate::Allow);
        assert_eq!(PageGate::combine([PageGate::Allow]), PageGate::Allow);
        assert_eq!(
            PageGate::combine([PageGate::Allow, PageGate::SnapshotOnly]),
            PageGate::SnapshotOnly
        );
    }

    #[test]
    fn every_future_step_has_a_registered_feature() {
        assert_eq!(FEATURES.len(), 40);
    }
}
