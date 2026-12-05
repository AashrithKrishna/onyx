//! Developer panel: "Show developer tools" (Cmd-Opt-I) opens WebKit's Web Inspector for the
//! shown page. Pages are inspectable only while `developer.web_inspector` is on (off by
//! default). `isInspectable` is public API; opening the inspector uses one private selector,
//! kept in `onyx-engine-webkit`'s `private.rs`. Plan:
//! `docs/superpowers/plans/2026-12-05-onyx-lookup-translate-dev.md`.

use objc2_app_kit::NSEventModifierFlags;
use onyx_engine::PageEvent;
use onyx_engine_webkit::{WebKitPage, inspector};
use onyx_settings::Registry as Settings;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::for_context;
use crate::features::{Feature, MenuItem};

pub struct Devtools;

pub static FEATURE: Devtools = Devtools;

const ACTION: &str = "show-developer-tools";
const KEY: &str = "developer.web_inspector";

const TURN_ON: &str = "Turn on Web Inspector in Settings, under Developer, to use developer tools.";
const CANT_OPEN: &str = "This version of macOS can\u{2019}t open the inspector from Onyx. \
     Use Safari\u{2019}s Develop menu instead.";

/// The setting; off when it is missing.
fn enabled(settings: &Settings) -> bool {
    settings
        .value_json(KEY)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

impl Feature for Devtools {
    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "View",
            title: "Show developer tools".into(),
            key: "i".into(),
            modifiers: NSEventModifierFlags::Command | NSEventModifierFlags::Option,
            action: ACTION,
        }]
    }

    fn page_created(&self, cx: &AppContext, _tab: Uuid, page: &WebKitPage) {
        inspector::set_inspectable(page.web_view(), enabled(&cx.settings.borrow()));
    }

    /// The setting may have changed since the page was made: follow it at each load.
    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        if !matches!(event, PageEvent::LoadStarted) {
            return;
        }
        if let Some(page) = for_context(cx).and_then(|b| b.pages.borrow().get(tab)) {
            inspector::set_inspectable(page.web_view(), enabled(&cx.settings.borrow()));
        }
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action != ACTION {
            return false;
        }
        let Some(b) = for_context(cx) else {
            return true;
        };
        if !enabled(&cx.settings.borrow()) {
            b.toast(TURN_ON);
            return true;
        }
        match b.shown_page() {
            Some(page) => {
                inspector::set_inspectable(page.web_view(), true);
                if !inspector::show(page.web_view()) {
                    b.toast(CANT_OPEN);
                }
            }
            None => b.toast("Open a page to use developer tools."),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_is_off_until_the_person_turns_it_on() {
        let mut r = Settings::default();
        assert!(!enabled(&r), "an unregistered key is off");
        onyx_settings::unowned::register_unowned(&mut r);
        assert!(!enabled(&r));
        r.set_json(KEY, true.into()).unwrap();
        assert!(enabled(&r));
    }

    #[test]
    fn the_setting_is_shown_in_the_developer_tab() {
        let mut r = Settings::default();
        onyx_settings::unowned::register_unowned(&mut r);
        let info = r.info(KEY);
        assert_eq!(info.tab, onyx_settings::Tab::Developer);
        assert!(info.applied);
    }
}
