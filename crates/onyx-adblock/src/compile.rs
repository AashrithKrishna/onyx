//! Filter text to WKContentRuleList JSON. Ports `content_blocking_ffi.rs` and the chunking
//! and caching parts of `ContentRuleListCompiler.swift`.

use crate::FilterList;
use adblock::content_blocking::{CbRule, CbRuleEquivalent, CbTrigger, CbType};
use adblock::filters::cosmetic::CosmeticFilterMask;
use adblock::lists::{ParseOptions, ParsedLine, parse_filter};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

/// Rules per compiled list, as in Nook. WebKit compiles larger lists, but slowly and with
/// occasional failures; each list is loaded into every WebContent process.
pub const CHUNK_SIZE: usize = 30_000;

/// Part of every cache key. Bump it when the converter's output changes for the same input.
pub(crate) const CONVERTER_VERSION: &str = "onyx-adblock-cb-v3";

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

/// What `write_rule_chunks` reports once every chunk has been handed to its sink.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChunkStats {
    pub chunk_count: usize,
    pub sha: String,
    pub rule_count: usize,
    pub skipped: usize,
    pub unconverted: usize,
}

/// Convert and chunk `lists`. `ignore-previous-rules` only reaches earlier rules in its own
/// list, so every chunk holds its share of the other rules, then every converted exception
/// (`@@`), then one entry per allowlisted host.
pub fn compile_rule_lists(lists: &[FilterList], allowlist: &[String]) -> Compiled {
    let mut chunks = Vec::new();
    let stats = write_rule_chunks(lists, allowlist, |_, rules| {
        chunks.push(serde_json::to_string(rules).expect("CbRule always serializes"));
        Ok(())
    })
    .expect("collecting into memory cannot fail");
    Compiled {
        chunks,
        sha: stats.sha,
        rule_count: stats.rule_count,
        skipped: stats.skipped,
        unconverted: stats.unconverted,
    }
}

/// `compile_rule_lists` without the chunk strings: `emit(n, rules)` gets each chunk's rules
/// in turn, so the caller can serialize straight into a file and never hold a whole chunk
/// as text. The JSON of `rules` is exactly what `compile_rule_lists` returns for chunk `n`.
pub fn write_rule_chunks(
    lists: &[FilterList],
    allowlist: &[String],
    mut emit: impl FnMut(usize, &[&CbRule]) -> Result<(), crate::Error>,
) -> Result<ChunkStats, crate::Error> {
    let mut conversion = Conversion::default();
    for list in lists {
        conversion.add_text(&list.text);
    }
    let converted = conversion.finish();
    let (exceptions, rules): (Vec<&CbRule>, Vec<&CbRule>) = converted
        .rules
        .iter()
        .partition(|r| matches!(r.action.typ, CbType::IgnorePreviousRules));
    let exempt = allowlist_rules(allowlist);
    let compat = compat_rules();
    let tail: Vec<&CbRule> = exceptions
        .into_iter()
        .chain(compat.iter())
        .chain(exempt.iter())
        .collect();
    // Keep each chunk within CHUNK_SIZE; a huge exception set still leaves half for rules.
    let per_chunk = CHUNK_SIZE.saturating_sub(tail.len()).max(CHUNK_SIZE / 2);
    let mut chunk_count = 0;
    for chunk in rules.chunks(per_chunk) {
        let all: Vec<&CbRule> = chunk.iter().chain(tail.iter()).copied().collect();
        emit(chunk_count, &all)?;
        chunk_count += 1;
    }
    Ok(ChunkStats {
        chunk_count,
        sha: rules_sha(lists, allowlist),
        rule_count: converted.rules.len(),
        skipped: converted.skipped,
        unconverted: converted.unconverted,
    })
}

