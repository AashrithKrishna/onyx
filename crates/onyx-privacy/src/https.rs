//! HTTPS first: upgrade plain `http` links, fall back once per host when the upgrade fails.

use std::collections::{HashMap, HashSet};

use url::{Host, Url};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Keep,
    Upgrade(Url),
    /// Load over plain http only if the user agrees.
    WarnHttp,
}

pub struct HttpsFirst {
    enabled: bool,
    warn_http: bool,
    /// Hosts whose upgrade failed this session: they load over http.
    failed: HashSet<String>,
    /// Hosts the user agreed to open over plain http this session.
    trusted: HashSet<String>,
    /// Upgrades in flight: host to the http URL it came from.
    pending: HashMap<String, Url>,
    /// Test hook: loopback addresses (and their ports) are upgraded like any site, so a local
    /// server that speaks only http can stand in for one that refuses https.
    loopback_for_test: bool,
}

fn exempt(url: &Url) -> bool {
    match url.host() {
        None => true,
        Some(Host::Ipv4(_) | Host::Ipv6(_)) => true,
        Some(Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            d == "localhost"
                || d.ends_with(".localhost")
                || d.ends_with(".local")
                || d.ends_with(".test")
                || !d.contains('.')
        }
    }
}

impl HttpsFirst {
    pub fn new(enabled: bool, warn_http: bool) -> HttpsFirst {
        HttpsFirst {
            enabled,
            warn_http,
            failed: HashSet::new(),
            trusted: HashSet::new(),
            pending: HashMap::new(),
            loopback_for_test: false,
        }
    }

    /// Test hook: see the field. Also forgets the session's failures and trusts.
    pub fn set_loopback_for_test(&mut self, on: bool) {
        self.loopback_for_test = on;
        self.reset_session();
    }

    pub fn set_options(&mut self, enabled: bool, warn_http: bool) {
        self.enabled = enabled;
        self.warn_http = warn_http;
    }

    /// What to do with a navigation to `url`. `now` is unused today (kept for a future expiry
    /// of the per-session failure list).
    pub fn decide(&mut self, url: &Url, _user_typed_scheme: bool, _now: f64) -> Decision {
        let loopback =
            self.loopback_for_test && matches!(url.host(), Some(Host::Ipv4(a)) if a.is_loopback());
        if url.scheme() != "http" || (exempt(url) && !loopback) {
            return Decision::Keep;
        }
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        // Only the default port is upgraded: another port has no known https twin.
        let upgradable =
            self.enabled && (url.port().is_none() || loopback) && !self.failed.contains(&host);
        if upgradable {
            let mut https = url.clone();
            if https.set_scheme("https").is_ok() {
                self.pending.insert(host, url.clone());
                return Decision::Upgrade(https);
            }
        }
        if self.warn_http && !self.trusted.contains(&host) {
            Decision::WarnHttp
        } else {
            Decision::Keep
        }
    }

    /// The user chose to continue to `host` over plain http: no more warnings this session.
    pub fn trust_http(&mut self, host: &str) {
        self.trusted.insert(host.to_ascii_lowercase());
    }

    /// Records that upgrading `host` failed, so the retry goes straight to http.
    pub fn upgrade_failed(&mut self, host: &str) {
        let host = host.to_ascii_lowercase();
        self.pending.remove(&host);
        self.failed.insert(host);
    }

    /// The upgrade of `host` loaded: a later failure is the site's, not a reason to drop to http.
    pub fn upgrade_ok(&mut self, host: &str) {
        self.pending.remove(&host.to_ascii_lowercase());
    }

    /// `failed` (an https URL) did not load: the http URL to retry once, if we upgraded it.
    pub fn take_fallback(&mut self, failed: &Url) -> Option<Url> {
        if failed.scheme() != "https" {
            return None;
        }
        let host = failed.host_str()?.to_ascii_lowercase();
        let original = self.pending.get(&host)?.clone();
        self.upgrade_failed(&host);
        Some(original)
    }

