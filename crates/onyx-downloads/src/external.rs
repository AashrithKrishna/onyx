//! External download manager presets, custom managers, routing rules, and safe template expansion.
//!
//! Pure Rust (no AppKit / objc2): macOS app detection, process spawning, and UI live in
//! `onyx-app-mac`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

/// How Onyx hands a download URL off to an external manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagerKind {
    /// Talk to a Chromium-style stdio native messaging host (e.g. Prism's `prism-native-host`).
    NativeHost,
    /// Open a desktop app bundle with the URL (e.g. `open -a <app> <url>`).
    App,
    /// Open a custom URL scheme template (e.g. `downie://XUOpenLink?url={url_encoded}`).
    Scheme,
    /// Spawn a CLI binary directly with an argument array (never `sh -c`).
    Cli,
}

impl ManagerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::NativeHost => "Native integration",
            Self::App => "Application",
            Self::Scheme => "URL scheme",
            Self::Cli => "Command-line tool",
        }
    }
}

/// Built-in definition for a well-known external download manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: ManagerKind,
    /// macOS bundle identifier if the manager ships as a `.app`.
    pub bundle_id: Option<&'static str>,
    /// Candidate `.app` bundle names under `/Applications` or `~/Applications`.
    pub app_names: &'static [&'static str],
    /// Relative path inside the `.app` bundle (for `NativeHost` binaries) or CLI binary name.
    pub binary: &'static str,
    /// Native messaging host name if applicable (e.g. `dev.prism.host`).
    pub native_host: Option<&'static str>,
    /// Default argument template for `Cli` managers.
    pub args: &'static [&'static str],
    /// Default URL scheme template for `Scheme` managers.
    pub scheme: &'static str,
}

/// Well-known download managers that Onyx can auto-detect and activate in one click.
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "prism",
        name: "Prism",
        kind: ManagerKind::NativeHost,
        bundle_id: Some("dev.prism.manager"),
        app_names: &["Prism.app"],
        binary: "Contents/MacOS/prism-native-host",
        native_host: Some("dev.prism.host"),
        args: &[],
        scheme: "",
    },
    Preset {
        id: "downie",
        name: "Downie",
        kind: ManagerKind::Scheme,
        bundle_id: Some("com.charliemonroe.Downie-4"),
        app_names: &["Downie 4.app", "Downie.app"],
        binary: "",
        native_host: None,
        args: &[],
        scheme: "downie://XUOpenLink?url={url_encoded}",
    },
    Preset {
        id: "aria2c",
        name: "aria2c",
        kind: ManagerKind::Cli,
        bundle_id: None,
        app_names: &[],
        binary: "aria2c",
        native_host: None,
        args: &["--input-file=-", "--auto-file-renaming=false"],
        scheme: "",
    },
];

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// A user-defined external download manager stored in `downloads.external.custom_managers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomManager {
    pub id: String,
    pub name: String,
    pub kind: ManagerKind,
    /// Full path to `.app` bundle (for `App`), executable (for `Cli`/`NativeHost`), or empty for `Scheme`.
    #[serde(default)]
    pub executable: String,
    /// Argument array template for `Cli` (never passed through a shell).
    #[serde(default)]
    pub args: Vec<String>,
    /// URL scheme template for `Scheme` (e.g. `mytool://add?url={url_encoded}`).
    #[serde(default)]
    pub scheme: String,
}

