//! `$removeparam` for main-frame navigations. Ports Nook's `TrackingParamStripper.swift`:
//! WebKit content rules cannot rewrite URLs, so these rules are parsed from the raw lines
//! and the app restarts the navigation without the parameters.
//!
//! Supported forms (uBO/AdGuard):
//!   `||host^$removeparam=name`, `||host/path$removeparam=/regex/`, `$removeparam=name`,
//!   `||host^$removeparam` (every parameter), `domain=a.com|~b.com`, `denyallow=a.com|b.com`,
//!   `doc`/`document`/party options (ignored), and `@@` exceptions of each.
//!
//! shortcut: pattern matching is host-suffix plus substring, not full ABP pattern
//! semantics; upgrade to adblock-rust's matcher if list authors start relying on wildcards.

use crate::oauth::is_oauth_flow;
use percent_encoding::percent_decode_str;
use regex::{Regex, RegexBuilder};
use std::collections::HashMap;
use std::sync::OnceLock;
use url::Url;

enum Param {
    All,
    Name(String),
    Regex(Regex),
}

impl Param {
    fn matches(&self, name: &str, value: Option<&str>) -> bool {
        match self {
            Param::All => true,
            Param::Name(n) => n == name,
            Param::Regex(re) => {
                let pair = value.map_or_else(|| name.to_owned(), |v| format!("{name}={v}"));
                re.is_match(&pair) || re.is_match(name)
            }
        }
    }
}

struct Rule {
    /// From `||host^`; `None` for a generic rule.
    host: Option<String>,
    /// Pattern text after the host, matched as a substring of the URL.
    path_hint: Option<String>,
    param: Param,
    permitted: Vec<String>,
    restricted: Vec<String>,
    exception: bool,
}

fn covers(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
}

impl Rule {
    fn matches(&self, url: &Url, host: &str) -> bool {
        if self.host.as_deref().is_some_and(|h| !covers(host, h)) {
            return false;
        }
        // A slash-prefixed hint names a path; only a hint with `?` may look into the query.
        let haystack = match &self.path_hint {
            Some(p) if p.starts_with('/') && !p.contains('?') => url.path(),
            _ => url.as_str(),
        };
        if self
            .path_hint
            .as_deref()
            .is_some_and(|p| !haystack.contains(p))
        {
            return false;
        }
        if self.restricted.iter().any(|d| covers(host, d)) {
            return false;
        }
        self.permitted.is_empty() || self.permitted.iter().any(|d| covers(host, d))
    }
}

#[derive(Default)]
pub struct TrackingParamStripper {
    host_rules: HashMap<String, Vec<Rule>>,
    generic_rules: Vec<Rule>,
    count: usize,
}

impl TrackingParamStripper {
    /// Reads the `removeparam` rules out of filter list text; other lines are ignored.
    pub fn new(text: &str) -> Self {
        let mut s = Self::default();
        for rule in text
            .lines()
            .filter(|l| l.contains("removeparam"))
            .filter_map(parse)
        {
            s.count += 1;
            match &rule.host {
                Some(h) => s.host_rules.entry(h.clone()).or_default().push(rule),
                None => s.generic_rules.push(rule),
            }
        }
        s
    }

    pub fn rule_count(&self) -> usize {
        self.count
    }

    /// `url` without its tracking parameters, or `None` when nothing is removed. OAuth URLs
    /// are never rewritten: their parameters are the sign-in.
    pub fn strip(&self, url: &Url) -> Option<Url> {
        if self.count == 0 || !matches!(url.scheme(), "http" | "https") || is_oauth_flow(url) {
            return None;
        }
        let host = url.host_str()?.to_ascii_lowercase();
        let query = url.query().filter(|q| !q.is_empty())?;

        let mut candidates: Vec<&Rule> = self.generic_rules.iter().collect();
        let mut h = host.as_str();
        loop {
            if let Some(list) = self.host_rules.get(h) {
                candidates.extend(list);
            }
            match h.split_once('.') {
                Some((_, parent)) if parent.contains('.') => h = parent,
                _ => break,
            }
        }
        let applicable: Vec<&Rule> = candidates
            .into_iter()
            .filter(|r| r.matches(url, &host))
            .collect();
        if !applicable.iter().any(|r| !r.exception) {
            return None;
        }
        if applicable
            .iter()
            .any(|r| r.exception && matches!(r.param, Param::All))
        {
            return None;
        }

        let pieces: Vec<&str> = query.split('&').collect();
        let kept: Vec<&str> = pieces
            .iter()
            .copied()
            .filter(|piece| {
                let (raw_name, raw_value) = match piece.split_once('=') {
                    Some((n, v)) => (n, Some(v)),
                    None => (*piece, None),
                };
                let name = decode(raw_name);
                let value = raw_value.map(decode);
                let removed = applicable
                    .iter()
                    .any(|r| !r.exception && r.param.matches(&name, value.as_deref()));
                let excepted = applicable
                    .iter()
                    .any(|r| r.exception && r.param.matches(&name, value.as_deref()));
                !(removed && !excepted)
            })
            .collect();
        if kept.len() == pieces.len() {
            return None;
        }
        let mut out = url.clone();
        out.set_query((!kept.is_empty()).then(|| kept.join("&")).as_deref());
        Some(out)
    }
}

