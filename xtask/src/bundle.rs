//! Builds `onyx-app-mac` and wraps it in a signed `Onyx.app` bundle.

use crate::version::PlistValue;
use crate::{appcast, keys, notices, sign, sparkle, version};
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

/// Options a release adds to a plain bundle.
#[derive(Default)]
pub struct Opts {
    /// Overrides `SUFeedURL` (a local test feed) and allows local-network HTTP, nothing more.
    pub test_feed: Option<String>,
    /// Builds as this version instead of the workspace's (a newer test build for the updater).
    pub version: Option<version::Version>,
}

/// Builds the app binary and writes `<out>/Onyx.app`. Returns the bundle path.
pub fn bundle(release: bool, out: &Path) -> Result<PathBuf> {
    bundle_with(release, out, &Opts::default())
}

/// The Sparkle keys for `Info.plist`: none at all without a real public key, so a dev
/// bundle never tries to update. `allow_local` adds `NSAllowsLocalNetworking` (test feeds).
pub fn sparkle_plist_keys(
    feed: &str,
    public_key: Option<&str>,
    allow_local: bool,
) -> Vec<(&'static str, PlistValue)> {
    let Some(key) = public_key else {
        return Vec::new();
    };
    let mut keys = vec![
        ("SUFeedURL", PlistValue::Str(feed.to_string())),
        ("SUPublicEDKey", PlistValue::Str(key.to_string())),
        ("SUEnableAutomaticChecks", PlistValue::Bool(true)),
        // Every 6 hours; updates download in the background and install on the next quit.
        ("SUScheduledCheckInterval", PlistValue::Int(21600)),
        ("SUAutomaticallyUpdate", PlistValue::Bool(true)),
    ];
    if allow_local {
        keys.push((
            "NSAppTransportSecurity",
            PlistValue::Raw("<dict><key>NSAllowsLocalNetworking</key><true/></dict>".into()),
        ));
    }
    keys
}

/// `https://<owner>.github.io/<repo>/appcast.xml` from `git remote get-url origin`.
pub fn feed_from_git() -> Result<String> {
    let remote = sign::tool(
        Command::new("git")
            .current_dir(root())
            .args(["remote", "get-url", "origin"]),
    )?;
    Ok(appcast::pages_url(remote.trim())?.2)
}

pub fn bundle_with(release: bool, out: &Path, opts: &Opts) -> Result<PathBuf> {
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
    let v = match opts.version {
        Some(v) => v,
        None => version::workspace_version(&root)?,
    };
    // Sparkle: release bundles only (dev bundles never update), and only with a real key.
    let key = keys::public_key(&root);
    let mut extra = Vec::new();
    if release {
        match &key {
            Ok(k) => {
                let feed = match &opts.test_feed {
                    Some(f) => f.clone(),
                    None => feed_from_git()?,
                };
                extra = sparkle_plist_keys(&feed, Some(k), opts.test_feed.is_some());
            }
            Err(e) => println!("warning: no Sparkle update keys in this bundle: {e}"),
        }
    }
    std::fs::write(
        contents.join("Info.plist"),
        version::template_plist(&template, &v, &extra),
    )
    .context("writing Info.plist")?;
    // Every other resource (the app icon, icon styles, the welcome tour), directories whole,
    // so later steps add resources without editing this file.
    for entry in std::fs::read_dir(root.join("crates/onyx-app-mac/resources"))? {
        let path = entry?.path();
        let name = path.file_name().expect("an entry has a name");
        // `fonts` is copied below as `Fonts`: one folder, whatever the volume's case rules.
        if name == "Info.plist" || name == "fonts" || name.to_string_lossy().starts_with('.') {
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
    if release {
        std::fs::copy(root.join("LICENSE"), contents.join("Resources/LICENSE"))
            .context("copying LICENSE")?;
        // Generated by `cargo xtask notices` (needs cargo-about); a missing file is only a warning.
        if !notices::copy_into(&app, &notices::dir(&root))? {
            println!(
                "warning: no THIRD_PARTY_NOTICES in this bundle (run `cargo xtask notices` first)"
            );
        }
        let sparkle_root = sparkle::fetch(&root.join("target/sparkle"))?;
        sparkle::embed(&app, &sparkle_root)?;
    }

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
        assert!(app.join("Contents/Resources/icons/teal.png").is_file());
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

    const KEY: &str = "Zm9vYmFyYmF6cXV4Zm9vYmFyYmF6cXV4Zm9vYmFyYmE=";

    #[test]
    fn bundle_injects_https_feed_from_remote() {
        let (_, _, feed) = appcast::pages_url("git@github.com:AashrithKrishna/onyx.git").unwrap();
        let keys = sparkle_plist_keys(&feed, Some(KEY), false);
        let get = |k: &str| {
            keys.iter().find(|(n, _)| *n == k).map(|(_, v)| match v {
                PlistValue::Str(s) => s.clone(),
                _ => String::new(),
            })
        };
        assert!(get("SUFeedURL").unwrap().starts_with("https://"));
        assert_eq!(get("SUPublicEDKey").as_deref(), Some(KEY));
        assert!(keys.iter().any(|(n, _)| *n == "SUScheduledCheckInterval"));
    }

    #[test]
    fn bundle_without_public_key_has_no_sparkle_keys() {
        assert!(sparkle_plist_keys("https://x/appcast.xml", None, false).is_empty());
    }

    #[test]
    fn release_bundle_has_no_ats_exception_and_no_http_url() {
        let template =
            std::fs::read_to_string(root().join("crates/onyx-app-mac/resources/Info.plist"))
                .unwrap();
        let v = version::Version::parse("1.0.0").unwrap();
        let keys = sparkle_plist_keys("https://o.github.io/r/appcast.xml", Some(KEY), false);
        let plist = version::template_plist(&template, &v, &keys);
        assert!(!plist.contains("NSAppTransportSecurity"));
        assert!(
            !plist.contains("<string>http://"),
            "no plain-http URL in a release plist"
        );
        // Only a test feed may carry the local-network exception.
        let test = sparkle_plist_keys("http://127.0.0.1:8000/appcast.xml", Some(KEY), true);
        assert!(test.iter().any(|(n, _)| *n == "NSAppTransportSecurity"));
    }

    #[test]
    fn release_bundle_order_embeds_before_signing() {
        let src = include_str!("bundle.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap();
        let embed = prod.find("sparkle::embed(").unwrap();
        let sign_at = prod.find("sign::sign_bundle(").unwrap();
        assert!(embed < sign_at);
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