/// SHA-256 over the converter version, each list's trust and text, and the allowlist.
/// Every field is length-prefixed, so different splits of the same bytes differ.
pub fn rules_sha(lists: &[FilterList], allowlist: &[String]) -> String {
    let mut h = Sha256::new();
    let mut field = |bytes: &[u8]| {
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    field(CONVERTER_VERSION.as_bytes());
    field(&(lists.len() as u64).to_le_bytes());
    for list in lists {
        field(&[u8::from(list.trusted)]);
        field(list.text.as_bytes());
    }
    let hosts = normalized_allowlist(allowlist);
    field(&(hosts.len() as u64).to_le_bytes());
    for host in hosts {
        field(host.as_bytes());
    }
    hex(&h.finalize())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Allowlist entries as lowercase ASCII (punycode) domains, sorted and deduplicated.
/// Anything that is not a domain name is dropped.
fn normalized_allowlist(allowlist: &[String]) -> Vec<String> {
    let mut hosts: Vec<String> = allowlist.iter().filter_map(|e| normalize_host(e)).collect();
    hosts.sort();
    hosts.dedup();
    hosts
}

/// A host or allowlist entry as a lowercase ASCII (punycode) domain, or `None`.
pub(crate) fn normalize_host(entry: &str) -> Option<String> {
    match url::Host::parse(entry.trim()) {
        Ok(url::Host::Domain(d)) if !d.is_empty() => Some(d),
        _ => None,
    }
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

/// Sites that stop rendering when the Google ad tag is blocked (unsplash.com shows 45 characters
/// of text instead of its page): the ad hosts load there, everything else stays blocked.
const NEEDS_AD_TAG: [&str; 1] = ["unsplash.com"];

fn compat_rules() -> Vec<CbRule> {
    // One rule per ad host: WebKit's rule regexes have no alternation, and one `(a|b)` makes the
    // whole list fail to compile (no ad blocking at all).
    let ad_hosts = [
        "doubleclick\\.net",
        "googletagservices\\.com",
        "googlesyndication\\.com",
    ];
    NEEDS_AD_TAG
        .iter()
        .flat_map(|host| ad_hosts.iter().map(move |ad| (host, ad)))
        .map(|(host, ad)| CbRule {
            trigger: CbTrigger {
                url_filter: (*ad).into(),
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
    /// Selectors of generic `#@#` lines, which adblock-rust does not parse.
    generic_unhides: HashSet<&'a str>,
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
                Err(_) => match line.strip_prefix("#@#") {
                    Some(selector) if !selector.starts_with("+js(") => {
                        self.generic_unhides.insert(selector);
                    }
                    _ => self.unconverted += 1,
                },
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
        let mut unhidden = cosmetic_exceptions(&self.parsed);
        for selector in &self.generic_unhides {
            unhidden.insert((*selector).to_owned(), None);
        }
        c.skipped += self.generic_unhides.len();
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
                Ok(rules) => {
                    for mut r in rules {
                        if !apply_cosmetic_exceptions(&mut r, &unhidden) {
                            c.skipped += 1;
                            continue;
                        }
                        widen_domains_to_subdomains(&mut r);
                        c.rules.push(r);
                    }
                }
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

/// Sites named by `#@#` exceptions, by selector. `None` marks a generic exception (`#@#.x`).
/// Scriptlet and entity (`site.*`) exceptions are left to the cosmetic engine.
fn cosmetic_exceptions(parsed: &[ParsedLine]) -> HashMap<String, Option<Vec<String>>> {
    let mut map: HashMap<String, Option<Vec<String>>> = HashMap::new();
    for p in parsed {
        let ParsedLine::Cosmetic(c) = p else { continue };
        if !c.mask.contains(CosmeticFilterMask::UNHIDE) {
            continue;
        }
        let Some((sites, selector)) = c.raw_line.as_deref().and_then(|l| l.split_once("#@#"))
        else {
            continue;
        };
        if selector.starts_with("+js(") {
            continue;
        }
        let domains: Vec<String> = sites
            .split(',')
            .filter(|s| !s.is_empty() && !s.starts_with('~') && !s.contains('*'))
            .filter_map(normalize_host)
            .collect();
        let entry = map
            .entry(selector.to_owned())
            .or_insert_with(|| Some(Vec::new()));
        match (sites.is_empty(), entry) {
            (true, e) => *e = None,
            (false, Some(list)) => list.extend(domains),
            (false, None) => {}
        }
    }
    map
}

/// Folds cosmetic exceptions into a site-wide `css-display-none` rule: a generic exception
/// drops it (returns false), site exceptions become `unless-domain`. WebKit cannot let a rule
/// in one list cancel another, so this is the only place they can apply. A rule that
/// already has `if-domain` cannot also take `unless-domain`; those exceptions stay lost.
fn apply_cosmetic_exceptions(
    rule: &mut CbRule,
    unhidden: &HashMap<String, Option<Vec<String>>>,
) -> bool {
    if !matches!(rule.action.typ, CbType::CssDisplayNone) || rule.trigger.if_domain.is_some() {
        return true;
    }
    match rule
        .action
        .selector
        .as_deref()
        .and_then(|s| unhidden.get(s))
    {
        None => true,
        Some(None) => false,
        Some(Some(domains)) => {
            if !domains.is_empty() {
                rule.trigger
                    .unless_domain
                    .get_or_insert_with(Vec::new)
                    .extend(domains.iter().cloned());
            }
            true
        }
    }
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
    #[test]
    fn compat_rules_have_no_alternation_which_webkit_rejects() {
        let rules = super::compat_rules();
        assert!(!rules.is_empty());
        assert!(rules.iter().all(|r| !r.trigger.url_filter.contains('|') && !r.trigger.url_filter.contains('(')));
    }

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
        assert_eq!(sizes, [30_000, 30_000, 5_009]); // each chunk also holds the three site-compat rules
    }

    #[test]
    fn ad_tag_stays_loadable_on_unsplash_only() {
        let out = compile_rule_lists(&[list("||doubleclick.net^\n")], &[]);
        let rules: Vec<Value> = serde_json::from_str(&out.chunks[0]).unwrap();
        let compat = &rules[rules.len() - 3..];
        for r in compat {
            assert_eq!(r["action"]["type"], "ignore-previous-rules");
            assert_eq!(r["trigger"]["if-domain"][0], "*unsplash.com");
        }
        assert!(compat.iter().any(|r| {
            r["trigger"]["url-filter"]
                .as_str()
                .unwrap()
                .contains("doubleclick")
        }));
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
            assert_eq!(
                rules[rules.len() - 2]["trigger"]["if-domain"][0],
                "*unsplash.com"
            );
            assert_ne!(
                rules[rules.len() - 5]["action"]["type"],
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

    #[test]
    fn network_exceptions_follow_blocks_in_every_chunk() {
        // The exception comes first in the input and the blocks span two chunks.
        let mut text = String::from("@@||cdn.example.com/ok.js\n");
        text.extend((0..30_000).map(|i| format!("||ads{i}.test^\n")));
        text.push_str("||cdn.example.com^\n");
        let out = compile_rule_lists(&[list(&text)], &[]);
        assert_eq!(out.chunks.len(), 2);
        let mut saw_block = false;
        for chunk in &out.chunks {
            let rules: Vec<Value> = serde_json::from_str(chunk).unwrap();
            assert!(rules.len() <= CHUNK_SIZE);
            let ignore = rules
                .iter()
                .position(|r| r["action"]["type"] == "ignore-previous-rules")
                .expect("every chunk carries the exception");
            assert!(
                rules[ignore..]
                    .iter()
                    .all(|r| r["action"]["type"] == "ignore-previous-rules"),
                "exceptions must come after every block"
            );
            saw_block |= rules[..ignore]
                .iter()
                .any(|r| r["trigger"]["url-filter"].as_str().unwrap().contains("cdn"));
        }
        assert!(saw_block);
    }

    #[test]
    fn generic_hide_takes_site_exceptions_as_unless_domain() {
        let out = convert("##.adBanner\njeep-cj.com#@#.adBanner\n");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["trigger"]["unless-domain"][0], "*jeep-cj.com");
    }

    #[test]
    fn generic_exception_drops_the_generic_hide() {
        let c = convert_text("##.x\n#@#.x\nexample.com##.x\n");
        assert_eq!(c.rules.len(), 1, "only the site-scoped hide stays");
        assert!(c.rules[0].trigger.if_domain.is_some());
    }

    #[test]
    fn sha_separates_list_boundaries() {
        assert_ne!(
            rules_sha(&[list("! note"), list("||ads.test^")], &[]),
            rules_sha(&[list("! note\0\0||ads.test^")], &[])
        );
    }
}