fn decode(s: &str) -> String {
    percent_decode_str(&s.replace('+', " "))
        .decode_utf8_lossy()
        .into_owned()
}

/// `url` stripped by the rules in the bundled lists (built once, on first use).
pub fn strip_tracking_params(url: &Url) -> Option<Url> {
    static BUNDLED: OnceLock<TrackingParamStripper> = OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            let text: Vec<String> = crate::bundled_lists().into_iter().map(|l| l.text).collect();
            TrackingParamStripper::new(&text.join("\n"))
        })
        .strip(url)
}

const IGNORED_OPTIONS: [&str; 10] = [
    "doc",
    "document",
    "~third-party",
    "3p",
    "~3p",
    "third-party",
    "first-party",
    "1p",
    "~1p",
    "important",
];

fn parse(raw: &str) -> Option<Rule> {
    let mut line = raw.trim();
    if line.starts_with('!') || line.contains("##") || line.contains("#$#") {
        return None;
    }
    let exception = line.starts_with("@@");
    if exception {
        line = &line[2..];
    }
    // The first `$` ends the pattern, so a regex value may end in `$`. A regex pattern
    // (`/.../$opts`) may itself hold `$`, so it splits at the last one instead.
    let (pattern, options) = if line.starts_with('/') {
        line.rsplit_once('$')?
    } else {
        line.split_once('$')?
    };

    let mut param = None;
    let (mut permitted, mut restricted) = (Vec::new(), Vec::new());
    for opt in options.split(',') {
        if opt == "removeparam" {
            param = Some(Param::All);
        } else if let Some(value) = opt.strip_prefix("removeparam=") {
            if value.starts_with('~') {
                return None; // inverted form: unsupported
            }
            param = Some(parse_param(value)?);
        } else if let Some(domains) = opt.strip_prefix("domain=") {
            for d in domains.split('|') {
                match d.strip_prefix('~') {
                    Some(d) => restricted.push(d.to_ascii_lowercase()),
                    None => permitted.push(d.to_ascii_lowercase()),
                }
            }
        } else if let Some(domains) = opt.strip_prefix("denyallow=") {
            // For a navigation the request host is the page host, so these are exclusions.
            restricted.extend(domains.split('|').map(str::to_ascii_lowercase));
        } else if IGNORED_OPTIONS.contains(&opt) || opt.starts_with("app=") {
            continue;
        } else {
            return None; // a resource-type or other option: not a navigation rule
        }
    }
    let param = param?;

    let (mut host, mut path_hint) = (None, None);
    if let Some(rest) = pattern.strip_prefix("||") {
        let end = rest.find(['^', '/', '*', '?']).unwrap_or(rest.len());
        host = Some(rest[..end].to_ascii_lowercase());
        let hint = rest[end..]
            .strip_prefix('^')
            .unwrap_or(&rest[end..])
            .replace('*', "");
        path_hint = (!hint.is_empty()).then_some(hint);
    } else if !pattern.is_empty() && pattern != "*" {
        let hint = pattern.replace('*', "");
        let hint = hint.strip_prefix('|').unwrap_or(&hint);
        let hint = hint.strip_suffix('|').unwrap_or(hint);
        path_hint = (!hint.is_empty()).then(|| hint.to_owned());
    }
    // A bare `$removeparam` strips every parameter from every navigation, OAuth callbacks included.
    // An exception of that form is harmless and switches stripping off everywhere it applies.
    if !exception
        && matches!(param, Param::All)
        && host.is_none()
        && path_hint.is_none()
        && permitted.is_empty()
    {
        return None;
    }
    Some(Rule {
        host,
        path_hint,
        param,
        permitted,
        restricted,
        exception,
    })
}

