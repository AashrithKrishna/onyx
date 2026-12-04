//! Builds `onyx-app-mac` and wraps it in a signed `Onyx.app` bundle.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const BUNDLE_ID: &str = "io.github.aashrithkrishna.onyx";

/// Workspace root (the parent of `xtask/`).
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace")
        .to_path_buf()
}

/// Builds the app binary and writes `<out>/Onyx.app`. Returns the bundle path.
pub fn bundle(release: bool, out: &Path) -> Result<PathBuf> {
    let root = root();
    let mut build = Command::new(env!("CARGO"));
    build
        .current_dir(&root)
        .args(["build", "-q", "-p", "onyx-app-mac"]);
    if release {
        build.arg("--release");
    }
    if !build.status().context("running cargo build")?.success() {
        bail!("cargo build -p onyx-app-mac failed");
    }
    // Honour CARGO_TARGET_DIR; a custom `build.target` triple would also move this, which we don't set.
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let bin = target_dir
        .join(if release { "release" } else { "debug" })
        .join("onyx");

    let app = out.join("Onyx.app");
    if app.exists() {
        std::fs::remove_dir_all(&app).context("removing old bundle")?;
    }
    let contents = app.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS"))?;
    std::fs::create_dir_all(contents.join("Resources"))?;
    std::fs::copy(&bin, contents.join("MacOS/onyx")).context("copying binary")?;
    std::fs::copy(
        root.join("crates/onyx-app-mac/resources/Info.plist"),
        contents.join("Info.plist"),
    )
    .context("copying Info.plist")?;
    // Every other resource (the app icon, icon styles, the welcome tour), directories whole,
    // so later steps add resources without editing this file.
    for entry in std::fs::read_dir(root.join("crates/onyx-app-mac/resources"))? {
        let path = entry?.path();
        let name = path.file_name().expect("an entry has a name");
        if name == "Info.plist" || name.to_string_lossy().starts_with('.') {
            continue;
        }
        copy_tree(&path, &contents.join("Resources").join(name)).context("copying resources")?;
    }

    // Ad-hoc signature with hardened runtime; a stable self-signed identity replaces this in step 14.
    let signed = Command::new("codesign")
        .args([
            "-s",
            "-",
            "--force",
            "--options",
            "runtime",
            "--entitlements",
        ])
        .arg(root.join("crates/onyx-app-mac/resources/Onyx.entitlements"))
        .arg(&app)
        .status()
        .context("running codesign")?;
    if !signed.success() {
        bail!("codesign failed");
    }
    Ok(app)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let path = entry?.path();
            let name = path.file_name().expect("an entry has a name");
            if !name.to_string_lossy().starts_with('.') {
                copy_tree(&path, &to.join(name))?;
            }
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn bundle_layout_is_correct() {
        let dir = tempfile::tempdir().unwrap();
        let app = bundle(false, dir.path()).unwrap();
        let exe = app.join("Contents/MacOS/onyx");
        assert!(exe.exists());
        assert!(exe.metadata().unwrap().permissions().mode() & 0o111 != 0);
        assert!(app.join("Contents/Resources").is_dir());
        assert!(app.join("Contents/Resources/Onyx.icns").is_file());
        assert!(app.join("Contents/Resources/icons/gold-onyx.png").is_file());
        // bundle_copies_every_resource_directory
        assert!(app.join("Contents/Resources/welcome/index.html").is_file());
        assert!(
            app.join("Contents/Resources/welcome/browsers/chrome.png")
                .is_file()
        );
        let plist: plist::Dictionary = plist::from_file(app.join("Contents/Info.plist")).unwrap();
        assert_eq!(
            plist.get("CFBundleIdentifier").and_then(|v| v.as_string()),
            Some(BUNDLE_ID)
        );
    }
}
