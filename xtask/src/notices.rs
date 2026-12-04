//! Third-party notices: `cargo about` for the crates, plus the hand-written extras for
//! everything that is not a crate. The result goes into `Contents/Resources/` of release bundles.

use crate::release::{RealRunner, Runner};
use anyhow::{Context, Result, anyhow};
use std::path::Path;

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Writes `THIRD_PARTY_NOTICES.html` and `.txt` into `out`.
pub fn generate_with(runner: &mut dyn Runner, root: &Path, out: &Path) -> Result<()> {
    let crates_html = runner
        .run(
            "cargo",
            &["about".into(), "generate".into(), "about.hbs".into()],
            root,
        )
        .map_err(|e| {
            anyhow!("{e}\n`cargo about` is required: install it with `cargo install cargo-about`")
        })?;
    let extras =
        std::fs::read_to_string(root.join("crates/onyx-app-mac/resources/notices-extra.md"))
            .context("reading notices-extra.md")?;
    std::fs::create_dir_all(out)?;
    let tail = format!(
        "<h2>Other components</h2>\n<pre>{}</pre>\n",
        escape_html(&extras)
    );
    let html = match crates_html.rfind("</body>") {
        Some(i) => format!("{}{tail}{}", &crates_html[..i], &crates_html[i..]),
        None => format!("{crates_html}{tail}"),
    };
    std::fs::write(out.join("THIRD_PARTY_NOTICES.html"), html)?;
    std::fs::write(
        out.join("THIRD_PARTY_NOTICES.txt"),
        format!("{extras}\nThe licences of the Rust crates are in THIRD_PARTY_NOTICES.html.\n"),
    )?;
    Ok(())
}

/// Where `cargo xtask notices` writes, and `bundle` reads.
pub fn dir(root: &Path) -> std::path::PathBuf {
    root.join("dist/notices")
}

/// Copies generated notices (if any) into `<app>/Contents/Resources/`. Returns whether it did.
pub fn copy_into(app: &Path, notices: &Path) -> Result<bool> {
    let mut copied = false;
    for name in ["THIRD_PARTY_NOTICES.html", "THIRD_PARTY_NOTICES.txt"] {
        let from = notices.join(name);
        if from.is_file() {
            std::fs::copy(&from, app.join("Contents/Resources").join(name))?;
            copied = true;
        }
    }
    Ok(copied)
}

/// `cargo xtask notices`.
pub fn run() -> Result<()> {
    let root = crate::bundle::root();
    generate_with(&mut RealRunner, &root, &dir(&root))?;
    println!("notices written to {}", dir(&root).display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rel: &str) -> String {
        std::fs::read_to_string(crate::bundle::root().join(rel)).unwrap()
    }

    #[test]
    fn extras_names_every_non_crate_dependency() {
        let t = read("crates/onyx-app-mac/resources/notices-extra.md");
        for name in [
            "Sparkle",
            "Bundled fonts",
            "Filter lists",
            "uBlock Origin scriptlets",
            "Zen assets",
            "Nook-derived code",
            "gradient maths",
        ] {
            assert!(t.contains(name), "{name}");
        }
        assert!(t.contains("MIT") && t.contains("OFL") || t.contains("Open Font License"));
    }

    #[test]
    fn deny_allow_list_has_no_copyleft_incompatible_licence() {
        let t = read("deny.toml");
        let allow = t
            .split("allow = [")
            .nth(1)
            .unwrap()
            .split(']')
            .next()
            .unwrap();
        for line in allow.lines() {
            let lic = line.split('#').next().unwrap();
            let justified = line.contains('#');
            for bad in ["AGPL", "SSPL", "Unlicense"] {
                assert!(
                    !lic.contains(bad) || justified,
                    "{bad} needs a justification comment: {line}"
                );
            }
        }
        assert!(t.contains("unknown-registry = \"deny\""));
    }

    #[test]
    fn ci_has_no_secrets_signing_or_publish() {
        let dir = crate::bundle::root().join(".github/workflows");
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            let text = std::fs::read_to_string(&p).unwrap();
            for bad in ["secrets.", "codesign", "gh release", "xtask release"] {
                assert!(!text.contains(bad), "{} contains {bad}", p.display());
            }
        }
    }

    #[test]
    fn ci_windows_check_lists_every_pure_crate_in_the_workspace_list() {
        let ci = read(".github/workflows/ci.yml");
        let line = ci
            .lines()
            .find(|l| l.contains("--target x86_64-pc-windows-msvc") && l.contains("cargo check"))
            .unwrap();
        for c in [
            "onyx-core",
            "onyx-engine",
            "onyx-settings",
            "onyx-security",
            "onyx-adblock",
            "onyx-diagnostics",
        ] {
            assert!(line.contains(&format!("-p {c}")), "{c}");
        }
    }

    #[test]
    fn bundle_contains_notices_when_generated() {
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("Onyx.app");
        std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        let n = d.path().join("n");
        assert!(
            !copy_into(&app, &n).unwrap(),
            "nothing generated, nothing copied"
        );
        std::fs::create_dir_all(&n).unwrap();
        std::fs::write(n.join("THIRD_PARTY_NOTICES.html"), "x").unwrap();
        assert!(copy_into(&app, &n).unwrap());
        assert!(
            app.join("Contents/Resources/THIRD_PARTY_NOTICES.html")
                .is_file()
        );
    }

    struct Failing;
    impl Runner for Failing {
        fn run(&mut self, _p: &str, _a: &[String], _c: &Path) -> Result<String> {
            Err(anyhow!("no such command: `about`"))
        }
    }

    #[test]
    fn notices_error_mentions_cargo_install_about_when_missing() {
        let d = tempfile::tempdir().unwrap();
        let e = generate_with(&mut Failing, &crate::bundle::root(), d.path()).unwrap_err();
        assert!(e.to_string().contains("cargo install cargo-about"));
    }
}
