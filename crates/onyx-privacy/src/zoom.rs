//! Per-site page zoom: presets, stepping and the saved levels (`zoom.json`).

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const PRESETS: [f64; 11] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];
const MIN: f64 = 0.5;
const MAX: f64 = 2.0;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    schema_version: u32,
    levels: BTreeMap<String, f64>,
}

pub struct ZoomStore {
    path: PathBuf,
    levels: BTreeMap<String, f64>,
    /// Levels set in private windows: never written.
    session: HashMap<String, f64>,
    default: f64,
}

/// `www.` dropped and lowercase, matching `site_key` in the security feature.
pub fn key(host: &str) -> String {
    let lower = host.to_ascii_lowercase();
    lower
        .strip_prefix("www.")
        .map(str::to_owned)
        .unwrap_or(lower)
}

fn clamp(level: f64) -> f64 {
    if level.is_finite() {
        level.clamp(MIN, MAX)
    } else {
        1.0
    }
}

/// The next preset above `current`; stays at the top.
pub fn step_in(current: f64) -> f64 {
    PRESETS
        .iter()
        .copied()
        .find(|p| *p > current + 1e-6)
        .unwrap_or(MAX)
}

/// The next preset below `current`; stays at the bottom.
pub fn step_out(current: f64) -> f64 {
    PRESETS
        .iter()
        .rev()
        .copied()
        .find(|p| *p < current - 1e-6)
        .unwrap_or(MIN)
}

pub fn label(level: f64) -> String {
    format!("{}%", (level * 100.0).round() as i64)
}

impl ZoomStore {
    /// A missing or corrupt file gives an empty store.
    pub fn open(path: &Path) -> ZoomStore {
        let levels = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<File>(&b).ok())
            .filter(|f| f.schema_version == 1)
            .map(|f| f.levels.into_iter().map(|(k, v)| (k, clamp(v))).collect())
            .unwrap_or_default();
        ZoomStore {
            path: path.to_owned(),
            levels,
            session: HashMap::new(),
            default: 1.0,
        }
    }

    pub fn set_default(&mut self, level: f64) {
        self.default = clamp(level);
    }

    /// The level a reset goes back to (the `zoom.default` setting).
    pub fn default_level(&self) -> f64 {
        self.default
    }

    /// The saved level for `host`, else the default.
    pub fn level(&self, host: &str) -> f64 {
        self.levels.get(&key(host)).copied().unwrap_or(self.default)
    }

    /// As `level`, but a private window sees its own session level first.
    pub fn level_in(&self, host: &str, private: bool) -> f64 {
        if private && let Some(l) = self.session.get(&key(host)) {
            return *l;
        }
        self.level(host)
    }

    /// Sets the level (clamped). The default level removes a saved entry. `persist == false`
    /// keeps it for this session only.
    pub fn set(&mut self, host: &str, level: f64, persist: bool) {
        let (k, level) = (key(host), clamp(level));
        if !persist {
            self.session.insert(k, level);
            return;
        }
        self.session.remove(&k);
        if (level - self.default).abs() < 1e-6 {
            self.levels.remove(&k);
        } else {
            self.levels.insert(k, level);
        }
    }

    /// Every saved site with its level, by name.
    pub fn sites(&self) -> Vec<(String, f64)> {
        self.levels.iter().map(|(k, v)| (k.clone(), *v)).collect()
    }

    /// Forgets the saved level for `host` (it follows the default again).
    pub fn forget(&mut self, host: &str) {
        let k = key(host);
        self.levels.remove(&k);
        self.session.remove(&k);
    }

    pub fn flush(&self) -> io::Result<()> {
        let file = File {
            schema_version: 1,
            levels: self.levels.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(io::Error::other)?;
        onyx_store::atomic::write(&self.path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, ZoomStore) {
        let d = tempfile::tempdir().unwrap();
        let s = ZoomStore::open(&d.path().join("zoom.json"));
        (d, s)
    }

    #[test]
    fn clamps_to_half_and_double() {
        let (_d, mut s) = store();
        s.set("a.test", 9.0, true);
        assert_eq!(s.level("a.test"), 2.0);
        s.set("a.test", 0.1, true);
        assert_eq!(s.level("a.test"), 0.5);
        s.set("a.test", f64::NAN, true);
        assert_eq!(s.level("a.test"), 1.0);
    }

    #[test]
    fn reset_removes_entry() {
        let (d, mut s) = store();
        s.set("a.test", 1.5, true);
        s.set("a.test", 1.0, true);
        s.flush().unwrap();
        let text = std::fs::read_to_string(d.path().join("zoom.json")).unwrap();
        assert!(!text.contains("a.test"));
    }

    #[test]
    fn step_walks_presets_and_stops_at_ends() {
        assert_eq!(step_in(1.0), 1.1);
        assert_eq!(step_out(1.0), 0.9);
        assert_eq!(step_in(1.3), 1.5);
        assert_eq!(step_in(2.0), 2.0);
        assert_eq!(step_out(0.5), 0.5);
        assert_eq!(step_out(0.55), 0.5);
    }

    #[test]
    fn saved_sites_list_and_forget() {
        let (_d, mut s) = store();
        s.set("www.a.test", 1.5, true);
        s.set("b.test", 0.8, true);
        assert_eq!(
            s.sites(),
            vec![("a.test".to_string(), 1.5), ("b.test".to_string(), 0.8)]
        );
        s.forget("A.test");
        assert_eq!(s.sites().len(), 1);
        assert_eq!(s.level("a.test"), 1.0);
    }

    #[test]
    fn private_levels_not_persisted() {
        let (d, mut s) = store();
        s.set("a.test", 1.5, false);
        assert_eq!(s.level_in("a.test", true), 1.5);
        assert_eq!(s.level_in("a.test", false), 1.0);
        s.flush().unwrap();
        let again = ZoomStore::open(&d.path().join("zoom.json"));
        assert_eq!(again.level("a.test"), 1.0);
    }

    #[test]
    fn saved_levels_survive_reopen() {
        let (d, mut s) = store();
        s.set("a.test", 1.25, true);
        s.flush().unwrap();
        assert_eq!(
            ZoomStore::open(&d.path().join("zoom.json")).level("a.test"),
            1.25
        );
    }

    #[test]
    fn corrupt_file_opens_empty() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("zoom.json");
        std::fs::write(&p, "{nope").unwrap();
        assert_eq!(ZoomStore::open(&p).level("a.test"), 1.0);
    }

    #[test]
    fn www_and_bare_host_share_level() {
        let (_d, mut s) = store();
        s.set("WWW.Example.com", 1.5, true);
        assert_eq!(s.level("example.com"), 1.5);
    }

    #[test]
    fn label_rounds() {
        assert_eq!(label(1.1), "110%");
        assert_eq!(label(0.67), "67%");
    }
}
