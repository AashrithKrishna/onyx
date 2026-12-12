//! Origins and site matching. Exact origin (scheme + host + port) is the default match; other
//! hosts under the same registrable domain are a separate tier the user picks. Public-suffix
//! hosts (github.io, herokuapp.com) never share. Opaque origins are refused.

use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Origin {
    /// "https" or "http" (lowercase).
    pub scheme: String,
    /// Lowercase, punycode, no trailing dot.
    pub host: String,
    /// The explicit port, or the scheme's default.
    pub port: u16,
}

/// How well a saved login's origin matches the page's. Ordered best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchTier {
    Exact,
    /// Same scheme and registrable domain, another host: offered only as "other logins for".
    SameSite,
}

impl Origin {
    /// The origin of an http or https URL. Anything else (about:blank, data:, file:, no host)
    /// is opaque and refused.
    pub fn parse(url: &str) -> Result<Origin> {
        let u = url::Url::parse(url).map_err(|_| Error::Invalid("not a URL"))?;
        let scheme = u.scheme();
        if scheme != "http" && scheme != "https" {
            return Err(Error::Invalid("opaque origin"));
        }
        let host = u
            .host_str()
            .ok_or(Error::Invalid("no host"))?
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if host.is_empty() {
            return Err(Error::Invalid("no host"));
        }
        let port = u.port_or_known_default().ok_or(Error::Invalid("no port"))?;
        Ok(Origin {
            scheme: scheme.to_owned(),
            host,
            port,
        })
    }

    /// From the parts WebKit reports for a frame's security origin.
    pub fn from_parts(scheme: &str, host: &str, port: i64) -> Result<Origin> {
        let default = match scheme {
            "https" => 443,
            "http" => 80,
            _ => return Err(Error::Invalid("opaque origin")),
        };
        let port = if port <= 0 {
            default
        } else {
            u16::try_from(port).map_err(|_| Error::Invalid("port"))?
        };
        Origin::parse(&format!(
            "{scheme}://{}:{port}/",
            host.trim_matches(['[', ']'])
        ))
    }

    /// The registrable domain ("example.co.uk"), or None for IP hosts, public suffixes and
    /// single-label hosts.
    /// The site a login belongs to: the registrable domain, or the host for IPs and "localhost".
    pub fn site_key(&self) -> String {
        self.registrable_domain()
            .unwrap_or_else(|| self.host.clone())
    }

    pub fn registrable_domain(&self) -> Option<String> {
        if self.host.parse::<std::net::IpAddr>().is_ok() || self.host.starts_with('[') {
            return None;
        }
        psl::domain_str(&self.host).map(str::to_owned)
    }
}

impl std::fmt::Display for Origin {
    /// "https://example.com" or "http://localhost:8080": the default port is omitted.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let default = if self.scheme == "https" { 443 } else { 80 };
        if self.port == default {
            write!(f, "{}://{}", self.scheme, self.host)
        } else {
            write!(f, "{}://{}:{}", self.scheme, self.host, self.port)
        }
    }
}

