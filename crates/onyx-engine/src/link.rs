//! The link seam: modifier link clicks and Onyx's context-menu items reach the app before the
//! engine acts on them.

use url::Url;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClickMods {
    pub cmd: bool,
    pub opt: bool,
    pub ctrl: bool,
    pub shift: bool,
    /// The middle button.
    pub middle: bool,
}

/// A main-frame link click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkClick {
    pub url: Url,
    /// The page the link is on.
    pub source: Option<Url>,
    pub mods: ClickMods,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkDecision {
    /// The engine does what it would have done.
    Default,
    /// The app took the click; the engine cancels the navigation.
    Handled,
}

/// A context-menu item chosen on a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextAction {
    OpenInPeek(Url),
    OpenInSplit(Url),
    /// The new tab goes on the left of the shown one (`OpenInSplit` puts it on the right).
    OpenInSplitLeft(Url),
    OpenInLittleWindow(Url),
    /// The engine's own "Open Link in New Window", shown as "Open Link in New Tab".
    OpenInNewWindow(Url),
    /// "Open Link in Background Tab": the tab opens without taking you away from the page.
    OpenInBackground(Url),
    /// "Open link in space": the link and the id of the space (as the router named it).
    OpenInSpace(Url, String),
    /// Selected text, trimmed, at most 1,000 characters, never empty.
    SearchInPeek(String),
}

pub trait LinkRouter {
    fn route(&self, click: &LinkClick) -> LinkDecision;
    fn context(&self, action: ContextAction);
    fn offers_little_window(&self) -> bool {
        false
    }
    fn offers_search_in_peek(&self) -> bool {
        false
    }
    /// The spaces "Open link in space" offers, as (id, name) in order; empty for none.
    fn space_choices(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

/// The text "Search in Peek" sends: trimmed, at most 1,000 characters, `None` when empty.
pub fn search_text(selection: &str) -> Option<String> {
    let t: String = selection.trim().chars().take(1000).collect();
    let t = t.trim_end().to_string();
    (!t.is_empty()).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bare;
    impl LinkRouter for Bare {
        fn route(&self, _click: &LinkClick) -> LinkDecision {
            LinkDecision::Default
        }
        fn context(&self, _action: ContextAction) {}
    }

    #[test]
    fn router_defaults_offer_nothing() {
        let r = Bare;
        assert!(!r.offers_little_window());
        assert!(!r.offers_search_in_peek());
        assert!(r.space_choices().is_empty());
    }

    #[test]
    fn search_text_is_trimmed_and_capped() {
        assert_eq!(search_text("  hi \n"), Some("hi".into()));
        assert_eq!(search_text(" \n\t"), None);
        assert_eq!(
            search_text(&"é".repeat(2000)).unwrap().chars().count(),
            1000
        );
    }
}
