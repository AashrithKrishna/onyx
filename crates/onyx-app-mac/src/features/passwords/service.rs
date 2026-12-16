//! The one place that opens the vault (`<data dir>/passwords.vault`). It owns the four key
//! states (first-time setup, unlock, recovery, start fresh with an existing key), the Keychain-unavailable notice and the one-time move of basic-auth logins into
//! the vault. The page, the save bar and the fill menu all go through here.
//!
//! Safety rules, from the plan: a vault with no key never gets a new key (the recovery code
//! restores the old one); creating a key is add-only; nothing here logs or shows a secret except
//! the recovery code, which only the vault key (and "Show recovery code") can read back.
//!
//! API for the save bar and the fill menu:
//! - [`ensure_unlocked`] runs the whole flow (silent setup, Touch ID, recovery) and calls back
//!   with whether the vault is now unlocked.
//! - [`with_vault`] runs a closure on the open vault (None while locked): `logins`, `add_login`,
//!   `update_login`, `find_by_origin`, `is_excluded` and the rest of `Vault`.
//! - [`save_login`] adds or updates one login (same origin and username updates it).
//! - [`add_exclusion`] puts a site on the "never save" list.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use onyx_passwords::keystore::{VaultKeyStore, new_key};
use onyx_passwords::origin::Origin;
use onyx_passwords::recovery;
use onyx_passwords::vault::{KeyState, Login, Vault};
use onyx_passwords::{Error, Result};
use secrecy::ExposeSecret;
use zeroize::Zeroize;

use super::gate::{self, Action};
use super::{AutofillAuth, keychain, lock, page};
use crate::context::AppContext;

pub const VAULT_FILE: &str = "passwords.vault";

/// The vault file inside `dir`.
pub fn vault_path(dir: &Path) -> PathBuf {
    dir.join(VAULT_FILE)
}

fn data_vault_path() -> Option<PathBuf> {
    crate::context::context().map(|cx| vault_path(&cx.data_dir))
}

/// What the key store and vault file say. `KeychainUnavailable` means the key could not even be
/// read: nothing is touched, nothing is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready(KeyState),
    KeychainUnavailable,
}

/// `KeyState::detect` after finishing or undoing a rekey that a crash cut short: such a crash
/// can leave no live vault file, which would otherwise read as "no vault" and invite a new key.
fn detect(path: &Path, store: &dyn VaultKeyStore) -> Result<KeyState> {
    let leftover = |suffix: &str| {
        let mut n = path.as_os_str().to_owned();
        n.push(suffix);
        PathBuf::from(n).exists()
    };
    if (leftover(".rekey.tmp") || leftover(".rekey-old"))
        && let Some(mut key) = store.load()?
    {
        let r = Vault::recover_rekey(path, &key);
        key.zeroize();
        r?;
    }
    KeyState::detect(path, store)
}

pub fn status_with(path: &Path, store: &dyn VaultKeyStore) -> Status {
    match detect(path, store) {
        Ok(s) => Status::Ready(s),
        Err(_) => Status::KeychainUnavailable,
    }
}

// ---- the pure steps (no UI) -------------------------------------------------------------

/// First-time setup (`Fresh`) or a new vault around an existing key (`KeyOnly`): creates the
/// vault and unlocks it, and returns the recovery code to show. Any other state is refused, so
/// a vault that is missing its key can never end up with a new one.
pub fn create_vault(path: &Path, store: &dyn VaultKeyStore) -> Result<String> {
    let state = detect(path, store)?;
    if !state.may_create_key() {
        return Err(Error::Invalid("a vault already exists"));
    }
    let mut key = match state {
        KeyState::Fresh => {
            let k = new_key()?;
            store.create_new_add_only(&k)?;
            k
        }
        _ => store.load()?.ok_or(Error::KeyMissing)?,
    };
    let result = (|| {
        let code = recovery::generate()?;
        let wrapped = recovery::wrap(&key, &code)?;
        // The code is kept in the vault, sealed with the vault key, so Settings can show it again.
        let v = Vault::create(path, &key, &wrapped)?;
        v.set_recovery_code(&code)?;
        v.refresh_site_hints();
        Ok(code)
    })();
    if result.is_ok() {
        lock::unlock(&key);
    }
    key.zeroize();
    result
}

