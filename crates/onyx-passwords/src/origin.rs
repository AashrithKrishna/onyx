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
    pub fn registrable_domain(&self) -> Option<String> {
        if self.host.parse::<std::net::IpAddr>().is_ok() || self.host.starts_with('[') {
            return None;
        }
        psl::domain_str(&self.host).map(str::to_owned)
    }
}

/// How `saved` matches `page`, or None for no match. Stub: the matching builder (P1) fills
/// this in; for now only an exact match is recognised.
pub fn match_tier(saved: &Origin, page: &Origin) -> Option<MatchTier> {
    (saved == page).then_some(MatchTier::Exact)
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

    #[test]
    fn exact_match_only_for_now() {
        let a = Origin::parse("https://a.test").unwrap();
        assert_eq!(match_tier(&a, &a), Some(MatchTier::Exact));
        assert_eq!(
            match_tier(&a, &Origin::parse("http://a.test").unwrap()),
            None
        );
    }
}
