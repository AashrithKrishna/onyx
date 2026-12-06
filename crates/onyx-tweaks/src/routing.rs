//! Site routing: a rule says which space a link opens in. A rule matches a domain with an
//! optional path prefix (the default), an exact address, or a regular expression over the whole
//! address. Exact beats regular expression beats domain; among domains the longest wins, then
//! the longest path.
use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::boost::Boost;

/// A rule whose target is this opens links in the space that was current before this one.
pub const MOST_RECENT: Uuid = Uuid::nil();

/// How a rule's `domain` text is matched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MatchKind {
    /// The site and its subdomains, under the optional path prefix.
    #[default]
    Domain,
    /// The whole address, ignoring a trailing slash and any `#fragment`.
    Exact,
    /// A regular expression searched in the whole address.
    Regex,
}

fn is_domain(k: &MatchKind) -> bool {
    *k == MatchKind::Domain
}

/// Longest regular expression a rule accepts.
const MAX_PATTERN: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingRule {
    pub id: Uuid,
    /// The domain, or for the other kinds the address or expression.
    pub domain: String,
    #[serde(default, skip_serializing_if = "is_domain")]
    pub match_kind: MatchKind,
    #[serde(default)]
    pub path_prefix: Option<String>,
    pub target_space_id: Uuid,
    #[serde(default = "yes")]
    pub is_enabled: bool,
}

fn yes() -> bool {
    true
}

impl RoutingRule {
    /// `None` when the domain could match too much (a bare `com`, a wildcard, a port).
    pub fn new(domain: &str, path_prefix: Option<&str>, target_space_id: Uuid) -> Option<Self> {
        let domain = Boost::normalize_host(domain);
        (!domain.is_empty()).then(|| RoutingRule {
            id: Uuid::new_v4(),
            domain,
            match_kind: MatchKind::Domain,
            path_prefix: path_prefix.map(str::to_string),
            target_space_id,
            is_enabled: true,
        })
    }

    /// A rule of `kind` for `pattern`. `None` when the text is no use: not a host, not a web
    /// address, or not a valid (or too long) expression.
    pub fn with_kind(kind: MatchKind, pattern: &str, target_space_id: Uuid) -> Option<Self> {
        let pattern = pattern.trim();
        let stored = match kind {
            MatchKind::Domain => return Self::new(pattern, None, target_space_id),
            MatchKind::Exact => normal_address(&Url::parse(pattern).ok()?)?,
            MatchKind::Regex => (pattern.len() <= MAX_PATTERN
                && regex::Regex::new(pattern).is_ok())
            .then(|| pattern.to_string())?,
        };
        Some(RoutingRule {
            id: Uuid::new_v4(),
            domain: stored,
            match_kind: kind,
            path_prefix: None,
            target_space_id,
            is_enabled: true,
        })
    }

    fn covers(&self, url: &Url, host: &str, path: &str) -> bool {
        if !self.is_enabled || self.domain.is_empty() {
            return false;
        }
        match self.match_kind {
            MatchKind::Domain => {
                (host == self.domain || host.ends_with(&format!(".{}", self.domain)))
                    && path.starts_with(self.path_prefix.as_deref().unwrap_or(""))
            }
            MatchKind::Exact => normal_address(url).is_some_and(|a| a == self.domain),
            MatchKind::Regex => {
                regex::Regex::new(&self.domain).is_ok_and(|re| re.is_match(url.as_str()))
            }
        }
    }

    /// Which kind wins when several rules cover a link: exact, then expression, then domain.
    fn rank(&self) -> u8 {
        match self.match_kind {
            MatchKind::Exact => 2,
            MatchKind::Regex => 1,
            MatchKind::Domain => 0,
        }
    }
}