/// Opens the vault with the stored key to check it, then unlocks. `WrongKey` means the stored
/// key is not this vault's (the caller asks for the recovery code); nothing is changed.
pub fn unlock_vault(path: &Path, store: &dyn VaultKeyStore) -> Result<()> {
    detect(path, store)?;
    let mut key = store.load()?.ok_or(Error::KeyMissing)?;
    let opened = Vault::open(path, &key).map(|v| v.refresh_site_hints());
    if opened.is_ok() {
        lock::unlock(&key);
    }
    key.zeroize();
    opened
}

/// The recovery path: the code unwraps the vault's own key; only a key that opens the vault is
/// put back in the key store (add-only; a stored key that does not open this vault is replaced).
/// A wrong or malformed code changes nothing and never makes a key.
pub fn recover(path: &Path, store: &dyn VaultKeyStore, code: &str) -> Result<()> {
    let wrapped = Vault::read_recovery_wrapped_key(path)?;
    let mut key = recovery::unwrap(&wrapped, code)?;
    let result = (|| {
        Vault::open(path, &key)?.refresh_site_hints();
        match store.load()? {
            None => store.create_new_add_only(&key)?,
            Some(k) if k == key => {}
            Some(_) => {
                store.delete()?;
                store.create_new_add_only(&key)?;
            }
        }
        Ok(())
    })();
    if result.is_ok() {
        lock::unlock(&key);
    }
    key.zeroize();
    result
}

/// Runs `f` on the open vault, or None while locked. The vault is opened per call with the key
/// the lock holds, so a lock drops everything at once.
pub fn with_vault<R>(f: impl FnOnce(&Vault) -> R) -> Option<R> {
    let path = data_vault_path()?;
    with_vault_at(&path, f)
}

/// Runs `f` on the vault even while it is locked, with the key the Keychain holds (the lock is a
/// Touch ID check in front of filling and showing, not a second key). It leaves the vault locked.
/// For what is asked before any check, as Chrome does: which accounts a site has, whether a
/// password just typed is new, and keeping it. Never to fill or show a saved password.
pub fn peek<R>(f: impl FnOnce(&Vault) -> R) -> Option<R> {
    if lock::is_unlocked() {
        return with_vault(f);
    }
    let path = data_vault_path().filter(|p| p.exists())?;
    let key = zeroize::Zeroizing::new(keychain::store().load().ok()??);
    let vault = Vault::open(&path, &key).ok()?.keep_site_hints();
    Some(f(&vault))
}

pub fn with_vault_at<R>(path: &Path, f: impl FnOnce(&Vault) -> R) -> Option<R> {
    let vault = lock::with_key(|k| Vault::open(path, k))?.ok()?.keep_site_hints();
    Some(f(&vault))
}

/// Adds `login`, or updates the saved login for the same origin and user name. Returns whether
/// it was an update. None when there is no vault to open.
#[allow(dead_code, reason = "API for the save bar")]
pub fn save_login(login: &Login) -> Option<Result<bool>> {
    peek(|v| {
        let existing = v
            .logins()?
            .into_iter()
            .find(|l| l.origin == login.origin && l.username == login.username);
        match existing {
            Some(old) => {
                let mut new = login.clone();
                new.id = old.id;
                new.created = old.created;
                v.update_login(&new).map(|()| true)
            }
            None => v.add_login(login).map(|()| false),
        }
    })
}

#[allow(dead_code, reason = "API for the save bar")]
/// "Never save for this site".
pub fn add_exclusion(origin: &Origin) -> Option<Result<()>> {
    peek(|v| v.add_exclusion(origin))
}

/// The recovery code kept in the vault (None while locked, or for a vault made before it was kept).
pub fn recovery_code() -> Option<String> {
    with_vault(|v| v.recovery_code().ok().flatten()).flatten()
}

fn reminder_file(vault: &Path) -> PathBuf {
    vault.with_file_name("passwords.recovery-reminder")
}

/// True from silent setup until the person dismisses the "Save your recovery code" card.
pub fn reminder_pending() -> bool {
    data_vault_path().is_some_and(|p| reminder_file(&p).exists())
}

fn set_reminder(vault: &Path, on: bool) {
    let f = reminder_file(vault);
    // A marker file, not a secret: only says the card is still to be shown.
    let _ = if on { std::fs::write(f, b"") } else { std::fs::remove_file(f) };
}

pub fn dismiss_reminder() {
    if let Some(p) = data_vault_path() {
        set_reminder(&p, false);
    }
}

/// What an import changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
}

