//! Crash reports on disk: the panic file Onyx writes itself, macOS's `.ips`, and the marker that
//! says which ones the user has already been told about.

use crate::{ips, scrub::scrub};
use onyx_store::atomic;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Reports kept on disk.
const KEEP: usize = 10;
/// A panic file and an `.ips` this close together are one crash.
const MERGE_SECS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanicReport {
    pub when_unix: i64,
    pub version: String,
    pub os: String,
    pub thread: String,
    pub location: String,
    pub message: String,
    pub backtrace: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub panic: Option<PathBuf>,
    pub ips: Option<PathBuf>,
    pub when_unix: i64,
    /// Scrubbed text, safe to copy and share.
    pub summary: String,
}

fn crashes(dir: &Path) -> PathBuf {
    dir.join("Crashes")
}

fn panic_when(path: &Path) -> Option<i64> {
    path.file_name()?
        .to_str()?
        .strip_prefix("panic-")?
        .strip_suffix(".txt")?
        .parse()
        .ok()
}

fn panic_files(dir: &Path) -> Vec<(i64, PathBuf)> {
    let mut v: Vec<(i64, PathBuf)> = std::fs::read_dir(crashes(dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((panic_when(&e.path())?, e.path())))
        .collect();
    v.sort();
    v
}

/// Writes `Crashes/panic-<unix>.txt` atomically and keeps only the newest 10.
pub fn write_panic(dir: &Path, r: &PanicReport) -> io::Result<PathBuf> {
    std::fs::create_dir_all(crashes(dir))?;
    let path = crashes(dir).join(format!("panic-{}.txt", r.when_unix));
    let text = format!(
        "Onyx panic report\nwhen: {}\nversion: {}\nos: {}\nthread: {}\nlocation: {}\nmessage: {}\nbacktrace:\n{}\n",
        r.when_unix, r.version, r.os, r.thread, r.location, r.message, r.backtrace
    );
    atomic::write(&path, text.as_bytes())?;
    let files = panic_files(dir);
    for (_, old) in files.iter().take(files.len().saturating_sub(KEEP)) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}

fn ips_files(home: &Path) -> Vec<(i64, PathBuf)> {
    let logs = home.join("Library/Logs/DiagnosticReports");
    [logs.clone(), logs.join("Retired")]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if !(name.starts_with("onyx-") && name.ends_with(".ips")) {
                return None;
            }
            let secs = e
                .metadata()
                .ok()?
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_secs();
            Some((secs as i64, p))
        })
        .collect()
}

fn read_seen(dir: &Path) -> i64 {
    std::fs::read(crashes(dir).join("seen.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["up_to"].as_i64())
        .unwrap_or(0)
}

/// The newest crash newer than both `since` and the seen marker, merging a panic file and an
/// `.ips` within 60 s into one. `None` when there is none.
pub fn pending(dir: &Path, home: &Path, since: i64) -> Option<Pending> {
    let since = since.max(read_seen(dir));
    let panic = panic_files(dir).into_iter().rfind(|(t, _)| *t > since);
    let ips = ips_files(home)
        .into_iter()
        .filter(|(t, _)| *t > since)
        .max();
    let when = panic.iter().chain(ips.iter()).map(|(t, _)| *t).max()?;
    let near = |(t, _): &&(i64, PathBuf)| (when - *t).abs() <= MERGE_SECS;
    let panic = panic.as_ref().filter(near).map(|(_, p)| p.clone());
    let ips = ips.as_ref().filter(near).map(|(_, p)| p.clone());
    let mut summary = String::new();
    if let Some(text) = panic.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        summary.push_str(&scrub(&text, home));
    }
    if let Some(text) = ips.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        summary.push_str(&scrub(&ips::summary(&text), home));
    }
    Some(Pending {
        panic,
        ips,
        when_unix: when,
        summary,
    })
}

