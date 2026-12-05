//! Behaviour settings for favourites, pinned tabs, spaces and folders. `Prefs` is the plain
//! struct the controller reads; `register` puts the keys in the settings registry.

use onyx_settings::{Info, Key, Registry, Tab, Widget};
use serde::{Deserialize, Serialize};

/// What Cmd-W does to a pinned tab or favourite, as Zen's `zen.pinned-tab-manager.close-shortcut-behavior`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PinnedClose {
    Close,
    Reset,
    Switch,
    ResetSwitch,
    UnloadSwitch,
    #[default]
    ResetUnloadSwitch,
}

/// Where a new tab goes in the Tabs section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NewTabPosition {
    /// First in the list, as Zen does.
    #[default]
    Top,
    Bottom,
    /// Right after the selected tab, in the same folder.
    AfterCurrent,
}

pub const NEW_TAB_POSITIONS: &[(&str, &str)] = &[
    ("top", "At the top of the tab list"),
    ("bottom", "At the bottom of the tab list"),
    ("after-current", "After the current tab"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub favorites_shared: bool,
    pub favorites_max: usize,
    pub favorite_previews: bool,
    pub pinned_close: PinnedClose,
    pub pinned_restore_home_on_launch: bool,
    pub pinned_middle_click_closes_unloaded: bool,
    /// Show a short name (the site's, else the cleaned title) on pinned tabs and favourites
    /// the user hasn't renamed.
    pub pinned_auto_name: bool,
    pub select_recent_on_close: bool,
    pub new_tab_when_last_closed: bool,
    pub drag_switch_padding: f64,
    pub drag_switch_delay_ms: u64,
    pub folder_max_depth: usize,
    pub owned_tabs_in_folders: bool,
    pub folder_search_hover_ms: u64,
    pub nest_tabs_from_links: bool,
    pub close_on_back_without_history: bool,
    pub new_tab_position: NewTabPosition,
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs {
            favorites_shared: false,
            favorites_max: 12,
            favorite_previews: true,
            pinned_close: PinnedClose::ResetUnloadSwitch,
            pinned_restore_home_on_launch: false,
            pinned_middle_click_closes_unloaded: true,
            pinned_auto_name: true,
            select_recent_on_close: true,
            new_tab_when_last_closed: false,
            drag_switch_padding: 20.0,
            drag_switch_delay_ms: 500,
            folder_max_depth: 5,
            owned_tabs_in_folders: false,
            folder_search_hover_ms: 500,
            nest_tabs_from_links: true,
            close_on_back_without_history: true,
            new_tab_position: NewTabPosition::Top,
        }
    }
}

pub struct PrefKeys {
    pub favorites_shared: Key<bool>,
    pub favorites_max: Key<usize>,
    pub favorite_previews: Key<bool>,
    pub pinned_close: Key<PinnedClose>,
    pub pinned_restore_home_on_launch: Key<bool>,
    pub pinned_middle_click_closes_unloaded: Key<bool>,
    pub pinned_auto_name: Key<bool>,
    pub select_recent_on_close: Key<bool>,
    pub new_tab_when_last_closed: Key<bool>,
    pub drag_switch_padding: Key<f64>,
    pub drag_switch_delay_ms: Key<u64>,
    pub folder_max_depth: Key<usize>,
    pub owned_tabs_in_folders: Key<bool>,
    pub folder_search_hover_ms: Key<u64>,
    pub nest_tabs_from_links: Key<bool>,
    pub close_on_back_without_history: Key<bool>,
    pub new_tab_position: Key<NewTabPosition>,
}

