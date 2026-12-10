//! Keys the app applies from code outside the settings window: startup, the new tab page and
//! home, downloads and search. `register_unowned` calls `register_wired`; each key is applied
//! by `crates/onyx-app-mac/src/features/options`.

use crate::unowned::{add, stepper};
use crate::{Registry, Widget};

pub const STARTUP: &[(&str, &str)] = &[
    ("restore", "Continue where I left off"),
    ("new_tab", "Open a new tab"),
    ("homepage", "Open the homepage"),
];

pub const NEW_TAB_PAGE: &[(&str, &str)] = &[
    ("command_bar", "The command bar"),
    ("homepage", "The homepage"),
    ("blank", "A blank page"),
];

/// The homepage a fresh install starts with.
pub const HOMEPAGE: &str = "https://www.google.com";

pub const CLOSE_BUTTON: &[(&str, &str)] = &[("hover", "On hover"), ("always", "Always")];

/// Keys `migrate` replaced. A save drops them: kept, `migrate` would apply an old "off" again
/// at every launch, so resetting "When Onyx starts" would snap back after a restart.
pub const MIGRATED_KEYS: [&str; 8] = [
    "session.continue_where_left_off",
    "session.startup_mode",
    "layout.sidebar_expand_on_hover",
    "tabs.sleep.mode",
    "tabs.sleep.after_secs",
    "tabs.sleep.max_awake",
    "tabs.sleep.in_background",
    "tabs.sleep.pressure_percent",
];

/// Carries values saved under the keys this replaced over to their successors: "Continue where
/// you left off" off becomes `session.startup` = `new_tab`; the old "On startup, open" choices
/// were all ways of restoring, so they become the default. Call on the saved JSON before it loads.
pub fn migrate(saved: &mut serde_json::Value) {
    let Some(map) = saved.as_object_mut() else {
        return;
    };
    let continued = map.remove("session.continue_where_left_off");
    map.remove("session.startup_mode");
    // The hover switch became the three-way "Expand tabs".
    if map.remove("layout.sidebar_expand_on_hover") == Some(serde_json::Value::Bool(true))
        && !map.contains_key("layout.expand_tabs")
    {
        map.insert("layout.expand_tabs".into(), "hover".into());
    }
    if continued == Some(serde_json::Value::Bool(false)) && !map.contains_key("session.startup") {
        map.insert("session.startup".into(), "new_tab".into());
    }
    // The old sleeping rules gave way to the memory coordinator: a user who chose Power saving
    // gets Aggressive; Standard, Performance and Custom become the default, Balanced. The
    // custom numbers have no equivalent.
    let mode = map.remove("tabs.sleep.mode");
    for k in [
        "tabs.sleep.after_secs",
        "tabs.sleep.max_awake",
        "tabs.sleep.in_background",
        "tabs.sleep.pressure_percent",
    ] {
        map.remove(k);
    }
    if mode == Some("power_saving".into()) && !map.contains_key("memory.saving_level") {
        map.insert("memory.saving_level".into(), "aggressive".into());
    }
}

