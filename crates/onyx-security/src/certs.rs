//! Certificate exceptions (this process only), HSTS, and the interstitial's words.

use std::collections::{HashMap, HashSet};

use onyx_engine::CertErrorKind;

/// Hosts the user chose to open despite a bad certificate. Kept in memory only: there is no
/// serde impl and no file, so an exception dies with the process.
#[derive(Default)]
pub struct CertExceptions {
    allowed: HashSet<(String, u16)>,
}

impl CertExceptions {
    pub fn new() -> CertExceptions {
        CertExceptions::default()
    }

    pub fn allow(&mut self, host: &str, port: u16) {
        self.allowed.insert((host.to_lowercase(), port));
    }

    pub fn is_allowed(&self, host: &str, port: u16) -> bool {
        self.allowed.contains(&(host.to_lowercase(), port))
    }

    pub fn clear(&mut self) {
        self.allowed.clear();
    }
}

/// Hosts that sent `Strict-Transport-Security` this session, and whether it covers subdomains.
#[derive(Default)]
pub struct HstsSet {
    hosts: HashMap<String, bool>,
}

impl HstsSet {
    pub fn new() -> HstsSet {
        HstsSet::default()
    }

    /// Records a `Strict-Transport-Security` header. `max-age=0` removes the host; a header
    /// without a valid `max-age` is ignored.
    pub fn note_response(&mut self, host: &str, header: &str) {
        let mut max_age = None;
        let mut subdomains = false;
        for part in header.split(';').map(str::trim) {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            match name.trim().to_ascii_lowercase().as_str() {
                "max-age" => max_age = value.trim().trim_matches('"').parse::<u64>().ok(),
                "includesubdomains" => subdomains = true,
                _ => {}
            }
        }
        let host = host.to_lowercase();
        match max_age {
            Some(0) => {
                self.hosts.remove(&host);
            }
            Some(_) => {
                self.hosts.insert(host, subdomains);
            }
            None => {}
        }
    }

    pub fn covers(&self, host: &str) -> bool {
        let host = host.to_lowercase();
        if self.hosts.contains_key(&host) {
            return true;
        }
        let mut rest = host.as_str();
        while let Some((_, parent)) = rest.split_once('.') {
            if self.hosts.get(parent) == Some(&true) {
                return true;
            }
            rest = parent;
        }
        false
    }
}

/// Bare TLDs that are HSTS-preloaded in Chromium's `transport_security_state_static.json`.
// shortcut: copied by hand, not generated; re-check against Chromium's list when it changes.
pub const PRELOADED_TLDS: &[&str] = &[
    "android",
    "app",
    "bank",
    "boo",
    "chrome",
    "dad",
    "day",
    "dev",
    "eat",
    "esq",
    "fly",
    "foo",
    "gle",
    "gmail",
    "google",
    "hangout",
    "ing",
    "insurance",
    "meet",
    "meme",
    "mov",
    "new",
    "nexus",
    "page",
    "phd",
    "play",
    "prof",
    "rsvp",
    "search",
    "youtube",
    "zip",
];

