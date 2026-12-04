//! Ported from Nook's `SearchUtils.swift`: what counts as a URL, and what Return navigates to.

use crate::engines::fill_template;

const SCHEMES: [&str; 7] = [
    "http://",
    "https://",
    "file://",
    "chrome-extension://",
    "moz-extension://",
    "webkit-extension://",
    "safari-web-extension://",
];

fn has_scheme(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    SCHEMES.iter().any(|s| l.starts_with(s))
}

fn host_portion(input: &str) -> &str {
    input.split(['/', '?', '#']).next().unwrap_or(input)
}

fn is_localhost(input: &str) -> bool {
    let h = host_portion(input);
    h == "localhost" || h.starts_with("localhost:")
}

fn is_ip(host: &str) -> bool {
    if host.starts_with('[') || host.contains("::") {
        return true;
    }
    let (addr, port) = match host.split_once(':') {
        Some((a, p)) => (a, Some(p)),
        None => (host, None),
    };
    if port.is_some_and(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    let parts: Vec<_> = addr.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Dotted labels ending in a TLD of 2+ letters: `([\p{L}\p{N}-]+\.)+\p{L}[\p{L}\p{N}-]+(:\d+)?`.
fn looks_like_domain(host: &str) -> bool {
    let name = match host.split_once(':') {
        Some((n, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => n,
        Some(_) => return false,
        None => host,
    };
    let labels: Vec<_> = name.split('.').collect();
    let ok = |c: char| c.is_alphanumeric() || c == '-';
    if labels.len() < 2 || labels.iter().any(|l| l.is_empty() || !l.chars().all(ok)) {
        return false;
    }
    let tld = labels[labels.len() - 1];
    tld.chars().count() >= 2 && tld.chars().next().is_some_and(char::is_alphabetic)
}

fn looks_like_host(input: &str) -> bool {
    if is_localhost(input) {
        return true;
    }
    if input.chars().any(char::is_whitespace) {
        return false;
    }
    let host = host_portion(input);
    is_ip(host) || looks_like_domain(host)
}

/// What Return navigates to: explicit schemes as typed, bare hosts as `https://` (`http://` for
/// localhost and IPs), anything else a search through `query_template`.
pub fn normalize_url(input: &str, query_template: &str) -> String {
    let t = input.trim();
    if has_scheme(t) {
        return t.to_string();
    }
    if is_localhost(t) || (looks_like_host(t) && is_ip(host_portion(t))) {
        return format!("http://{t}");
    }
    if looks_like_host(t) {
        return format!("https://{t}");
    }
    fill_template(query_template, t)
}

/// The same test `normalize_url` navigates on, so the row shown is what Return does.
pub fn is_likely_url(text: &str) -> bool {
    let t = text.trim();
    has_scheme(t) || looks_like_host(t)
}

/// Lowercase host without `www.`. None when the URL has no host.
pub fn host_of(url: &str) -> Option<String> {
    let h = url::Url::parse(url).ok()?.host_str()?.to_lowercase();
    Some(h.strip_prefix("www.").map(str::to_string).unwrap_or(h))
}

/// Whether the typed text starts a tab's host or title: the match that puts the tab above the
/// typed row, so Return switches to it.
pub fn typed_starts_tab(typed: &str, title: &str, url: &str) -> bool {
    let typed = typed.trim().to_lowercase();
    let typed = typed.strip_prefix("www.").unwrap_or(&typed);
    if typed.is_empty() {
        return false;
    }
    host_of(url).is_some_and(|h| h.starts_with(typed)) || title.to_lowercase().starts_with(typed)
}

#[cfg(test)]
mod tests {
    use super::*;
    const G: &str = "https://g.test/search?q={query}";

    #[test]
    fn explicit_scheme_passes_through() {
        assert_eq!(
            normalize_url("  https://a.test/x?y=1 ", G),
            "https://a.test/x?y=1"
        );
        assert_eq!(normalize_url("http://a.test", G), "http://a.test");
        assert_eq!(normalize_url("file:///tmp/x", G), "file:///tmp/x");
    }

    #[test]
    fn localhost_and_ips_get_http() {
        assert_eq!(normalize_url("localhost:3000", G), "http://localhost:3000");
        assert_eq!(
            normalize_url("192.168.1.140:8080/p", G),
            "http://192.168.1.140:8080/p"
        );
        assert_eq!(normalize_url("[::1]:80", G), "http://[::1]:80");
    }

    #[test]
    fn hosts_get_https() {
        assert_eq!(normalize_url("example.test", G), "https://example.test");
        assert_eq!(
            normalize_url("sub.example.test/a?b=1", G),
            "https://sub.example.test/a?b=1"
        );
        assert_eq!(normalize_url("bücher.test", G), "https://bücher.test");
    }

    #[test]
    fn near_misses_are_searches() {
        for s in [
            "3.14",
            "what.",
            "asp.net core",
            "hello world",
            "a.b",
            "foo.1",
        ] {
            assert!(!is_likely_url(s), "{s}");
            assert!(
                normalize_url(s, G).starts_with("https://g.test/search?q="),
                "{s}"
            );
        }
        assert_eq!(
            normalize_url("rust & go", G),
            "https://g.test/search?q=rust%20%26%20go"
        );
    }

    #[test]
    fn is_likely_url_matches_normalize() {
        assert!(is_likely_url("example.test"));
        assert!(is_likely_url("http://x"));
        assert!(is_likely_url("localhost"));
        assert!(is_likely_url("HTTPS://X.test/a"));
        assert!(is_likely_url("file:///tmp/x"));
        assert_eq!(normalize_url("HTTP://A.test", G), "HTTP://A.test");
        assert!(!is_likely_url(""));
    }

    #[test]
    fn typed_starts_tab_strips_www_and_folds_case() {
        assert!(typed_starts_tab("goo", "x", "https://www.google.test/a"));
        assert!(typed_starts_tab("www.goo", "x", "https://google.test/a"));
        assert!(typed_starts_tab(
            "MY NOTES",
            "My notes today",
            "https://z.test"
        ));
        assert!(!typed_starts_tab("", "t", "https://z.test"));
        assert!(!typed_starts_tab("oogle", "t", "https://google.test"));
    }
}
