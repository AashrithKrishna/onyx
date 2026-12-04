//! Site routing: domain + optional path prefix -> space. Longest domain wins, then longest path.
use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::boost::Boost;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingRule {
    pub id: Uuid,
    pub domain: String,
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
            path_prefix: path_prefix.map(str::to_string),
            target_space_id,
            is_enabled: true,
        })
    }

    fn covers(&self, host: &str, path: &str) -> bool {
        self.is_enabled
            && !self.domain.is_empty()
            && (host == self.domain || host.ends_with(&format!(".{}", self.domain)))
            && path.starts_with(self.path_prefix.as_deref().unwrap_or(""))
    }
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
        for r in self.rules.iter().filter(|r| r.covers(&host, path)) {
            let key = |r: &RoutingRule| {
                (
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
        self.rules.retain(|r| live.contains(&r.target_space_id));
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
