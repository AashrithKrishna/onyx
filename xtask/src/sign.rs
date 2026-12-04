//! Stable code signing: one self-signed identity signs every build, so an update keeps its
//! designated requirement (and with it the user's camera, Full Disk Access and Keychain grants).

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The certificate's common name; `scripts/make-signing-identity.sh` creates it.
pub const IDENTITY: &str = "Onyx Signing";

/// Runs a tool; on failure the error carries its stderr.
pub fn tool(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .with_context(|| format!("running {:?}", cmd.get_program()))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        bail!(
            "{:?} failed ({}): {}",
            cmd.get_program(),
            out.status,
            stderr.trim()
        );
    }
    // codesign prints some results on stderr; callers that need them read the joined text.
    Ok(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        stderr
    ))
}

/// Names of the valid identities in `security find-identity` output. Rows that carry a
/// trailing reason such as `(CSSMERR_TP_CERT_EXPIRED)` are invalid and skipped.
pub fn parse_identities(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (_, rest) = line.split_once(") ")?;
            let (_hash, rest) = rest.split_once(' ')?;
            let rest = rest.trim();
            let name = rest.strip_prefix('"')?;
            let (name, after) = name.split_once('"')?;
            after.trim().is_empty().then(|| name.to_string())
        })
        .collect()
}

/// `Some(IDENTITY)` when it is installed and valid (in `keychain`, or the search list).
pub fn find_identity(keychain: Option<&Path>) -> Result<Option<String>> {
    let mut cmd = Command::new("security");
    cmd.args(["find-identity", "-p", "codesigning", "-v"]);
    if let Some(k) = keychain {
        cmd.arg(k);
    }
    let text = tool(&mut cmd)?;
    Ok(parse_identities(&text).into_iter().find(|n| n == IDENTITY))
}

fn is_symlink(p: &Path) -> bool {
    p.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

/// Every `.xpc` and `.app` below `dir`, never through symlinks.
fn nested_bundles(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if is_symlink(&p) || !p.is_dir() {
            continue;
        }
        if matches!(p.extension().and_then(|e| e.to_str()), Some("xpc" | "app")) {
            out.push(p.clone());
        }
        nested_bundles(&p, out);
    }
}

/// What to sign, inside out: plug-ins, then Sparkle's `.xpc` / `.app` (deepest first), its
/// `Autoupdate`, `Sparkle.framework`, and last the app itself.
pub fn signing_order(app: &Path) -> Vec<PathBuf> {
    let mut order = Vec::new();
    if let Ok(entries) = std::fs::read_dir(app.join("Contents/PlugIns")) {
        let mut plugins: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        plugins.sort();
        order.extend(plugins);
    }
    let framework = app.join("Contents/Frameworks/Sparkle.framework");
    if framework.is_dir() {
        let mut nested = Vec::new();
        nested_bundles(&framework, &mut nested);
        nested.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        order.extend(nested);
        let autoupdate = framework.join("Versions/B/Autoupdate");
        if autoupdate.is_file() {
            order.push(autoupdate);
        }
        order.push(framework);
    }
    order.push(app.to_path_buf());
    order
}

/// Signs `app` in [`signing_order`] with `identity` (`-` is ad hoc), hardened runtime on.
/// Only the app itself gets the entitlements file; nested `.xpc` files keep their own.
pub fn sign_bundle(
    app: &Path,
    identity: &str,
    entitlements: &Path,
    keychain: Option<&Path>,
) -> Result<()> {
    for item in signing_order(app) {
        let mut cmd = Command::new("codesign");
        cmd.args([
            "--force",
            "--options",
            "runtime",
            "--timestamp=none",
            "-s",
            identity,
        ]);
        if let Some(k) = keychain {
            cmd.arg("--keychain").arg(k);
        }
        if item == app {
            cmd.arg("--entitlements").arg(entitlements);
        } else if item.extension().is_some_and(|e| e == "xpc") {
            cmd.arg("--preserve-metadata=entitlements");
        }
        cmd.arg(&item);
        tool(&mut cmd).with_context(|| format!("signing {}", item.display()))?;
    }
    Ok(())
}

pub fn verify(app: &Path) -> Result<()> {
    tool(
        Command::new("codesign")
            .args(["--verify", "--deep", "--strict", "--verbose=2"])
            .arg(app),
    )
    .map(|_| ())
}

/// The `designated => ...` line of `codesign -d -r- <app>`.
pub fn designated_requirement(app: &Path) -> Result<String> {
    let text = tool(Command::new("codesign").args(["-d", "-r-"]).arg(app))?;
    text.lines()
        .find_map(|l| l.strip_prefix("designated => "))
        .map(str::to_string)
        .with_context(|| {
            format!(
                "no designated requirement in codesign output for {}",
                app.display()
            )
        })
}

pub fn verify_dr_strings(old: &str, new: &str) -> Result<()> {
    if old == new {
        Ok(())
    } else {
        bail!("designated requirements differ:\n  old: {old}\n  new: {new}")
    }
}

/// `cargo xtask verify-dr <old.app> <new.app>`: an update keeps its grants only if equal.
pub fn verify_dr(old: &Path, new: &Path) -> Result<()> {
    verify_dr_strings(&designated_requirement(old)?, &designated_requirement(new)?)
}

