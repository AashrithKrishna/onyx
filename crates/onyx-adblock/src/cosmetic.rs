//! The cosmetic-only engine: what the content rule list cannot express. Ports
//! `cosmetic_ffi.rs` and the scriptlet half of Nook's `lib.rs`.
//!
//! Plain hides (`example.com##.ad`, `##.ad`) are already `css-display-none` entries in the
//! compiled rule list, so they stay out. Kept here: procedural filters (`:has-text`,
//! `:style`, `:remove`...), hides scoped to entities (`google.*`) or beside excluded hosts,
//! every `#@#` exception, and `+js` scriptlets.

use crate::{Error, FilterList};
use adblock::filters::cosmetic::CosmeticFilterMask;
use adblock::lists::{ParseOptions, ParsedLine, parse_filter};
use adblock::resources::{PermissionMask, Resource};
use adblock::{Engine, FilterSet};

/// The one permission bit Onyx grants, as Nook does. A trusted list may invoke `trusted-*`
/// scriptlets; a resource declaring the bit is refused to every other list.
const TRUSTED: u8 = 1;

/// Header of `CosmeticEngine::serialize`: magic, then the rule count as u32 LE.
const MAGIC: &[u8; 4] = b"OXC1";

pub struct CosmeticEngine {
    engine: Engine,
    rules: u32,
}

impl CosmeticEngine {
    /// Builds the engine from the cosmetic lines of `lists` that need a per-URL lookup.
    pub fn from_lists(lists: &[FilterList]) -> Self {
        let mut set = FilterSet::new(false);
        let mut rules = 0u32;
        for list in lists {
            let kept: Vec<&str> = list
                .text
                .lines()
                .map(str::trim)
                .filter(|l| keep(l))
                .collect();
            rules += kept.len() as u32;
            let permissions = if list.trusted {
                PermissionMask::from_bits(TRUSTED)
            } else {
                PermissionMask::default()
            };
            set.add_filter_list(
                kept.join("\n"),
                ParseOptions {
                    permissions,
                    ..ParseOptions::default()
                },
            );
        }
        CosmeticEngine {
            engine: Engine::new_with_filter_set(set),
            rules,
        }
    }

    /// Installs uBO scriptlet resources (a JSON array of `adblock::resources::Resource`).
    /// Not part of `serialize`: call again after `deserialize`.
    pub fn use_resources(&mut self, resources_json: &str) -> Result<(), Error> {
        let resources: Vec<Resource> = serde_json::from_str(resources_json)?;
        self.engine.use_resources(resources);
        Ok(())
    }

    /// CSS selectors to hide on `url`, exceptions applied, sorted.
    pub fn selectors_for(&self, url: &str) -> Vec<String> {
        sorted(self.engine.url_cosmetic_resources(url).hide_selectors)
    }

    /// Procedural filters for `url`, each a JSON string in adblock-rust's format, sorted.
    pub fn procedural_for(&self, url: &str) -> Vec<String> {
        sorted(self.engine.url_cosmetic_resources(url).procedural_actions)
    }

    /// The scriptlet code to inject into `url`, or `None` when nothing applies.
    pub fn scriptlets_for(&self, url: &str) -> Option<String> {
        let script = self.engine.url_cosmetic_resources(url).injected_script;
        (!script.trim().is_empty()).then_some(script)
    }

    /// Lines kept from the lists.
    pub fn rule_count(&self) -> usize {
        self.rules as usize
    }

    pub fn serialize(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&self.rules.to_le_bytes());
        out.extend(self.engine.serialize());
        out
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, Error> {
        let rest = bytes.strip_prefix(MAGIC).ok_or(Error::BadCache)?;
        let (count, data) = rest.split_at_checked(4).ok_or(Error::BadCache)?;
        let rules = u32::from_le_bytes(count.try_into().map_err(|_| Error::BadCache)?);
        let mut engine = Engine::default();
        engine.deserialize(data).map_err(|_| Error::BadCache)?;
        Ok(CosmeticEngine { engine, rules })
    }
}