/// Hides every crash up to `up_to_unix` from [`pending`].
pub fn mark_seen(dir: &Path, up_to_unix: i64) {
    let _ = std::fs::create_dir_all(crashes(dir));
    let body = format!("{{\"up_to\":{up_to_unix}}}");
    let _ = atomic::write(&crashes(dir).join("seen.json"), body.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(when: i64) -> PanicReport {
        PanicReport {
            when_unix: when,
            version: "1.0.0".into(),
            os: "macos aarch64".into(),
            thread: "main".into(),
            location: "src/a.rs:1".into(),
            message: "boom".into(),
            backtrace: "0: f".into(),
        }
    }

    fn set_mtime(path: &Path, unix: i64) {
        let t = UNIX_EPOCH + std::time::Duration::from_secs(unix as u64);
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    fn ips_in(home: &Path, name: &str, when: i64) -> PathBuf {
        let d = home.join("Library/Logs/DiagnosticReports");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, crate::ips::FIXTURE).unwrap();
        set_mtime(&p, when);
        p
    }

    #[test]
    fn write_panic_is_atomic_and_keeps_newest_ten() {
        let d = tempfile::tempdir().unwrap();
        for t in 1..=12 {
            write_panic(d.path(), &report(1000 + t)).unwrap();
        }
        let names: Vec<_> = panic_files(d.path()).into_iter().map(|(t, _)| t).collect();
        assert_eq!(names.len(), 10);
        assert_eq!(names[0], 1003);
        let leftovers = std::fs::read_dir(d.path().join("Crashes"))
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn pending_finds_panic_file() {
        let (d, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write_panic(d.path(), &report(5000)).unwrap();
        let p = pending(d.path(), home.path(), 0).unwrap();
        assert!(p.panic.is_some() && p.ips.is_none());
        assert_eq!(p.when_unix, 5000);
        assert!(p.summary.contains("message: boom"));
        assert!(
            pending(d.path(), home.path(), 5000).is_none(),
            "since is exclusive"
        );
    }

    #[test]
    fn pending_finds_ips_with_synthetic_fixture() {
        let (d, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        ips_in(home.path(), "onyx-2026-12-05-120000.ips", 7000);
        let p = pending(d.path(), home.path(), 0).unwrap();
        assert!(p.ips.is_some() && p.panic.is_none());
        assert!(p.summary.contains("EXC_BAD_ACCESS"));
    }

    #[test]
    fn pending_merges_panic_and_ips_within_60_seconds_into_one() {
        let (d, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write_panic(d.path(), &report(9000)).unwrap();
        ips_in(home.path(), "onyx-a.ips", 9030);
        let p = pending(d.path(), home.path(), 0).unwrap();
        assert!(p.panic.is_some() && p.ips.is_some());
        assert_eq!(p.when_unix, 9030);
        // 61 s apart: the newest alone
        let (d2, home2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write_panic(d2.path(), &report(9000)).unwrap();
        ips_in(home2.path(), "onyx-a.ips", 9061);
        let p = pending(d2.path(), home2.path(), 0).unwrap();
        assert!(p.panic.is_none() && p.ips.is_some());
    }

    #[test]
    fn pending_ignores_other_apps_ips_and_seen_ones() {
        let (d, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        ips_in(home.path(), "Safari-2026.ips", 7000);
        assert!(pending(d.path(), home.path(), 0).is_none());
        write_panic(d.path(), &report(8000)).unwrap();
        mark_seen(d.path(), 8000);
        assert!(pending(d.path(), home.path(), 0).is_none());
    }

    #[test]
    fn mark_seen_hides_it_once() {
        let (d, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        write_panic(d.path(), &report(100)).unwrap();
        let p = pending(d.path(), home.path(), 0).unwrap();
        mark_seen(d.path(), p.when_unix);
        assert!(pending(d.path(), home.path(), 0).is_none());
        write_panic(d.path(), &report(200)).unwrap();
        assert_eq!(pending(d.path(), home.path(), 0).unwrap().when_unix, 200);
    }

    #[test]
    fn summary_is_scrubbed() {
        let (d, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut r = report(1);
        r.message = format!("failed at {}/x", home.path().display());
        write_panic(d.path(), &r).unwrap();
        let p = pending(d.path(), home.path(), 0).unwrap();
        assert!(!p.summary.contains(&*home.path().to_string_lossy()));
    }
}