impl CustomManager {
    /// Returns an error message if this custom manager cannot be saved/dispatched safely.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.trim().is_empty()
            || matches!(self.id.as_str(), "onyx" | "ask")
            || preset(&self.id).is_some()
        {
            return Err("Custom manager ID is empty or reserved.");
        }
        if self.name.trim().is_empty() {
            return Err("Enter a name for the download manager.");
        }
        match self.kind {
            // `open -a App <link>` can't tell whether the app took the download.
            ManagerKind::App => {
                return Err(
                    "Opening an app with a link isn't supported. Use a URL scheme or a command.",
                );
            }
            ManagerKind::NativeHost => {
                if !Path::new(self.executable.trim()).is_absolute() {
                    return Err("Choose the full path of the native host.");
                }
            }
            ManagerKind::Cli => {
                if self.executable.trim().is_empty() {
                    return Err("Choose an application or executable path.");
                }
            }
            ManagerKind::Scheme => {
                let s = self.scheme.trim();
                if s.is_empty() || !s.contains("://") {
                    return Err(
                        "Enter a URL scheme template containing \"://\" and {url} or {url_encoded}.",
                    );
                }
                if !s.contains("{url}") && !s.contains("{url_encoded}") {
                    return Err("URL scheme template must include {url} or {url_encoded}.");
                }
                // The scheme itself is fixed text, never filled in from the download.
                let scheme = s.split("://").next().unwrap_or_default();
                if scheme.is_empty()
                    || !scheme
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                {
                    return Err("The URL scheme must be plain text, like myapp://.");
                }
                let lower = s.to_ascii_lowercase();
                if lower.starts_with("javascript:")
                    || lower.starts_with("file:")
                    || lower.starts_with("data:")
                    || lower.starts_with("blob:")
                {
                    return Err("That URL scheme is not allowed.");
                }
            }
        }
        Ok(())
    }
}

/// Parses `downloads.external.custom_managers` from a JSON value, skipping malformed rows.
pub fn parse_custom_managers(value: &serde_json::Value) -> Vec<CustomManager> {
    let Some(arr) = value.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| serde_json::from_value::<CustomManager>(v.clone()).ok())
        .filter(|m| m.validate().is_ok())
        .collect()
}

/// Effective configuration read from Onyx's settings registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalConfig {
    /// `"onyx"` (built-in), `"ask"`, a preset id (e.g. `"prism"`), or a custom manager id.
    pub manager: String,
    /// When `true`, fall back to Onyx's built-in downloader if the external handoff fails.
    pub fallback_to_onyx: bool,
    /// When `false` (default), private window downloads never leave Onyx automatically.
    pub allow_private: bool,
    /// Minimum expected size in megabytes to route externally (`0` = all sizes).
    pub min_size_mb: u32,
    /// Domains that always download inside Onyx (exact or subdomain match).
    pub bypass_domains: Vec<String>,
    /// User-added custom managers.
    pub custom_managers: Vec<CustomManager>,
}

impl Default for ExternalConfig {
    fn default() -> Self {
        Self {
            manager: "onyx".into(),
            fallback_to_onyx: true,
            allow_private: false,
            min_size_mb: 0,
            bypass_domains: Vec::new(),
            custom_managers: Vec::new(),
        }
    }
}

impl ExternalConfig {
    /// Display name for a manager id (`"onyx"`, `"ask"`, preset id, or custom id).
    pub fn display_name<'a>(&'a self, id: &'a str) -> &'a str {
        if id == "onyx" || id.is_empty() {
            return "Onyx";
        }
        if id == "ask" {
            return "Ask every time";
        }
        if let Some(p) = preset(id) {
            return p.name;
        }
        if let Some(c) = self.custom_managers.iter().find(|c| c.id == id) {
            return &c.name;
        }
        id
    }

    /// Whether `id` resolves to a known preset or configured custom manager.
    pub fn has_manager(&self, id: &str) -> bool {
        preset(id).is_some() || self.custom_managers.iter().any(|c| c.id == id)
    }
}

/// Information about a download request used for routing and template expansion.
#[derive(Debug, Clone)]
pub struct HandoffRequest<'a> {
    pub url: &'a Url,
    pub filename: &'a str,
    pub expected_len: Option<u64>,
    pub save_dir: &'a Path,
    pub private: bool,
    /// What the page sent with the request, so the manager fetches the same file.
    pub extra: Option<&'a Extras>,
}

/// The request around a download, as the page made it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extras {
    pub referrer: Option<String>,
    pub page_url: Option<String>,
    pub final_url: Option<String>,
    pub user_agent: Option<String>,
    pub cookies: Option<String>,
    pub final_url_cookies: Option<String>,
    pub mime: Option<String>,
}

/// Where Onyx should send a download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    /// Handle inside Onyx's built-in downloader.
    Onyx,
    /// Ask the user whether to save in Onyx or hand off to an external manager.
    Ask,
    /// Hand off directly to the named preset or custom manager id.
    External { manager_id: String },
}

