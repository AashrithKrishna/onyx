//! The Sparkle public key. The private key lives in the owner's login Keychain and is never
//! opened, read or printed here; Sparkle's own tools are the only code that touches it.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

/// The committed public key (`SUPublicEDKey`); a placeholder until the owner runs
/// `scripts/make-update-key.sh`.
pub fn key_file(root: &Path) -> PathBuf {
    root.join("crates/onyx-app-mac/resources/sparkle-public-key.txt")
}

/// 44 base64 characters (32 bytes), or an error. The committed placeholder is an error.
pub fn public_key(root: &Path) -> Result<String> {
    let text = std::fs::read_to_string(key_file(root)).context("reading sparkle-public-key.txt")?;
    // Comment lines start with `#`: the placeholder file explains itself.
    let key = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("");
    if key.len() != 44
        || !key.ends_with('=')
        || !key[..43]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    {
        bail!(
            "sparkle-public-key.txt holds no real key yet (expected 44 base64 characters); \
             run scripts/make-update-key.sh"
        );
    }
    Ok(key.to_string())
}

fn short(k: &str) -> String {
    format!("{}...", &k[..k.len().min(10)])
}

/// The committed key must equal the one Sparkle's `generate_keys -p` reports.
pub fn check(public_key_file: &Path, reported: &str) -> Result<()> {
    let text = std::fs::read_to_string(public_key_file)?;
    let committed = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("");
    if committed.len() != 44 {
        bail!(
            "the committed key has the wrong length ({})",
            committed.len()
        );
    }
    if committed != reported.trim() {
        bail!(
            "the committed public key ({}) is not the Keychain's ({})",
            short(committed),
            short(reported.trim())
        );
    }
    Ok(())
}

/// `cargo xtask keys [check]`: compares the committed key with the one Sparkle's
/// `generate_keys -p` prints (it reads the Keychain itself; this code never sees the private key).
pub fn run(args: &[String]) -> Result<()> {
    let root = crate::bundle::root();
    match args.first().map(String::as_str) {
        None => match public_key(&root) {
            Ok(k) => println!("committed public key: {}", short(&k)),
            Err(e) => println!("{e}"),
        },
        Some("check") => {
            let sparkle = crate::sparkle::fetch(&root.join("target/sparkle"))?;
            let reported = crate::sign::tool(
                std::process::Command::new(crate::sparkle::tool_path(&sparkle, "generate_keys"))
                    .arg("-p"),
            )?;
            check(&key_file(&root), &reported)?;
            println!("the committed public key matches the Keychain's");
        }
        Some(other) => bail!("usage: cargo xtask keys [check] (got `{other}`)"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "Zm9vYmFyYmF6cXV4Zm9vYmFyYmF6cXV4Zm9vYmFyYmE=";

    fn file(content: &str) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("k.txt");
        std::fs::write(&p, content).unwrap();
        (d, p)
    }

    #[test]
    fn matching_key_passes() {
        let (_d, p) = file(&format!("# comment\n{KEY}\n"));
        assert!(check(&p, &format!("{KEY}\n")).is_ok());
    }

    #[test]
    fn different_key_fails_with_both_shown_truncated() {
        let (_d, p) = file(KEY);
        let other = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVowMTIzNDU=";
        let e = check(&p, other).unwrap_err().to_string();
        assert!(e.contains("Zm9vYmFyYm...") && e.contains("QUJDREVGR0..."));
        assert!(!e.contains(KEY));
    }

    #[test]
    fn bad_length_is_rejected() {
        let (_d, p) = file("short");
        assert!(check(&p, "short").is_err());
    }

    #[test]
    fn public_key_rejects_the_placeholder() {
        let root = crate::bundle::root();
        let shipped = std::fs::read_to_string(key_file(&root)).unwrap();
        if public_key(&root).is_err() {
            assert!(
                shipped.contains("PLACEHOLDER"),
                "an unusable key must say so"
            );
        }
    }

    #[test]
    fn module_never_reads_private_material() {
        let src = include_str!("keys.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap();
        for bad in [
            ["--ed-key", "-file"].concat(),
            ["SUPrivate", "EDKey"].concat(),
            ["generate_keys", " -x"].concat(),
            ["add-", "generic-password"].concat(),
        ] {
            assert!(
                !prod.contains(&bad),
                "keys.rs must not touch private keys: {bad}"
            );
        }
    }
}
