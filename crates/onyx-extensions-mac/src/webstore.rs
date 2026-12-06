//! Chrome Web Store download and install: CRX -> zip -> staged package -> compat patch ->
//! `<data dir>/Extensions/<id>/<version>` -> registry.

use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::ExtensionError;
use crate::compat;
use crate::crx::{FALLBACK_CHROME_VERSION, crx_to_zip, is_valid_id, update_url};
use crate::registry::{Installed, Registry, Source, extensions_dir};
use crate::unpack::unzip;

const MAX_CRX: u64 = 64 << 20;

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .build();
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .tls_config(tls)
        .build()
        .into()
}

/// The update service filters by browser version, so report a current stable Chrome.
fn chrome_version(agent: &ureq::Agent) -> String {
    let url =
        "https://versionhistory.googleapis.com/v1/chrome/platforms/mac/channels/stable/versions";
    agent
        .get(url)
        .call()
        .ok()
        .and_then(|mut r| r.body_mut().read_to_vec().ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["versions"][0]["version"].as_str().map(str::to_owned))
        .filter(|v| v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .unwrap_or_else(|| FALLBACK_CHROME_VERSION.to_owned())
}

/// Download the current CRX for `id`. Blocking: run it off the main thread.
pub fn download(id: &str) -> Result<Vec<u8>, ExtensionError> {
    let agent = agent();
    let url = update_url(id, &chrome_version(&agent)).ok_or(ExtensionError::InvalidId)?;
    let mut resp = agent
        .get(&url)
        .call()
        .map_err(|e| ExtensionError::Download(e.to_string()))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(ExtensionError::Download(format!(
            "the store answered {status}"
        )));
    }
    resp.body_mut()
        .with_config()
        .limit(MAX_CRX)
        .read_to_vec()
        .map_err(|e| ExtensionError::Download(e.to_string()))
}

/// Install `crx` as extension `id`. Nothing is left behind on failure, and an existing version
/// stays installed until the new one is in place.
pub fn install_crx(
    data_dir: &Path,
    id: &str,
    crx: &[u8],
    now: u64,
) -> Result<Installed, ExtensionError> {
    if !is_valid_id(id) {
        return Err(ExtensionError::InvalidId);
    }
    let zip = crx_to_zip(crx)?;
    let root = extensions_dir(data_dir);
    fs::create_dir_all(&root)?;
    let staging = root.join(format!(".staging-{id}"));
    let _ = fs::remove_dir_all(&staging);
    let result = stage(&staging, zip, id, now).and_then(|installed| {
        let dest = Registry::package_dir(data_dir, &installed);
        fs::create_dir_all(dest.parent().expect("package dir has a parent"))?;
        let _ = fs::remove_dir_all(&dest);
        fs::rename(&staging, &dest)?;
        let mut registry = Registry::load(data_dir);
        registry.upsert(installed.clone());
        registry.save(data_dir)?;
        remove_other_versions(&root.join(id), &installed.version);
        Ok(installed)
    });
    let _ = fs::remove_dir_all(&staging);
    result
}

/// The package's `manifest.json`, read straight from the CRX (nothing is written), so the user
/// can see the permissions before installing.
pub fn read_manifest(crx: &[u8]) -> Result<Value, ExtensionError> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(crx_to_zip(crx)?))
        .map_err(|e| ExtensionError::Unpack(e.to_string()))?;
    let mut text = String::new();
    archive
        .by_name("manifest.json")
        .map_err(|e| ExtensionError::Manifest(e.to_string()))?
        .take(1 << 20)
        .read_to_string(&mut text)?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| ExtensionError::Manifest(e.to_string()))
}

/// What an extension may do, as sentence-case lines for the install sheet (Chrome's warnings).
pub fn describe_permissions(manifest: &Value) -> Vec<String> {
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let permissions = strings(&manifest["permissions"]);
    let mut hosts: Vec<String> = strings(&manifest["host_permissions"]);
    // MV2 lists hosts among the permissions.
    hosts.extend(
        permissions
            .iter()
            .filter(|p| p.contains("://") || *p == "<all_urls>")
            .cloned(),
    );
    for script in manifest["content_scripts"].as_array().into_iter().flatten() {
        hosts.extend(strings(&script["matches"]));
    }
    let mut lines = Vec::new();
    let all = hosts.iter().any(|h| {
        h == "<all_urls>"
            || h.starts_with("*://*/")
            || h.starts_with("http://*/")
            || h.starts_with("https://*/")
    });
    if all {
        lines.push("Read and change data on all websites".to_owned());
    } else {
        let mut names: Vec<String> = hosts
            .iter()
            .filter_map(|h| {
                h.split("://")
                    .nth(1)?
                    .split('/')
                    .next()
                    .map(|d| d.trim_start_matches("*.").to_owned())
            })
            .collect();
        names.sort();
        names.dedup();
        if !names.is_empty() {
            lines.push(format!("Read and change data on {}", names.join(", ")));
        }
    }
    const WARNINGS: &[(&str, &str)] = &[
        ("tabs", "Read your browsing history"),
        ("history", "Read and change your browsing history"),
        ("bookmarks", "Read and change your bookmarks"),
        ("clipboardRead", "Read what you copy and paste"),
        ("clipboardWrite", "Change what you copy and paste"),
        ("nativeMessaging", "Talk to apps on this Mac"),
        ("notifications", "Show notifications"),
        ("downloads", "Manage your downloads"),
        ("privacy", "Change your privacy settings"),
        ("management", "Manage your extensions"),
        ("declarativeNetRequest", "Block content on any page"),
        ("webRequest", "Block content on any page"),
    ];
    for (permission, line) in WARNINGS {
        if permissions.iter().any(|p| p == permission) && !lines.iter().any(|l| l == line) {
            lines.push((*line).to_owned());
        }
    }
    lines
}