/// An http(s) address with a host, without fragment or trailing slash on the path.
fn normal_address(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    let mut u = url.clone();
    u.set_fragment(None);
    let s = u.as_str();
    Some(s.strip_suffix('/').unwrap_or(s).to_string())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoutingTable {
    pub rules: Vec<RoutingRule>,
}

impl RoutingTable {
    /// The enabled rule for `url`: a rule covers its domain and every subdomain; the longest
    /// domain wins, then the longest path prefix. On a full tie the earlier rule wins.
    pub fn best(&self, url: &Url) -> Option<&RoutingRule> {
        let host = url.host_str()?.to_ascii_lowercase();
        let path = url.path();
        let mut best: Option<&RoutingRule> = None;
        for r in self.rules.iter().filter(|r| r.covers(url, &host, path)) {
            let key = |r: &RoutingRule| {
                (
                    r.rank(),
                    r.domain.len(),
                    r.path_prefix.as_ref().map_or(0, String::len),
                )
            };
            if best.is_none_or(|b| key(r) > key(b)) {
                best = Some(r);
            }
        }
        best
    }

    pub fn route(&self, url: &Url) -> Option<Uuid> {
        self.best(url).map(|r| r.target_space_id)
    }

    /// Drops rules whose space is gone. True when anything changed.
    pub fn drop_dead_targets(&mut self, live: &HashSet<Uuid>) -> bool {
        let before = self.rules.len();
        self.rules
            .retain(|r| r.target_space_id == MOST_RECENT || live.contains(&r.target_space_id));
        self.rules.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }
    fn table(rules: Vec<RoutingRule>) -> RoutingTable {
        RoutingTable { rules }
    }

    #[test]
    fn exact_and_subdomain_match() {
        let s = Uuid::new_v4();
        let t = table(vec![RoutingRule::new("example.com", None, s).unwrap()]);
        assert_eq!(t.route(&u("https://example.com/a")), Some(s));
        assert_eq!(t.route(&u("https://m.Example.com/")), Some(s));
    }

    #[test]
    fn lookalike_domain_no_match() {
        let t = table(vec![
            RoutingRule::new("example.com", None, Uuid::new_v4()).unwrap(),
        ]);
        assert_eq!(t.route(&u("https://notexample.com/")), None);
        assert_eq!(t.route(&u("https://example.com.evil.io/")), None);
    }

    #[test]
    fn longest_domain_wins() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let t = table(vec![
            RoutingRule::new("example.com", None, a).unwrap(),
            RoutingRule::new("docs.example.com", None, b).unwrap(),
        ]);
        assert_eq!(t.route(&u("https://docs.example.com/")), Some(b));
        assert_eq!(t.route(&u("https://www.example.com/")), Some(a));
    }

    #[test]
    fn longest_path_prefix_wins_on_equal_domain() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let t = table(vec![
            RoutingRule::new("example.com", None, a).unwrap(),
            RoutingRule::new("example.com", Some("/work"), b).unwrap(),
            RoutingRule::new("example.com", Some("/work/deep"), c).unwrap(),
        ]);
        assert_eq!(t.route(&u("https://example.com/work/deep/x")), Some(c));
        assert_eq!(t.route(&u("https://example.com/work/x")), Some(b));
        assert_eq!(t.route(&u("https://example.com/other")), Some(a));
    }

    #[test]
    fn exact_address_matches_only_that_page() {
        let s = Uuid::new_v4();
        let r = RoutingRule::with_kind(MatchKind::Exact, "https://example.com/a/", s).unwrap();
        let t = table(vec![r]);
        assert_eq!(t.route(&u("https://example.com/a")), Some(s));
        assert_eq!(t.route(&u("https://example.com/a/#frag")), Some(s));
        assert_eq!(t.route(&u("https://example.com/a/b")), None);
        assert_eq!(t.route(&u("https://example.com/a?x=1")), None);
        assert!(RoutingRule::with_kind(MatchKind::Exact, "example.com", s).is_none());
        assert!(RoutingRule::with_kind(MatchKind::Exact, "ftp://example.com/", s).is_none());
    }

    #[test]
    fn regex_matches_the_whole_address_and_bad_ones_are_refused() {
        let s = Uuid::new_v4();
        let r = RoutingRule::with_kind(MatchKind::Regex, r"^https://github\.com/(acme|corp)/", s)
            .unwrap();
        let t = table(vec![r]);
        assert_eq!(t.route(&u("https://github.com/acme/repo")), Some(s));
        assert_eq!(t.route(&u("https://github.com/other/repo")), None);
        assert!(RoutingRule::with_kind(MatchKind::Regex, "(unclosed", s).is_none());
        assert!(RoutingRule::with_kind(MatchKind::Regex, &"a".repeat(301), s).is_none());
    }

    #[test]
    fn exact_beats_regex_beats_domain() {
        let (d, g, e) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut rules = vec![
            RoutingRule::with_kind(MatchKind::Domain, "example.com", d).unwrap(),
            RoutingRule::with_kind(MatchKind::Regex, "example", g).unwrap(),
            RoutingRule::with_kind(MatchKind::Exact, "https://example.com/x", e).unwrap(),
        ];
        assert_eq!(
            table(rules.clone()).route(&u("https://example.com/x")),
            Some(e)
        );
        assert_eq!(
            table(rules.clone()).route(&u("https://example.com/y")),
            Some(g)
        );
        rules.remove(1);
        assert_eq!(table(rules).route(&u("https://example.com/y")), Some(d));
    }

    #[test]
    fn kind_is_stored_only_when_not_domain_and_the_most_recent_target_survives() {
        let s = Uuid::new_v4();
        let plain = serde_json::to_string(&RoutingRule::new("a.com", None, s).unwrap()).unwrap();
        assert!(!plain.contains("matchKind"));
        let rx = RoutingRule::with_kind(MatchKind::Regex, "a", MOST_RECENT).unwrap();
        let json = serde_json::to_string(&rx).unwrap();
        assert!(json.contains("\"matchKind\":\"regex\""));
        assert_eq!(serde_json::from_str::<RoutingRule>(&json).unwrap(), rx);
        let mut t = table(vec![rx]);
        assert!(!t.drop_dead_targets(&HashSet::new()));
    }

    #[test]
    fn disabled_rule_ignored() {
        let mut r = RoutingRule::new("example.com", None, Uuid::new_v4()).unwrap();
        r.is_enabled = false;
        assert_eq!(table(vec![r]).route(&u("https://example.com/")), None);
    }

    #[test]
    fn path_prefix_must_match() {
        let t = table(vec![
            RoutingRule::new("example.com", Some("/work"), Uuid::new_v4()).unwrap(),
        ]);
        assert_eq!(t.route(&u("https://example.com/home")), None);
    }

    #[test]
    fn domain_normalised_from_url_text() {
        assert_eq!(
            RoutingRule::new("https://www.Example.com/path", None, Uuid::new_v4())
                .unwrap()
                .domain,
            "example.com"
        );
    }

    #[test]
    fn drop_dead_targets_removes_rules_for_gone_spaces() {
        let (live, dead) = (Uuid::new_v4(), Uuid::new_v4());
        let mut t = table(vec![
            RoutingRule::new("a.com", None, live).unwrap(),
            RoutingRule::new("b.com", None, dead).unwrap(),
        ]);
        assert!(t.drop_dead_targets(&HashSet::from([live])));
        assert_eq!(t.rules.len(), 1);
        assert!(!t.drop_dead_targets(&HashSet::from([live])));
    }

    #[test]
    fn overbroad_or_port_domains_are_refused() {
        for d in ["com", "*.com", "example.com:8080", ""] {
            assert!(RoutingRule::new(d, None, Uuid::new_v4()).is_none(), "{d}");
        }
    }

    #[test]
    fn serde_matches_nook_keys() {
        let json = r#"[{"id":"11111111-1111-1111-1111-111111111111","domain":"example.com","pathPrefix":"/x","targetSpaceId":"22222222-2222-2222-2222-222222222222","isEnabled":true}]"#;
        let t: RoutingTable = serde_json::from_str(json).unwrap();
        assert_eq!(t.rules[0].path_prefix.as_deref(), Some("/x"));
        let back = serde_json::to_string(&t).unwrap();
        assert!(back.contains("targetSpaceId") && back.contains("pathPrefix"));
    }
}