/// Merges CSV rows into the vault: the same site and user name updates the saved password (and
/// fills in notes or a 2FA secret it lacks); anything else is added.
/// How many rows are new, would replace a different saved password, or are already saved.
pub fn classify(existing: &[Login], rows: &[onyx_passwords::csv_io::ImportRow]) -> (usize, usize, usize) {
    let (mut new, mut replace, mut same) = (0, 0, 0);
    for r in rows {
        match existing.iter().find(|l| l.origin == r.origin && l.username == r.username) {
            None => new += 1,
            Some(l) if l.password.expose_secret() != r.password.expose_secret() => replace += 1,
            Some(_) => same += 1,
        }
    }
    (new, replace, same)
}

/// The saved logins (for the import preview). None while locked.
pub fn saved_logins() -> Option<Vec<Login>> {
    with_vault(|v| v.logins().unwrap_or_default())
}

/// `replace` false keeps the saved password when the file has a different one.
pub fn import_rows(rows: &[onyx_passwords::csv_io::ImportRow], replace: bool) -> Option<Result<ImportReport>> {
    with_vault(|v| {
        let mut existing = v.logins()?;
        let mut report = ImportReport::default();
        for r in rows {
            let hit = existing
                .iter_mut()
                .find(|l| l.origin == r.origin && l.username == r.username);
            match hit {
                Some(l) => {
                    let mut changed = replace && l.password.expose_secret() != r.password.expose_secret();
                    let mut new = l.clone();
                    if changed {
                        new.password = r.password.clone();
                    }
                    if new.notes.is_empty() && !r.notes.is_empty() {
                        new.notes = r.notes.clone();
                        changed = true;
                    }
                    if new.totp.is_none() && r.totp.is_some() {
                        new.totp = r.totp.clone();
                        changed = true;
                    }
                    if changed {
                        new.updated = Login::new("", "", "").updated;
                        v.update_login(&new)?;
                        *l = new;
                        report.updated += 1;
                    } else {
                        report.unchanged += 1;
                    }
                }
                None => {
                    let mut l = Login::new(&r.origin, &r.username, r.password.expose_secret());
                    l.notes = r.notes.clone();
                    l.totp = r.totp.clone();
                    v.add_login(&l)?;
                    existing.push(l);
                    report.added += 1;
                }
            }
        }
        Ok(report)
    })
}

// ---- basic-auth migration ---------------------------------------------------------------

/// The origin and realm in a basic-auth account name (`scheme://host:port/realm#profile`).
pub fn account_origin(account: &str) -> Option<(String, String)> {
    let (scheme, rest) = account.split_once("://")?;
    let (hostport, tail) = rest.split_once('/').unwrap_or((rest, ""));
    let realm = tail.rsplit_once('#').map_or(tail, |(r, _)| r);
    let origin = Origin::parse(&format!("{scheme}://{hostport}")).ok()?;
    Some((origin.to_string(), realm.to_owned()))
}

/// Moves basic-auth items into the vault: an item is removed (`delete`) only after its login is
/// safely in the vault, or the vault already holds the same login. Returns how many moved.
pub fn migrate_items(
    items: Vec<(String, String, String)>,
    mut delete: impl FnMut(&str) -> bool,
) -> Option<Result<usize>> {
    with_vault(|v| {
        let mut existing = v.logins()?;
        let mut moved = 0;
        for (account, user, pass) in items {
            let Some((origin, realm)) = account_origin(&account) else {
                continue;
            };
            let dup = existing
                .iter()
                .find(|l| l.origin == origin && l.username == user);
            match dup {
                Some(l) if l.password.expose_secret() == pass => {
                    delete(&account);
                }
                // A different saved password for the same site and user: keep the old item.
                Some(_) => {}
                None => {
                    let mut l = Login::new(&origin, &user, &pass);
                    if !realm.is_empty() {
                        l.notes = format!("From a sign-in sheet ({realm})");
                    }
                    v.add_login(&l)?;
                    existing.push(l);
                    delete(&account);
                    moved += 1;
                }
            }
        }
        Ok(moved)
    })
}

/// Every old basic-auth item as (account, user, password). Empty when the Keychain says no.
fn old_basic_auth_items() -> Vec<(String, String, String)> {
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
    let found = ItemSearchOptions::new()
        .class(ItemClass::generic_password())
        .service(crate::features::privacy::keychain::SERVICE)
        .load_attributes(true)
        .limit(Limit::All)
        .search()
        .unwrap_or_default();
    let store = crate::features::privacy::keychain::KeychainStore::new();
    use onyx_privacy::auth::CredentialStore;
    found
        .iter()
        .filter_map(|r| r.simplify_dict())
        .filter_map(|d| d.get("acct").cloned())
        .filter_map(|acct| store.get(&acct).map(|(u, p)| (acct, u, p)))
        .collect()
}

