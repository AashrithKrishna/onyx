//! What happens to a navigation before it starts: redirect skipping, tracking-parameter
//! stripping, and the exemption that keeps sign-in and allowlisted sites untouched.

use onyx_adblock::{allowlist_covering, is_oauth_flow, skip_redirect, strip_tracking_params};
use onyx_engine::{NavDecision, NavKind, NavRequest};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavSettings {
    pub strip_params: bool,
    pub skip_redirects: bool,
    pub blocking: bool,
    pub allowlist: Vec<String>,
    /// Sites that open in the lighter mode (WebKit Lockdown: no JIT, so much less memory).
    pub lighter: Vec<String>,
    /// The Maximum memory level is on: reading sites (articles, docs) open in the lighter mode.
    pub auto_lighter: bool,
    /// Sites kept out of that automatic lighter mode.
    pub lighter_off: Vec<String>,
}

/// Text and reference sites (wikis, documentation, papers): pages that are read, with no logins
/// and no video or audio players. News and media sites are left out on purpose.
/// Pages that are read, not apps. At the Maximum memory level
/// they open in the lighter mode by themselves. Never mail, calendars, editors, chat or shops.
const READING_SITES: &[&str] = &[
    "wikipedia.org",
    "wikibooks.org",
    "wikimedia.org",
    "developer.mozilla.org",
    "docs.rs",
    "doc.rust-lang.org",
    "docs.python.org",
    "pkg.go.dev",
    "readthedocs.io",
    "man7.org",
    "arxiv.org",
    "paulgraham.com",
];

/// Drops every entry of `list` that covers `host` (the host itself or a parent domain).
pub fn remove_covering(list: &mut Vec<String>, host: &str) {
    list.retain(|h| h != host); // also an address that is not a domain name (127.0.0.1)
    while let Some(e) = allowlist_covering(host, list).map(str::to_owned) {
        list.retain(|h| *h != e);
    }
}

/// Records the user's lighter-mode choice for `host` in the two lists: on adds it to `lighter`
/// (and drops an opt-out), off drops it and, when `auto` would still lighten it, opts it out.
pub fn set_lighter(
    lighter: &mut Vec<String>,
    off: &mut Vec<String>,
    host: &str,
    on: bool,
    auto: bool,
) {
    remove_covering(lighter, host);
    remove_covering(off, host);
    if on {
        lighter.push(host.to_owned());
    } else if auto && is_reading_site(host) {
        off.push(host.to_owned());
    }
}

/// Whether `host` is one of the reading sites (or a subdomain of one).
pub fn is_reading_site(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    READING_SITES
        .iter()
        .any(|e| h == *e || h.strip_suffix(e).is_some_and(|r| r.ends_with('.')))
}

pub struct NavPolicy {
    settings: NavSettings,
}

impl NavPolicy {
    pub fn new(settings: NavSettings) -> NavPolicy {
        NavPolicy { settings }
    }

    /// True when the page loads without rule lists and is never rewritten: blocking is off, the
    /// site is allowlisted, or the URL is part of a sign-in flow.
    pub fn exempt(&self, url: &Url) -> bool {
        !self.settings.blocking || self.untouchable(url)
    }

    /// True when `url`'s site is set to the lighter mode, by the user or by the Maximum memory
    /// level for a reading site (never a sign-in flow).
    pub fn lighter(&self, url: &Url) -> bool {
        let Some(h) = url.host_str().filter(|_| !is_oauth_flow(url)) else {
            return false;
        };
        allowlist_covering(h, &self.settings.lighter).is_some()
            || (self.settings.auto_lighter
                && is_reading_site(h)
                && allowlist_covering(h, &self.settings.lighter_off).is_none())
    }

    /// Sign-in and allowlisted pages are never rewritten, even with blocking off.
    fn untouchable(&self, url: &Url) -> bool {
        url.host_str()
            .is_some_and(|h| allowlist_covering(h, &self.settings.allowlist).is_some())
            || is_oauth_flow(url)
    }

