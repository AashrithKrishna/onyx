//! The release version: the workspace `Cargo.toml` is the only source.

use anyhow::{Context, Result, bail};
use std::fmt;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub fn parse(s: &str) -> Result<Version> {
        let parts: Vec<&str> = s.split('.').collect();
        let [a, b, c] = parts.as_slice() else {
            bail!("version `{s}` must be x.y.z");
        };
        let num = |p: &str| -> Result<u64> {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                bail!("version `{s}` must be x.y.z with plain numbers");
            }
            let n: u64 = p.parse()?;
            if n >= 1000 {
                bail!("version `{s}`: each part must be under 1000");
            }
            Ok(n)
        };
        Ok(Version {
            major: num(a)?,
            minor: num(b)?,
            patch: num(c)?,
        })
    }

    /// Sparkle's `sparkle:version` / `CFBundleVersion`: grows with the version.
    pub fn build_number(&self) -> u64 {
        self.major * 1_000_000 + self.minor * 1_000 + self.patch
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// `[workspace.package].version` from `<root>/Cargo.toml`.
pub fn workspace_version(root: &Path) -> Result<Version> {
    let text = std::fs::read_to_string(root.join("Cargo.toml")).context("reading Cargo.toml")?;
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line == "[workspace.package]";
        } else if in_section && let Some(rest) = line.strip_prefix("version") {
            let value = rest.trim_start().strip_prefix('=').map(str::trim);
            if let Some(v) = value.and_then(|v| v.strip_prefix('"')?.split('"').next()) {
                return Version::parse(v);
            }
        }
    }
    bail!("no [workspace.package] version in Cargo.toml")
}

pub enum PlistValue {
    Str(String),
    Bool(bool),
    Int(i64),
    /// Pre-rendered plist XML (for a nested `<dict>`).
    Raw(String),
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Sets both version keys (replacing any in the template) and appends the extra keys before
/// the closing `</dict>` of the top-level dictionary.
pub fn template_plist(template: &str, version: &Version, extra: &[(&str, PlistValue)]) -> String {
    let mut keys: Vec<(&str, PlistValue)> = vec![
        (
            "CFBundleShortVersionString",
            PlistValue::Str(version.to_string()),
        ),
        (
            "CFBundleVersion",
            PlistValue::Str(version.build_number().to_string()),
        ),
    ];
    for (k, v) in extra {
        keys.push((
            k,
            match v {
                PlistValue::Str(s) => PlistValue::Str(s.clone()),
                PlistValue::Bool(b) => PlistValue::Bool(*b),
                PlistValue::Int(i) => PlistValue::Int(*i),
                PlistValue::Raw(r) => PlistValue::Raw(r.clone()),
            },
        ));
    }
    let mut text = template.to_string();
    // Drop keys the template already carries, so a key is never present twice.
    for (k, _) in &keys {
        let needle = format!("<key>{k}</key>");
        if let Some(start) = text.find(&needle) {
            let rest = &text[start + needle.len()..];
            let end = value_end(rest);
            let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
            text.replace_range(line_start..start + needle.len() + end, "");
        }
    }
    let mut block = String::new();
    for (k, v) in &keys {
        let value = match v {
            PlistValue::Str(s) => format!("<string>{}</string>", xml_escape(s)),
            PlistValue::Bool(true) => "<true/>".into(),
            PlistValue::Bool(false) => "<false/>".into(),
            PlistValue::Int(i) => format!("<integer>{i}</integer>"),
            PlistValue::Raw(r) => r.clone(),
        };
        block.push_str(&format!("  <key>{k}</key>{value}\n"));
    }
    let at = text
        .rfind("</dict>")
        .expect("a plist template has a </dict>");
    // The top-level dict closes the file; nested dicts close earlier.
    text.insert_str(at, &block);
    text
}

/// Length of a scalar plist value (`<string>..</string>`, `<true/>`, ...) at the start of `s`,
/// including whitespace before it and its trailing newline.
fn value_end(s: &str) -> usize {
    let trimmed = s.trim_start();
    let lead = s.len() - trimmed.len();
    let len = if trimmed.starts_with("<true/>") {
        7
    } else if trimmed.starts_with("<false/>") {
        8
    } else if let Some(tag_end) = trimmed.find('>') {
        let tag = &trimmed[1..tag_end];
        let close = format!("</{tag}>");
        trimmed
            .find(&close)
            .map_or(tag_end + 1, |i| i + close.len())
    } else {
        0
    };
    let after = &s[lead + len..];
    lead + len + usize::from(after.starts_with('\n'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_workspace_version() {
        let v = workspace_version(&crate::bundle::root()).unwrap();
        // Any valid x.y.z: the number changes every release.
        assert_eq!(
            Version::parse(&v.to_string()).unwrap().to_string(),
            v.to_string()
        );
    }

    #[test]
    fn rejects_bad_versions() {
        for bad in ["1.0", "1.0.0-beta", "1.1000.0", "1.0.x", "", "1..0"] {
            assert!(Version::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn build_number_is_monotonic() {
        let n = |s| Version::parse(s).unwrap().build_number();
        assert!(n("1.0.1") < n("1.1.0") && n("1.1.0") < n("2.0.0"));
        assert_eq!(n("1.0.0"), 1_000_000);
    }

    #[test]
    fn template_sets_both_version_keys_and_keeps_others() {
        let tpl = "<plist><dict>\n  <key>CFBundleName</key><string>Onyx</string>\n  <key>CFBundleShortVersionString</key><string>0.0.1</string>\n  <key>CFBundleVersion</key><string>1</string>\n  <key>Nested</key><dict><key>a</key><true/></dict>\n</dict></plist>";
        let v = Version::parse("1.2.3").unwrap();
        let out = template_plist(
            tpl,
            &v,
            &[("SUEnableAutomaticChecks", PlistValue::Bool(true))],
        );
        assert!(out.contains("<key>CFBundleName</key><string>Onyx</string>"));
        assert!(out.contains("<key>CFBundleShortVersionString</key><string>1.2.3</string>"));
        assert!(out.contains("<key>CFBundleVersion</key><string>1002003</string>"));
        assert!(out.contains("<key>SUEnableAutomaticChecks</key><true/>"));
        assert!(out.contains("<key>Nested</key><dict><key>a</key><true/></dict>"));
        assert_eq!(out.matches("CFBundleVersion</key>").count(), 1);
        assert!(!out.contains("0.0.1"));
    }
}
