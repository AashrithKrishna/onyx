//! One-click import of the passwords another browser saved. The Chromium family needs that
//! browser's "Safe Storage" secret from the login Keychain (macOS asks the person first). Runs only from a click on
//! a browser's "Import" button in the guide. The result goes through the same preview and
//! confirmations as a CSV. Parsing and decryption are in `onyx_passwords::browser_import`.
//! Under `--self-test` the folders and the secret are fakes.

use std::cell::RefCell;
use std::path::PathBuf;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSSecureTextField};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_passwords::browser_import as bi;
use onyx_passwords::csv_io::ImportRow;
use zeroize::Zeroizing;

use super::direct_import_firefox as ff;
use super::{import_guide, page};

pub enum Kind {
    /// Data folders under Application Support, and the Keychain item holding the secret.
    Chromium { dirs: &'static [&'static str], service: &'static str, account: &'static str },
    /// The Firefox family: data folders under Application Support (profiles.ini inside); logins
    /// are decrypted by `direct_import_firefox`, with the primary password if one is set.
    Firefox { dirs: &'static [&'static str] },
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
pub const DIRECT: [Direct; 13] = [
    chromium("Chrome", "com.google.Chrome", &["Google/Chrome", "Google/Chrome Beta", "Google/Chrome Canary"], "Chrome Safe Storage", "Chrome"),
    chromium("Arc", "company.thebrowser.Browser", &["Arc"], "Arc Safe Storage", "Arc"),
    chromium("Brave", "com.brave.Browser", &["BraveSoftware/Brave-Browser", "BraveSoftware/Brave-Browser-Beta", "BraveSoftware/Brave-Browser-Nightly"], "Brave Safe Storage", "Brave"),
    chromium("Edge", "com.microsoft.edgemac", &["Microsoft Edge"], "Microsoft Edge Safe Storage", "Microsoft Edge"),
    chromium("Vivaldi", "com.vivaldi.Vivaldi", &["Vivaldi"], "Vivaldi Safe Storage", "Vivaldi"),
    chromium("Opera", "com.operasoftware.Opera", &["com.operasoftware.Opera"], "Opera Safe Storage", "Opera"),
    chromium("Dia", "company.thebrowser.dia", &["Dia"], "Dia Safe Storage", "Dia"),
    chromium("Chromium", "org.chromium.Chromium", &["Chromium"], "Chromium Safe Storage", "Chromium"),
    firefox("Firefox", "org.mozilla.firefox", &["Firefox"]),
    firefox("Zen", "app.zen-browser.zen", &["zen", "Zen"]),
    firefox("Floorp", "one.ablaze.floorp", &["Floorp"]),
    firefox("LibreWolf", "io.gitlab.librewolf-community.librewolf", &["LibreWolf"]),
    firefox("Waterfox", "net.waterfox.waterfox", &["Waterfox"]),
];

const fn firefox(name: &'static str, bundle: &'static str, dirs: &'static [&'static str]) -> Direct {
    Direct { name, bundle, kind: Kind::Firefox { dirs } }
}

pub fn for_bundle(bundle: &str) -> Option<&'static Direct> {
    DIRECT.iter().find(|d| d.bundle == bundle)
}

