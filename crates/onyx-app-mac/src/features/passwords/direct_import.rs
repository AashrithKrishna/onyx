//! One-click import of the passwords another browser saved. The Chromium family needs that
//! browser's "Safe Storage" secret from the login Keychain (macOS asks the person first). Runs only from a click on
//! a browser's "Import" button in the guide. The result goes through the same preview and
//! confirmations as a CSV. Parsing and decryption are in `onyx_passwords::browser_import`.
//! Under `--self-test` the folders and the secret are fakes.

use std::cell::RefCell;
use std::path::PathBuf;

use objc2::MainThreadMarker;
use onyx_passwords::browser_import as bi;
use onyx_passwords::csv_io::ImportRow;
use zeroize::Zeroizing;

use super::{import_guide, page};

pub enum Kind {
    /// Data folders under Application Support, and the Keychain item holding the secret.
    Chromium { dirs: &'static [&'static str], service: &'static str, account: &'static str },
    // The Firefox family adds its variant here (direct_import_firefox.rs).
}

pub struct Direct {
    pub name: &'static str,
    pub bundle: &'static str,
    pub kind: Kind,
}

const fn chromium(name: &'static str, bundle: &'static str, dirs: &'static [&'static str], service: &'static str, account: &'static str) -> Direct {
    Direct { name, bundle, kind: Kind::Chromium { dirs, service, account } }
}

/// Keychain names: Chrome, Edge, Vivaldi and Opera were checked against items on a real Mac;
/// Chromium and Brave follow Chromium's os_crypt source; Chrome Beta/Canary share Chrome's item
/// (Chromium's branding picks the name, not the channel); Arc and Dia are assumed to follow the
/// same "<Name> Safe Storage" / "<Name>" pattern.
pub const DIRECT: [Direct; 8] = [
    chromium("Chrome", "com.google.Chrome", &["Google/Chrome", "Google/Chrome Beta", "Google/Chrome Canary"], "Chrome Safe Storage", "Chrome"),
    chromium("Arc", "company.thebrowser.Browser", &["Arc"], "Arc Safe Storage", "Arc"),
    chromium("Brave", "com.brave.Browser", &["BraveSoftware/Brave-Browser", "BraveSoftware/Brave-Browser-Beta", "BraveSoftware/Brave-Browser-Nightly"], "Brave Safe Storage", "Brave"),
    chromium("Edge", "com.microsoft.edgemac", &["Microsoft Edge"], "Microsoft Edge Safe Storage", "Microsoft Edge"),
    chromium("Vivaldi", "com.vivaldi.Vivaldi", &["Vivaldi"], "Vivaldi Safe Storage", "Vivaldi"),
    chromium("Opera", "com.operasoftware.Opera", &["com.operasoftware.Opera"], "Opera Safe Storage", "Opera"),
    chromium("Dia", "company.thebrowser.dia", &["Dia"], "Dia Safe Storage", "Dia"),
    chromium("Chromium", "org.chromium.Chromium", &["Chromium"], "Chromium Safe Storage", "Chromium"),
];

pub fn for_bundle(bundle: &str) -> Option<&'static Direct> {
    DIRECT.iter().find(|d| d.bundle == bundle)
}

pub enum Outcome {
    Rows(Vec<ImportRow>, usize),
    NothingFound,
    /// The person refused, or the browser has no key in the Keychain.
    NoKey,
    Failed,
}

thread_local! {
    static FAKE_ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static FAKE_SECRET: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

fn testing() -> bool {
    crate::features::self_test::instant()
}

fn support_dir() -> PathBuf {
    FAKE_ROOT.with(|f| f.borrow().clone()).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support"))
}

/// The Safe Storage secret. macOS shows its own "Onyx wants to use your confidential
/// information" prompt here; the self-test never reaches the Keychain.
fn secret(service: &str, account: &str) -> Option<Zeroizing<Vec<u8>>> {
    if testing() {
        return FAKE_SECRET.with(|f| f.borrow().clone()).map(Zeroizing::new);
    }
    security_framework::passwords::get_generic_password(service, account).ok().map(Zeroizing::new)
}

/// Reads a browser's saved passwords. Pure of UI.
pub fn read(d: &Direct) -> Outcome {
    let base = support_dir();
    let mut rows: Vec<ImportRow> = Vec::new();
    let (mut skipped, mut found) = (0, false);
    match &d.kind {
        Kind::Chromium { dirs, service, account } => {
            let profiles: Vec<PathBuf> = dirs.iter().flat_map(|dir| bi::chromium_profiles(&base.join(dir))).collect();
            if profiles.is_empty() {
                return Outcome::NothingFound;
            }
            let Some(secret) = secret(service, account) else { return Outcome::NoKey };
            let key = bi::chromium_key(&secret);
            let scratch = std::env::temp_dir();
            for p in profiles {
                match bi::read_chromium_profile(&p, &key, &scratch) {
                    Ok((r, s)) => {
                        found = true;
                        rows.extend(r);
                        skipped += s;
                    }
                    Err(_) => skipped += 1,
                }
            }
        }
    }
    bi::dedupe(&mut rows);
    if !found {
        return Outcome::Failed;
    }
    if rows.is_empty() { Outcome::NothingFound } else { Outcome::Rows(rows, skipped) }
}

/// The "Import" click: read, then `import_guide::import_direct` (the shared preview and confirmations).
pub fn run(bundle: &str) {
    let (Some(d), Some(cx)) = (for_bundle(bundle), crate::context::context()) else { return };
    let mtm = cx.mtm;
    attempt(mtm, d);
}

fn attempt(mtm: MainThreadMarker, d: &'static Direct) {
    match read(d) {
        Outcome::Rows(rows, skipped) => import_guide::import_direct(rows, skipped),
        Outcome::NothingFound => page::notice(mtm, &format!("No passwords found in {}", d.name), &format!("{} has no saved passwords Onyx can use.", d.name)),
        Outcome::NoKey => page::notice(
            mtm,
            &format!("Couldn't open {}'s passwords", d.name),
            &format!("macOS didn't let Onyx use {}'s saved-password key. Click Import again and choose Allow, or export a CSV file instead.", d.name),
        ),
        Outcome::Failed => page::notice(mtm, &format!("Couldn't read {}'s passwords", d.name), "Close the browser and try again, or export a CSV file instead."),
    }
}

// ---- self-test hooks -----------------------------------------------------------------------

/// Point the importer at fake browser folders, and a fake Safe Storage secret.
pub fn test_fake(root: Option<PathBuf>, secret: Option<&[u8]>) {
    FAKE_ROOT.with(|f| *f.borrow_mut() = root);
    FAKE_SECRET.with(|f| *f.borrow_mut() = secret.map(<[u8]>::to_vec));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_browser_has_a_unique_bundle_and_a_keychain_name_in_the_safe_storage_pattern() {
        for (i, d) in DIRECT.iter().enumerate() {
            assert!(DIRECT[i + 1..].iter().all(|o| o.bundle != d.bundle), "{}", d.name);
            #[allow(irrefutable_let_patterns, reason = "the Firefox variant is coming")]
            if let Kind::Chromium { service, .. } = &d.kind {
                assert!(service.ends_with(" Safe Storage"), "{}", d.name);
            }
        }
    }
}