    pub fn reset_session(&mut self) {
        self.failed.clear();
        self.trusted.clear();
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn upgrades_plain_http_host() {
        let mut h = HttpsFirst::new(true, false);
        assert_eq!(
            h.decide(&u("http://example.com/a?b=1"), false, 0.0),
            Decision::Upgrade(u("https://example.com/a?b=1"))
        );
        assert_eq!(
            h.decide(&u("https://example.com/"), false, 0.0),
            Decision::Keep
        );
        assert_eq!(
            h.decide(&u("http://user:pw@example.com:80/"), false, 0.0),
            Decision::Upgrade(u("https://user:pw@example.com/"))
        );
    }

    #[test]
    fn explicit_http_typed_is_upgraded_too() {
        let mut h = HttpsFirst::new(true, false);
        assert_eq!(
            h.decide(&u("http://example.com/"), true, 0.0),
            Decision::Upgrade(u("https://example.com/"))
        );
    }

    #[test]
    fn localhost_ip_and_local_names_are_kept() {
        let mut h = HttpsFirst::new(true, true);
        for s in [
            "http://localhost/",
            "http://127.0.0.1:8080/",
            "http://[::1]/",
            "http://printer.local/",
            "http://a.test/",
            "http://intranet/",
        ] {
            assert_eq!(h.decide(&u(s), false, 0.0), Decision::Keep, "{s}");
        }
    }

    #[test]
    fn failed_upgrade_falls_back_once_per_session() {
        let mut h = HttpsFirst::new(true, false);
        let http = u("http://example.com/x");
        let Decision::Upgrade(https) = h.decide(&http, false, 0.0) else {
            panic!()
        };
        assert_eq!(h.take_fallback(&https), Some(http.clone()));
        assert_eq!(h.take_fallback(&https), None);
        assert_eq!(h.decide(&http, false, 0.0), Decision::Keep);
        h.reset_session();
        assert!(matches!(h.decide(&http, false, 0.0), Decision::Upgrade(_)));
    }

    #[test]
    fn successful_upgrade_never_falls_back_later() {
        let mut h = HttpsFirst::new(true, false);
        let Decision::Upgrade(https) = h.decide(&u("http://example.com/"), false, 0.0) else {
            panic!()
        };
        h.upgrade_ok("example.com");
        assert_eq!(h.take_fallback(&https), None);
    }

    #[test]
    fn loopback_test_hook_upgrades_a_local_server_and_keeps_its_port() {
        let mut h = HttpsFirst::new(true, false);
        let url = u("http://127.0.0.1:8080/p");
        assert_eq!(h.decide(&url, true, 0.0), Decision::Keep);
        h.set_loopback_for_test(true);
        let Decision::Upgrade(https) = h.decide(&url, true, 0.0) else {
            panic!()
        };
        assert_eq!(https, u("https://127.0.0.1:8080/p"));
        assert_eq!(h.take_fallback(&https), Some(url.clone()));
        assert_eq!(h.decide(&url, true, 0.0), Decision::Keep);
        h.set_loopback_for_test(false);
        assert_eq!(h.decide(&url, true, 0.0), Decision::Keep);
    }

    #[test]
    fn custom_port_is_not_upgraded() {
        let mut h = HttpsFirst::new(true, false);
        assert_eq!(
            h.decide(&u("http://example.com:8080/"), false, 0.0),
            Decision::Keep
        );
    }

    #[test]
    fn warn_http_returns_warning_after_the_upgrade_failed() {
        let mut h = HttpsFirst::new(true, true);
        let url = u("http://example.com/");
        assert!(matches!(h.decide(&url, true, 0.0), Decision::Upgrade(_)));
        h.upgrade_failed("example.com");
        assert_eq!(h.decide(&url, true, 0.0), Decision::WarnHttp);
        // A custom port has no https twin, so it warns at once.
        assert_eq!(
            h.decide(&u("http://other.com:8080/"), false, 0.0),
            Decision::WarnHttp
        );
    }

    #[test]
    fn trusted_host_is_not_warned_again() {
        let mut h = HttpsFirst::new(true, true);
        let url = u("http://example.com/");
        h.upgrade_failed("example.com");
        assert_eq!(h.decide(&url, true, 0.0), Decision::WarnHttp);
        h.trust_http("Example.com");
        assert_eq!(h.decide(&url, true, 0.0), Decision::Keep);
    }

    #[test]
    fn disabled_keeps_everything() {
        let mut h = HttpsFirst::new(false, false);
        assert_eq!(
            h.decide(&u("http://example.com/"), false, 0.0),
            Decision::Keep
        );
    }
}
