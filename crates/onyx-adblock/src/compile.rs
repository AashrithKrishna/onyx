//! Filter text to WKContentRuleList JSON. Ports `content_blocking_ffi.rs` and the chunking
//! and caching parts of `ContentRuleListCompiler.swift`.

use crate::FilterList;
use adblock::content_blocking::{CbRule, CbRuleEquivalent, CbTrigger, CbType};
use adblock::filters::cosmetic::CosmeticFilterMask;
use adblock::lists::{ParseOptions, ParsedLine, parse_filter};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// Rules per compiled list, as in Nook. WebKit compiles larger lists, but slowly and with
/// occasional failures; each list is loaded into every WebContent process.
pub const CHUNK_SIZE: usize = 30_000;

/// Part of every cache key. Bump it when the converter's output changes for the same input.
pub(crate) const CONVERTER_VERSION: &str = "onyx-adblock-cb-v1";

/// The compiled rule lists for a set of filter lists and an allowlist.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Compiled {
    /// WKContentRuleList JSON arrays, each at most `CHUNK_SIZE` converted rules plus the
    /// allowlist's `ignore-previous-rules` entries.
    pub chunks: Vec<String>,
    /// Cache key: `rules_sha(lists, allowlist)`.
    pub sha: String,
    /// Converted rules, before chunking (allowlist entries not counted).
    pub rule_count: usize,
    /// Lines skipped on purpose: `#@#` exceptions, `$badfilter` and the rules they cancel.
    pub skipped: usize,
    /// Lines with no WebKit equivalent. Procedural cosmetics come back through
    /// `CosmeticEngine`, `$removeparam` through `TrackingParamStripper`; `$redirect`,
    /// regex lookarounds and similar are lost.
    pub unconverted: usize,
}

/// Convert and chunk `lists`; every chunk ends with one `ignore-previous-rules` entry per
/// allowlisted host, since `ignore-previous-rules` only reaches rules in its own list.
pub fn compile_rule_lists(lists: &[FilterList], allowlist: &[String]) -> Compiled {
    let mut conversion = Conversion::default();
    for list in lists {
        conversion.add_text(&list.text);
    }
    let converted = conversion.finish();
    let exempt = allowlist_rules(allowlist);
    let chunks = converted
        .rules
        .chunks(CHUNK_SIZE)
        .map(|chunk| {
            let all: Vec<&CbRule> = chunk.iter().chain(exempt.iter()).collect();
            serde_json::to_string(&all).expect("CbRule always serializes")
        })
        .collect();
    Compiled {
        chunks,
        sha: rules_sha(lists, allowlist),
        rule_count: converted.rules.len(),
        skipped: converted.skipped,
        unconverted: converted.unconverted,
    }
}

/// SHA-256 over the converter version, each list's trust and text, and the allowlist.
pub fn rules_sha(lists: &[FilterList], allowlist: &[String]) -> String {
    let mut h = Sha256::new();
    h.update(CONVERTER_VERSION);
    for list in lists {
        h.update([0, u8::from(list.trusted)]);
        h.update(&list.text);
    }
    h.update([1]);
    for host in normalized_allowlist(allowlist) {
        h.update(host);
        h.update([0]);
    }
    hex(&h.finalize())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Allowlist entries as lowercase ASCII (punycode) domains, sorted and deduplicated.
/// Anything that is not a domain name is dropped.
fn normalized_allowlist(allowlist: &[String]) -> Vec<String> {
    let mut hosts: Vec<String> = allowlist
        .iter()
        .filter_map(|e| match url::Host::parse(e.trim()) {
            Ok(url::Host::Domain(d)) if !d.is_empty() => Some(d),
            _ => None,
        })
        .collect();
    hosts.sort();
    hosts.dedup();
    hosts
}

fn allowlist_rules(allowlist: &[String]) -> Vec<CbRule> {
    normalized_allowlist(allowlist)
        .into_iter()
        .map(|host| CbRule {
            trigger: CbTrigger {
                url_filter: ".*".into(),
                if_domain: Some(vec![format!("*{host}")]),
                ..CbTrigger::default()
            },
            action: adblock::content_blocking::CbAction {
                typ: CbType::IgnorePreviousRules,
                selector: None,
            },
        })
        .collect()
}

#[derive(Default)]
pub(crate) struct Converted {
    pub rules: Vec<CbRule>,
    pub skipped: usize,
    pub unconverted: usize,
}

/// Parses lines from any number of lists, then converts once so a `$badfilter` in one list
/// cancels its target in another.
#[derive(Default)]
struct Conversion<'a> {
    parsed: Vec<ParsedLine<'a>>,
    unconverted: usize,
}