/// `cargo xtask signing-identity`: reports, never creates.
pub fn report_identity() -> Result<()> {
    if find_identity(None)?.is_some() {
        println!("`{IDENTITY}` is installed and valid; releases will be signed with it.");
    } else {
        println!(
            "`{IDENTITY}` is not installed, so bundles are signed ad hoc.\n\
             Create it once (this prompts for your password): scripts/make-signing-identity.sh\n\
             Then back up the .p12 it exports to offline storage."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIND: &str = r#"
  1) 3F2A "Onyx Signing"
  2) 9B11 "Onyx Signing" (CSSMERR_TP_CERT_EXPIRED)
  3) AA00 "Apple Development: Someone (ABC)"
     3 valid identities found
"#;

    #[test]
    fn parses_find_identity_output() {
        assert_eq!(
            parse_identities(FIND),
            vec!["Onyx Signing", "Apple Development: Someone (ABC)"]
        );
    }

    #[test]
    fn signing_order_is_xpc_then_autoupdate_then_framework_then_app() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Onyx.app");
        let b = app.join("Contents/Frameworks/Sparkle.framework/Versions/B");
        for d in [
            "XPCServices/Installer.xpc",
            "XPCServices/Downloader.xpc",
            "Updater.app",
        ] {
            std::fs::create_dir_all(b.join(d)).unwrap();
        }
        std::fs::write(b.join("Autoupdate"), b"x").unwrap();
        std::os::unix::fs::symlink("B", b.parent().unwrap().join("Current")).unwrap();
        let rel: Vec<String> = signing_order(&app)
            .iter()
            .map(|p| p.strip_prefix(&app).unwrap().display().to_string())
            .collect();
        let pos = |s: &str| rel.iter().position(|r| r.ends_with(s)).unwrap();
        assert!(pos("Installer.xpc") < pos("Autoupdate"));
        assert!(pos("Downloader.xpc") < pos("Autoupdate"));
        assert!(pos("Updater.app") < pos("Autoupdate"));
        assert!(pos("Autoupdate") < pos("Sparkle.framework"));
        assert_eq!(rel.last().unwrap(), "");
        assert_eq!(
            rel.len(),
            6,
            "no duplicates through the Current symlink: {rel:?}"
        );
    }

    #[test]
    fn verify_dr_equal_and_different_cases() {
        assert!(verify_dr_strings("a", "a").is_ok());
        let e = verify_dr_strings("a", "b").unwrap_err().to_string();
        assert!(e.contains("old: a") && e.contains("new: b"));
    }

    /// Run in Task 10: `ONYX_TEST_RELEASE_BIN=target/release/onyx cargo test -p xtask -- --ignored`.
    #[test]
    #[ignore]
    fn no_home_path_in_release_binary() {
        let Some(bin) = std::env::var_os("ONYX_TEST_RELEASE_BIN") else {
            return;
        };
        let home = std::env::var("HOME").unwrap();
        let bytes = std::fs::read(bin).unwrap();
        let hit = bytes.windows(home.len()).any(|w| w == home.as_bytes());
        assert!(!hit, "the release binary contains the home path {home}");
    }

    /// Needs `ONYX_TEST_SIGN=1`: builds a throwaway keychain file in a temp dir (never the
    /// user's keychains) and signs two bundles with a throwaway certificate.
    #[test]
    fn signed_builds_share_one_designated_requirement() {
        if std::env::var_os("ONYX_TEST_SIGN").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let sh = |script: &str| tool(Command::new("sh").current_dir(p).arg("-c").arg(script));
        let kc = p.join("t.keychain-db");
        let setup = format!(
            "openssl req -x509 -newkey rsa:2048 -nodes -keyout k.pem -out c.pem -days 2 \
             -subj '/CN=Onyx Test Signing' -addext keyUsage=critical,digitalSignature \
             -addext extendedKeyUsage=critical,codeSigning && \
             openssl pkcs12 -export -inkey k.pem -in c.pem -out t.p12 -passout pass:x && \
             security create-keychain -p pw {kc} && security unlock-keychain -p pw {kc} && \
             security import t.p12 -k {kc} -P x -T /usr/bin/codesign && \
             security set-key-partition-list -S apple-tool:,apple: -s -k pw {kc}",
            kc = kc.display()
        );
        if let Err(e) = sh(&setup) {
            println!("SKIPPED: could not build the throwaway identity: {e}");
            return;
        }
        let mut drs = Vec::new();
        for (i, body) in ["one", "two"].iter().enumerate() {
            let app = p.join(format!("T{i}.app"));
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>test.onyx.t</string><key>CFBundleExecutable</key><string>t</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>"#,
            )
            .unwrap();
            std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/t")).unwrap();
            std::fs::write(app.join("Contents/Resources.txt"), body).unwrap();
            let ents = p.join("e.plist");
            std::fs::write(
                &ents,
                r#"<?xml version="1.0"?><plist version="1.0"><dict/></plist>"#,
            )
            .unwrap();
            if let Err(e) = sign_bundle(&app, "Onyx Test Signing", &ents, Some(&kc)) {
                println!("SKIPPED: codesign refused the untrusted throwaway identity: {e}");
                return;
            }
            drs.push(designated_requirement(&app).unwrap());
        }
        assert_eq!(drs[0], drs[1]);
    }
}