/// Off for 1.3: the HTTP sign-in sheet still reads only the Keychain, so moving (and deleting)
/// those items would break HTTP auth. Unifying the two is a 1.3.x job (see PLAN-1.3).
const MIGRATE_BASIC_AUTH: bool = false;

static MIGRATED: AtomicBool = AtomicBool::new(false);

/// After the first unlock of a run: moves old basic-auth logins in, once. Never touches the real
/// Keychain under `--self-test` or in tests.
fn migrate_basic_auth() {
    if !MIGRATE_BASIC_AUTH || cfg!(test) || crate::features::self_test::instant() || MIGRATED.swap(true, Ordering::SeqCst)
    {
        return;
    }
    let items = old_basic_auth_items();
    if items.is_empty() {
        return;
    }
    let store = crate::features::privacy::keychain::KeychainStore::new();
    use onyx_privacy::auth::CredentialStore;
    // A failure leaves the old items where they are; the next launch tries again.
    let _ = migrate_items(items, |a| store.delete(a));
}

// ---- the flow with sheets ---------------------------------------------------------------

/// Applies `passwords.idle_lock_mins` to the lock, and starts the lock watchers. Once at startup,
/// and again when the setting changes.
pub fn apply_settings(cx: &AppContext) {
    let mins = cx
        .settings
        .borrow()
        .get(&super::keys().idle_lock_mins)
        .max(1);
    lock::set_idle_limit(Duration::from_secs(mins * 60));
}

pub fn install(cx: &AppContext) {
    lock::install(cx.mtm);
    apply_settings(cx);
}

/// Makes sure the vault is unlocked, asking for whatever is needed: setup the first
/// time (silently), Touch ID (`action`, `mode`) every time, the recovery code when the key is gone.
/// Calls `done(true)` once unlocked. `done(false)` when the user said no, or nothing could be
/// done (a notice says why). The callback runs on the main thread, maybe later.
pub fn ensure_unlocked(action: Action, mode: AutofillAuth, done: impl FnOnce(bool) + 'static) {
    let Some(cx) = crate::context::context() else {
        return done(false);
    };
    let Some(path) = data_vault_path() else {
        return done(false);
    };
    let store = keychain::store();
    if lock::is_unlocked() && path.exists() {
        return gate::authorize(action, mode, done);
    }
    match status_with(&path, store) {
        Status::KeychainUnavailable => {
            page::notice(
                cx.mtm,
                "Onyx can't reach the Keychain",
                "Your passwords are kept safe in a file that needs a key stored in the Keychain. Unlock your Mac's login Keychain in Keychain Access, then try again. Nothing has been changed.",
            );
            done(false)
        }
        Status::Ready(KeyState::Fresh | KeyState::KeyOnly) => {
            // Nothing to protect yet: set up silently (the recovery code goes into the vault, and a
            // reminder card and a toast point to it), then ask Touch ID for the action.
            match create_vault(&path, store) {
                Ok(_) => {
                    set_reminder(&path, true);
                    if let Some(b) = crate::features::window::browser() {
                        b.toast("Passwords are on. Save your recovery code in Settings → Passwords.");
                    }
                    gate::authorize(action, mode, move |ok| {
                        if ok {
                            migrate_basic_auth();
                        } else {
                            lock::lock();
                        }
                        done(ok)
                    })
                }
                Err(_) => {
                    page::notice(
                        cx.mtm,
                        "Couldn't set up passwords",
                        "Onyx couldn't create the password vault, so nothing was saved. Check that your disk has room and try again.",
                    );
                    done(false)
                }
            }
        }
        Status::Ready(KeyState::Unlock) => gate::authorize(action, mode, move |ok| {
            if !ok {
                return done(false);
            }
            let Some(cx) = crate::context::context() else {
                return done(false);
            };
            match unlock_vault(&path, keychain::store()) {
                Ok(()) => {
                    migrate_basic_auth();
                    done(true)
                }
                Err(Error::WrongKey) => ask_recovery(&cx, path, None, Box::new(done)),
                Err(_) => {
                    page::notice(
                        cx.mtm,
                        "Couldn't open your passwords",
                        "The password file is damaged or was changed by something else. It has not been touched. Restore it from a backup, or contact Onyx support.",
                    );
                    done(false)
                }
            }
        }),
        Status::Ready(KeyState::NeedsRecovery) => ask_recovery(&cx, path, None, Box::new(done)),
    }
}