fn parse_param(value: &str) -> Option<Param> {
    if value.len() > 2 && value.starts_with('/') {
        let end = value.rfind('/').filter(|&i| i > 0)?;
        let body = &value[1..end];
        let flags = &value[end + 1..];
        // These run for every navigation; a long pattern from a list is not worth the risk.
        if body.len() > 200 {
            return None;
        }
        // Lookarounds and backreferences fail to compile here and the rule is dropped.
        let re = RegexBuilder::new(body)
            .case_insensitive(flags.contains('i'))
            .size_limit(1 << 20)
            .build()
            .ok()?;
        return Some(Param::Regex(re));
    }
    (!value.is_empty()).then(|| Param::Name(value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(rules: &str, url: &str) -> Option<String> {
        TrackingParamStripper::new(rules)
            .strip(&Url::parse(url).unwrap())
            .map(String::from)
    }

    #[test]
    fn strips_named_param() {
        assert_eq!(
            strip(
                "$removeparam=gclid",
                "https://shop.example/a?x=1&gclid=abc&y=%20b"
            )
            .as_deref(),
            Some("https://shop.example/a?x=1&y=%20b")
        );
        assert_eq!(
            strip("$removeparam=gclid", "https://shop.example/a?gclid=abc").as_deref(),
            Some("https://shop.example/a")
        );
        assert_eq!(
            strip("$removeparam=gclid", "https://shop.example/a?x=1"),
            None
        );
    }

    #[test]
    fn host_rule_only_on_its_host() {
        let rules = "||trib.al$removeparam=fbclid";
        assert!(strip(rules, "https://www.trib.al/x?fbclid=1").is_some());
        assert!(strip(rules, "https://nottrib.al/x?fbclid=1").is_none());
        assert!(strip(rules, "https://example.com/x?fbclid=1").is_none());
    }

    #[test]
    fn path_hint_must_appear() {
        let rules = "||example.com/track$removeparam=ref";
        assert!(strip(rules, "https://example.com/track/1?ref=x").is_some());
        assert!(strip(rules, "https://example.com/other?ref=x").is_none());
    }

    #[test]
    fn regex_param() {
        let rules = "||store.example^$removeparam=/utm_/";
        assert_eq!(
            strip(rules, "https://store.example/?utm_a=1&keep=2&x_utm_b=3").as_deref(),
            Some("https://store.example/?keep=2")
        );
        // Lookarounds do not compile in Rust's regex: the rule is dropped, not misapplied.
        assert_eq!(
            TrackingParamStripper::new("$removeparam=/^(?!keep)/").rule_count(),
            0
        );
    }

    #[test]
    fn exception_keeps_param() {
        let rules = "$removeparam=utm_source\n@@||hobby.example^$removeparam=utm_source";
        assert!(strip(rules, "https://a.example/?utm_source=x").is_some());
        assert!(strip(rules, "https://hobby.example/?utm_source=x").is_none());
    }

    #[test]
    fn exception_all_disables_rule() {
        let rules = "$removeparam=gclid\n@@||bank.example^$removeparam";
        assert!(strip(rules, "https://bank.example/?gclid=1").is_none());
    }

    #[test]
    fn domain_and_denyallow_scoping() {
        let rules = "$removeparam=ref,domain=a.example|~b.a.example\n\
                     $denyallow=c.example|d.example,removeparam=utm_medium";
        assert!(strip(rules, "https://x.a.example/?ref=1").is_some());
        assert!(strip(rules, "https://b.a.example/?ref=1").is_none());
        assert!(strip(rules, "https://other.example/?ref=1").is_none());
        assert!(strip(rules, "https://other.example/?utm_medium=1").is_some());
        assert!(strip(rules, "https://www.c.example/?utm_medium=1").is_none());
    }

    #[test]
    fn bare_removeparam_is_refused() {
        assert_eq!(TrackingParamStripper::new("$removeparam").rule_count(), 0);
        assert_eq!(TrackingParamStripper::new("*$removeparam").rule_count(), 0);
    }

    #[test]
    fn inverted_and_resource_type_rules_are_ignored() {
        let s = TrackingParamStripper::new(
            "$removeparam=~keep\n||a.example^$removeparam=x,xhr\n! $removeparam=gclid\nexample.com##.removeparam",
        );
        assert_eq!(s.rule_count(), 0);
    }

    #[test]
    fn non_web_and_queryless_urls_return_none() {
        assert_eq!(strip("$removeparam=gclid", "https://shop.example/a"), None);
        assert_eq!(
            strip("$removeparam=gclid", "ftp://shop.example/a?gclid=1"),
            None
        );
    }

    #[test]
    fn oauth_urls_are_never_rewritten() {
        let url = "https://accounts.google.com/o/oauth2/v2/auth?client_id=1&utm_source=x";
        assert_eq!(strip("$removeparam=utm_source", url), None);
    }

    #[test]
    fn path_hint_does_not_match_inside_the_query() {
        let rules = "||example.com/track$removeparam=ref";
        assert!(strip(rules, "https://example.com/other?next=/track&ref=x").is_none());
    }

    #[test]
    fn global_exception_switches_stripping_off() {
        let rules = "$removeparam=gclid\n@@$removeparam";
        assert!(strip(rules, "https://shop.example/?gclid=1").is_none());
    }

    #[test]
    fn regex_value_may_end_in_dollar() {
        let rules = "$removeparam=/^ref=campaign$/";
        assert_eq!(
            strip(rules, "https://shop.example/?ref=campaign&ref=other").as_deref(),
            Some("https://shop.example/?ref=other")
        );
    }
}