pub fn register(reg: &mut Registry) -> PrefKeys {
    let d = Prefs::default();
    PrefKeys {
        favorites_shared: reg.register(
            "favorites.shared",
            d.favorites_shared,
            "Share favourites across spaces",
            &["essentials", "grid", "spaces"],
        ),
        favorites_max: reg.register(
            "favorites.max",
            d.favorites_max,
            "Maximum favourites",
            &["essentials", "limit"],
        ),
        favorite_previews: reg.register(
            "favorites.previews",
            d.favorite_previews,
            "Show page previews on favourites",
            &["thumbnail", "snapshot"],
        ),
        pinned_close: reg.register(
            "pinned.close_behaviour",
            d.pinned_close,
            "When closing a pinned tab",
            &["cmd-w", "reset", "unload", "switch"],
        ),
        pinned_restore_home_on_launch: reg.register(
            "pinned.restore_home_on_launch",
            d.pinned_restore_home_on_launch,
            "Reset pinned tabs to their home page at launch",
            &["startup", "restore"],
        ),
        pinned_middle_click_closes_unloaded: reg.register(
            "pinned.middle_click_closes_unloaded",
            d.pinned_middle_click_closes_unloaded,
            "Middle-click closes an unloaded pinned tab",
            &["mouse"],
        ),
        pinned_auto_name: reg.register(
            "pinned.auto_name",
            d.pinned_auto_name,
            "Show short names on pinned tabs and favourites",
            &["rename", "title", "site name", "label"],
        ),
        select_recent_on_close: reg.register(
            "tabs.select_recent_on_close",
            d.select_recent_on_close,
            "Select the most recent tab when closing one",
            &["close", "switch"],
        ),
        new_tab_when_last_closed: reg.register(
            "spaces.new_tab_when_last_closed",
            d.new_tab_when_last_closed,
            "Open a new tab when the last tab closes",
            &["empty", "space"],
        ),
        drag_switch_padding: reg.register(
            "spaces.drag_switch_padding",
            d.drag_switch_padding,
            "Edge size for switching spaces while dragging",
            &["drag", "edge"],
        ),
        drag_switch_delay_ms: reg.register(
            "spaces.drag_switch_delay_ms",
            d.drag_switch_delay_ms,
            "Delay before switching space while dragging",
            &["drag", "hover"],
        ),
        folder_max_depth: reg.register(
            "folders.max_depth",
            d.folder_max_depth,
            "Deepest folder nesting",
            &["subfolder", "levels"],
        ),
        owned_tabs_in_folders: reg.register(
            "folders.owned_tabs",
            d.owned_tabs_in_folders,
            "Open links from a folder's tabs inside that folder",
            &["link", "nest"],
        ),
        folder_search_hover_ms: reg.register(
            "folders.search_hover_ms",
            d.folder_search_hover_ms,
            "Delay before the folder search field appears",
            &["hover", "filter"],
        ),
        nest_tabs_from_links: reg.register(
            "tabs.nest_from_links",
            d.nest_tabs_from_links,
            "Nest tabs opened from links under their opener",
            &["trail", "child"],
        ),
        close_on_back_without_history: reg.register(
            "tabs.close_on_back_without_history",
            d.close_on_back_without_history,
            "Close a link-opened tab on Back with no history",
            &["back", "opener"],
        ),
        new_tab_position: {
            let key = reg.register(
                "tabs.new_tab_position",
                d.new_tab_position,
                "Open new tabs",
                &["new tab", "position", "order", "after current", "bottom"],
            );
            reg.describe(
                "tabs.new_tab_position",
                Info {
                    tab: Tab::Tabs,
                    widget: Widget::Popup(NEW_TAB_POSITIONS),
                    help: "Where a tab you open yourself appears. Links keep opening under their page.",
                    applied: true,
                },
            );
            key
        },
    }
}

