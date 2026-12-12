//! One-click import of saved logins from Firefox, Zen, Floorp, LibreWolf and Waterfox. Finds the
//! profiles through each browser's `profiles.ini`, then decrypts them with the pure reader in
//! `onyx_passwords::firefox` (no NSS, no Keychain). Read-only: nothing in the browser's folder is
//! changed. The rows go on through the shared preview and import step.

use std::path::{Path, PathBuf};

use onyx_passwords::csv_io::ImportRow;
pub use onyx_passwords::firefox::FirefoxError;

/// A Firefox-family browser with at least one profile that holds saved logins.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundBrowser {
    pub name: &'static str,
    pub profiles: Vec<PathBuf>,
}

/// What an import read, and how many logins could not be decrypted.
pub struct FirefoxImport {
    pub rows: Vec<ImportRow>,
    pub skipped: usize,
}

/// Folder names under Application Support. Firefox and zen are the names Onyx's bookmark importer
/// uses; Floorp, LibreWolf and Waterfox follow each browser's own naming and are unverified on a
/// real Mac (matching is case-insensitive on the default volume).
#[allow(dead_code, reason = "the guide lists browsers from direct_import::DIRECT; kept as the public lookup")]
pub fn detect_firefox_family() -> Vec<FoundBrowser> {
    std::env::var_os("HOME").map_or_else(Vec::new, |h| detect_in(&Path::new(&h).join("Library/Application Support")))
}

fn detect_in(support: &Path) -> Vec<FoundBrowser> {
    [("Firefox", "Firefox"), ("Zen", "zen"), ("Floorp", "Floorp"), ("LibreWolf", "LibreWolf"), ("Waterfox", "Waterfox")]
        .into_iter()
        .filter_map(|(name, dir)| {
            let profiles = profiles_in(&support.join(dir));
            (!profiles.is_empty()).then_some(FoundBrowser { name, profiles })
        })
        .collect()
}

/// The profiles of one browser folder (its profiles.ini) that hold saved logins.
pub fn profiles_in(root: &Path) -> Vec<PathBuf> {
    let Ok(ini) = std::fs::read_to_string(root.join("profiles.ini")) else { return Vec::new() };
    profile_paths(&ini, root).into_iter().filter(|p| p.join("key4.db").is_file() && p.join("logins.json").is_file()).collect()
}

/// The `Path=` of every `[ProfileN]` section, made absolute when `IsRelative=1`.
fn profile_paths(ini: &str, root: &Path) -> Vec<PathBuf> {
    let (mut out, mut path, mut rel, mut in_profile) = (Vec::new(), None::<String>, true, false);
    let mut flush = |path: &mut Option<String>, rel: &mut bool| {
        if let Some(p) = path.take() {
            out.push(if *rel { root.join(p) } else { PathBuf::from(p) });
        }
        *rel = true;
    };
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            flush(&mut path, &mut rel);
            in_profile = line.starts_with("[Profile");
        } else if in_profile {
            match line.split_once('=') {
                Some(("Path", v)) => path = Some(v.to_owned()),
                Some(("IsRelative", v)) => rel = v != "0",
                _ => {}
            }
        }
    }
    flush(&mut path, &mut rel);
    out
}

/// Decrypts every profile of `found`. A profile that fails for a reason of its own is skipped,
/// but a primary-password problem is returned so the sheet can ask for it.
pub fn import_firefox(found: &FoundBrowser, primary_password: Option<&str>, scratch: &Path) -> Result<FirefoxImport, FirefoxError> {
    let (mut rows, mut skipped, mut last_err) = (Vec::new(), 0, None);
    for p in &found.profiles {
        match onyx_passwords::firefox::read_profile(p, primary_password, scratch) {
            Ok(i) => {
                rows.extend(i.rows);
                skipped += i.skipped;
            }
            Err(e @ (FirefoxError::PrimaryPasswordNeeded | FirefoxError::WrongPrimaryPassword)) => return Err(e),
            Err(e) => last_err = Some(e),
        }
    }
    match last_err {
        Some(e) if rows.is_empty() => Err(e),
        _ => Ok(FirefoxImport { rows, skipped }),
    }
}

/// Self-test: a fake Zen profile (made-up logins) under `support`; returns what was found and
/// imported.
#[cfg(test)]
pub(crate) fn test_fake_zen(support: &Path) -> (Vec<FoundBrowser>, Result<FirefoxImport, FirefoxError>) {
    write_fake_zen(support);
    let found = detect_in(support);
    let r = found.iter().find(|b| b.name == "Zen").map_or(Err(FirefoxError::Io), |b| import_firefox(b, None, support));
    (found, r)
}

pub fn write_fake_zen(support: &Path) {
    let prof = support.join("zen/Profiles/abc123.Default (release)");
    let _ = std::fs::create_dir_all(&prof);
    let _ = std::fs::write(support.join("zen/profiles.ini"), "[Profile0]\nName=default\nIsRelative=1\nPath=Profiles/abc123.Default (release)\nDefault=1\n\n[General]\nVersion=2\n");
    onyx_passwords::firefox::fixture::write_profile(
        &prof,
        false,
        "",
        &[("https://zen-one.example", "ann", "zen-pw-1"), ("https://zen-two.example", "bob", "zen-pw-2"), ("https://zen-three.example", "cy", "zen-pw-3")],
    );
}

pub fn test_detect_in(support: &Path) -> Vec<FoundBrowser> {
    detect_in(support)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_ini_relative_and_absolute() {
        let ini = "[Install1]\nDefault=Profiles/x\n\n[Profile1]\nName=a\nIsRelative=0\nPath=/abs/p\n\n[Profile0]\nName=b\nIsRelative=1\nPath=Profiles/r\n";
        assert_eq!(profile_paths(ini, Path::new("/root")), [PathBuf::from("/abs/p"), PathBuf::from("/root/Profiles/r")]);
    }

    #[test]
    fn fake_zen_is_found_and_imports_three_rows() {
        let d = tempfile::tempdir().unwrap();
        let (found, r) = test_fake_zen(d.path());
        assert_eq!(found.len(), 1);
        let i = r.unwrap();
        assert_eq!((i.rows.len(), i.skipped), (3, 1));
    }
}