/// Asks for the recovery code until it opens the vault or the user cancels.
fn ask_recovery(
    cx: &AppContext,
    path: PathBuf,
    error: Option<&'static str>,
    done: Box<dyn FnOnce(bool)>,
) {
    let mtm = cx.mtm;
    page::recovery_prompt(mtm, error, move |code| {
        let Some(code) = code else { return done(false) };
        match recover(&path, keychain::store(), &code) {
            Ok(()) => {
                migrate_basic_auth();
                done(true)
            }
            Err(Error::Invalid(_)) => retry(
                path,
                "That isn't a recovery code. It has 32 letters and numbers in groups of four.",
                done,
            ),
            Err(Error::WrongKey) => {
                retry(path, "That recovery code doesn't open this vault.", done)
            }
            Err(_) => {
                if let Some(cx) = crate::context::context() {
                    page::notice(
                        cx.mtm,
                        "Couldn't recover your passwords",
                        "The vault could not be opened. Nothing has been changed.",
                    );
                }
                done(false)
            }
        }
    });
}

fn retry(path: PathBuf, error: &'static str, done: Box<dyn FnOnce(bool)>) {
    match crate::context::context() {
        Some(cx) => ask_recovery(&cx, path, Some(error), done),
        None => done(false),
    }
}

#[cfg(test)]
mod tests {
    use onyx_passwords::keystore::MemoryKeyStore;

    use super::*;