fn stage(staging: &Path, zip: &[u8], id: &str, now: u64) -> Result<Installed, ExtensionError> {
    unzip(zip, staging)?;
    let path = staging.join("manifest.json");
    let text = fs::read_to_string(&path).map_err(|e| ExtensionError::Manifest(e.to_string()))?;
    // Store manifests may start with a byte-order mark.
    let mut manifest: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| ExtensionError::Manifest(e.to_string()))?;
    let version = manifest["version"].as_str().unwrap_or_default().to_owned();
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Err(ExtensionError::Manifest(format!("bad version {version:?}")));
    }
    let name = localized(&manifest, staging, "name").unwrap_or_else(|| id.to_owned());
    if compat::patch(&mut manifest, staging) {
        let json = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| ExtensionError::Manifest(e.to_string()))?;
        onyx_store::atomic::write(&path, &json)?;
    }
    Ok(Installed {
        id: id.to_owned(),
        version,
        name,
        source: Source::Chrome,
        installed_at: now,
        hidden: false,
    })
}

/// Manifest string `key`, with a `__MSG_x__` placeholder looked up (case-insensitively, as
/// Chrome does) in the default locale's `messages.json`.
fn localized(manifest: &Value, root: &Path, key: &str) -> Option<String> {
    let raw = manifest[key].as_str()?;
    let Some(msg) = raw
        .strip_prefix("__MSG_")
        .and_then(|r| r.strip_suffix("__"))
    else {
        return Some(raw.to_owned());
    };
    let locale = manifest["default_locale"].as_str().unwrap_or("en");
    // The locale names a folder; keep it from naming anything else.
    if !locale
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let path = root.join("_locales").join(locale).join("messages.json");
    let messages: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    messages
        .as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(msg))?
        .1["message"]
        .as_str()
        .map(str::to_owned)
}

fn remove_other_versions(dir: &Path, keep: &str) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name() != keep {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unpack::tests::zip_of;

    const ID: &str = "nngceckbapebfimnlniiiahkandclblb";

    fn crx(files: &[(&str, &str)]) -> Vec<u8> {
        let zip = zip_of(files);
        [
            b"Cr24".as_slice(),
            &3u32.to_le_bytes(),
            &2u32.to_le_bytes(),
            b"hh",
            &zip,
        ]
        .concat()
    }

    #[test]
    fn install_crx_puts_package_in_versioned_dir_and_registers_it() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = r#"{"name":"__MSG_extName__","default_locale":"en","version":"2026.11.0","background":{"service_worker":"background.js"}}"#;
        let messages = r#"{"extname":{"message":"Bitwarden Password Manager"}}"#;
        let old = crx(&[
            ("manifest.json", &manifest.replace("2026.11.0", "1.0")),
            ("background.js", ""),
        ]);
        install_crx(dir.path(), ID, &old, 1).unwrap();
        let new = crx(&[
            ("manifest.json", manifest),
            ("background.js", "x"),
            ("_locales/en/messages.json", messages),
        ]);
        let got = install_crx(dir.path(), ID, &new, 2).unwrap();
        assert_eq!(
            (got.version.as_str(), got.source, got.installed_at),
            ("2026.11.0", Source::Chrome, 2)
        );
        assert_eq!(got.name, "Bitwarden Password Manager");
        let pkg = dir.path().join("Extensions").join(ID).join("2026.11.0");
        assert!(pkg.join("onyx_compat.js").exists());
        let m: Value =
            serde_json::from_slice(&fs::read(pkg.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m["background"]["service_worker"], "onyx_compat_worker.js");
        assert!(!dir.path().join("Extensions").join(ID).join("1.0").exists());
        assert!(Registry::load(dir.path()).store_verified(ID));
    }

    #[test]
    fn manifest_is_read_without_installing() {
        let m = read_manifest(&crx(&[("manifest.json", r#"{"name":"x","version":"1"}"#)])).unwrap();
        assert_eq!(m["name"], "x");
        assert!(read_manifest(&crx(&[("a.js", "")])).is_err());
    }

    #[test]
    fn permissions_read_like_chrome() {
        let bitwarden = serde_json::json!({
            "permissions": ["tabs", "storage", "nativeMessaging", "clipboardWrite", "tabs"],
            "host_permissions": ["https://*/*", "http://*/*"],
        });
        assert_eq!(
            describe_permissions(&bitwarden),
            [
                "Read and change data on all websites",
                "Read your browsing history",
                "Change what you copy and paste",
                "Talk to apps on this Mac",
            ]
        );
        let narrow = serde_json::json!({
            "permissions": ["storage"],
            "content_scripts": [{"matches": ["https://*.example.com/*", "https://a.org/x"]}],
        });
        assert_eq!(
            describe_permissions(&narrow),
            ["Read and change data on a.org, example.com"]
        );
        assert!(describe_permissions(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn failed_install_leaves_no_staging_dir() {
        let dir = tempfile::tempdir().unwrap();
        let bad = crx(&[("manifest.json", r#"{"version":"1.0; rm"}"#)]);
        assert!(install_crx(dir.path(), ID, &bad, 1).is_err());
        let evil = crx(&[("../../evil", "x")]);
        assert!(install_crx(dir.path(), ID, &evil, 1).is_err());
        assert!(install_crx(dir.path(), "../x", &evil, 1).is_err());
        let left: Vec<_> = fs::read_dir(dir.path().join("Extensions"))
            .unwrap()
            .flatten()
            .collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        assert!(Registry::load(dir.path()).extensions.is_empty());
    }
}
