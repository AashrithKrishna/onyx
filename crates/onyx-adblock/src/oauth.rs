//! OAuth/OIDC/SSO detection and the site allowlist. Ports Nook's `OAuthDetector.swift` and
//! `AllowlistRule.swift`. Sign-in pages are exempt from blocking and URL rewriting.

use crate::compile::normalize_host;
use url::Url;

/// Hosts that serve sign-in and nothing else, matched as the host or a parent domain.
/// Whole sites (facebook.com, github.com) are left out: their OAuth pages match by path or
/// by the `client_id` every authorization request carries.
const KNOWN_PROVIDER_HOSTS: [&str; 37] = [
    "accounts.google.com",
    "identitytoolkit.googleapis.com",
    "securetoken.googleapis.com",
    "login.microsoftonline.com",
    "login.live.com",
    "login.windows.net",
    "b2clogin.com",
    "appleid.apple.com",
    "idmsa.apple.com",
    "auth0.com",
    "okta.com",
    "oktapreview.com",
    "onelogin.com",
    "pingidentity.com",
    "ping.one",
    "pingone.com",
    "pingone.eu",
    "pingone.asia",
    "pingone.ca",
    "cloudflareaccess.com",
    "signin.aws.amazon.com",
    "auth.aws.amazon.com",
    "amazoncognito.com",
    "api.twitter.com",
    "id.twitch.tv",
    "accounts.spotify.com",
    "login.yahoo.com",
    "public-api.wordpress.com",
    "login.salesforce.com",
    "test.salesforce.com",
    "account.box.com",
    "id.atlassian.com",
    "auth.atlassian.com",
    "ims-na1.adobelogin.com",
    "connect.stripe.com",
    "accounts.shopify.com",
    "login.twilio.com",
    // Keycloak, Dex and GitHub Enterprise use custom domains; matched by path below.
];

const STRONG_PATHS: [&str; 13] = [
    "/oauth2/authorize",
    "/oauth/authorize",
    "/oauth2/token",
    "/oauth/token",
    "/oauth2/",
    "/oauth/",
    "/openid-connect/",
    "/protocol/openid-connect/",
    "/realms/",
    "/connect/authorize",
    "/connect/token",
    "/saml/",
    "/saml2/",
];

const OAUTH_PARAMS: [&str; 6] = [
    "client_id=",
    "redirect_uri=",
    "response_type=",
    "grant_type=",
    "id_token=",
    "access_token=",
];

fn parts(url: &Url) -> (String, String, String) {
    (
        url.host_str().unwrap_or("").to_ascii_lowercase(),
        url.path().to_ascii_lowercase(),
        url.query().unwrap_or("").to_ascii_lowercase(),
    )
}