pub enum Outcome {
    Rows(Vec<ImportRow>, usize),
    NothingFound,
    /// The browser has no key in the Keychain (it never saved passwords, or isn't signed in).
    NoKey,
    /// The person refused (Don't Allow, or cancelled) to hand over the key.
    Denied,
    /// The login Keychain is locked, or macOS couldn't show its prompt.
    Locked,
    /// Any other Keychain failure (the code is shown).
    KeyError(i32),
    /// Firefox family: a primary password is set and none (`wrong: false`) or a wrong one was given.
    PrimaryNeeded { wrong: bool },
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
fn secret(service: &str, account: &str) -> Result<Zeroizing<Vec<u8>>, KeyFail> {
    if testing() {
        return FAKE_SECRET.with(|f| f.borrow().clone()).map(Zeroizing::new).ok_or(KeyFail::Missing);
    }
    security_framework::passwords::get_generic_password(service, account)
        .map(Zeroizing::new)
        .map_err(|e| key_fail(e.code()))
}

#[derive(Debug, PartialEq, Eq)]
pub enum KeyFail {
    Missing,
    Denied,
    Locked,
    Other(i32),
}

/// errSecItemNotFound (-25300): no such item. errSecUserCanceled (-128) and errSecAuthFailed
/// (-25293): the person said no or gave a wrong password. errSecInteractionNotAllowed (-25308):
/// the Keychain is locked or no prompt could be shown. Anything else is reported with its code.
pub fn key_fail(code: i32) -> KeyFail {
    match code {
        -25300 => KeyFail::Missing,
        -128 | -25293 => KeyFail::Denied,
        -25308 => KeyFail::Locked,
        c => KeyFail::Other(c),
    }
}

/// Where copies of another browser's login files are made: Onyx's own `Import scratch` folder,
/// never the system temp folder. None before the import feature has set it.
fn scratch_dir() -> Option<PathBuf> {
    onyx_importers::guard::scratch_dir()
}

/// Reads a browser's saved passwords. Pure of UI.
/// `primary` is the Firefox primary password, if the person typed one.
pub fn read_with(d: &Direct, primary: Option<&str>) -> Outcome {
    // Each copy sits in its own private folder that is removed when the read ends; the
    // folder itself is swept at startup (not here: a browser import may be using it).
    read_inner(d, primary)
}

fn read_inner(d: &Direct, primary: Option<&str>) -> Outcome {
    let base = support_dir();
    let mut rows: Vec<ImportRow> = Vec::new();
    let (mut skipped, mut found) = (0, false);
    match &d.kind {
        Kind::Chromium { dirs, service, account } => {
            let profiles: Vec<PathBuf> = dirs.iter().flat_map(|dir| bi::chromium_profiles(&base.join(dir))).collect();
            if profiles.is_empty() {
                return Outcome::NothingFound;
            }
            let secret = match secret(service, account) {
                Ok(s) => s,
                Err(KeyFail::Missing) => return Outcome::NoKey,
                Err(KeyFail::Denied) => return Outcome::Denied,
                Err(KeyFail::Locked) => return Outcome::Locked,
                Err(KeyFail::Other(c)) => return Outcome::KeyError(c),
            };
            let key = bi::chromium_key(&secret);
            let Some(scratch) = scratch_dir() else { return Outcome::Failed };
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
        Kind::Firefox { dirs } => {
            let profiles: Vec<PathBuf> = dirs.iter().flat_map(|dir| ff::profiles_in(&base.join(dir))).collect();
            if profiles.is_empty() {
                return Outcome::NothingFound;
            }
            let Some(scratch) = scratch_dir() else { return Outcome::Failed };
            match ff::import_firefox(&ff::FoundBrowser { name: d.name, profiles }, primary, &scratch) {
                Ok(i) => {
                    (rows, skipped, found) = (i.rows, i.skipped, true);
                }
                Err(ff::FirefoxError::PrimaryPasswordNeeded) => return Outcome::PrimaryNeeded { wrong: false },
                Err(ff::FirefoxError::WrongPrimaryPassword) => return Outcome::PrimaryNeeded { wrong: true },
                Err(_) => {}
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
    match &d.kind {
        Kind::Chromium { service, .. } if !testing() => explain_keychain(mtm, d, service),
        _ => attempt_with(mtm, d, None),
    }
}

pub fn explain_text(name: &str, service: &str) -> (String, String) {
    (
        format!("macOS will ask about {name}'s passwords"),
        format!("To read the passwords saved in {name}, macOS will ask whether Onyx may use \"{service}\" from your Keychain. Enter your Mac password if it asks, then click Allow. Choose Always Allow so it doesn't ask again. Onyx uses the key once, to read the passwords, and doesn't keep it."),
    )
}

/// Says beforehand that macOS is about to ask for the browser's key, and what to click.
fn explain_keychain(mtm: MainThreadMarker, d: &'static Direct, service: &str) {
    let alert = NSAlert::new(mtm);
    let (title, body) = explain_text(d.name, service);
    alert.setMessageText(&NSString::from_str(&title));
    alert.setInformativeText(&NSString::from_str(&body));
    for t in ["Continue", "Cancel"] {
        let b = alert.addButtonWithTitle(&NSString::from_str(t));
        b.setAccessibilityLabel(Some(&NSString::from_str(t)));
    }
    crate::features::window::sheet::alert(&alert, mtm, move |r| {
        if r == NSAlertFirstButtonReturn {
            attempt_with(mtm, d, None);
        }
    });
}

fn attempt_with(mtm: MainThreadMarker, d: &'static Direct, primary: Option<&str>) {
    match read_with(d, primary) {
        Outcome::PrimaryNeeded { wrong } => ask_primary(mtm, d, wrong),
        Outcome::Rows(rows, skipped) => import_guide::import_direct(rows, skipped),
        Outcome::NothingFound => page::notice(mtm, &format!("No passwords found in {}", d.name), &format!("{} has no saved passwords Onyx can use.", d.name)),
        Outcome::Denied => page::notice(mtm, "macOS didn't allow it", &denied_text(d.name)),
        Outcome::Locked => page::notice(mtm, "Your Keychain is locked", &locked_text(d.name)),
        Outcome::KeyError(c) => page::notice(mtm, "macOS couldn't open the key", &key_error_text(d.name, c)),
        Outcome::NoKey => page::notice(mtm, &format!("No saved-password key for {}", d.name), &missing_text(d.name)),
        Outcome::Failed => page::notice(mtm, &format!("Couldn't read {}'s passwords", d.name), "Close the browser and try again, or export a CSV file instead."),
    }
}

pub fn denied_text(name: &str) -> String {
    format!("You didn't allow Onyx to use {name}'s saved-password key, so nothing was imported. Click Import again and choose Allow, or export a CSV file from {name} instead.")
}

pub fn locked_text(name: &str) -> String {
    format!("macOS couldn't ask for {name}'s saved-password key because your login Keychain is locked or couldn't show its prompt. Unlock it in Keychain Access (or log out and back in), then click Import again. You can also export a CSV file from {name}.")
}

pub fn key_error_text(name: &str, code: i32) -> String {
    format!("macOS couldn't give Onyx {name}'s saved-password key (Keychain error {code}). Try again, or export a CSV file from {name} instead.")
}

pub fn missing_text(name: &str) -> String {
    format!("{name} has no saved-password key on this Mac, so it has no passwords Onyx can read. If you do use {name}'s passwords, export a CSV file from it instead.")
}

/// Asks for the browser's primary password in a sheet, then reads again.
fn ask_primary(mtm: MainThreadMarker, d: &'static Direct, wrong: bool) {
    if testing() {
        return;
    }
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&format!("Enter {}'s primary password", d.name)));
    alert.setInformativeText(&NSString::from_str(if wrong {
        "That primary password didn't work. Try again."
    } else {
        "Its saved passwords are locked with a primary password. Onyx uses it once to read them and doesn't keep it."
    }));
    alert.addButtonWithTitle(&NSString::from_str("Import"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let field = NSSecureTextField::new(mtm);
    field.setPlaceholderString(Some(&NSString::from_str("Primary password")));
    field.setAccessibilityLabel(Some(&NSString::from_str("Primary password")));
    field.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(260.0, 24.0)));
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    let f = field.clone();
    crate::features::window::sheet::alert(&alert, mtm, move |r| {
        let mut typed = f.stringValue().to_string();
        f.setStringValue(&NSString::from_str(""));
        if r == NSAlertFirstButtonReturn {
            attempt_with(mtm, d, Some(&typed));
        }
        zeroize::Zeroize::zeroize(&mut typed);
    });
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
    fn keychain_refusals_are_told_apart_from_a_missing_key() {
        assert_eq!(key_fail(-25300), KeyFail::Missing);
        for code in [-128, -25293] {
            assert_eq!(key_fail(code), KeyFail::Denied);
        }
        assert_eq!(key_fail(-25308), KeyFail::Locked);
        assert_eq!(key_fail(-60008), KeyFail::Other(-60008));
        assert!(locked_text("Chrome").contains("Keychain is locked"));
        assert!(key_error_text("Chrome", -60008).contains("-60008"));
        assert!(!key_error_text("Chrome", -60008).contains("didn't allow"));
        assert!(denied_text("Chrome").contains("didn't allow"));
        assert!(missing_text("Chrome").contains("no saved-password key"));
    }

    #[test]
    fn every_browser_has_a_unique_bundle_and_a_keychain_name_in_the_safe_storage_pattern() {
        for (i, d) in DIRECT.iter().enumerate() {
            assert!(DIRECT[i + 1..].iter().all(|o| o.bundle != d.bundle), "{}", d.name);
            if let Kind::Chromium { service, .. } = &d.kind {
                assert!(service.ends_with(" Safe Storage"), "{}", d.name);
            }
        }
    }
}