/// How `saved` matches `page`, or None for no match.
/// - `Exact`: same scheme, host and port.
/// - `SameSite`: same scheme and port, a different host with the same registrable domain.
///   Never for IP hosts, `localhost`, or hosts that are themselves a public suffix. Suffixes
///   from the private registry (github.io, herokuapp.com) count, so `a.github.io` and
///   `b.github.io` are different sites. http and https never match each other.
pub fn match_tier(saved: &Origin, page: &Origin) -> Option<MatchTier> {
    if saved == page {
        return Some(MatchTier::Exact);
    }
    if saved.scheme != page.scheme || saved.port != page.port {
        return None;
    }
    let local = |h: &str| h == "localhost" || h.ends_with(".localhost");
    if local(&saved.host) || local(&page.host) {
        return None;
    }
    match (saved.registrable_domain(), page.registrable_domain()) {
        (Some(a), Some(b)) if a == b && saved.host != page.host => Some(MatchTier::SameSite),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults_and_ports() {
        let o = Origin::parse("https://Example.COM/a?b#c").unwrap();
        assert_eq!(
            (o.scheme.as_str(), o.host.as_str(), o.port),
            ("https", "example.com", 443)
        );
        assert_eq!(Origin::parse("http://localhost:8080/").unwrap().port, 8080);
        assert_eq!(Origin::parse("http://a.test").unwrap().port, 80);
    }

    #[test]
    fn opaque_origins_are_refused() {
        for u in [
            "about:blank",
            "data:text/html,x",
            "file:///etc/hosts",
            "javascript:1",
            "nope",
        ] {
            assert!(Origin::parse(u).is_err(), "{u}");
        }
        assert!(Origin::from_parts("about", "", 0).is_err());
    }

    #[test]
    fn from_parts_uses_default_port_for_zero() {
        assert_eq!(
            Origin::from_parts("https", "a.test", 0).unwrap(),
            Origin::parse("https://a.test").unwrap()
        );
        assert_eq!(
            Origin::from_parts("http", "a.test", 3000).unwrap().port,
            3000
        );
    }

    #[test]
    fn registrable_domain_skips_ips_and_suffixes() {
        assert_eq!(
            Origin::parse("https://a.b.example.co.uk")
                .unwrap()
                .registrable_domain()
                .as_deref(),
            Some("example.co.uk")
        );
        assert_eq!(
            Origin::parse("http://127.0.0.1:1")
                .unwrap()
                .registrable_domain(),
            None
        );
        assert_eq!(
            Origin::parse("https://github.io")
                .unwrap()
                .registrable_domain(),
            None
        );
    }

    fn tier(a: &str, b: &str) -> Option<MatchTier> {
        match_tier(&Origin::parse(a).unwrap(), &Origin::parse(b).unwrap())
    }

    #[test]
    fn match_tiers_table() {
        use MatchTier::*;
        let rows: &[(&str, &str, Option<MatchTier>)] = &[
            ("https://a.test", "https://a.test/x", Some(Exact)),
            ("https://a.test", "https://A.TEST:443", Some(Exact)),
            ("https://a.test", "http://a.test", None),
            ("http://a.test", "https://a.test", None),
            ("https://a.test", "https://a.test:8443", None),
            (
                "https://example.com",
                "https://login.example.com",
                Some(SameSite),
            ),
            (
                "https://login.example.com",
                "https://www.example.com",
                Some(SameSite),
            ),
            (
                "https://a.example.co.uk",
                "https://b.example.co.uk",
                Some(SameSite),
            ),
            ("https://a.example.co.uk", "https://a.other.co.uk", None),
            ("https://example.com", "https://example.org", None),
            ("https://login.example.com", "http://www.example.com", None),
            ("https://example.com", "https://www.example.com:444", None),
            ("https://evil-example.com", "https://example.com", None),
            ("https://example.com.evil.test", "https://example.com", None),
            // private-registry suffixes: each subdomain is its own site
            ("https://alice.github.io", "https://bob.github.io", None),
            (
                "https://alice.github.io",
                "https://alice.github.io",
                Some(Exact),
            ),
            (
                "https://x.alice.github.io",
                "https://y.alice.github.io",
                Some(SameSite),
            ),
            ("https://a.herokuapp.com", "https://b.herokuapp.com", None),
            ("https://github.io", "https://alice.github.io", None),
            ("https://co.uk", "https://a.co.uk", None),
            // IPs and localhost: exact only
            (
                "http://127.0.0.1:3000",
                "http://127.0.0.1:3000",
                Some(Exact),
            ),
            ("http://127.0.0.1", "http://127.0.0.2", None),
            ("http://[::1]:8080", "http://[::1]:8080", Some(Exact)),
            ("http://localhost", "http://localhost", Some(Exact)),
            ("http://localhost:3000", "http://localhost:4000", None),
            ("http://a.localhost", "http://b.localhost", None),
            ("http://intranet", "http://other", None),
            // IDN is compared in punycode
            (
                "https://bücher.example",
                "https://xn--bcher-kva.example",
                Some(Exact),
            ),
            (
                "https://www.bücher.de",
                "https://shop.xn--bcher-kva.de",
                Some(SameSite),
            ),
            ("https://example.com.", "https://example.com", Some(Exact)),
        ];
        for (a, b, want) in rows {
            assert_eq!(tier(a, b), *want, "{a} vs {b}");
            assert_eq!(tier(b, a), *want, "{b} vs {a} (symmetric)");
        }
    }

    #[test]
    fn display_round_trips() {
        for u in [
            "https://a.test",
            "http://a.test:8080",
            "https://xn--bcher-kva.de",
        ] {
            assert_eq!(Origin::parse(u).unwrap().to_string(), u);
        }
    }
}