fn is_known_provider(host: &str) -> bool {
    KNOWN_PROVIDER_HOSTS.iter().any(|known| {
        host == *known
            || host
                .strip_suffix(known)
                .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// Strict: `url` is very likely an OAuth/OIDC/SSO endpoint. Use where a false positive has
/// a visible cost (exempting a page from blocking, rewriting).
pub fn is_oauth_flow(url: &Url) -> bool {
    let (host, path, query) = parts(url);
    is_known_provider(&host)
        || STRONG_PATHS.iter().any(|p| path.contains(p))
        || path.contains("/.well-known/openid-configuration")
        || has_param(&query, &OAUTH_PARAMS)
        // An authorization-code callback: `code` and `state` together (RFC 6749 §4.1.2).
        || (has_param(&query, &["code="]) && has_param(&query, &["state="]))
}

/// A query parameter name at the start of the query or after `&` (not `xclient_id=`).
fn has_param(query: &str, names: &[&str]) -> bool {
    query
        .split('&')
        .any(|pair| names.iter().any(|n| pair.starts_with(n)))
}

/// Broad: `url` is plausibly an OAuth/SSO popup. Use where inclusion is cheap (routing a
/// popup to a small window).
pub fn is_oauth_popup(url: &Url) -> bool {
    if is_oauth_flow(url) {
        return true;
    }
    let (host, path, query) = parts(url);
    const PREFIXES: [&str; 9] = [
        "login.",
        "auth.",
        "sso.",
        "oauth.",
        "signin.",
        "identity.",
        "id.",
        "account.",
        "accounts.",
    ];
    const LOOSE_PATHS: [&str; 5] = ["/signin", "/login", "/callback", "/sso", "/logout"];
    PREFIXES.iter().any(|p| host.starts_with(p))
        || LOOSE_PATHS.iter().any(|p| path.contains(p))
        || has_param(&query, &["scope="])
}

/// The allowlist entry that exempts `host`: the host itself or its longest listed parent.
pub fn allowlist_covering<'a>(host: &str, entries: &'a [String]) -> Option<&'a str> {
    // The same normalisation as the compiled allowlist, so IDN entries match punycode hosts.
    let h = normalize_host(host)?;
    entries
        .iter()
        .filter_map(|entry| normalize_host(entry).map(|e| (entry, e)))
        .filter(|(_, e)| h == *e || h.strip_suffix(e.as_str()).is_some_and(|r| r.ends_with('.')))
        .max_by_key(|(_, e)| e.len())
        .map(|(entry, _)| entry.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn known_provider_hosts() {
        assert!(is_oauth_flow(&u("https://accounts.google.com/signin")));
        assert!(is_oauth_flow(&u("https://acme.okta.com/app")));
        assert!(is_oauth_flow(&u(
            "https://login.microsoftonline.com/common"
        )));
    }

    #[test]
    fn lookalike_host_is_not_a_provider() {
        assert!(!is_oauth_flow(&u("https://myokta.com/")));
        assert!(!is_oauth_flow(&u("https://accounts.google.com.evil.test/")));
    }

    #[test]
    fn ordinary_links_are_not_sign_in() {
        for link in [
            "https://l.facebook.com/l.php?u=https%3A%2F%2Fnews.example%2Fpolitics&h=AT0x",
            "https://www.facebook.com/groups/123",
            "https://github.com/example/repo/pull/400",
            "https://www.reddit.com/r/macapps/comments/abc",
            "https://x.com/someone/status/1",
            "https://www.notion.so/Team-Notes-abc123",
            "https://www.figma.com/file/abc/Design",
            "https://www.linkedin.com/in/someone",
            "https://shop.example/?xclient_id=1",
        ] {
            assert!(!is_oauth_popup(&u(link)), "{link}");
        }
    }

    #[test]
    fn sign_ins_are_detected() {
        for link in [
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=1&redirect_uri=x&response_type=code",
            "https://www.facebook.com/v19.0/dialog/oauth?client_id=1&redirect_uri=https%3A%2F%2Fexample.com",
            "https://github.com/login/oauth/authorize?client_id=1",
            "https://slack.com/oauth/v2/authorize?client_id=1&scope=chat",
            "https://www.reddit.com/api/v1/authorize?client_id=1&response_type=code",
            "https://api.twitter.com/oauth/authenticate?oauth_token=abc",
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?client_id=1",
            "https://appleid.apple.com/auth/authorize?client_id=1",
            "https://sso.corp.example/realms/main/protocol/openid-connect/auth",
        ] {
            assert!(is_oauth_flow(&u(link)), "{link}");
        }
    }

    #[test]
    fn popup_is_broader() {
        let url = u("https://login.example.com/start");
        assert!(!is_oauth_flow(&url));
        assert!(is_oauth_popup(&url));
        assert!(is_oauth_popup(&u("https://example.com/api?scope=read")));
    }

    #[test]
    fn allowlist_picks_longest_parent() {
        let list = vec!["example.com".to_string(), "Docs.Google.com".to_string()];
        assert_eq!(
            allowlist_covering("example.com", &list),
            Some("example.com")
        );
        assert_eq!(
            allowlist_covering("www.example.com", &list),
            Some("example.com")
        );
        assert_eq!(
            allowlist_covering("docs.google.com", &list),
            Some("Docs.Google.com")
        );
        assert_eq!(allowlist_covering("google.com", &list), None);
        assert_eq!(allowlist_covering("notexample.com", &list), None);
        let nested = vec!["example.com".to_string(), "a.example.com".to_string()];
        assert_eq!(
            allowlist_covering("a.example.com", &nested),
            Some("a.example.com")
        );
        assert_eq!(allowlist_covering("x.org", &[]), None);
    }

    #[test]
    fn code_and_state_callback_is_a_flow() {
        assert!(is_oauth_flow(&u(
            "https://app.example/return?code=abc&state=xyz"
        )));
        assert!(!is_oauth_flow(&u("https://app.example/docs?code=abc")));
    }

    #[test]
    fn allowlist_matches_idn_entries() {
        let list = vec!["bücher.example".to_string()];
        let host = u("https://www.bücher.example/")
            .host_str()
            .unwrap()
            .to_string();
        assert_eq!(allowlist_covering(&host, &list), Some("bücher.example"));
    }
}