fn sorted(set: std::collections::HashSet<String>) -> Vec<String> {
    let mut v: Vec<String> = set.into_iter().collect();
    v.sort();
    v
}

/// True for a line the cosmetic engine keeps. Lines are tested as text first: parsing every
/// line of every list costs a few hundred milliseconds.
fn keep(line: &str) -> bool {
    if line.starts_with('!') {
        return false;
    }
    let Some(sharp) = line.find('#') else {
        return false;
    };
    let rest = &line[sharp..];
    if !["##", "#@#", "#?#", "#@?#"]
        .iter()
        .any(|p| rest.starts_with(p))
    {
        return false;
    }
    let Ok(ParsedLine::Cosmetic(c)) = parse_filter(line, true, ParseOptions::default()) else {
        return false;
    };
    if c.mask
        .intersects(CosmeticFilterMask::UNHIDE | CosmeticFilterMask::SCRIPT_INJECT)
        || c.action.is_some()
        || c.plain_css_selector().is_none()
    {
        return true;
    }
    // A plain hide the rule list cannot scope to all of its sites: it names an entity
    // (`google.*`), or hostnames beside excluded ones. With no site left it would hide everywhere.
    let has_site = c.entities.is_some() || c.hostnames.is_some();
    has_site && (c.entities.is_some() || c.not_entities.is_some() || c.not_hostnames.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    fn engine(rules: &str, trusted: bool) -> CosmeticEngine {
        CosmeticEngine::from_lists(&[FilterList {
            name: "t".into(),
            text: rules.into(),
            trusted,
        }])
    }

    fn hides(rules: &str, url: &str) -> Vec<String> {
        engine(rules, false).selectors_for(url)
    }

    #[test]
    fn entity_rule_applies_on_every_suffix_and_nowhere_else() {
        let rules = "google.*##.ad\n";
        assert_eq!(hides(rules, "https://www.google.co.uk/search?q=x"), [".ad"]);
        assert_eq!(hides(rules, "https://google.com/"), [".ad"]);
        assert!(hides(rules, "https://example.com/").is_empty());
    }

    #[test]
    fn entity_rule_with_an_excluded_host() {
        let rules = "~vipbox.pl,vipbox.*,vipboxtv.*##.position-absolute\n";
        assert_eq!(hides(rules, "https://vipbox.lc/"), [".position-absolute"]);
        assert!(hides(rules, "https://vipbox.pl/").is_empty());
        assert!(hides(rules, "https://github.com/notifications").is_empty());
    }

    #[test]
    fn hostnames_beside_an_excluded_subdomain() {
        let rules = "wp.pl,~www.wp.pl##.x\n";
        assert_eq!(hides(rules, "https://poczta.wp.pl/"), [".x"]);
        assert!(hides(rules, "https://www.wp.pl/").is_empty());
    }

    #[test]
    fn exception_cancels_the_rule_on_its_site() {
        let rules = "google.*##.ad\ngoogle.de#@#.ad\n";
        assert_eq!(hides(rules, "https://www.google.fr/"), [".ad"]);
        assert!(hides(rules, "https://www.google.de/").is_empty());
    }

    /// What the rule list already covers, and what would hide everywhere, stays out.
    #[test]
    fn everything_else_is_left_out() {
        let rules = "example.com##.plain\n##.generic\n~x.com##.everywhere-but\n\
                     ||ads.example.com^\n! google.*##.commented\n@@||example.com^\n";
        let e = engine(rules, false);
        assert_eq!(e.rule_count(), 0);
        for url in [
            "https://example.com/",
            "https://www.google.com/",
            "https://y.test/",
        ] {
            assert!(e.selectors_for(url).is_empty(), "{url}");
        }
    }

    #[test]
    fn procedural_filter_comes_back_as_json() {
        let e = engine(
            "example.com##.ad-banner\nexample.com##.promo:has-text(Sponsored)\n",
            false,
        );
        assert_eq!(e.rule_count(), 1);
        let procedural = e.procedural_for("https://www.example.com/page");
        assert_eq!(procedural.len(), 1);
        let parsed: serde_json::Value = serde_json::from_str(&procedural[0]).unwrap();
        assert!(parsed.get("selector").is_some(), "shape was {parsed}");
        assert!(e.procedural_for("https://other.test/").is_empty());
    }

    #[test]
    fn no_rules_means_no_result() {
        let e = engine("", false);
        assert!(e.selectors_for("https://example.com/").is_empty());
        assert!(e.scriptlets_for("https://example.com/").is_none());
    }

    fn resource(name: &str, body: &str, trusted: bool) -> String {
        format!(
            r#"{{"name":"{name}","aliases":[],"kind":{{"mime":"application/javascript"}},"content":"{}","dependencies":[],"permission":{}}}"#,
            STANDARD.encode(body),
            if trusted { TRUSTED } else { 0 }
        )
    }

    const BODY: &str = "function onyxMark(a) { window.__m = a; }";

    fn injected(rules: &str, trusted: bool, res: &str) -> String {
        let mut e = engine(rules, trusted);
        e.use_resources(&format!("[{res}]")).unwrap();
        e.scriptlets_for("https://example.com/").unwrap_or_default()
    }

    #[test]
    fn plain_scriptlet_runs_from_any_list() {
        let out = injected(
            "example.com##+js(mark, hello)",
            false,
            &resource("mark.js", BODY, false),
        );
        assert!(out.contains(r#"onyxMark("hello")"#), "got: {out}");
    }

    #[test]
    fn trusted_scriptlet_runs_from_a_trusted_list() {
        let out = injected(
            "example.com##+js(trusted-mark, hello)",
            true,
            &resource("trusted-mark.js", BODY, true),
        );
        assert!(out.contains(r#"onyxMark("hello")"#), "got: {out}");
    }

    #[test]
    fn trusted_scriptlet_is_refused_to_an_untrusted_list() {
        let out = injected(
            "example.com##+js(trusted-mark, hello)",
            false,
            &resource("trusted-mark.js", BODY, true),
        );
        assert!(!out.contains("onyxMark"), "trusted body leaked: {out}");
    }

    #[test]
    fn unknown_scriptlet_name_injects_nothing() {
        let out = injected(
            "example.com##+js(no-such-thing, x)",
            true,
            &resource("mark.js", BODY, false),
        );
        assert_eq!(out, "");
    }

    #[test]
    fn bad_resources_json_is_an_error() {
        assert!(engine("", false).use_resources("not json").is_err());
    }

    #[test]
    fn serialize_round_trip_keeps_answers() {
        let rules = "google.*##.ad\ngoogle.de#@#.ad\nexample.com##.p:has-text(x)\n";
        let e = engine(rules, false);
        let back = CosmeticEngine::deserialize(&e.serialize()).unwrap();
        assert_eq!(back.rule_count(), 3);
        for url in [
            "https://www.google.fr/",
            "https://www.google.de/",
            "https://example.com/",
        ] {
            assert_eq!(back.selectors_for(url), e.selectors_for(url));
            assert_eq!(back.procedural_for(url), e.procedural_for(url));
        }
    }

    #[test]
    fn garbage_bytes_fail_to_deserialize() {
        assert!(CosmeticEngine::deserialize(b"garbage").is_err());
        assert!(CosmeticEngine::deserialize(b"OXC1\x01\x00\x00\x00garbage").is_err());
        assert!(CosmeticEngine::deserialize(b"OXC1").is_err());
    }

    #[test]
    fn extended_css_exception_reaches_the_engine() {
        let e = engine(
            "example.com#?#div:-abp-contains(Sponsored)\nshop.example.com#@?#div:-abp-contains(Sponsored)\n",
            false,
        );
        assert_eq!(e.rule_count(), 2);
        assert!(!e.procedural_for("https://www.example.com/").is_empty());
        assert!(e.procedural_for("https://shop.example.com/").is_empty());
    }
}
