//! Which sites have a saved login, kept outside the vault so features that must skip those
//! sites (Remember what you read) can tell before the vault is first unlocked. Only salted
//! SHA-256 hashes of each site (registrable domain, or the host for IPs) are stored, never a
//! host name; the salt is per install and lives in the same file. Rewritten on every vault
//! change and unlock; deleted once the vault file is gone.
//!
//! This is obfuscation, not secrecy: a hash of a guessable site name can be tested by anyone
//! who can read the file, so it is written owner-only (0600) and atomically, and only says
//! "some login is saved for a site like this", never which account or password.

use std::path::{Path, PathBuf};

use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};

use crate::origin::Origin;

/// The hints file next to the vault.
pub fn hints_path(vault: &Path) -> PathBuf {
    vault.with_file_name("passwords.sites")
}

fn hash(salt: &[u8], site: &str) -> String {
    let mut h = Sha256::new();
    h.update(salt);
    h.update(site.as_bytes());
    HEXLOWER.encode(&h.finalize())
}

fn read_salt(file: &Path) -> Option<Vec<u8>> {
    let text = std::fs::read_to_string(file).ok()?;
    HEXLOWER
        .decode(text.lines().next()?.as_bytes())
        .ok()
        .filter(|s| s.len() == 16)
}

/// Rewrites the hints for the saved logins' `origins` (best effort: a failure only means the
/// next change or unlock tries again). Keeps the install's salt once it exists.
pub fn refresh(vault: &Path, origins: &[String]) {
    let file = hints_path(vault);
    let salt = read_salt(&file).unwrap_or_else(|| {
        let mut s = [0u8; 16];
        let _ = crate::random_bytes(&mut s);
        s.to_vec()
    });
    let mut sites: Vec<String> = origins
        .iter()
        .filter_map(|o| Origin::parse(o).ok())
        .map(|o| o.site_key())
        .map(|k| hash(&salt, &k))
        .collect();
    sites.sort();
    sites.dedup();
    let mut text = HEXLOWER.encode(&salt);
    for s in sites {
        text.push('\n');
        text.push_str(&s);
    }
    // A temp file made owner-only from the start, then renamed over the old one.
    let tmp = file.with_extension("sites.tmp");
    let written = (|| {
        use std::io::Write;
        let _ = std::fs::remove_file(&tmp);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut f = opts.open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &file)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// A vault exists but its hints do not yet (made before hints, or not unlocked since): nothing
/// is known about which sites have logins, so callers that must skip those sites skip all.
pub fn missing(vault: &Path) -> bool {
    vault.exists() && read_salt(&hints_path(vault)).is_none()
}

/// Whether `origin`'s site has a saved login. False once the vault file is gone (and the
/// leftover hints are deleted).
pub fn has_login(vault: &Path, origin: &Origin) -> bool {
    let file = hints_path(vault);
    if !vault.exists() {
        let _ = std::fs::remove_file(&file);
        return false;
    }
    let (Some(salt), Ok(text)) = (read_salt(&file), std::fs::read_to_string(&file)) else {
        return false;
    };
    let want = hash(&salt, &origin.site_key());
    text.lines().skip(1).any(|l| l == want)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(s: &str) -> Origin {
        Origin::parse(s).unwrap()
    }

    #[test]
    fn hints_match_the_site_and_hold_no_host_name() {
        let d = tempfile::tempdir().unwrap();
        let vault = d.path().join("passwords.vault");
        std::fs::write(&vault, b"x").unwrap();
        refresh(
            &vault,
            &[
                "https://login.example.co.uk".into(),
                "http://127.0.0.1:8080".into(),
            ],
        );
        assert!(has_login(&vault, &o("https://www.example.co.uk/a")));
        assert!(has_login(&vault, &o("http://127.0.0.1:8080")));
        assert!(!has_login(&vault, &o("https://other.com")));
        let text = std::fs::read_to_string(hints_path(&vault)).unwrap();
        assert!(!text.contains("example.co.uk") && !text.contains("127.0.0.1"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(hints_path(&vault))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(!hints_path(&vault).with_extension("sites.tmp").exists());
    }

    #[test]
    fn hints_are_missing_only_for_a_vault_without_them() {
        let d = tempfile::tempdir().unwrap();
        let vault = d.path().join("passwords.vault");
        assert!(!missing(&vault));
        std::fs::write(&vault, b"x").unwrap();
        assert!(missing(&vault));
        refresh(&vault, &[]);
        assert!(!missing(&vault));
        std::fs::remove_file(&vault).unwrap();
        assert!(!missing(&vault));
    }

    #[test]
    fn the_salt_stays_and_hints_go_with_the_vault() {
        let d = tempfile::tempdir().unwrap();
        let vault = d.path().join("passwords.vault");
        std::fs::write(&vault, b"x").unwrap();
        refresh(&vault, &["https://a.com".into()]);
        let salt = read_salt(&hints_path(&vault));
        refresh(&vault, &["https://b.com".into()]);
        assert_eq!(salt, read_salt(&hints_path(&vault)));
        assert!(!has_login(&vault, &o("https://a.com")));
        assert!(has_login(&vault, &o("https://b.com")));
        std::fs::remove_file(&vault).unwrap();
        assert!(!has_login(&vault, &o("https://b.com")));
        assert!(!hints_path(&vault).exists());
    }
}