impl<'a> Conversion<'a> {
    fn add_text(&mut self, text: &'a str) {
        let opts = ParseOptions::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('!') || line.starts_with("[Adblock") {
                continue;
            }
            match parse_filter(line, true, opts) {
                Ok(parsed) => self.parsed.push(parsed),
                Err(_) => self.unconverted += 1,
            }
        }
    }

    fn finish(self) -> Converted {
        let mut c = Converted {
            unconverted: self.unconverted,
            ..Converted::default()
        };
        // `get_id` leaves the badfilter bit out, so a `$badfilter` and its target share an id.
        let cancelled: HashSet<_> = self
            .parsed
            .iter()
            .filter_map(|p| match p {
                ParsedLine::Network(n) if n.is_badfilter() => Some(n.get_id()),
                _ => None,
            })
            .collect();
        for parsed in self.parsed {
            let is_cancelled =
                matches!(&parsed, ParsedLine::Network(n) if cancelled.contains(&n.get_id()));
            if is_cancelled || cancels_another_rule(&parsed) {
                c.skipped += 1;
                continue;
            }
            let scoped = names_sites(&parsed);
            match CbRuleEquivalent::try_from(parsed).map(|e| e.into_iter().collect::<Vec<_>>()) {
                Ok(rules) if scoped && rules.iter().any(|r| r.trigger.if_domain.is_none()) => {
                    c.unconverted += 1
                }
                Ok(rules) => c.rules.extend(rules.into_iter().map(|mut r| {
                    widen_domains_to_subdomains(&mut r);
                    r
                })),
                Err(_) => c.unconverted += 1,
            }
        }
        c
    }
}

#[cfg(test)]
pub(crate) fn convert_text(text: &str) -> Converted {
    let mut c = Conversion::default();
    c.add_text(text);
    c.finish()
}

/// True for rules that cancel another rule rather than describing one. The crate inverts a
/// `#@#` into "hide everywhere except here", and converting a `$badfilter` turns a
/// cancellation into a block. Cosmetic exceptions belong to the cosmetic engine.
fn cancels_another_rule(parsed: &ParsedLine) -> bool {
    match parsed {
        ParsedLine::Cosmetic(c) => c.mask.contains(CosmeticFilterMask::UNHIDE),
        ParsedLine::Network(n) => n.is_badfilter(),
    }
}

/// WebKit matches `if-domain`/`unless-domain` exactly unless the entry starts with `*`.
/// The crate prefixes network rule domains but not cosmetic ones.
fn widen_domains_to_subdomains(rule: &mut CbRule) {
    for list in [&mut rule.trigger.if_domain, &mut rule.trigger.unless_domain] {
        let Some(domains) = list else { continue };
        for domain in domains.iter_mut() {
            if !domain.starts_with('*') {
                domain.insert(0, '*');
            }
        }
    }
}