pub fn register_wired(r: &mut Registry) {
    add(
        r,
        "session.startup",
        "restore".to_string(),
        "When Onyx starts",
        &["startup", "launch", "restore", "session", "new tab"],
        Some(Widget::Popup(STARTUP)),
        "Your tabs always stay in the sidebar. This picks what is in front.",
        true,
    );
    add(
        r,
        "session.load_all_tabs",
        false,
        "Load all restored tabs at startup",
        &["startup", "restore", "lazy", "preload", "tabs"],
        None,
        "Off: only the tab you were on loads, and the rest load when you open them.",
        true,
    );
    add(
        r,
        "session.load_pinned",
        false,
        "Always load pinned tabs at startup",
        &["startup", "pinned", "preload"],
        None,
        "Loads every pinned tab in the background, so they are ready when you click them.",
        true,
    );
    add(
        r,
        "session.ask_before_quit",
        false,
        "Warn before quitting",
        &["quit", "confirm", "cmd-q", "ask"],
        None,
        "Asks first when you quit with more than one window open, or more tabs loaded than the limit below.",
        true,
    );
    add(
        r,
        "session.quit_warn_tabs",
        5u32,
        "Warn when more tabs than this are loaded",
        &["quit", "confirm", "tabs", "limit"],
        Some(stepper(1.0, 200.0, 1.0)),
        "Counts tabs with a live page. Applies when Warn before quitting is on.",
        true,
    );
    add(
        r,
        "general.new_tab_page",
        "command_bar".to_string(),
        "New tabs open",
        &["new tab", "cmd-t", "start page", "blank", "homepage"],
        Some(Widget::Popup(NEW_TAB_PAGE)),
        "What Cmd-T and the New tab button show.",
        true,
    );
    add(
        r,
        "general.homepage",
        HOMEPAGE.to_string(),
        "Homepage",
        &["home", "start page", "url"],
        None,
        "Opened by Navigate, Home, and by the choices above.",
        true,
    );
    add(
        r,
        "tabs.close_button",
        "hover".to_string(),
        "Show the close button",
        &["close", "tab", "x", "button", "hover"],
        Some(Widget::Popup(CLOSE_BUTTON)),
        "On a tab's row in the sidebar. Cmd-W and middle-click always close a tab.",
        true,
    );
    add(
        r,
        "downloads.folder",
        String::new(),
        "Download folder",
        &["downloads", "save", "location", "directory"],
        Some(Widget::Folder),
        "Where files go. Downloads in your home folder when not set.",
        true,
    );
    add(
        r,
        "downloads.ask_where",
        false,
        "Ask where to save each file",
        &["downloads", "save", "location", "ask", "dialog"],
        None,
        "Shows a save dialog for every download.",
        true,
    );
    add(
        r,
        "search.custom_engines",
        serde_json::json!([]),
        "Custom search engines",
        &["search", "engine", "keyword", "shortcut", "bang"],
        Some(Widget::Custom),
        "A list of engines, each with a name, a keyword and an address with %s for the search.",
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_switch_migrates_to_expand_tabs() {
        let mut v = serde_json::json!({"layout.sidebar_expand_on_hover": true});
        migrate(&mut v);
        assert_eq!(v["layout.expand_tabs"], "hover");
        assert!(v.get("layout.sidebar_expand_on_hover").is_none());
        let mut v = serde_json::json!({"layout.sidebar_expand_on_hover": false});
        migrate(&mut v);
        assert!(v.get("layout.expand_tabs").is_none());
    }

    #[test]
    fn old_sleep_rules_migrate_to_the_saving_level() {
        let mut v = serde_json::json!({
            "tabs.sleep.mode": "power_saving",
            "tabs.sleep.after_secs": 60,
            "tabs.sleep.max_awake": 3,
            "tabs.sleep.never_sites": ["a.com"]
        });
        migrate(&mut v);
        assert_eq!(
            v,
            serde_json::json!({"memory.saving_level": "aggressive", "tabs.sleep.never_sites": ["a.com"]})
        );
        for old in ["standard", "performance", "custom"] {
            let mut v = serde_json::json!({"tabs.sleep.mode": old});
            migrate(&mut v);
            assert_eq!(v, serde_json::json!({}), "{old}");
        }
        // A choice already made under the new key wins.
        let mut v = serde_json::json!({"tabs.sleep.mode": "power_saving", "memory.saving_level": "maximum"});
        migrate(&mut v);
        assert_eq!(v["memory.saving_level"], "maximum");
    }

    #[test]
    fn old_startup_keys_migrate_to_session_startup() {
        let mut v = serde_json::json!({
            "session.continue_where_left_off": false,
            "session.startup_mode": "favorites",
            "fonts.scale": 1.1
        });
        migrate(&mut v);
        assert_eq!(
            v,
            serde_json::json!({"session.startup": "new_tab", "fonts.scale": 1.1})
        );
        // Left on (the default), or a choice already made under the new key, stays as it is.
        let mut v = serde_json::json!({"session.continue_where_left_off": true});
        migrate(&mut v);
        assert_eq!(v, serde_json::json!({}));
        let mut v = serde_json::json!({"session.continue_where_left_off": false, "session.startup": "homepage"});
        migrate(&mut v);
        assert_eq!(v["session.startup"], "homepage");
        let mut v = serde_json::json!([1]);
        migrate(&mut v);
    }

    #[test]
    fn wired_keys_are_registered_with_help_and_applied() {
        let mut r = Registry::default();
        register_wired(&mut r);
        for key in [
            "session.startup",
            "session.load_all_tabs",
            "session.load_pinned",
            "session.quit_warn_tabs",
            "general.new_tab_page",
            "general.homepage",
            "downloads.folder",
            "downloads.ask_where",
            "search.custom_engines",
            "tabs.close_button",
        ] {
            let i = r.info(key);
            assert!(i.applied && !i.help.is_empty(), "{key}");
        }
        assert_eq!(r.value_json("session.startup").unwrap(), "restore");
        assert_eq!(r.value_json("downloads.folder").unwrap(), "");
    }
}
