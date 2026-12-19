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
        id: "fdm",
        name: "Free Download Manager",
        kind: ManagerKind::App,
        bundle_id: Some("org.freedownloadmanager.fdm6"),
        app_names: &["Free Download Manager.app"],
        binary: "",
        native_host: Some("org.freedownloadmanager.fdm5.cnh"),
        args: &[],
        scheme: "",
    },
    Preset {
        id: "motrix",
        name: "Motrix",
        kind: ManagerKind::App,
        bundle_id: Some("net.agalwood.Motrix"),
        app_names: &["Motrix.app"],
        binary: "",
        native_host: None,
        args: &[],
        scheme: "",
    },
    Preset {
        id: "folx",
        name: "Folx",
        kind: ManagerKind::App,
        bundle_id: Some("com.eltima.Folx3"),
        app_names: &["Folx.app"],
        binary: "",
        native_host: None,
        args: &[],
        scheme: "",
    },
    Preset {
        id: "ndm",
        name: "Neat Download Manager",
        kind: ManagerKind::App,
        bundle_id: Some("com.neatdownloadmanager.ndm"),
        app_names: &["NeatDownloadManager.app", "Neat Download Manager.app"],
        binary: "",
        native_host: None,
        args: &[],
        scheme: "",
    },
    Preset {
        id: "progressive",
        name: "Progressive Downloader",
        kind: ManagerKind::App,
        bundle_id: Some("com.ps.ProgressiveDownloader"),
        app_names: &["Progressive Downloader.app"],
        binary: "",
        native_host: None,
        args: &[],
        scheme: "",
    },
    Preset {
        id: "jdownloader",
        name: "JDownloader 2",
        kind: ManagerKind::App,
        bundle_id: Some("org.jdownloader.launcher"),
        app_names: &["JDownloader 2.app", "JDownloader2.app"],
        binary: "",
        native_host: None,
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
        args: &["-d", "{save_dir}", "-o", "{filename}", "{url}"],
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
            ManagerKind::App | ManagerKind::Cli | ManagerKind::NativeHost => {
                if self.executable.trim().is_empty() {
                    return Err("Choose an application or executable path.");
                }
            }
            ManagerKind::Scheme => {
                let s = self.scheme.trim();
                if s.is_empty() || !s.contains("://") {
                    return Err("Enter a URL scheme template containing \"://\" and {url} or {url_encoded}.");
                }
                if !s.contains("{url}") && !s.contains("{url_encoded}") {
                    return Err("URL scheme template must include {url} or {url_encoded}.");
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
    matches!(url.scheme(), "http" | "https" | "magnet")
}

/// Returns `true` when `host` matches `domain` exactly or as a subdomain.
pub fn domain_matches(host: &str, domain: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let domain = domain.trim().trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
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
        && config.bypass_domains.iter().any(|d| domain_matches(host, d))
    {
        return RouteDecision::Onyx;
    }

    // 4. Mode check + Option-key override.
    let mode = config.manager.as_str();
    if mode.is_empty() || mode == "onyx" {
        if option_held
            && let Some(id) = fallback_override_id.filter(|id| config.has_manager(id))
        {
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

/// Builds the JSON payload expected by Prism's `prism-native-host` for a single download.
pub fn prism_download_payload(req: &HandoffRequest<'_>, id: &str) -> serde_json::Value {
    let safe_name = crate::sanitize_name(req.filename);
    let mut obj = serde_json::json!({
        "id": id,
        "type": "download",
        "url": req.url.as_str(),
        "filename": safe_name,
        "method": "GET",
        "incognito": req.private,
        "source": "onyx",
    });
    if let Some(len) = req.expected_len
        && let Some(map) = obj.as_object_mut()
    {
        map.insert("fileSize".into(), serde_json::json!(len));
    }
    obj
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_req(url: &str) -> (Url, PathBuf) {
        (Url::parse(url).unwrap(), PathBuf::from("/Users/test/Downloads"))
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
        };
        assert_eq!(decide_route(&req, &ExternalConfig::default(), false, None), RouteDecision::Onyx);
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
        };
        let cfg = ExternalConfig {
            manager: "prism".into(),
            ..Default::default()
        };
        assert_eq!(
            decide_route(&req, &cfg, false, None),
            RouteDecision::External { manager_id: "prism".into() }
        );
    }

    #[test]
    fn synthetic_schemes_always_stay_in_onyx() {
        for raw in ["blob:https://example.com/abc", "data:text/plain;base64,SGk=", "file:///tmp/a.zip"] {
            let (url, dir) = sample_req(raw);
            let req = HandoffRequest {
                url: &url,
                filename: "a.zip",
                expected_len: Some(99_000_000),
                save_dir: &dir,
                private: false,
            };
            let cfg = ExternalConfig {
                manager: "prism".into(),
                ..Default::default()
            };
            assert_eq!(decide_route(&req, &cfg, false, None), RouteDecision::Onyx, "{raw}");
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
            RouteDecision::External { manager_id: "prism".into() }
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
        };
        assert_eq!(decide_route(&small, &cfg, false, None), RouteDecision::Onyx);

        let large = HandoffRequest {
            url: &url,
            filename: "iso.dmg",
            expected_len: Some(25 * 1024 * 1024),
            save_dir: &dir,
            private: false,
        };
        assert_eq!(
            decide_route(&large, &cfg, false, None),
            RouteDecision::External { manager_id: "prism".into() }
        );

        let unknown = HandoffRequest {
            url: &url,
            filename: "stream.bin",
            expected_len: None,
            save_dir: &dir,
            private: false,
        };
        assert_eq!(
            decide_route(&unknown, &cfg, false, None),
            RouteDecision::External { manager_id: "prism".into() }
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
        };
        let ext = ExternalConfig {
            manager: "prism".into(),
            ..Default::default()
        };
        assert_eq!(decide_route(&req, &ext, true, None), RouteDecision::Onyx);

        let onyx = ExternalConfig::default();
        assert_eq!(
            decide_route(&req, &onyx, true, Some("prism")),
            RouteDecision::External { manager_id: "prism".into() }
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
}