    pub fn decide(&self, req: &NavRequest) -> NavDecision {
        let rewritable = req.main_frame
            && matches!(req.kind, NavKind::LinkClicked | NavKind::Other)
            && matches!(req.url.scheme(), "http" | "https");
        if !rewritable || self.untouchable(&req.url) {
            return NavDecision::Allow;
        }
        let mut url = req.url.clone();
        if self.settings.blocking
            && self.settings.skip_redirects
            && let Some(target) = skip_redirect(&url)
        {
            url = target;
        }
        // The redirect target may itself be a sign-in or allowlisted page.
        if self.settings.strip_params
            && !self.untouchable(&url)
            && let Some(stripped) = strip_tracking_params(&url)
        {
            url = stripped;
        }
        if url == req.url {
            NavDecision::Allow
        } else {
            NavDecision::Load(url)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximum_level_lightens_reading_sites_only_and_the_user_can_opt_out() {
        let u = |s: &str| Url::parse(s).unwrap();
        let mut s = NavSettings {
            auto_lighter: true,
            lighter_off: vec!["arxiv.org".into()],
            ..on()
        };
        let p = NavPolicy::new(s.clone());
        assert!(p.lighter(&u("https://en.wikipedia.org/wiki/Rust")));
        assert!(p.lighter(&u("https://docs.rs/url")));
        assert!(!p.lighter(&u("https://arxiv.org/a"))); // opted out
        assert!(!p.lighter(&u("https://x.arxiv.org/a")));
        for app in [
            "mail.google.com",
            "docs.google.com",
            "github.com",
            "figma.com",
            "notion.so",
            "youtube.com",
            "notwikipedia.org",
        ] {
            assert!(!p.lighter(&u(&format!("https://{app}/"))), "{app}");
        }
        assert!(!p.lighter(&u("https://accounts.google.com/o/oauth2/auth?client_id=1")));
        s.auto_lighter = false;
        assert!(!NavPolicy::new(s).lighter(&u("https://en.wikipedia.org/")));
    }

    #[test]
    fn a_listed_parent_domain_is_removed_when_its_subdomain_is_switched_off() {
        let (mut on, mut off) = (
            vec!["wikipedia.org".to_string(), "other.test".to_string()],
            vec![],
        );
        set_lighter(&mut on, &mut off, "en.wikipedia.org", false, false);
        assert_eq!(on, ["other.test"]);
        let mut allow = vec!["example.com".to_string()];
        remove_covering(&mut allow, "www.example.com");
        assert!(allow.is_empty());
    }

    #[test]
    fn the_lighter_switch_keeps_the_lists_consistent() {
        let (mut on, mut off) = (vec![], vec![]);
        set_lighter(&mut on, &mut off, "en.wikipedia.org", false, true);
        assert_eq!(
            (on.len(), off.as_slice()),
            (0, &["en.wikipedia.org".to_string()][..])
        );
        set_lighter(&mut on, &mut off, "en.wikipedia.org", true, true);
        assert_eq!(
            (on.as_slice(), off.len()),
            (&["en.wikipedia.org".to_string()][..], 0)
        );
        set_lighter(&mut on, &mut off, "en.wikipedia.org", false, false);
        assert!(on.is_empty() && off.is_empty());
        set_lighter(&mut on, &mut off, "example.com", false, true); // not a reading site
        assert!(off.is_empty());
    }

    #[test]
    fn lighter_mode_covers_a_site_and_its_subdomains_but_not_sign_in() {
        let p = NavPolicy::new(NavSettings {
            lighter: vec!["docs.example".into()],
            auto_lighter: false,
            lighter_off: vec![],
            ..on()
        });
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(p.lighter(&u("https://docs.example/a")));
        assert!(p.lighter(&u("https://www.docs.example/a")));
        assert!(!p.lighter(&u("https://mail.example/")));
        assert!(!p.lighter(&u("https://other.test/docs.example")));
        assert!(!NavPolicy::new(on()).lighter(&u("https://docs.example/")));
    }

    fn on() -> NavSettings {
        NavSettings {
            strip_params: true,
            skip_redirects: true,
            blocking: true,
            allowlist: vec![],
            lighter: vec![],
            auto_lighter: false,
            lighter_off: vec![],
        }
    }

    fn req(url: &str, kind: NavKind, main_frame: bool) -> NavRequest {
        NavRequest {
            url: Url::parse(url).unwrap(),
            source: None,
            main_frame,
            kind,
        }
    }

    fn click(url: &str) -> NavRequest {
        req(url, NavKind::LinkClicked, true)
    }

    fn load(s: &str) -> NavDecision {
        NavDecision::Load(Url::parse(s).unwrap())
    }

    const TRACKED: &str = "https://shop.example/a?utm_source=news&id=7";

    #[test]
    fn utm_is_stripped_on_link_click() {
        let p = NavPolicy::new(on());
        assert_eq!(
            p.decide(&click(TRACKED)),
            load("https://shop.example/a?id=7")
        );
        assert_eq!(
            p.decide(&req(TRACKED, NavKind::Other, true)),
            load("https://shop.example/a?id=7")
        );
    }

    #[test]
    fn reload_and_back_forward_untouched() {
        let p = NavPolicy::new(on());
        for kind in [NavKind::Reload, NavKind::BackForward] {
            assert_eq!(p.decide(&req(TRACKED, kind, true)), NavDecision::Allow);
        }
    }

    #[test]
    fn form_submit_untouched() {
        let p = NavPolicy::new(on());
        assert_eq!(
            p.decide(&req(TRACKED, NavKind::FormSubmit, true)),
            NavDecision::Allow
        );
    }

    #[test]
    fn subframe_untouched() {
        let p = NavPolicy::new(on());
        assert_eq!(
            p.decide(&req(TRACKED, NavKind::LinkClicked, false)),
            NavDecision::Allow
        );
    }

    #[test]
    fn oauth_url_untouched() {
        let p = NavPolicy::new(on());
        let url = "https://accounts.google.com/o/oauth2/auth?client_id=1&utm_source=x&u=https%3A%2F%2Fa.example";
        assert!(p.exempt(&Url::parse(url).unwrap()));
        assert_eq!(p.decide(&click(url)), NavDecision::Allow);
    }

    #[test]
    fn allowlisted_host_untouched_and_exempt() {
        let p = NavPolicy::new(NavSettings {
            allowlist: vec!["shop.example".into()],
            lighter: vec![],
            auto_lighter: false,
            lighter_off: vec![],
            ..on()
        });
        assert!(p.exempt(&Url::parse(TRACKED).unwrap()));
        assert_eq!(p.decide(&click(TRACKED)), NavDecision::Allow);
        assert!(!p.exempt(&Url::parse("https://other.example/").unwrap()));
    }

    #[test]
    fn redirect_then_strip() {
        let p = NavPolicy::new(on());
        let url =
            "https://l.facebook.com/l.php?u=https%3A%2F%2Fshop.example%2Fa%3Ffbclid%3D1&h=AT1";
        assert_eq!(p.decide(&click(url)), load("https://shop.example/a"));
    }

    #[test]
    fn skip_needs_blocking_on() {
        let p = NavPolicy::new(NavSettings {
            blocking: false,
            ..on()
        });
        let url = "https://l.facebook.com/l.php?u=https%3A%2F%2Fshop.example%2Fa&h=AT1";
        assert!(
            !matches!(p.decide(&click(url)), NavDecision::Load(u) if u.host_str() == Some("shop.example"))
        );
        assert_eq!(
            p.decide(&click(TRACKED)),
            load("https://shop.example/a?id=7")
        );
        assert!(p.exempt(&Url::parse(TRACKED).unwrap()));
    }

    #[test]
    fn skip_follows_its_own_setting() {
        let p = NavPolicy::new(NavSettings {
            skip_redirects: false,
            ..on()
        });
        let url = "https://l.facebook.com/l.php?u=https%3A%2F%2Fshop.example%2Fa&h=AT1";
        assert!(
            !matches!(p.decide(&click(url)), NavDecision::Load(u) if u.host_str() == Some("shop.example"))
        );
    }

    #[test]
    fn strip_follows_its_own_setting() {
        let p = NavPolicy::new(NavSettings {
            strip_params: false,
            ..on()
        });
        assert_eq!(p.decide(&click(TRACKED)), NavDecision::Allow);
    }

    #[test]
    fn non_http_schemes_untouched() {
        let p = NavPolicy::new(on());
        for url in [
            "file:///tmp/a.html?utm_source=x",
            "data:text/html,hi",
            "javascript:void(0)",
        ] {
            assert_eq!(p.decide(&click(url)), NavDecision::Allow, "{url}");
        }
    }

    #[test]
    fn rewrite_that_changes_nothing_is_allow() {
        let p = NavPolicy::new(on());
        assert_eq!(
            p.decide(&click("https://shop.example/a?id=7")),
            NavDecision::Allow
        );
    }
}
