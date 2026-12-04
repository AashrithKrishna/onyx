//! Which compiled rule lists are active, and the filter-list refresh the app runs off the main
//! thread. A failed fetch or a corrupt cache never costs protection: the previous lists stay.

use std::io;
use std::path::Path;

use onyx_adblock::{Fetch, FilterListManager};
use serde::{Deserialize, Serialize};

/// Seconds after the first frame before the first list check, then between checks.
pub const FIRST_CHECK_SECS: u64 = 30;
pub const CHECK_EVERY_SECS: u64 = 3600;

/// WebKit store identifiers for a compiled set: `onyx.<sha[..16]>.<n>`.
pub fn chunk_ids(sha: &str, count: usize) -> Vec<String> {
    let short = sha.get(..16).unwrap_or(sha);
    (0..count).map(|n| format!("onyx.{short}.{n}")).collect()
}

/// The pointer to the rule lists in WebKit's store: `<dir>/active.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveRules {
    pub sha: String,
    pub chunk_ids: Vec<String>,
}

impl ActiveRules {
    fn path(dir: &Path) -> std::path::PathBuf {
        dir.join("active.json")
    }

    /// `None` when the file is missing, corrupt, or its ids don't match its sha. The caller
    /// then compiles before the first navigation rather than loading unblocked.
    pub fn load(dir: &Path) -> Option<ActiveRules> {
        let bytes = std::fs::read(Self::path(dir)).ok()?;
        let rules: ActiveRules = serde_json::from_slice(&bytes).ok()?;
        let valid = !rules.sha.is_empty()
            && !rules.chunk_ids.is_empty()
            && rules.chunk_ids == chunk_ids(&rules.sha, rules.chunk_ids.len());
        valid.then_some(rules)
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        onyx_store::atomic::write(&Self::path(dir), &bytes)
    }

    /// Ids in the store that are not ours: what a prune removes.
    pub fn stale(&self, store_ids: &[String]) -> Vec<String> {
        store_ids
            .iter()
            .filter(|id| !self.chunk_ids.contains(id))
            .cloned()
            .collect()
    }
}

/// What a refresh produced: the lists that changed or failed, and the full compiled set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refresh {
    pub changed: Vec<String>,
    pub failed: Vec<String>,
    pub sha: String,
    pub chunks: Vec<String>,
}

