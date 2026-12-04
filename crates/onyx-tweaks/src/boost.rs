//! A per-site style (and optional script): Nook's Boost plus Zen's editor controls.
use std::collections::BTreeMap;

use onyx_core::swift_codable::{Date, now};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

pub const MAX_CSS_BYTES: usize = 64 * 1024;
pub const MAX_SCRIPT_BYTES: usize = 64 * 1024;
pub const MAX_BOOSTS: usize = 200;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BoostError {
    #[error("the site is not a valid host")]
    InvalidHost,
    #[error("the CSS is larger than 64 KB")]
    CssTooLarge,
    #[error("the script is larger than 64 KB")]
    ScriptTooLarge,
    #[error("a number is not finite")]
    NotFinite,
    #[error("there are already 200 Boosts")]
    TooMany,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextCase {
    #[default]
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

impl TextCase {
    fn css(self) -> &'static str {
        match self {
            TextCase::None => "none",
            TextCase::Uppercase => "uppercase",
            TextCase::Lowercase => "lowercase",
            TextCase::Capitalize => "capitalize",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Boost {
    pub id: Uuid,
    pub name: String,
    /// Normalised host: no scheme, path or `www.`.
    pub host: String,
    pub include_subdomains: bool,
    pub is_enabled: bool,
    pub brightness: f64,
    pub contrast: f64,
    /// Zen: 1 is unchanged, 0 is grey.
    pub saturation: f64,
    /// `#RRGGBB`, or empty for no tint.
    pub tint: String,
    pub tint_strength: f64,
    /// Zen's "invert" (smart invert): the page inverted to dark, media inverted back.
    #[serde(alias = "smartInvert")]
    pub dark_page: bool,
    pub font_family: String,
    /// Text size (root font-size scale).
    pub font_scale: f64,
    /// Zen's page size override (CSS `zoom`).
    pub size: f64,
    pub text_case: TextCase,
    pub css: String,
    /// Selectors hidden by Zap.
    pub zaps: Vec<String>,
    /// Zen's focus mode: everything except these selectors is hidden.
    pub focus: Vec<String>,
    /// Zen: animate a zapped element away (UI only; the app reads it).
    pub dissolve_on_zap: bool,
    /// Zen: do not apply in private windows.
    pub disable_on_anonymous: bool,
    pub script: String,
    /// Off by default and forced off on import.
    pub script_enabled: bool,
    pub updated: Date,
}

impl Default for Boost {
    fn default() -> Self {
        Boost {
            id: Uuid::new_v4(),
            name: String::new(),
            host: String::new(),
            include_subdomains: true,
            is_enabled: true,
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            tint: String::new(),
            tint_strength: 0.35,
            dark_page: false,
            font_family: String::new(),
            font_scale: 1.0,
            size: 1.0,
            text_case: TextCase::None,
            css: String::new(),
            zaps: Vec::new(),
            focus: Vec::new(),
            dissolve_on_zap: true,
            disable_on_anonymous: false,
            script: String::new(),
            script_enabled: false,
            updated: now(),
        }
    }
}

const TEXT: &str =
    "p, span, a, li, h1, h2, h3, h4, h5, h6, td, th, label, button, input, textarea, blockquote";

/// A multiplier for CSS: finite, within 0..=10, two decimals.
fn num(v: f64) -> String {
    let v = if v.is_finite() {
        v.clamp(0.0, 10.0)
    } else {
        1.0
    };
    format!("{v:.2}")
}

fn differs(v: f64) -> bool {
    !v.is_finite() || (v - 1.0).abs() > 1e-9
}

impl Boost {
    pub fn new(host: &str) -> Boost {
        Boost {
            host: Self::normalize_host(host),
            ..Boost::default()
        }
    }

    /// `"https://www.Example.com/x"` -> `"example.com"`. Empty when the result could match too
    /// much: no dot, a wildcard, or characters a hostname cannot hold.
    pub fn normalize_host(input: &str) -> String {
        let host = normalize_domain(input);
        let ok = host.contains('.')
            && !host.starts_with('.')
            && !host.ends_with('.')
            && host
                .chars()
                .all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || c == '-' || c == '.');
        if !ok {
            return String::new();
        }
        // Unicode hosts are stored as Url::host_str() reports them (punycode), or they never match.
        Url::parse(&format!("http://{host}/"))
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// http(s) pages only: same host, or a subdomain of it when `include_subdomains`.
    pub fn matches(&self, url: &Url) -> bool {
        if !self.is_enabled || self.host.is_empty() || !matches!(url.scheme(), "http" | "https") {
            return false;
        }
        let Some(page) = url.host_str() else {
            return false;
        };
        let page = page.to_ascii_lowercase();
        page == self.host || (self.include_subdomains && page.ends_with(&format!(".{}", self.host)))
    }

    pub fn applies(&self, url: &Url, private: bool) -> bool {
        self.matches(url) && !(private && self.disable_on_anonymous)
    }

    /// Zen's shuffle: a new tint colour from `seed` (same seed, same result).
    pub fn shuffle(&mut self, seed: u64) {
        let mut x = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut next = || {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) as f64 / u64::MAX as f64
        };
        let (h, s, l) = (next() * 360.0, 0.55 + next() * 0.3, 0.45 + next() * 0.15);
        self.tint = hsl_hex(h, s, l);
        self.tint_strength = 0.2 + next() * 0.4;
        self.updated = now();
    }

    pub fn reset_visuals(&mut self) {
        let d = Boost::default();
        self.brightness = d.brightness;
        self.contrast = d.contrast;
        self.saturation = d.saturation;
        self.tint = d.tint;
        self.dark_page = false;
        self.font_family = d.font_family;
        self.font_scale = 1.0;
        self.size = 1.0;
        self.text_case = TextCase::None;
        self.focus.clear();
        self.updated = now();
    }

    pub fn validate(&self) -> Result<(), BoostError> {
        if Self::normalize_host(&self.host).is_empty() {
            return Err(BoostError::InvalidHost);
        }
        let numbers = [
            self.brightness,
            self.contrast,
            self.saturation,
            self.tint_strength,
            self.font_scale,
            self.size,
        ];
        if numbers.iter().any(|n| !n.is_finite()) {
            return Err(BoostError::NotFinite);
        }
        if self.css.len() > MAX_CSS_BYTES {
            return Err(BoostError::CssTooLarge);
        }
        if self.script.len() > MAX_SCRIPT_BYTES {
            return Err(BoostError::ScriptTooLarge);
        }
        Ok(())
    }
}

pub(crate) fn normalize_domain(input: &str) -> String {
    let mut d = input.trim().to_lowercase();
    for p in ["https://", "http://"] {
        if let Some(rest) = d.strip_prefix(p) {
            d = rest.to_string();
        }
    }
    if let Some(rest) = d.strip_prefix("www.") {
        d = rest.to_string();
    }
    if let Some(i) = d.find(['/', '?', '#']) {
        d.truncate(i);
    }
    d
}

fn hsl_hex(h: f64, s: f64, l: f64) -> String {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let b8 = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02X}{:02X}{:02X}", b8(r), b8(g), b8(b))
}

pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// A zap or focus selector goes into a stylesheet and a filter list: one plain selector, no
/// braces, no filter syntax. YouTube's ad-block bait (`#player-ads`) is never hidden.
pub fn is_allowed_zap(selector: &str) -> bool {
    let s = selector.trim();
    if s.is_empty() || s.len() > 500 || s.replace('\\', "").to_lowercase().contains("player-ads") {
        return false;
    }
    !s.contains("/*")
        && !s.contains(['{', '}', ';', '\n', '\r', '\\'])
        && !s.contains("##")
        && !s.contains("#@#")
        && !s.contains("#?#")
}

/// CSS without the rules that mention YouTube's `player-ads` bait, in any spelling.
/// shortcut: splits on `}`, so a rule nested in `@media` loses its block but leaves the wrapper unbalanced.
pub fn remove_bait_rules(css: &str) -> String {
    if !css.replace('\\', "").to_lowercase().contains("player-ads") {
        return css.to_string();
    }
    let parts: Vec<&str> = css.split('}').collect();
    let last = parts.len() - 1;
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        if part.replace('\\', "").to_lowercase().contains("player-ads") {
            continue;
        }
        out.push_str(part);
        if i < last {
            out.push('}');
        }
    }
    out.trim().to_string()
}

/// CSS that may not reach the network: no `@import`, no `url(` (or `src(`, `image-set(`).
/// Backslashes go first, since CSS escapes can spell any of them.
pub fn strip_remote_css(css: &str) -> String {
    let mut out = css.replace('\\', "");
    // Each pass removes one occurrence; ASCII lowercasing keeps byte offsets.
    loop {
        let lower = out.to_ascii_lowercase();
        if let Some(i) = lower.find("@import") {
            let end = lower[i..].find([';', '{']).map_or(out.len(), |j| {
                if lower.as_bytes()[i + j] == b';' {
                    i + j + 1
                } else {
                    i + j
                }
            });
            out.replace_range(i..end, "");
            continue;
        }
        let hit = ["url", "src", "image-set"].iter().find_map(|name| {
            lower.match_indices(name).find_map(|(i, _)| {
                let rest = lower[i + name.len()..].trim_start();
                rest.starts_with('(').then_some(i)
            })
        });
        let Some(i) = hit else { break };
        let end = lower[i..].find(')').map_or(out.len(), |j| i + j + 1);
        out.replace_range(i..end, "none");
    }
    out
}

/// Visual controls first, the user's own CSS last so it can override them.
pub fn boost_to_css(b: &Boost) -> String {
    let mut rules: Vec<String> = Vec::new();
    // No filter goes on the root element (it would make every fixed element position against
    // the page). A fixed layer over the page filters what is painted under it instead.
    let mut filters: Vec<String> = Vec::new();
    if b.dark_page {
        filters.push("invert(1) hue-rotate(180deg)".into());
    }
    if differs(b.brightness) {
        filters.push(format!("brightness({})", num(b.brightness)));
    }
    if differs(b.contrast) {
        filters.push(format!("contrast({})", num(b.contrast)));
    }
    if differs(b.saturation) {
        filters.push(format!("saturate({})", num(b.saturation)));
    }
    if !filters.is_empty() {
        let f = filters.join(" ");
        rules.push(format!("html::before {{ content: \"\" !important; display: block !important; position: fixed !important; inset: 0 !important; pointer-events: none !important; z-index: 2147483646 !important; -webkit-backdrop-filter: {f}; backdrop-filter: {f}; }}"));
    }
    if b.dark_page {
        rules.push(":where(html) { background-color: #fff; }".into());
        rules.push(":is(img, video, picture, canvas, iframe, embed, object, svg image):not(:fullscreen, :fullscreen *, dialog[open] *, :popover-open *) { filter: invert(1) hue-rotate(180deg) !important; }".into());
    }
    if is_hex_color(&b.tint) {
        let strength = if b.tint_strength.is_finite() {
            b.tint_strength.clamp(0.05, 0.8)
        } else {
            0.35
        };
        rules.push(format!("html::after {{ content: \"\"; position: fixed; inset: 0; pointer-events: none; z-index: 2147483647; background: {}; mix-blend-mode: color; opacity: {strength:.2}; }}", b.tint));
    }
    let font = safe_font(&b.font_family);
    if !font.is_empty() {
        rules.push(format!(
            "html, body, {TEXT} {{ font-family: {font} !important; }}"
        ));
    }
    if differs(b.font_scale) {
        let pct = if b.font_scale.is_finite() {
            b.font_scale.clamp(0.5, 3.0)
        } else {
            1.0
        } * 100.0;
        rules.push(format!("html {{ font-size: {pct:.0}% !important; }}"));
    }
    if differs(b.size) {
        let z = if b.size.is_finite() {
            b.size.clamp(0.5, 3.0)
        } else {
            1.0
        };
        rules.push(format!("html {{ zoom: {z:.2} !important; }}"));
    }
    if b.text_case != TextCase::None {
        rules.push(format!(
            "{TEXT} {{ text-transform: {} !important; }}",
            b.text_case.css()
        ));
    }
    let focus: Vec<&str> = b
        .focus
        .iter()
        .map(String::as_str)
        .filter(|s| is_allowed_zap(s))
        .collect();
    if !focus.is_empty() {
        let s = focus.join(", ");
        rules.push(format!("body :not(:is({s})):not(:is({s}) *):not(:has(:is({s}))) {{ display: none !important; }}"));
    }
    for z in b.zaps.iter().filter(|z| is_allowed_zap(z)) {
        rules.push(format!("{z} {{ display: none !important; }}"));
    }
    let own = remove_bait_rules(&b.css);
    let own = own.trim();
    if !own.is_empty() {
        rules.push(own.to_string());
    }
    rules.join("\n")
}

/// The script to run once the page has loaded, or `None` unless the person turned it on.
pub fn boost_to_script(b: &Boost) -> Option<String> {
    (b.script_enabled && !b.script.trim().is_empty()).then(|| {
        format!(
            "try {{\n{}\n}} catch (e) {{ console.error('Onyx Boost script:', e); }}",
            b.script
        )
    })
}

/// The stylesheet for a page: every applying Boost's CSS, joined, in list order.
pub fn css_for(url: &Url, boosts: &[Boost], private: bool) -> String {
    boosts
        .iter()
        .filter(|b| b.applies(url, private))
        .map(boost_to_css)
        .filter(|c| !c.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Zap selectors per host (enabled Boosts only), for the content blocker's cosmetic rules.
pub fn zap_rules(boosts: &[Boost]) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for b in boosts.iter().filter(|b| b.is_enabled && !b.host.is_empty()) {
        for z in b.zaps.iter().filter(|z| is_allowed_zap(z)) {
            map.entry(b.host.clone()).or_default().push(z.clone());
        }
    }
    map
}

/// `host##selector` lines, one per allowed zap of each enabled Boost.
pub fn zap_filter_lines(boosts: &[Boost]) -> Vec<String> {
    zap_rules(boosts)
        .into_iter()
        .flat_map(|(h, sels)| sels.into_iter().map(move |s| format!("{h}##{s}")))
        .collect()
}

/// A font list the user typed goes into a stylesheet: keep names, commas and quotes only.
fn safe_font(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || " ,-".contains(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn normalize_host_strips_scheme_www_path() {
        assert_eq!(
            Boost::normalize_host("https://www.Example.com/x?y"),
            "example.com"
        );
    }

    #[test]
    fn normalize_host_rejects_bare_tld_and_wildcards() {
        for bad in ["com", "*.com", "a b.com", ".com", "x.", "ex_ample.com"] {
            assert_eq!(Boost::normalize_host(bad), "", "{bad}");
        }
    }

    #[test]
    fn matches_subdomains_only_when_enabled() {
        let mut b = Boost::new("example.com");
        assert!(b.matches(&u("https://a.example.com/")));
        b.include_subdomains = false;
        assert!(!b.matches(&u("https://a.example.com/")));
        assert!(b.matches(&u("http://example.com/")));
    }

    #[test]
    fn lookalike_host_does_not_match() {
        assert!(!Boost::new("example.com").matches(&u("https://notexample.com/")));
    }

    #[test]
    fn non_http_never_matches() {
        assert!(!Boost::new("example.com").matches(&u("ftp://example.com/")));
    }

    #[test]
    fn css_has_backdrop_layer_for_brightness_contrast_saturation_invert() {
        let mut b = Boost::new("example.com");
        assert_eq!(boost_to_css(&b), "");
        b.brightness = 0.8;
        b.contrast = 1.3;
        b.saturation = 0.5;
        b.dark_page = true;
        let css = boost_to_css(&b);
        for f in [
            "brightness(0.80)",
            "contrast(1.30)",
            "saturate(0.50)",
            "invert(1) hue-rotate(180deg)",
        ] {
            assert!(css.contains(f), "{f} in {css}");
        }
        assert!(css.contains("backdrop-filter"));
    }

    #[test]
    fn css_never_puts_filter_on_html_root() {
        let mut b = Boost::new("example.com");
        b.brightness = 0.8;
        b.dark_page = true;
        for line in boost_to_css(&b).lines() {
            assert!(
                !line.starts_with("html {") || !line.contains("filter"),
                "{line}"
            );
        }
    }

    #[test]
    fn css_orders_user_css_last() {
        let mut b = Boost::new("example.com");
        b.font_family = "Inter, sans-serif".into();
        b.zaps = vec![".ad".into()];
        b.css = "body{color:red}".into();
        let css = boost_to_css(&b);
        assert!(css.ends_with("body{color:red}"));
        assert!(css.find("font-family").unwrap() < css.find(".ad {").unwrap());
    }

    #[test]
    fn css_text_case_font_size_rules() {
        let mut b = Boost::new("example.com");
        b.text_case = TextCase::Uppercase;
        b.font_scale = 1.2;
        b.font_family = "Inter; } body { display:none".into();
        let css = boost_to_css(&b);
        assert!(css.contains("text-transform: uppercase"));
        assert!(css.contains("font-size: 120%"));
        assert!(
            !css.contains(';') || !css.contains("display:none"),
            "font list is sanitised: {css}"
        );
    }

    #[test]
    fn css_size_uses_zoom() {
        let mut b = Boost::new("example.com");
        b.size = 1.5;
        assert!(boost_to_css(&b).contains("zoom: 1.50"));
        b.size = f64::NAN;
        assert!(!boost_to_css(&b).contains("NaN"));
    }

    #[test]
    fn focus_css_hides_everything_but_selectors() {
        let mut b = Boost::new("example.com");
        b.focus = vec!["article".into(), "{bad}".into()];
        let css = boost_to_css(&b);
        assert!(css.contains(":not(:has(:is(article)))"), "{css}");
        assert!(!css.contains("bad"));
    }

    #[test]
    fn zap_with_braces_or_player_ads_is_dropped() {
        for bad in ["a{}", "#player-ads", "#player\\-ads", "x##y", "a;b", ""] {
            assert!(!is_allowed_zap(bad), "{bad}");
        }
        assert!(is_allowed_zap("div.promo > a:nth-of-type(2)"));
    }

    #[test]
    fn zap_filter_lines_are_host_hash_hash_selector() {
        let mut b = Boost::new("example.com");
        b.zaps = vec![".ad".into(), "{x}".into()];
        let mut off = Boost::new("other.org");
        off.zaps = vec![".y".into()];
        off.is_enabled = false;
        let boosts = [b, off];
        assert_eq!(zap_filter_lines(&boosts), vec!["example.com##.ad"]);
        assert_eq!(zap_rules(&boosts)["example.com"], vec![".ad"]);
    }

    #[test]
    fn bait_css_rules_removed() {
        let css = "a{color:red}#player-ads{display:block}.x[id=\"player\\-ads\"]{}b{top:0}";
        assert_eq!(remove_bait_rules(css), "a{color:red}b{top:0}");
    }

    #[test]
    fn strip_remote_css_removes_import_and_url() {
        let s = strip_remote_css(
            "@import 'x.css'; a{background:u\\rl( https://e.com/x )} b{color:red} @IMPORT url(y);",
        );
        assert!(
            !s.to_lowercase().contains("import") && !s.to_lowercase().contains("url("),
            "{s}"
        );
        assert!(s.contains("b{color:red}"));
    }

    #[test]
    fn anonymous_boost_does_not_apply_in_private() {
        let mut b = Boost::new("example.com");
        b.disable_on_anonymous = true;
        let url = u("https://example.com/");
        assert!(b.applies(&url, false));
        assert!(!b.applies(&url, true));
        b.disable_on_anonymous = false;
        assert!(b.applies(&url, true));
    }

    #[test]
    fn shuffle_is_deterministic_per_seed_and_yields_valid_hex() {
        let (mut a, mut b, mut c) = (
            Boost::new("a.com"),
            Boost::new("a.com"),
            Boost::new("a.com"),
        );
        a.shuffle(7);
        b.shuffle(7);
        c.shuffle(8);
        assert_eq!(a.tint, b.tint);
        assert_ne!(a.tint, c.tint);
        assert!(is_hex_color(&a.tint) && is_hex_color(&c.tint));
        assert!((0.2..=0.6).contains(&a.tint_strength));
    }

    #[test]
    fn script_none_until_enabled() {
        let mut b = Boost::new("example.com");
        b.script = "1+1".into();
        assert_eq!(boost_to_script(&b), None);
        b.script_enabled = true;
        assert!(boost_to_script(&b).is_some());
        b.script = "  ".into();
        assert_eq!(boost_to_script(&b), None);
    }

    #[test]
    fn script_wraps_in_try_catch() {
        let mut b = Boost::new("example.com");
        b.script = "foo()".into();
        b.script_enabled = true;
        let s = boost_to_script(&b).unwrap();
        assert!(s.starts_with("try {\nfoo()\n}") && s.contains("catch"));
    }

    #[test]
    fn serde_missing_fields_use_defaults() {
        let b: Boost =
            serde_json::from_str(r#"{"host":"example.com","smartInvert":true}"#).unwrap();
        assert!(b.dark_page && b.is_enabled && b.include_subdomains && b.dissolve_on_zap);
        assert_eq!((b.saturation, b.size), (1.0, 1.0));
        assert!(!b.script_enabled);
    }

    #[test]
    fn serde_round_trip_equal() {
        let mut b = Boost::new("example.com");
        b.zaps = vec![".a".into()];
        b.focus = vec!["main".into()];
        b.text_case = TextCase::Capitalize;
        let back: Boost = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(b, back);
    }

    #[test]
    fn validate_rejects_oversize_css_and_script() {
        let mut b = Boost::new("example.com");
        assert!(b.validate().is_ok());
        b.css = "a".repeat(MAX_CSS_BYTES + 1);
        assert_eq!(b.validate(), Err(BoostError::CssTooLarge));
        b.css.clear();
        b.script = "a".repeat(MAX_SCRIPT_BYTES + 1);
        assert_eq!(b.validate(), Err(BoostError::ScriptTooLarge));
        assert_eq!(Boost::new("nope").validate(), Err(BoostError::InvalidHost));
        let mut n = Boost::new("example.com");
        n.brightness = f64::NAN;
        assert_eq!(n.validate(), Err(BoostError::NotFinite));
    }

    #[test]
    fn unicode_host_stored_as_punycode_and_matches() {
        let b = Boost::new("münchen.de");
        assert_eq!(b.host, "xn--mnchen-3ya.de");
        assert!(b.matches(&u("https://münchen.de/")));
        assert_eq!(Boost::normalize_host("example.com:8080"), "");
    }

    #[test]
    fn zap_comment_opener_and_font_quotes_cannot_break_the_stylesheet() {
        assert!(!is_allowed_zap(".ad /*"));
        let mut b = Boost::new("example.com");
        b.font_family = "\"Helvetica Neue".into();
        assert!(boost_to_css(&b).contains("font-family: Helvetica Neue !important; }"));
    }
}
