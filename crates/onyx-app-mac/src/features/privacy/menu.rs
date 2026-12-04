//! The Privacy menu: titles and actions as plain data, so order and enabling are tested
//! without AppKit.

/// What choosing an item does, besides the clear scope its action names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    /// A page with an http(s) host.
    Site,
    /// A page whose fingerprinting protection is active.
    Fingerprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub title: &'static str,
    pub action: &'static str,
    pub needs: Needs,
}

pub const MENU: &str = "Privacy";
pub const CLEAR: &str = "privacy.clear:";
pub const CLEAR_EVERY: &str = "privacy.clear_every:";
pub const RELOAD_STANDARD: &str = "privacy.reload_standard";

const fn s(title: &'static str, action: &'static str, needs: Needs) -> Spec {
    Spec { title, action, needs }
}

/// Every item, in menu order (Nook's, then the every-profile variants).
pub fn menu_spec() -> Vec<Spec> {
    use Needs::*;
    vec![
        s("Clear cookies for this site…", "privacy.clear:cookies.this_site", Site),
        s("Clear expired cookies…", "privacy.clear:cookies.expired", Nothing),
        s("Clear all cookies…", "privacy.clear:cookies.all", Nothing),
        s("Clear third-party cookies…", "privacy.clear:cookies.third_party", Site),
        s("Clear high-risk cookies…", "privacy.clear:cookies.high_risk", Nothing),
        s("Clear cache for this site…", "privacy.clear:cache.this_site", Site),
        s("Clear stale cache…", "privacy.clear:cache.stale", Nothing),
        s("Clear disk cache…", "privacy.clear:cache.disk", Nothing),
        s("Clear memory cache…", "privacy.clear:cache.memory", Nothing),
        s("Clear all cached files…", "privacy.clear:cache.all", Nothing),
        s("Clear site storage…", "privacy.clear:cache.personal", Nothing),
        s("Clear saved site icons…", "privacy.clear:cache.favicons", Nothing),
        s("Privacy cleanup…", "privacy.clear:cleanup", Nothing),
        s("Clear browsing history…", "privacy.clear:history", Nothing),
        s("Clear all website data…", "privacy.clear:all", Nothing),
        s("Clear cookies and refresh…", "privacy.clear:cookies.refresh", Site),
        s("Reload with standard fingerprinting protection", RELOAD_STANDARD, Fingerprint),
        s("Clear all cookies in every profile…", "privacy.clear_every:cookies.all", Nothing),
        s("Privacy cleanup in every profile…", "privacy.clear_every:cleanup", Nothing),
        s("Clear all website data in every profile…", "privacy.clear_every:all", Nothing),
    ]
}

/// Whether the item can be used now. `site` is the current page's http(s) host.
pub fn enabled(spec: &Spec, site: Option<&str>, fingerprint_active: bool) -> bool {
    match spec.needs {
        Needs::Nothing => true,
        Needs::Site => site.is_some(),
        Needs::Fingerprint => fingerprint_active,
    }
}

/// The scope id and whether it is the every-profile variant, from an action string.
pub fn parse_clear(action: &str) -> Option<(&str, bool)> {
    action
        .strip_prefix(CLEAR)
        .map(|id| (id, false))
        .or_else(|| action.strip_prefix(CLEAR_EVERY).map(|id| (id, true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_privacy::clear::ClearScope;

    #[test]
    fn menu_has_all_nook_items_in_order() {
        let titles: Vec<_> = menu_spec().iter().map(|s| s.title).collect();
        assert_eq!(titles[0], "Clear cookies for this site…");
        assert_eq!(titles[4], "Clear high-risk cookies…");
        assert_eq!(titles[11], "Clear saved site icons…");
        assert_eq!(titles[12], "Privacy cleanup…");
        assert_eq!(titles[16], "Reload with standard fingerprinting protection");
        assert_eq!(titles.len(), 20);
    }

    #[test]
    fn every_action_names_a_real_scope_and_titles_are_sentence_case() {
        for spec in menu_spec() {
            if let Some((id, _)) = parse_clear(spec.action) {
                assert!(ClearScope::parse(id, Some("a.test")).is_some(), "{}", spec.action);
            } else {
                assert_eq!(spec.action, RELOAD_STANDARD);
            }
            let rest: String = spec.title.chars().skip(1).collect();
            assert_eq!(rest, rest.to_lowercase(), "{}", spec.title);
        }
    }

    #[test]
    fn site_items_disabled_without_http_host() {
        let all = menu_spec();
        let site_items = all.iter().filter(|s| s.needs == Needs::Site).count();
        assert_eq!(site_items, 4);
        for spec in &all {
            assert_eq!(enabled(spec, None, true), spec.needs != Needs::Site);
            assert!(enabled(spec, Some("a.test"), true));
        }
    }

    #[test]
    fn fingerprint_item_disabled_when_off() {
        let all = menu_spec();
        let spec = all.iter().find(|s| s.action == RELOAD_STANDARD).unwrap();
        assert!(!enabled(spec, Some("a.test"), false));
    }

    #[test]
    fn parse_clear_splits_variants() {
        assert_eq!(parse_clear("privacy.clear:all"), Some(("all", false)));
        assert_eq!(parse_clear("privacy.clear_every:cleanup"), Some(("cleanup", true)));
        assert_eq!(parse_clear("privacy.other"), None);
    }
}
