//! Builds `onyx-app-mac` and wraps it in a signed `Onyx.app` bundle.

use crate::{sign, version};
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
        .args(["build", "-q", "-p", "onyx-app-mac", "-p", "onyx-docktile"]);
    if release {
        build.arg("--release").env("RUSTFLAGS", release_rustflags());
    }
    if !build.status().context("running cargo build")?.success() {
        bail!("cargo build -p onyx-app-mac -p onyx-docktile failed");
    }
    // Honour CARGO_TARGET_DIR; a custom `build.target` triple would also move this, which we don't set.
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let built = target_dir.join(if release { "release" } else { "debug" });
    let bin = built.join("onyx");

    let app = out.join("Onyx.app");
    if app.exists() {
        std::fs::remove_dir_all(&app).context("removing old bundle")?;
    }
    let contents = app.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS"))?;
    std::fs::create_dir_all(contents.join("Resources"))?;
    std::fs::copy(&bin, contents.join("MacOS/onyx")).context("copying binary")?;
    let template = std::fs::read_to_string(root.join("crates/onyx-app-mac/resources/Info.plist"))
        .context("reading Info.plist")?;
    let v = version::workspace_version(&root)?;
    std::fs::write(
        contents.join("Info.plist"),
        version::template_plist(&template, &v, &[]),
    )
    .context("writing Info.plist")?;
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

    // Bundled OFL font families (step 10), registered at run time only when a setting uses one.
    let fonts_src = root.join("crates/onyx-app-mac/resources/fonts");
    if fonts_src.is_dir() {
        copy_dir(&fonts_src, &contents.join("Resources/Fonts")).context("copying fonts")?;
    }

    // The Dock tile plug-in (step 10), signed before the app (inside-out).
    let [_, plugin_bin, plugin_plist] = plugin_layout(&app);
    std::fs::create_dir_all(plugin_bin.parent().expect("a parent"))?;
    std::fs::copy(built.join("libonyx_docktile.dylib"), &plugin_bin)
        .context("copying the Dock tile plug-in")?;
    std::fs::copy(root.join("crates/onyx-docktile/Info.plist"), &plugin_plist)
        .context("copying the plug-in's Info.plist")?;
    // Inside-out signing (plug-in, then the app). The stable `Onyx Signing` identity keeps an
    // update's designated requirement; without it the bundle is ad hoc, as in dev builds.
    let identity = match sign::find_identity(None) {
        Ok(Some(name)) if release => name,
        _ => "-".to_string(),
    };
    println!(
        "signing with {}",
        if identity == "-" {
            "an ad hoc signature (no `Onyx Signing` identity, or a dev build)"
        } else {
            sign::IDENTITY
        }
    );
    sign::sign_bundle(
        &app,
        &identity,
        &root.join("crates/onyx-app-mac/resources/Onyx.entitlements"),
        None,
    )?;
    Ok(app)
}

/// `RUSTFLAGS` for a release build: Apple Silicon codegen, and no build-machine paths in the
/// public binary (`--remap-path-prefix`; later mappings win, so the cargo home goes last).
fn release_rustflags() -> String {
    let home = std::env::home_dir().unwrap_or_default();
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cargo"));
    let mut flags = std::env::var("RUSTFLAGS").unwrap_or_default();
    flags.push_str(&format!(
        " -C target-cpu=apple-m1 --remap-path-prefix={}=/home --remap-path-prefix={}=/cargo",
        home.display(),
        cargo_home.display()
    ));
    flags.trim().to_string()
}

/// The Dock tile plug-in inside `app`: the bundle, its binary and its Info.plist.
pub fn plugin_layout(app: &Path) -> [PathBuf; 3] {
    let plugin = app.join("Contents/PlugIns/OnyxDock.docktileplugin");
    [
        plugin.clone(),
        plugin.join("Contents/MacOS/OnyxDock"),
        plugin.join("Contents/Info.plist"),
    ]
}

/// Copies `from` into `to`, recursively.
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        let dest = to.join(path.file_name().expect("a file"));
        if path.is_dir() {
            copy_dir(&path, &dest)?;
        } else {
            std::fs::copy(&path, &dest)?;
        }
    }
    Ok(())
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
        for p in plugin_layout(&app) {
            assert!(p.exists(), "{}", p.display());
        }
        let plist: plist::Dictionary = plist::from_file(app.join("Contents/Info.plist")).unwrap();
        assert_eq!(
            plist.get("CFBundleIdentifier").and_then(|v| v.as_string()),
            Some(BUNDLE_ID)
        );
        let v = version::workspace_version(&root()).unwrap();
        assert_eq!(
            plist
                .get("CFBundleShortVersionString")
                .and_then(|v| v.as_string()),
            Some(v.to_string().as_str())
        );
        assert_eq!(
            plist.get("CFBundleVersion").and_then(|v| v.as_string()),
            Some(v.build_number().to_string().as_str())
        );
        assert_eq!(
            plist.get("NSDockTilePlugIn").and_then(|v| v.as_string()),
            Some("OnyxDock.docktileplugin")
        );
    }

    #[test]
    fn xtask_bundle_layout_lists_plugin_path() {
        let [plugin, bin, plist] = plugin_layout(Path::new("/x/Onyx.app"));
        assert_eq!(
            plugin,
            Path::new("/x/Onyx.app/Contents/PlugIns/OnyxDock.docktileplugin")
        );
        assert!(bin.ends_with("Contents/MacOS/OnyxDock"));
        assert!(plist.ends_with("Contents/Info.plist"));
    }

    /// The signed bundle's own icon is never changed: no `NSWorkspace` icon setter anywhere.
    #[test]
    fn no_set_icon_for_file() {
        fn walk(dir: &Path, hits: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    walk(&p, hits);
                } else if p.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    let needle = ["setIcon", "_forFile"].concat();
                    let selector = ["setIcon", ":forFile"].concat();
                    if text.contains(&needle) || text.contains(&selector) {
                        hits.push(p);
                    }
                }
            }
        }
        let mut hits = Vec::new();
        walk(&root().join("crates"), &mut hits);
        assert!(hits.is_empty(), "the bundle icon must not be set: {hits:?}");
    }
}
