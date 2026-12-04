//! The pinned Sparkle release: downloaded once from Sparkle's official GitHub release, checked
//! against the published SHA-256 before anything is extracted, then embedded in the bundle.

use crate::sign::tool;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The newest 2.x stable that is more than two weeks old (published 2026-10-25).
pub const VERSION: &str = "2.10.1";
/// SHA-256 of `Sparkle-2.10.1.tar.xz`, from the release's asset digest on GitHub.
pub const SHA256: &str = "1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27";

fn url() -> String {
    format!(
        "https://github.com/sparkle-project/Sparkle/releases/download/{VERSION}/Sparkle-{VERSION}.tar.xz"
    )
}

/// Downloads and verifies the pinned release under `cache`; returns the extracted root.
pub fn fetch(cache: &Path) -> Result<PathBuf> {
    fetch_with(&url(), SHA256, &cache.join(VERSION), "=https")
}

/// `fetch` with the URL, checksum and curl `--proto` as parameters, for tests (`file://`).
pub fn fetch_with(url: &str, sha256: &str, dir: &Path, proto: &str) -> Result<PathBuf> {
    let root = dir.join("root");
    let marker = dir.join("verified");
    if marker.is_file() && root.join("Sparkle.framework").is_dir() {
        return Ok(root);
    }
    // The archive is untrusted: it gets its own empty directory, and nothing is extracted
    // until the checksum matches.
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    let download = dir.join("download");
    std::fs::create_dir_all(&download)?;
    let archive = download.join("Sparkle.tar.xz");
    tool(
        Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                proto,
                "--tlsv1.2",
                "-o",
            ])
            .arg(&archive)
            .arg(url),
    )
    .context("downloading Sparkle")?;
    let sum = tool(Command::new("shasum").args(["-a", "256"]).arg(&archive))?;
    let got = sum.split_whitespace().next().unwrap_or("");
    if !got.eq_ignore_ascii_case(sha256) {
        std::fs::remove_dir_all(&download)?;
        bail!("Sparkle checksum mismatch: expected {sha256}, got {got}; the download was deleted");
    }
    std::fs::create_dir_all(&root)?;
    tool(
        Command::new("tar")
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&root),
    )
    .context("extracting Sparkle")?;
    if !root.join("Sparkle.framework").is_dir() {
        bail!("the Sparkle archive has no Sparkle.framework");
    }
    std::fs::write(marker, sha256)?;
    Ok(root)
}

/// `bin/sign_update`, `bin/generate_keys`, ... inside the extracted root.
pub fn tool_path(root: &Path, name: &str) -> PathBuf {
    root.join("bin").join(name)
}

/// Copies the framework into `<app>/Contents/Frameworks/` (`ditto` keeps symlinks and flags).
pub fn embed(app: &Path, root: &Path) -> Result<()> {
    let frameworks = app.join("Contents/Frameworks");
    std::fs::create_dir_all(&frameworks)?;
    tool(
        Command::new("ditto")
            .arg(root.join("Sparkle.framework"))
            .arg(frameworks.join("Sparkle.framework")),
    )
    .context("embedding Sparkle.framework")?;
    Ok(())
}

/// `cargo xtask sparkle`: fetch and verify, then print where it is.
pub fn run() -> Result<()> {
    let cache = crate::bundle::root().join("target/sparkle");
    let root = fetch(&cache)?;
    println!(
        "Sparkle {VERSION} verified (sha256 {SHA256})\n{}",
        root.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_checksum_is_64_hex_and_version_is_semver() {
        assert_eq!(SHA256.len(), 64);
        assert!(SHA256.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(crate::version::Version::parse(VERSION).is_ok());
    }

    /// A tiny archive with a `Sparkle.framework` folder, and its checksum.
    fn archive(dir: &Path) -> (PathBuf, String) {
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("Sparkle.framework")).unwrap();
        std::fs::write(src.join("Sparkle.framework/x"), "framework").unwrap();
        let tar = dir.join("a.tar.xz");
        tool(
            Command::new("tar")
                .arg("-cJf")
                .arg(&tar)
                .arg("-C")
                .arg(&src)
                .arg("Sparkle.framework"),
        )
        .unwrap();
        let sum = tool(Command::new("shasum").args(["-a", "256"]).arg(&tar)).unwrap();
        (tar, sum.split_whitespace().next().unwrap().to_string())
    }

    #[test]
    fn checksum_mismatch_deletes_download_and_errors() {
        let d = tempfile::tempdir().unwrap();
        let (tar, sum) = archive(d.path());
        let mut bytes = std::fs::read(&tar).unwrap();
        *bytes.last_mut().unwrap() ^= 1; // tampered by one byte
        std::fs::write(&tar, bytes).unwrap();
        let cache = d.path().join("cache");
        let e = fetch_with(&format!("file://{}", tar.display()), &sum, &cache, "all").unwrap_err();
        assert!(e.to_string().contains("mismatch"));
        assert!(!cache.join("download/Sparkle.tar.xz").exists());
    }

    #[test]
    fn fetch_extracts_only_after_checksum_passes() {
        let d = tempfile::tempdir().unwrap();
        let (tar, sum) = archive(d.path());
        let url = format!("file://{}", tar.display());
        let bad = d.path().join("bad");
        assert!(fetch_with(&url, &"0".repeat(64), &bad, "all").is_err());
        assert!(
            !bad.join("root").exists(),
            "nothing is extracted on a mismatch"
        );
        let good = d.path().join("good");
        let root = fetch_with(&url, &sum, &good, "all").unwrap();
        assert!(root.join("Sparkle.framework/x").is_file());
        // A second call reuses the verified cache without a download.
        assert_eq!(
            fetch_with("file:///nonexistent", &sum, &good, "all").unwrap(),
            root
        );
    }

    #[test]
    fn embed_places_framework_under_contents_frameworks() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        std::fs::create_dir_all(root.join("Sparkle.framework/Versions/B")).unwrap();
        std::fs::write(root.join("Sparkle.framework/Versions/B/Sparkle"), "bin").unwrap();
        let app = d.path().join("Onyx.app");
        embed(&app, &root).unwrap();
        assert!(
            app.join("Contents/Frameworks/Sparkle.framework/Versions/B/Sparkle")
                .is_file()
        );
    }
}
