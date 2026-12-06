//! Which compiled rule lists are active, and the filter-list refresh the app runs off the main
//! thread. A failed fetch or a corrupt cache never costs protection: the previous lists stay.

use std::io;
use std::path::{Path, PathBuf};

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

/// What a refresh produced: the lists that changed or failed, and the compiled set as
/// chunk files (JSON arrays, in the manager's cache) rather than strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refresh {
    pub changed: Vec<String>,
    pub failed: Vec<String>,
    pub sha: String,
    pub chunks: Vec<PathBuf>,
}

/// Updates the lists that are due, then returns the compiled rules (from the SHA-keyed cache
/// when nothing changed) and warms the cosmetic cache. Blocking: run it off the main thread.
pub fn refresh(
    manager: &FilterListManager,
    fetch: &dyn Fetch,
    now: u64,
    allowlist: &[String],
) -> Result<Refresh, onyx_adblock::Error> {
    refresh_with(manager, fetch, now, allowlist, false)
}

/// `refresh`, fetching every list now (`force`) instead of only the ones that are due.
pub fn refresh_with(
    manager: &FilterListManager,
    fetch: &dyn Fetch,
    now: u64,
    allowlist: &[String],
    force: bool,
) -> Result<Refresh, onyx_adblock::Error> {
    let report = manager.update(fetch, now, force)?;
    let lists = manager.load();
    let compiled = manager.compiled_files(&lists, allowlist)?;
    manager.cosmetic(&lists)?;
    Ok(Refresh {
        changed: report.changed,
        failed: report.failed,
        sha: compiled.stats.sha,
        chunks: compiled.chunks,
    })
}

/// First argument of the hidden helper mode:
/// `onyx --onyx-refresh-lists <dir> online|offline|online-now` (`online-now` fetches every list).
pub const HELPER_FLAG: &str = "--onyx-refresh-lists";

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Runs `refresh` in a short-lived child (this same executable in helper mode), so the
/// list text, the converted rules and the cosmetic engine, hundreds of MB at their peak and
/// kept by the allocator after they are freed, go away with the process. The chunk JSON
/// comes back as files; stdout carries only the small `Refresh`.
pub fn refresh_in_helper(dir: &Path, online: bool) -> io::Result<Refresh> {
    helper(dir, if online { "online" } else { "offline" })
}

/// `refresh_in_helper` fetching every list now ("Update now").
pub fn refresh_in_helper_now(dir: &Path) -> io::Result<Refresh> {
    helper(dir, "online-now")
}

fn helper(dir: &Path, mode: &str) -> io::Result<Refresh> {
    let out = std::process::Command::new(std::env::current_exe()?)
        .arg(HELPER_FLAG)
        .arg(dir)
        .arg(mode)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "helper exited with {}",
            out.status
        )));
    }
    serde_json::from_slice(&out.stdout).map_err(io::Error::other)
}

/// Call first thing in `main`: when the process was started as the helper, does its work,
/// prints the `Refresh` to stdout and returns true (the caller then exits).
pub fn run_helper_if_requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|a| a != HELPER_FLAG) {
        return false;
    }
    let (Some(dir), Some(mode)) = (args.next(), args.next()) else {
        std::process::exit(2);
    };
    let manager = FilterListManager::new(PathBuf::from(&dir), onyx_adblock::default_sources());
    let fetch: Box<dyn Fetch> = if mode == "online" || mode == "online-now" {
        Box::new(onyx_adblock::UreqFetcher::default())
    } else {
        Box::new(Offline)
    };
    match refresh_with(&manager, &*fetch, unix_now(), &[], mode == "online-now") {
        Ok(r) => {
            let _ = io::Write::write_all(
                &mut io::stdout(),
                &serde_json::to_vec(&r).unwrap_or_default(),
            );
        }
        Err(e) => {
            eprintln!("onyx: filter list refresh failed: {e}");
            std::process::exit(1);
        }
    }
    true
}

/// No network: the first compile uses only what is on disk or bundled.
pub struct Offline;

impl Fetch for Offline {
    fn fetch(
        &self,
        _: &str,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<onyx_adblock::Response, onyx_adblock::Error> {
        Err(onyx_adblock::Error::Fetch("offline at startup".into()))
    }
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
            .join(format!("{}.rules.d", first.sha))
            .join("meta.json");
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