/// Updates the lists that are due, then returns the compiled rules (from the SHA-keyed cache
/// when nothing changed) and warms the cosmetic cache. Blocking: run it off the main thread.
pub fn refresh(
    manager: &FilterListManager,
    fetch: &dyn Fetch,
    now: u64,
    allowlist: &[String],
) -> Result<Refresh, onyx_adblock::Error> {
    let report = manager.update(fetch, now, false)?;
    let lists = manager.load();
    let compiled = manager.compiled(&lists, allowlist)?;
    manager.cosmetic(&lists)?;
    Ok(Refresh {
        changed: report.changed,
        failed: report.failed,
        sha: compiled.sha,
        chunks: compiled.chunks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_adblock::{Error, ListSource, Response, default_sources};
    use std::collections::HashMap;

    #[test]
    fn pointer_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let sha = "0123456789abcdef0123";
        let a = ActiveRules {
            sha: sha.into(),
            chunk_ids: chunk_ids(sha, 3),
        };
        a.save(d.path()).unwrap();
        assert_eq!(ActiveRules::load(d.path()), Some(a));
    }

    #[test]
    fn corrupt_pointer_is_none() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("active.json"), b"{\"sha\":").unwrap();
        assert_eq!(ActiveRules::load(d.path()), None);
        // Well-formed JSON whose ids don't belong to its sha is corrupt too.
        std::fs::write(
            d.path().join("active.json"),
            br#"{"sha":"0123456789abcdef","chunk_ids":["onyx.ffffffffffffffff.0"]}"#,
        )
        .unwrap();
        assert_eq!(ActiveRules::load(d.path()), None);
        std::fs::write(
            d.path().join("active.json"),
            br#"{"sha":"0123456789abcdef","chunk_ids":[]}"#,
        )
        .unwrap();
        assert_eq!(ActiveRules::load(d.path()), None);
    }

    #[test]
    fn missing_pointer_is_none() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(ActiveRules::load(d.path()), None);
    }

    #[test]
    fn chunk_ids_are_prefixed_and_numbered() {
        assert_eq!(
            chunk_ids("0123456789abcdef0123", 2),
            vec!["onyx.0123456789abcdef.0", "onyx.0123456789abcdef.1"]
        );
    }

    #[test]
    fn stale_lists_only_foreign_ids() {
        let sha = "0123456789abcdef";
        let a = ActiveRules {
            sha: sha.into(),
            chunk_ids: chunk_ids(sha, 2),
        };
        let mut store = chunk_ids(sha, 2);
        store.push("onyx.old.0".into());
        assert_eq!(a.stale(&store), vec!["onyx.old.0".to_string()]);
    }

    /// Canned responses by URL; anything else fails as if offline.
    struct Canned(HashMap<String, Response>);

    impl Fetch for Canned {
        fn fetch(&self, url: &str, _: Option<&str>, _: Option<&str>) -> Result<Response, Error> {
            self.0
                .get(url)
                .cloned()
                .ok_or_else(|| Error::Fetch("offline".into()))
        }
    }

    const TEST_URL: &str = "https://lists.test/a.txt";

    fn serving(rule: &str) -> Canned {
        let mut body = String::from("! Title: Test\n! Expires: 2 days\n");
        for i in 0..20 {
            body.push_str(&format!("||{rule}{i}.test^\n"));
        }
        Canned(HashMap::from([(
            TEST_URL.to_string(),
            Response {
                status: 200,
                body: body.into_bytes(),
                etag: None,
                last_modified: None,
            },
        )]))
    }

    fn test_manager(dir: &Path) -> FilterListManager {
        FilterListManager::new(
            dir,
            vec![ListSource {
                name: "Test".into(),
                url: TEST_URL.into(),
                filename: "a.txt".into(),
                size: (10, 100_000),
                trusted: false,
            }],
        )
    }

    #[test]
    fn refresh_reports_changed_and_recompiles() {
        let d = tempfile::tempdir().unwrap();
        let m = test_manager(d.path());
        let first = refresh(&m, &serving("ads"), 0, &[]).unwrap();
        assert_eq!(first.changed, vec!["Test".to_string()]);
        assert!(!first.chunks.is_empty());
        let later = 10 * 86400;
        let second = refresh(&m, &serving("trackers"), later, &[]).unwrap();
        assert_eq!(second.changed, vec!["Test".to_string()]);
        assert_ne!(first.sha, second.sha);
    }

    #[test]
    fn refresh_with_nothing_due_keeps_sha() {
        let d = tempfile::tempdir().unwrap();
        let m = test_manager(d.path());
        let fetch = serving("ads");
        let first = refresh(&m, &fetch, 0, &[]).unwrap();
        let cache = d
            .path()
            .join("cache")
            .join(format!("{}.rules.json", first.sha));
        let mtime = std::fs::metadata(&cache).unwrap().modified().unwrap();
        let second = refresh(&m, &fetch, 0, &[]).unwrap();
        assert!(second.changed.is_empty());
        assert_eq!(second.sha, first.sha);
        assert_eq!(second.chunks, first.chunks);
        assert_eq!(
            std::fs::metadata(&cache).unwrap().modified().unwrap(),
            mtime
        );
    }

    #[test]
    fn failed_fetch_keeps_previous_rules() {
        let d = tempfile::tempdir().unwrap();
        let m = FilterListManager::new(d.path(), default_sources());
        let r = refresh(&m, &Canned(HashMap::new()), 0, &[]).unwrap();
        assert!(r.changed.is_empty());
        assert!(r.failed.contains(&"EasyList".to_string()));
        let bundled = onyx_adblock::compile_rule_lists(&onyx_adblock::bundled_lists(), &[]);
        // The same input SHA means the same rules; chunk bytes are not compared because
        // `compile_rule_lists` does not emit rules in a stable order.
        assert_eq!(r.sha, bundled.sha);
        assert_eq!(r.chunks.len(), bundled.chunks.len());
    }
}