/// Whether the interstitial may offer "Proceed". Never for an HSTS host.
pub fn can_bypass(host: &str, hsts: &HstsSet) -> bool {
    let host = host.to_lowercase();
    let tld = host.trim_end_matches('.').rsplit('.').next().unwrap_or("");
    !hsts.covers(&host) && !PRELOADED_TLDS.contains(&tld)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterstitialCopy {
    pub title: String,
    pub detail: String,
    pub back_button: String,
    pub proceed_button: Option<String>,
    pub no_proceed_reason: Option<String>,
}

pub fn interstitial_copy(kind: CertErrorKind, host: &str, bypassable: bool) -> InterstitialCopy {
    let why = match kind {
        CertErrorKind::Untrusted => format!("The certificate for {host} isn't trusted."),
        CertErrorKind::UnknownRoot => {
            format!("The certificate for {host} comes from an authority Onyx doesn't recognise.")
        }
        CertErrorKind::Expired => format!("The certificate for {host} has expired."),
        CertErrorKind::NotYetValid => format!(
            "The certificate for {host} isn't valid yet. Check that your Mac's date and time are right."
        ),
    };
    InterstitialCopy {
        title: "Your connection isn't private".to_owned(),
        detail: format!(
            "{why} Someone may be pretending to be this site to steal your passwords or other information."
        ),
        back_button: "Go back".to_owned(),
        proceed_button: bypassable.then(|| format!("Proceed to {host} (unsafe)")),
        no_proceed_reason: (!bypassable)
            .then(|| format!("{host} requires a secure connection, so Onyx can't open it.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exception_is_per_host_and_port() {
        let mut e = CertExceptions::new();
        e.allow("a.test", 443);
        assert!(e.is_allowed("a.test", 443));
        assert!(!e.is_allowed("a.test", 8443));
        assert!(!e.is_allowed("b.test", 443));
        e.clear();
        assert!(!e.is_allowed("a.test", 443));
    }

    #[test]
    fn host_match_is_case_insensitive() {
        let mut e = CertExceptions::new();
        e.allow("A.Test", 443);
        assert!(e.is_allowed("a.TEST", 443));
    }

    #[test]
    fn exceptions_do_not_outlive_the_value() {
        let mut e = CertExceptions::new();
        e.allow("a.test", 443);
        drop(e);
        assert!(!CertExceptions::new().is_allowed("a.test", 443));
    }

    #[test]
    fn hsts_header_parsing() {
        let mut h = HstsSet::new();
        h.note_response("host.test", "max-age=31536000; includeSubDomains");
        assert!(h.covers("host.test"));
        assert!(h.covers("sub.host.test"));
        assert!(!h.covers("otherhost.test"));

        let mut h = HstsSet::new();
        h.note_response("host.test", "max-age=31536000");
        assert!(h.covers("HOST.test"));
        assert!(!h.covers("sub.host.test"));

        h.note_response("host.test", "max-age=0");
        assert!(!h.covers("host.test"));

        h.note_response("x.test", "includeSubDomains");
        assert!(!h.covers("x.test"));
    }

    #[test]
    fn preloaded_tld_cannot_be_bypassed() {
        assert!(!can_bypass("foo.dev", &HstsSet::new()));
        assert!(!can_bypass("shop.APP", &HstsSet::new()));
    }

    #[test]
    fn plain_host_can_be_bypassed() {
        assert!(can_bypass("expired.example.com", &HstsSet::new()));
    }

    #[test]
    fn hsts_host_cannot_be_bypassed() {
        let mut h = HstsSet::new();
        h.note_response("bank.example", "max-age=100");
        assert!(!can_bypass("bank.example", &h));
    }

    #[test]
    fn copy_names_the_host_and_kind() {
        let c = interstitial_copy(CertErrorKind::Expired, "old.example", true);
        assert!(c.detail.contains("old.example"));
        assert!(c.detail.contains("expired"));
        assert_eq!(
            c.proceed_button.as_deref(),
            Some("Proceed to old.example (unsafe)")
        );
        assert_eq!(c.no_proceed_reason, None);
    }

    #[test]
    fn hsts_copy_has_no_proceed_button() {
        let c = interstitial_copy(CertErrorKind::Untrusted, "bank.example", false);
        assert_eq!(c.proceed_button, None);
        assert_eq!(
            c.no_proceed_reason.as_deref(),
            Some("bank.example requires a secure connection, so Onyx can't open it.")
        );
    }

    #[test]
    fn copy_is_sentence_case() {
        let c = interstitial_copy(CertErrorKind::UnknownRoot, "a.test", true);
        for s in [&c.title, &c.back_button, c.proceed_button.as_ref().unwrap()] {
            let mut words = s.split_whitespace();
            assert!(words.next().unwrap().starts_with(char::is_uppercase));
            assert!(
                words.all(|w| !w.starts_with(char::is_uppercase)),
                "not sentence case: {s}"
            );
        }
        assert_eq!(c.title, "Your connection isn't private");
    }
}