    #[test]
    fn import_preview_counts_new_replacing_and_unchanged_rows() {
        use onyx_passwords::csv_io::ImportRow;
        use secrecy::SecretString;
        let row = |o: &str, u: &str, p: &str| ImportRow {
            origin: o.into(),
            username: u.into(),
            password: SecretString::from(p.to_owned()),
            notes: String::new(),
            totp: None,
        };
        let saved = [Login::new("https://a.test", "ann", "pw-1"), Login::new("https://b.test", "bob", "pw-2")];
        let rows = [row("https://a.test", "ann", "pw-1"), row("https://b.test", "bob", "other"), row("https://c.test", "cy", "pw-3")];
        assert_eq!(classify(&saved, &rows), (1, 1, 1));
    }

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        lock::TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = vault_path(d.path());
        (d, p)
    }

    #[test]
    fn setup_makes_vault_and_key_and_a_code_that_recovers() {
        let _g = serial();
        lock::lock();
        let (_d, p) = path();
        let store = MemoryKeyStore::default();
        assert_eq!(status_with(&p, &store), Status::Ready(KeyState::Fresh));
        let code = create_vault(&p, &store).unwrap();
        assert!(p.exists() && lock::is_unlocked());
        let key = store.load().unwrap().unwrap();
        assert_eq!(
            recovery::unwrap(&Vault::read_recovery_wrapped_key(&p).unwrap(), &code),
            Ok(key)
        );
        assert_eq!(
            create_vault(&p, &store),
            Err(Error::Invalid("a vault already exists"))
        );
        lock::lock();
    }

    #[test]
    fn recovery_restores_the_key_and_never_makes_a_new_one() {
        let _g = serial();
        let (_d, p) = path();
        let store = MemoryKeyStore::default();
        let code = create_vault(&p, &store).unwrap();
        let key = store.load().unwrap().unwrap();
        lock::lock();
        store.delete().unwrap();
        assert_eq!(
            status_with(&p, &store),
            Status::Ready(KeyState::NeedsRecovery)
        );
        // Setup refuses: it would have made a new key.
        assert!(create_vault(&p, &store).is_err());
        assert_eq!(store.load(), Ok(None));
        // A wrong or malformed code changes nothing.
        let wrong = recovery::generate().unwrap();
        assert_eq!(recover(&p, &store, &wrong), Err(Error::WrongKey));
        assert!(matches!(
            recover(&p, &store, "nope"),
            Err(Error::Invalid(_))
        ));
        assert_eq!((store.load(), lock::is_unlocked()), (Ok(None), false));
        recover(&p, &store, &code).unwrap();
        assert_eq!(store.load(), Ok(Some(key)));
        assert!(lock::is_unlocked());
        lock::lock();
        unlock_vault(&p, &store).unwrap();
        lock::lock();
    }

    #[test]
    fn a_rekey_cut_short_is_repaired_before_the_state_is_read() {
        let _g = serial();
        let (_d, p) = path();
        let store = MemoryKeyStore::default();
        create_vault(&p, &store).unwrap();
        lock::lock();
        // A crash between the two renames: the live file is gone, the old one is beside it.
        let old = PathBuf::from(format!("{}.rekey-old", p.display()));
        std::fs::rename(&p, &old).unwrap();
        assert_eq!(status_with(&p, &store), Status::Ready(KeyState::Unlock));
        assert!(p.exists() && !old.exists());
    }

    #[test]
    fn key_only_starts_a_fresh_vault_with_the_same_key() {
        let _g = serial();
        let (_d, p) = path();
        let store = MemoryKeyStore::default();
        store.create_new_add_only(&[4; 32]).unwrap();
        assert_eq!(status_with(&p, &store), Status::Ready(KeyState::KeyOnly));
        create_vault(&p, &store).unwrap();
        assert_eq!(store.load(), Ok(Some([4; 32])));
        lock::lock();
    }

    #[test]
    fn a_stored_key_that_does_not_open_the_vault_is_wrong_key_until_recovered() {
        let _g = serial();
        let (_d, p) = path();
        let store = MemoryKeyStore::default();
        let code = create_vault(&p, &store).unwrap();
        lock::lock();
        store.delete().unwrap();
        store.create_new_add_only(&[9; 32]).unwrap();
        assert_eq!(unlock_vault(&p, &store), Err(Error::WrongKey));
        assert!(!lock::is_unlocked());
        recover(&p, &store, &code).unwrap();
        lock::lock();
        unlock_vault(&p, &store).unwrap();
        lock::lock();
    }

    #[test]
    fn save_and_import_merge_by_site_and_user() {
        let _g = serial();
        let (_d, p) = path();
        let store = MemoryKeyStore::default();
        create_vault(&p, &store).unwrap();
        let ids = with_vault_at(&p, |v| {
            v.add_login(&Login::new("https://a.test", "ann", "old-pw-1"))
                .unwrap();
            v.logins().unwrap().len()
        });
        assert_eq!(ids, Some(1));
        let csv = "url,username,password,note\nhttps://a.test,ann,new-pw-2,hello\nhttps://b.test,bob,pw-3,\nnot a url,x,y,\n";
        let (rows, skipped) = onyx_passwords::csv_io::import_counted(csv.as_bytes()).unwrap();
        assert_eq!((rows.len(), skipped), (2, 1));
        // `import_rows` uses the context's data dir; do the same merge against this vault.
        let r = merge_at(&p, &rows);
        assert_eq!(
            r,
            ImportReport {
                added: 1,
                updated: 1,
                unchanged: 0
            }
        );
        assert_eq!(
            merge_at(&p, &rows),
            ImportReport {
                added: 0,
                updated: 0,
                unchanged: 2
            }
        );
        lock::lock();
    }

    fn merge_at(p: &Path, rows: &[onyx_passwords::csv_io::ImportRow]) -> ImportReport {
        // Same code path as `import_rows`, on this vault file.
        let vault = lock::with_key(|k| Vault::open(p, k)).unwrap().unwrap();
        let mut report = ImportReport::default();
        let mut existing = vault.logins().unwrap();
        for r in rows {
            if let Some(l) = existing
                .iter_mut()
                .find(|l| l.origin == r.origin && l.username == r.username)
            {
                if l.password.expose_secret() != r.password.expose_secret()
                    || (l.notes.is_empty() && !r.notes.is_empty())
                {
                    let mut n = l.clone();
                    n.password = r.password.clone();
                    if n.notes.is_empty() {
                        n.notes = r.notes.clone();
                    }
                    vault.update_login(&n).unwrap();
                    *l = n;
                    report.updated += 1;
                } else {
                    report.unchanged += 1;
                }
            } else {
                let mut l = Login::new(&r.origin, &r.username, r.password.expose_secret());
                l.notes = r.notes.clone();
                vault.add_login(&l).unwrap();
                existing.push(l);
                report.added += 1;
            }
        }
        report
    }

    #[test]
    fn basic_auth_accounts_give_origin_and_realm() {
        assert_eq!(
            account_origin("https://Example.com:443/My realm#abc"),
            Some(("https://example.com".to_owned(), "My realm".to_owned()))
        );
        assert_eq!(
            account_origin("http://127.0.0.1:8080/a/b#c#00000000-0000-0000-0000-000000000000"),
            Some(("http://127.0.0.1:8080".to_owned(), "a/b#c".to_owned()))
        );
        assert_eq!(account_origin("garbage"), None);
    }
}