/// True for a cosmetic rule that names the sites it applies to. The crate drops the ones it
/// cannot express (`vipbox.*`); with only a negation left the rule would hide on the whole web.
fn names_sites(parsed: &ParsedLine) -> bool {
    let ParsedLine::Cosmetic(c) = parsed else {
        return false;
    };
    let sites = c
        .raw_line
        .as_deref()
        .and_then(|l| l.split('#').next())
        .unwrap_or("");
    sites
        .split(',')
        .any(|s| !s.is_empty() && !s.starts_with('~'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn convert(text: &str) -> Vec<Value> {
        serde_json::from_str(&serde_json::to_string(&convert_text(text).rules).unwrap()).unwrap()
    }

    fn list(text: &str) -> FilterList {
        FilterList {
            name: "t".into(),
            text: text.into(),
            trusted: false,
        }
    }

    #[test]
    fn network_block_rule_converts() {
        let out = convert("||ads.example.com^");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["action"]["type"], "block");
        assert!(
            out[0]["trigger"]["url-filter"]
                .as_str()
                .unwrap()
                .contains("ads")
        );
    }

    #[test]
    fn exception_rule_becomes_ignore_previous_rules() {
        let out = convert("@@||example.com/ok.js");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["action"]["type"], "ignore-previous-rules");
    }

    #[test]
    fn cosmetic_rule_becomes_css_display_none() {
        let out = convert("example.com##.sponsored");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["action"]["type"], "css-display-none");
        assert_eq!(out[0]["action"]["selector"], ".sponsored");
    }

    #[test]
    fn cosmetic_domains_cover_subdomains() {
        let out = convert("reddit.com##shreddit-ad-post");
        assert_eq!(out[0]["trigger"]["if-domain"][0], "*reddit.com");
        let out = convert("~old.reddit.com##.x");
        assert_eq!(out[0]["trigger"]["unless-domain"][0], "*old.reddit.com");
    }

    #[test]
    fn cosmetic_if_domain_reaches_subdomains() {
        let c = convert_text(
            "youtube.com##tp-yt-paper-dialog:has(ytd-enforcement-dialog-view-model)\n",
        );
        assert_eq!(c.rules.len(), 1);
        assert_eq!(
            c.rules[0].trigger.if_domain.as_ref().unwrap(),
            &vec!["*youtube.com".to_string()]
        );
    }

    #[test]
    fn rule_that_loses_its_sites_is_not_converted() {
        for line in [
            "~vipbox.pl,vipbox.*,vipboxtv.*##.position-absolute",
            "oxy.*,~oxy.edu##[href*=\".info\"]",
        ] {
            let c = convert_text(line);
            assert!(c.rules.is_empty(), "{line}");
            assert_eq!(c.unconverted, 1);
        }
    }

    #[test]
    fn rule_that_keeps_a_site_still_converts() {
        let out = convert("softonic.com,softonic.*##.x");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["trigger"]["if-domain"][0], "*softonic.com");
    }

    #[test]
    fn network_domains_are_not_double_prefixed() {
        let out = convert("||ads.example.com^$domain=reddit.com");
        assert_eq!(out[0]["trigger"]["if-domain"][0], "*reddit.com");
    }

    #[test]
    fn comments_and_blank_lines_are_skipped_not_counted_as_errors() {
        let c = convert_text("! a comment\n\n[Adblock Plus 2.0]\n||x.test^\n");
        assert_eq!(c.rules.len(), 1);
        assert_eq!(c.unconverted, 0);
    }

    #[test]
    fn unconvertible_lines_are_counted() {
        assert!(convert_text("||x.test^$redirect=noopjs\n").unconverted >= 1);
    }

    #[test]
    fn multiple_rule_expansion_is_preserved() {
        assert!(
            convert_text("||example.com^$third-party\n||other.test^\n")
                .rules
                .len()
                >= 2
        );
    }

    #[test]
    fn cosmetic_exception_produces_no_rule() {
        let c = convert_text("redtube.com#@#svg\n");
        assert!(c.rules.is_empty());
        assert_eq!(c.skipped, 1);
    }

    #[test]
    fn cosmetic_exception_never_becomes_a_global_hide() {
        let c = convert_text("redtube.com#@#svg\nexample.com##.ad\n");
        for r in &c.rules {
            let sel = r.action.selector.as_deref().unwrap_or("");
            assert_ne!(sel, "svg");
            if sel == ".ad" {
                assert!(r.trigger.if_domain.is_some());
            }
        }
    }

    #[test]
    fn badfilter_rules_are_skipped() {
        let c = convert_text("||example.com^$badfilter\n");
        assert!(c.rules.is_empty());
        assert_eq!(c.skipped, 1);
    }

    #[test]
    fn badfilter_removes_the_rule_it_names() {
        let c = convert_text(
            "||t.co^\n||x.test^$script,third-party\n||t.co^$badfilter\n||x.test^$3p,script,badfilter\n",
        );
        assert!(c.rules.is_empty());
        assert_eq!(c.skipped, 4);
    }

    #[test]
    fn badfilter_reaches_across_lists() {
        let out = compile_rule_lists(&[list("||t.co^"), list("||t.co^$badfilter")], &[]);
        assert_eq!(out.rule_count, 0);
        assert_eq!(out.skipped, 2);
    }

    #[test]
    fn badfilter_leaves_other_variants_alone() {
        let c = convert_text("||t.co^$subdocument,domain=kshow123.tv\n||t.co^$badfilter\n");
        assert_eq!(c.rules.len(), 1);
    }

    #[test]
    fn deliberate_skips_are_counted_apart_from_failures() {
        let c = convert_text("redtube.com#@#svg\n||example.com^$badfilter\n");
        assert_eq!(c.unconverted, 0);
        assert_eq!(c.skipped, 2);
    }

    #[test]
    fn chunks_hold_at_most_chunk_size_rules() {
        let text: String = (0..65_000).map(|i| format!("||ads{i}.test^\n")).collect();
        let out = compile_rule_lists(&[list(&text)], &[]);
        assert_eq!(out.rule_count, 65_000);
        let sizes: Vec<usize> = out
            .chunks
            .iter()
            .map(|c| serde_json::from_str::<Vec<Value>>(c).unwrap().len())
            .collect();
        assert_eq!(sizes, [30_000, 30_000, 5_000]);
    }

    #[test]
    fn allowlist_appends_ignore_previous_rules_to_every_chunk() {
        let text: String = (0..30_001).map(|i| format!("||ads{i}.test^\n")).collect();
        let allow = vec![
            "Example.com".to_string(),
            "not a host!".to_string(),
            String::new(),
        ];
        let out = compile_rule_lists(&[list(&text)], &allow);
        assert_eq!(out.chunks.len(), 2);
        for chunk in &out.chunks {
            let rules: Vec<Value> = serde_json::from_str(chunk).unwrap();
            let last = rules.last().unwrap();
            assert_eq!(last["action"]["type"], "ignore-previous-rules");
            assert_eq!(last["trigger"]["if-domain"][0], "*example.com");
            assert_eq!(last["trigger"]["url-filter"], ".*");
            assert_ne!(
                rules[rules.len() - 2]["action"]["type"],
                "ignore-previous-rules"
            );
        }
    }

    #[test]
    fn sha_changes_with_lists_allowlist_and_trust() {
        let a = [list("||a.test^")];
        let base = rules_sha(&a, &[]);
        assert_eq!(base, rules_sha(&a, &[]));
        assert_eq!(base.len(), 64);
        assert_ne!(base, rules_sha(&[list("||b.test^")], &[]));
        assert_ne!(base, rules_sha(&a, &["x.test".into()]));
        let mut trusted = a.clone();
        trusted[0].trusted = true;
        assert_ne!(base, rules_sha(&trusted, &[]));
        // Allowlist order and case do not matter.
        assert_eq!(
            rules_sha(&a, &["b.test".into(), "A.test".into()]),
            rules_sha(&a, &["a.test".into(), "b.test".into()])
        );
    }

    #[test]
    fn empty_input_gives_no_chunks() {
        let out = compile_rule_lists(&[], &["example.com".into()]);
        assert!(out.chunks.is_empty());
        assert_eq!(out.rule_count, 0);
    }
}
