//! Settings keys for the command bar, Option+digit space switching and Ctrl+Tab.
use crate::{Info, Key, Registry, Tab, Widget};

pub struct BarKeys {
    pub search_engine: Key<String>,
    pub search_suggestions: Key<bool>,
    pub wait_to_clear_secs: Key<u32>,
    /// "option" or "control".
    pub space_modifier: Key<String>,
    /// "mru", "sidebar", "reverse_sidebar" or "recently_opened".
    pub tab_order: Key<String>,
    /// "space" or "all".
    pub tab_scope: Key<String>,
    pub tab_favourites: Key<bool>,
    pub tab_pinned: Key<bool>,
    pub tab_sleeping: Key<bool>,
    pub tab_card: Key<bool>,
    pub tab_card_size: Key<u32>,
    /// Lets `onyx://` links (open, search, space) act; off until the user says so.
    pub onyx_urls: Key<bool>,
    /// Starts Onyx when the user logs in.
    pub open_at_login: Key<bool>,
    /// Keeps the passages the user reads (and each page's text) so the bar can find them.
    pub remember_reading: Key<bool>,
}

pub fn register(r: &mut Registry) -> BarKeys {
    BarKeys {
        search_engine: r.register(
            "bar.search_engine",
            "google".to_string(),
            "Search engine",
            &["default search", "google", "duckduckgo", "bing"],
        ),
        search_suggestions: r.register(
            "bar.search_suggestions",
            true,
            "Search suggestions",
            &["autocomplete", "suggest", "google"],
        ),
        wait_to_clear_secs: r.register(
            "bar.wait_to_clear_secs",
            45u32,
            "Keep bar text after closing (seconds)",
            &["wait to clear", "command bar", "reopen"],
        ),
        space_modifier: r.register(
            "spaces.switch_modifier",
            "option".to_string(),
            "Space switching key",
            &["option", "control", "switch space", "digit"],
        ),
        tab_order: r.register(
            "tabs.switcher.order",
            "mru".to_string(),
            "Ctrl+Tab order",
            &["ctrl tab", "tab switcher", "recent", "sidebar order"],
        ),
        tab_scope: r.register(
            "tabs.switcher.scope",
            "space".to_string(),
            "Ctrl+Tab scope",
            &["ctrl tab", "all spaces", "current space"],
        ),
        tab_favourites: r.register(
            "tabs.switcher.favourites",
            false,
            "Include favourites in Ctrl+Tab",
            &["ctrl tab", "favorites"],
        ),
        tab_pinned: r.register(
            "tabs.switcher.pinned",
            true,
            "Include pinned tabs in Ctrl+Tab",
            &["ctrl tab"],
        ),
        tab_sleeping: r.register(
            "tabs.switcher.sleeping",
            true,
            "Include sleeping tabs in Ctrl+Tab",
            &["ctrl tab", "asleep", "unloaded"],
        ),
        tab_card: r.register(
            "tabs.switcher.card",
            true,
            "Show the Ctrl+Tab card",
            &["ctrl tab", "tab switcher", "preview"],
        ),
        tab_card_size: r.register(
            "tabs.switcher.card_size",
            8u32,
            "Ctrl+Tab card size (tabs shown)",
            &["ctrl tab", "tab switcher"],
        ),
        onyx_urls: r.register(
            "links.onyx_urls",
            false,
            "Allow onyx:// links",
            &[
                "raycast",
                "alfred",
                "url scheme",
                "automation",
                "open",
                "search",
            ],
        ),
        open_at_login: r.register(
            "general.open_at_login",
            false,
            "Open Onyx at login",
            &["startup", "launch", "login item", "boot"],
        ),
        remember_reading: {
            let k = r.register(
                "privacy.remember_reading",
                true,
                "Remember what you read",
                &[
                    "find anything",
                    "reading",
                    "page text",
                    "words on page",
                    "memory",
                    "search history",
                ],
            );
            r.describe(
                "privacy.remember_reading",
                Info {
                    tab: Tab::Privacy,
                    widget: Widget::Switch,
                    help: "Keeps the paragraphs you read on this Mac so the search bar can find them. Skips private windows, password pages, pages on this Mac or with a local network name, and sites Onyx can tell you\u{2019}re signed in to; a signed-in site it can\u{2019}t recognize may still be remembered.",
                    applied: true,
                },
            );
            k
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_keys_register_once_with_defaults() {
        let mut r = Registry::default();
        let k = register(&mut r);
        assert_eq!(r.get(&k.search_engine), "google");
        assert!(r.get(&k.search_suggestions));
        assert!(r.get(&k.remember_reading));
        assert_eq!(r.get(&k.wait_to_clear_secs), 45);
        assert_eq!(r.get(&k.space_modifier), "option");
        assert_eq!(r.get(&k.tab_order), "mru");
        assert_eq!(r.get(&k.tab_scope), "space");
        assert!(!r.get(&k.tab_favourites));
        assert!(r.get(&k.tab_pinned));
        assert!(r.get(&k.tab_sleeping));
        assert!(r.get(&k.tab_card));
        assert_eq!(r.get(&k.tab_card_size), 8);
        assert!(!r.get(&k.onyx_urls));
        assert!(!r.get(&k.open_at_login));
    }

    #[test]
    #[should_panic(expected = "registered twice")]
    fn bar_keys_cannot_register_twice() {
        let mut r = Registry::default();
        register(&mut r);
        register(&mut r);
    }

    #[test]
    fn bar_keys_searchable_by_keyword() {
        let mut r = Registry::default();
        register(&mut r);
        assert!(r.search("ctrl tab").contains(&"tabs.switcher.order"));
    }
}
