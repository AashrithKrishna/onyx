//! The install registry: which extensions are installed, shared by every data store's controller.
//! Lives at `<data dir>/Extensions/registry.json`.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::crx::is_valid_id;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Chrome,
    File,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub id: String,
    pub version: String,
    pub name: String,
    pub source: Source,
    /// Unix seconds.
    pub installed_at: u64,
    /// Kept off the toolbar (it still runs).
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Registry {
    #[serde(default = "schema")]
    schema_version: u32,
    pub extensions: Vec<Installed>,
}

fn schema() -> u32 {
    1
}

/// `<data dir>/Extensions`.
pub fn extensions_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("Extensions")
}

impl Registry {
    /// A missing registry is empty. A corrupt one is logged and treated as empty, so a bad file
    /// never stops the browser from starting; the packages on disk stay where they are.
    pub fn load(data_dir: &Path) -> Registry {
        let path = extensions_dir(data_dir).join("registry.json");
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                eprintln!("onyx: ignoring unreadable {}: {e}", path.display());
                Registry::default()
            }),
            Err(_) => Registry::default(),
        }
    }

    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        let dir = extensions_dir(data_dir);
        std::fs::create_dir_all(&dir)?;
        let json = serde_json::to_vec_pretty(&Registry {
            schema_version: 1,
            extensions: self.extensions.clone(),
        })?;
        onyx_store::atomic::write(&dir.join("registry.json"), &json)
    }

    pub fn get(&self, id: &str) -> Option<&Installed> {
        self.extensions.iter().find(|e| e.id == id)
    }

    pub fn upsert(&mut self, installed: Installed) {
        match self.extensions.iter_mut().find(|e| e.id == installed.id) {
            // An update keeps the user's toolbar choice.
            Some(slot) => {
                *slot = Installed {
                    hidden: slot.hidden,
                    ..installed
                }
            }
            None => self.extensions.push(installed),
        }
    }

    /// Shows or hides `id`'s toolbar button; false if it isn't installed.
    pub fn set_hidden(&mut self, id: &str, hidden: bool) -> bool {
        self.extensions
            .iter_mut()
            .find(|e| e.id == id)
            .map(|e| e.hidden = hidden)
            .is_some()
    }

    /// The installed package's `manifest.json`, for showing its permissions.
    pub fn manifest(data_dir: &Path, installed: &Installed) -> Option<serde_json::Value> {
        let bytes =
            std::fs::read(Self::package_dir(data_dir, installed).join("manifest.json")).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
    }

    pub fn remove(&mut self, id: &str) -> Option<Installed> {
        let at = self.extensions.iter().position(|e| e.id == id)?;
        Some(self.extensions.remove(at))
    }

    /// Where the unpacked package lives.
    pub fn package_dir(data_dir: &Path, installed: &Installed) -> PathBuf {
        extensions_dir(data_dir)
            .join(&installed.id)
            .join(&installed.version)
    }

    /// A Chrome-format ID is only a claim (a sideload can copy a store build's manifest `key`).
    /// A Web Store install is what proves it.
    pub fn store_verified(&self, id: &str) -> bool {
        is_valid_id(id) && self.get(id).is_some_and(|e| e.source == Source::Chrome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bw(source: Source) -> Installed {
        Installed {
            id: "nngceckbapebfimnlniiiahkandclblb".into(),
            version: "2026.11.0".into(),
            name: "Bitwarden".into(),
            source,
            installed_at: 1_700_000_000,
            hidden: false,
        }
    }

    #[test]
    fn hidden_survives_an_update_and_old_files_load() {
        let mut r = Registry::default();
        r.upsert(bw(Source::Chrome));
        assert!(r.set_hidden("nngceckbapebfimnlniiiahkandclblb", true));
        assert!(!r.set_hidden("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", true));
        let mut newer = bw(Source::Chrome);
        newer.version = "2027.1.0".into();
        r.upsert(newer);
        assert!(r.get("nngceckbapebfimnlniiiahkandclblb").unwrap().hidden);
        let old = r#"{"schemaVersion":1,"extensions":[{"id":"nngceckbapebfimnlniiiahkandclblb","version":"1","name":"B","source":"chrome","installedAt":1}]}"#;
        let back: Registry = serde_json::from_str(old).unwrap();
        assert!(!back.extensions[0].hidden);
    }

    #[test]
    fn registry_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Registry::load(dir.path());
        assert!(r.extensions.is_empty());
        r.upsert(bw(Source::Chrome));
        r.upsert(bw(Source::Chrome));
        r.save(dir.path()).unwrap();
        let back = Registry::load(dir.path());
        assert_eq!(back.extensions, vec![bw(Source::Chrome)]);
        let text = std::fs::read_to_string(dir.path().join("Extensions/registry.json")).unwrap();
        assert!(text.contains("\"schemaVersion\": 1") && text.contains("\"installedAt\""));
    }

    #[test]
    fn corrupt_registry_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Extensions")).unwrap();
        std::fs::write(dir.path().join("Extensions/registry.json"), "{nope").unwrap();
        assert!(Registry::load(dir.path()).extensions.is_empty());
    }

    #[test]
    fn store_verified_only_for_chrome_source() {
        let mut r = Registry::default();
        r.upsert(bw(Source::File));
        assert!(!r.store_verified("nngceckbapebfimnlniiiahkandclblb"));
        r.upsert(bw(Source::Chrome));
        assert!(r.store_verified("nngceckbapebfimnlniiiahkandclblb"));
        assert!(!r.store_verified("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert_eq!(
            r.remove("nngceckbapebfimnlniiiahkandclblb"),
            Some(bw(Source::Chrome))
        );
    }
}