/// Schemes Onyx is allowed to hand off to an external download manager.
pub fn is_handoff_scheme(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Returns `true` when `host` matches `domain` exactly or as a subdomain.
pub fn domain_matches(host: &str, domain: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let domain = domain
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() || domain.is_empty() {
        return false;
    }
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(&domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

/// Decides whether a download stays in Onyx, asks, or goes to an external download manager.
///
/// `option_held` flips the decision for a single click:
/// - If an external manager is active, holding Option keeps the download in Onyx.
/// - If Onyx is active and `fallback_override_id` is `Some(id)`, holding Option sends it to `id`.
pub fn decide_route(
    req: &HandoffRequest<'_>,
    config: &ExternalConfig,
    option_held: bool,
    fallback_override_id: Option<&str>,
) -> RouteDecision {
    // 1. Never hand off internal / synthetic URLs (blob:, data:, file:, onyx:, about:).
    if !is_handoff_scheme(req.url) {
        return RouteDecision::Onyx;
    }

    // 2. Private windows stay in Onyx unless explicitly allowed.
    if req.private && !config.allow_private {
        return RouteDecision::Onyx;
    }

    // 3. Bypass domains always stay in Onyx.
    if let Some(host) = req.url.host_str()
        && config
            .bypass_domains
            .iter()
            .any(|d| domain_matches(host, d))
    {
        return RouteDecision::Onyx;
    }

    // 4. Mode check + Option-key override.
    let mode = config.manager.as_str();
    if mode.is_empty() || mode == "onyx" {
        if option_held && let Some(id) = fallback_override_id.filter(|id| config.has_manager(id)) {
            return RouteDecision::External {
                manager_id: id.to_string(),
            };
        }
        return RouteDecision::Onyx;
    }

    if mode == "ask" {
        return if option_held {
            RouteDecision::Onyx
        } else {
            RouteDecision::Ask
        };
    }

    if !config.has_manager(mode) {
        return RouteDecision::Onyx;
    }

    if option_held {
        return RouteDecision::Onyx;
    }

    // 5. Minimum file size filter (only when the server reported Content-Length).
    if config.min_size_mb > 0
        && let Some(len) = req.expected_len
    {
        let min_bytes = u64::from(config.min_size_mb) * 1024 * 1024;
        if len < min_bytes {
            return RouteDecision::Onyx;
        }
    }

    RouteDecision::External {
        manager_id: mode.to_string(),
    }
}

/// Percent-encodes a string for safe embedding inside a query parameter of a URL scheme.
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Substitutes supported placeholders into a single argument without any shell parsing.
pub fn expand_token(token: &str, req: &HandoffRequest<'_>) -> String {
    let safe_name = crate::sanitize_name(req.filename);
    let url_str = req.url.as_str();
    let save_dir = req.save_dir.to_string_lossy();
    token
        .replace("{url_encoded}", &percent_encode(url_str))
        .replace("{url}", url_str)
        .replace("{filename_encoded}", &percent_encode(&safe_name))
        .replace("{filename}", &safe_name)
        .replace("{save_dir}", &save_dir)
}

/// Expands a CLI argument template into a concrete argv list.
pub fn expand_args(template: &[String], req: &HandoffRequest<'_>) -> Vec<String> {
    template.iter().map(|t| expand_token(t, req)).collect()
}

/// Expands a URL scheme template into a concrete URL string.
pub fn expand_scheme(template: &str, req: &HandoffRequest<'_>) -> Result<Url, String> {
    let expanded = expand_token(template.trim(), req);
    Url::parse(&expanded).map_err(|e| format!("Invalid manager URL scheme: {e}"))
}

/// Builds the JSON payload expected by Prism's `prism-native-host` for a single download: the
/// same fields Prism's own browser extension sends, so downloads behind a login work.
pub fn prism_download_payload(req: &HandoffRequest<'_>, id: &str) -> serde_json::Value {
    let safe_name = crate::sanitize_name(req.filename);
    let mut obj = serde_json::json!({
        "id": id,
        "type": "download",
        "url": req.url.as_str(),
        "filename": safe_name,
        "method": "GET",
        "incognito": req.private,
        "source": "capture",
    });
    let Some(map) = obj.as_object_mut() else {
        return obj;
    };
    if let Some(len) = req.expected_len {
        map.insert("fileSize".into(), serde_json::json!(len));
    }
    if let Some(e) = req.extra {
        for (key, value) in [
            ("referrer", &e.referrer),
            ("pageUrl", &e.page_url),
            ("finalUrl", &e.final_url),
            ("userAgent", &e.user_agent),
            ("cookies", &e.cookies),
            ("finalUrlCookies", &e.final_url_cookies),
            ("mime", &e.mime),
        ] {
            if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
                map.insert(key.into(), serde_json::json!(v));
            }
        }
    }
    obj
}

/// Whether a native host's reply means it took the download. Prism answers `accepted: true`;
/// anything else (an error, a missing field) is a refusal, so the download stays in Onyx.
pub fn host_accepted(reply: &serde_json::Value) -> bool {
    reply.get("accepted").and_then(serde_json::Value::as_bool) == Some(true)
}

/// aria2c's input file (read on stdin): the link and its options, so neither the link nor the
/// cookies show in the process list. Values are kept on one line each.
pub fn aria2_input(req: &HandoffRequest<'_>) -> String {
    let one_line = |v: &str| v.replace(['\r', '\n'], " ");
    let mut out = format!("{}\n", one_line(req.url.as_str()));
    out.push_str(&format!(
        " dir={}\n",
        one_line(&req.save_dir.to_string_lossy())
    ));
    out.push_str(&format!(
        " out={}\n",
        one_line(&crate::sanitize_name(req.filename))
    ));
    if let Some(e) = req.extra {
        if let Some(r) = e.referrer.as_deref().filter(|r| !r.is_empty()) {
            out.push_str(&format!(" referer={}\n", one_line(r)));
        }
        if let Some(ua) = e.user_agent.as_deref().filter(|u| !u.is_empty()) {
            out.push_str(&format!(" user-agent={}\n", one_line(ua)));
        }
        if let Some(c) = e.cookies.as_deref().filter(|c| !c.is_empty()) {
            out.push_str(&format!(" header=Cookie: {}\n", one_line(c)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_req(url: &str) -> (Url, PathBuf) {
        (
            Url::parse(url).unwrap(),
            PathBuf::from("/Users/test/Downloads"),
        )
    }

    #[test]
    fn default_config_stays_in_onyx() {
        let (url, dir) = sample_req("https://example.com/file.zip");
        let req = HandoffRequest {
            url: &url,
            filename: "file.zip",
            expected_len: Some(50_000_000),
            save_dir: &dir,
            private: false,
            extra: None,
        };
        assert_eq!(
            decide_route(&req, &ExternalConfig::default(), false, None),
            RouteDecision::Onyx
        );
    }

    #[test]
    fn routes_to_configured_external_manager() {
        let (url, dir) = sample_req("https://example.com/big.dmg");
        let req = HandoffRequest {
            url: &url,
            filename: "big.dmg",
            expected_len: Some(50_000_000),
            save_dir: &dir,
            private: false,
            extra: None,
        };
        let cfg = ExternalConfig {
            manager: "prism".into(),
            ..Default::default()
        };
        assert_eq!(
            decide_route(&req, &cfg, false, None),
            RouteDecision::External {
                manager_id: "prism".into()
            }
        );
    }

    #[test]
    fn synthetic_schemes_always_stay_in_onyx() {
        for raw in [
            "blob:https://example.com/abc",
            "data:text/plain;base64,SGk=",
            "file:///tmp/a.zip",
        ] {
            let (url, dir) = sample_req(raw);
            let req = HandoffRequest {
                url: &url,
                filename: "a.zip",
                expected_len: Some(99_000_000),
                save_dir: &dir,
                private: false,
                extra: None,
            };
            let cfg = ExternalConfig {
                manager: "prism".into(),
                ..Default::default()
            };
            assert_eq!(
                decide_route(&req, &cfg, false, None),
                RouteDecision::Onyx,
                "{raw}"
            );
        }
    }

    #[test]
    fn private_windows_stay_in_onyx_unless_opted_in() {
        let (url, dir) = sample_req("https://example.com/secret.zip");
        let req = HandoffRequest {
            url: &url,
            filename: "secret.zip",
            expected_len: Some(20_000_000),
            save_dir: &dir,
            private: true,
            extra: None,
        };
        let mut cfg = ExternalConfig {
            manager: "prism".into(),
            allow_private: false,
            ..Default::default()
        };
        assert_eq!(decide_route(&req, &cfg, false, None), RouteDecision::Onyx);
        cfg.allow_private = true;
        assert_eq!(
            decide_route(&req, &cfg, false, None),
            RouteDecision::External {
                manager_id: "prism".into()
            }
        );
    }

    #[test]
    fn bypass_domains_match_exact_and_subdomains() {
        let (url, dir) = sample_req("https://cdn.bank.example.com/statement.pdf");
        let req = HandoffRequest {
            url: &url,
            filename: "statement.pdf",
            expected_len: None,
            save_dir: &dir,
            private: false,
            extra: None,
        };
        let cfg = ExternalConfig {
            manager: "prism".into(),
            bypass_domains: vec!["bank.example.com".into()],
            ..Default::default()
        };
        assert_eq!(decide_route(&req, &cfg, false, None), RouteDecision::Onyx);
        assert!(!domain_matches("notbank.example.com", "bank.example.com"));
        assert!(domain_matches("bank.example.com", "bank.example.com"));
    }

    #[test]
    fn min_size_filter_keeps_small_files_in_onyx() {
        let (url, dir) = sample_req("https://example.com/icon.png");
        let cfg = ExternalConfig {
            manager: "prism".into(),
            min_size_mb: 10,
            ..Default::default()
        };
        let small = HandoffRequest {
            url: &url,
            filename: "icon.png",
            expected_len: Some(1024),
            save_dir: &dir,
            private: false,
            extra: None,
        };
        assert_eq!(decide_route(&small, &cfg, false, None), RouteDecision::Onyx);

        let large = HandoffRequest {
            url: &url,
            filename: "iso.dmg",
            expected_len: Some(25 * 1024 * 1024),
            save_dir: &dir,
            private: false,
            extra: None,
        };
        assert_eq!(
            decide_route(&large, &cfg, false, None),
            RouteDecision::External {
                manager_id: "prism".into()
            }
        );

        let unknown = HandoffRequest {
            url: &url,
            filename: "stream.bin",
            expected_len: None,
            save_dir: &dir,
            private: false,
            extra: None,
        };
        assert_eq!(
            decide_route(&unknown, &cfg, false, None),
            RouteDecision::External {
                manager_id: "prism".into()
            }
        );
    }

    #[test]
    fn option_key_flips_routing() {
        let (url, dir) = sample_req("https://example.com/a.zip");
        let req = HandoffRequest {
            url: &url,
            filename: "a.zip",
            expected_len: None,
            save_dir: &dir,
            private: false,
            extra: None,
        };
        let ext = ExternalConfig {
            manager: "prism".into(),
            ..Default::default()
        };
        assert_eq!(decide_route(&req, &ext, true, None), RouteDecision::Onyx);

        let onyx = ExternalConfig::default();
        assert_eq!(
            decide_route(&req, &onyx, true, Some("prism")),
            RouteDecision::External {
                manager_id: "prism".into()
            }
        );
    }

    #[test]
    fn template_expansion_preserves_spaces_and_special_chars_without_shell() {
        let (url, dir) = sample_req("https://example.com/a%20b/file.zip?x=1&y=$(rm -rf /)");
        let req = HandoffRequest {
            url: &url,
            filename: "../../my file; $(evil).zip",
            expected_len: Some(42),
            save_dir: &dir,
            private: false,
            extra: None,
        };
        let template = vec![
            "-d".into(),
            "{save_dir}".into(),
            "-o".into(),
            "{filename}".into(),
            "{url}".into(),
        ];
        let args = expand_args(&template, &req);
        assert_eq!(args[0], "-d");
        assert_eq!(args[1], "/Users/test/Downloads");
        assert_eq!(args[3], "_.._my file; $(evil).zip");
        assert_eq!(args[4], url.as_str());

        let scheme = expand_scheme("downie://XUOpenLink?url={url_encoded}", &req).unwrap();
        assert_eq!(scheme.scheme(), "downie");
        assert!(scheme.as_str().contains("https%3A%2F%2Fexample.com"));
    }

    #[test]
    fn custom_manager_validation_rejects_bad_entries() {
        let bad = CustomManager {
            id: "prism".into(),
            name: "Collision".into(),
            kind: ManagerKind::Cli,
            executable: "/usr/bin/true".into(),
            args: vec![],
            scheme: String::new(),
        };
        assert!(bad.validate().is_err());

        let bad_scheme = CustomManager {
            id: "custom-1".into(),
            name: "JS".into(),
            kind: ManagerKind::Scheme,
            executable: String::new(),
            args: vec![],
            scheme: "javascript:{url}".into(),
        };
        assert!(bad_scheme.validate().is_err());

        let good = CustomManager {
            id: "custom-aria".into(),
            name: "My aria2".into(),
            kind: ManagerKind::Cli,
            executable: "/opt/homebrew/bin/aria2c".into(),
            args: vec!["{url}".into()],
            scheme: String::new(),
        };
        assert!(good.validate().is_ok());
    }

    #[test]
    fn prism_payload_carries_what_the_page_sent() {
        let (url, dir) = sample_req("https://files.test/a.zip");
        let extra = Extras {
            referrer: Some("https://files.test/page".into()),
            page_url: Some("https://files.test/page".into()),
            user_agent: Some("UA".into()),
            cookies: Some("s=1".into()),
            mime: Some("application/zip".into()),
            ..Extras::default()
        };
        let req = HandoffRequest {
            url: &url,
            filename: "a.zip",
            expected_len: Some(5),
            save_dir: &dir,
            private: false,
            extra: Some(&extra),
        };
        let p = prism_download_payload(&req, "x");
        assert_eq!(p["type"], "download");
        assert_eq!(p["cookies"], "s=1");
        assert_eq!(p["referrer"], "https://files.test/page");
        assert_eq!(p["pageUrl"], "https://files.test/page");
        assert_eq!(p["userAgent"], "UA");
        assert_eq!(p["mime"], "application/zip");
        assert_eq!(p["fileSize"], 5);
        assert!(p.get("finalUrl").is_none(), "empty fields are left out");
    }

    #[test]
    fn only_an_explicit_yes_is_accepted() {
        assert!(host_accepted(&serde_json::json!({"accepted": true})));
        for reply in [
            serde_json::json!({"accepted": false}),
            serde_json::json!({"error": "Prism refused the request"}),
            serde_json::json!({"accepted": "true"}),
            serde_json::json!({}),
        ] {
            assert!(!host_accepted(&reply), "{reply}");
        }
    }

    #[test]
    fn aria2_input_keeps_each_value_on_its_line() {
        let (url, dir) = sample_req("https://files.test/a.zip");
        let extra = Extras {
            cookies: Some("a=1\n header=X: injected".into()),
            referrer: Some("https://files.test/".into()),
            ..Extras::default()
        };
        let req = HandoffRequest {
            url: &url,
            filename: "a.zip",
            expected_len: None,
            save_dir: &dir,
            private: false,
            extra: Some(&extra),
        };
        let text = aria2_input(&req);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "https://files.test/a.zip");
        assert!(lines[1..].iter().all(|l| l.starts_with(' ')));
        assert!(lines.contains(&" dir=/Users/test/Downloads"));
        assert!(lines.contains(&" out=a.zip"));
        assert!(lines.contains(&" referer=https://files.test/"));
        assert!(lines.contains(&" header=Cookie: a=1  header=X: injected"));
        assert!(!lines.iter().any(|l| l.starts_with(" header=X")));
    }

    #[test]
    fn scheme_and_app_managers_are_checked() {
        let base = CustomManager {
            id: "custom-x".into(),
            name: "X".into(),
            kind: ManagerKind::Scheme,
            executable: String::new(),
            args: Vec::new(),
            scheme: "{filename}://add?url={url_encoded}".into(),
        };
        assert!(
            base.validate().is_err(),
            "the scheme can't come from the download"
        );
        let ok = CustomManager {
            scheme: "my-app://add?url={url_encoded}".into(),
            ..base.clone()
        };
        assert!(ok.validate().is_ok());
        let app = CustomManager {
            kind: ManagerKind::App,
            executable: "/Applications/X.app".into(),
            ..base.clone()
        };
        assert!(app.validate().is_err());
        let relative_host = CustomManager {
            kind: ManagerKind::NativeHost,
            executable: "prism-native-host".into(),
            ..base
        };
        assert!(relative_host.validate().is_err());
    }
}