impl PrefKeys {
    pub fn read(&self, reg: &Registry) -> Prefs {
        Prefs {
            favorites_shared: reg.get(&self.favorites_shared),
            favorites_max: reg.get(&self.favorites_max),
            favorite_previews: reg.get(&self.favorite_previews),
            pinned_close: reg.get(&self.pinned_close),
            pinned_restore_home_on_launch: reg.get(&self.pinned_restore_home_on_launch),
            pinned_middle_click_closes_unloaded: reg.get(&self.pinned_middle_click_closes_unloaded),
            pinned_auto_name: reg.get(&self.pinned_auto_name),
            select_recent_on_close: reg.get(&self.select_recent_on_close),
            new_tab_when_last_closed: reg.get(&self.new_tab_when_last_closed),
            drag_switch_padding: reg.get(&self.drag_switch_padding),
            drag_switch_delay_ms: reg.get(&self.drag_switch_delay_ms),
            folder_max_depth: reg.get(&self.folder_max_depth),
            owned_tabs_in_folders: reg.get(&self.owned_tabs_in_folders),
            folder_search_hover_ms: reg.get(&self.folder_search_hover_ms),
            nest_tabs_from_links: reg.get(&self.nest_tabs_from_links),
            close_on_back_without_history: reg.get(&self.close_on_back_without_history),
            new_tab_position: reg.get(&self.new_tab_position),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_zen_and_nook() {
        let p = Prefs::default();
        assert!(!p.favorites_shared);
        assert_eq!(p.favorites_max, 12);
        assert!(p.favorite_previews);
        assert_eq!(p.pinned_close, PinnedClose::ResetUnloadSwitch);
        assert!(!p.pinned_restore_home_on_launch);
        assert!(p.pinned_middle_click_closes_unloaded);
        assert!(p.pinned_auto_name);
        assert!(p.select_recent_on_close);
        assert!(!p.new_tab_when_last_closed);
        assert_eq!(p.drag_switch_padding, 20.0);
        assert_eq!(p.drag_switch_delay_ms, 500);
        assert_eq!(p.folder_max_depth, 5);
        assert!(!p.owned_tabs_in_folders);
        assert_eq!(p.folder_search_hover_ms, 500);
        assert!(p.nest_tabs_from_links);
        assert!(p.close_on_back_without_history);
        assert_eq!(p.new_tab_position, NewTabPosition::Top);
    }

    #[test]
    fn pinned_close_uses_zen_strings() {
        for (v, s) in [
            (PinnedClose::Close, "close"),
            (PinnedClose::Reset, "reset"),
            (PinnedClose::Switch, "switch"),
            (PinnedClose::ResetSwitch, "reset-switch"),
            (PinnedClose::UnloadSwitch, "unload-switch"),
            (PinnedClose::ResetUnloadSwitch, "reset-unload-switch"),
        ] {
            let json = serde_json::to_string(&v).unwrap();
            assert_eq!(json, format!("\"{s}\""));
            assert_eq!(serde_json::from_str::<PinnedClose>(&json).unwrap(), v);
        }
    }

    #[test]
    fn new_tab_position_uses_the_popup_values() {
        for (v, s) in [
            (NewTabPosition::Top, "top"),
            (NewTabPosition::Bottom, "bottom"),
            (NewTabPosition::AfterCurrent, "after-current"),
        ] {
            assert_eq!(serde_json::to_string(&v).unwrap(), format!("\"{s}\""));
            assert!(NEW_TAB_POSITIONS.iter().any(|(k, _)| *k == s));
        }
    }

    #[test]
    fn register_then_read_returns_defaults() {
        let mut reg = Registry::default();
        let keys = register(&mut reg);
        assert_eq!(keys.read(&reg), Prefs::default());
        let mut reg2 = Registry::default();
        let keys2 = register(&mut reg2);
        reg2.set(&keys2.pinned_close, PinnedClose::Switch);
        assert_eq!(keys2.read(&reg2).pinned_close, PinnedClose::Switch);
    }

    #[test]
    fn no_key_registered_twice() {
        // The step-1 keys and ours must not clash: registering both panics on a duplicate.
        let mut reg = Registry::default();
        reg.register("ui.font", "Inter".to_string(), "Interface font", &[]);
        register(&mut reg);
    }
}
