//! The vault: one SQLite file (`<data dir>/passwords.vault`, `journal_mode=DELETE`) whose rows
//! have every personal field (host, username, password, notes, TOTP) sealed with AES-256-GCM,
//! a random 96-bit nonce per write and AAD = vault id + row id + column name. Locking drops
//! the key and the decrypted rows. Secrets use `secrecy`/`zeroize` and have no Debug/Display.
//!
//! Storage layout: `meta(key, value)` holds the format version, vault id, key-check value and
//! the recovery-wrapped key; `logins` and `exclusions` hold sealed columns (`nonce || sealed`).
//! Only the timestamps are plain. Hosts are encrypted, so lookups decrypt and filter in memory.

use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

use crate::origin::{MatchTier, Origin, match_tier};
use crate::{Error, Result, random_bytes};

/// A saved login. `Debug` is deliberately not derived: it holds secrets.
#[derive(Clone)]
pub struct Login {
    pub id: uuid::Uuid,
    /// Where it was saved, as an origin string ("https://example.com").
    pub origin: String,
    pub username: String,
    pub password: SecretString,
    pub notes: String,
    /// An `otpauth://` URI or a base32 secret, if the login has 2FA.
    pub totp: Option<SecretString>,
    /// Unix seconds.
    pub created: i64,
    pub updated: i64,
}

impl Login {
    /// A new login with a fresh id and both timestamps set to now.
    pub fn new(origin: &str, username: &str, password: &str) -> Login {
        let now = now();
        Login {
            id: uuid::Uuid::new_v4(),
            origin: origin.to_owned(),
            username: username.to_owned(),
            password: SecretString::from(password.to_owned()),
            notes: String::new(),
            totp: None,
            created: now,
            updated: now,
        }
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The plain header stored in the vault file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultHeader {
    /// Bumped on every on-disk format change; a newer file than this build knows is refused.
    pub format_version: u32,
    pub vault_id: uuid::Uuid,
    /// A known value sealed with the vault key: a wrong key fails to open it and is never used.
    pub key_check: Vec<u8>,
    /// The vault key wrapped by the recovery code (see `recovery`).
    pub recovery_wrapped_key: Vec<u8>,
}

pub const FORMAT_VERSION: u32 = 1;

/// The four states of (vault file, Keychain key). Only `Fresh` and `KeyOnly` may make a key;
/// `NeedsRecovery` never creates one and asks for the recovery code instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    /// No vault, no key: create both (and show the recovery code).
    Fresh,
    /// Vault and key: unlock.
    Unlock,
    /// Vault but no key: ask for the recovery code. Never create a new key.
    NeedsRecovery,
    /// Key but no vault: start a fresh vault with the existing key.
    KeyOnly,
}

impl KeyState {
    pub fn from_presence(vault_exists: bool, key_exists: bool) -> KeyState {
        match (vault_exists, key_exists) {
            (false, false) => KeyState::Fresh,
            (true, true) => KeyState::Unlock,
            (true, false) => KeyState::NeedsRecovery,
            (false, true) => KeyState::KeyOnly,
        }
    }

    /// Looks at the vault file and the key store. The key store is only read, never written.
    pub fn detect(vault: &Path, keys: &dyn crate::keystore::VaultKeyStore) -> Result<KeyState> {
        Ok(KeyState::from_presence(
            vault.exists(),
            keys.load()?.is_some(),
        ))
    }

    /// May a new key be generated in this state? Only when no vault exists.
    pub fn may_create_key(self) -> bool {
        matches!(self, KeyState::Fresh | KeyState::KeyOnly)
    }
}

const KEY_CHECK_PLAIN: &[u8] = b"onyx-vault-key-check-v1";

fn aad(vault_id: &uuid::Uuid, row: &str, column: &str) -> Vec<u8> {
    let mut a = vault_id.as_bytes().to_vec();
    a.extend_from_slice(row.as_bytes());
    a.extend_from_slice(column.as_bytes());
    a
}

fn seal(
    key: &[u8; 32],
    vid: &uuid::Uuid,
    row: &str,
    column: &str,
    plain: &[u8],
) -> Result<Vec<u8>> {
    let mut nonce = [0u8; 12];
    random_bytes(&mut nonce)?;
    let ct = Aes256Gcm::new_from_slice(key)
        .map_err(|_| Error::Storage)?
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plain,
                aad: &aad(vid, row, column),
            },
        )
        .map_err(|_| Error::Storage)?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    Ok(out)
}

fn unseal(
    key: &[u8; 32],
    vid: &uuid::Uuid,
    row: &str,
    column: &str,
    blob: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    if blob.len() < 12 + 16 {
        return Err(Error::Corrupt);
    }
    let (nonce, ct) = blob.split_at(12);
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| Error::Storage)?
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ct,
                aad: &aad(vid, row, column),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| Error::Corrupt)
}

fn unseal_string(
    key: &[u8; 32],
    vid: &uuid::Uuid,
    row: &str,
    column: &str,
    blob: &[u8],
) -> Result<String> {
    String::from_utf8(unseal(key, vid, row, column, blob)?.to_vec()).map_err(|_| Error::Corrupt)
}

fn db<T>(r: rusqlite::Result<T>) -> Result<T> {
    r.map_err(|_| Error::Storage)
}

const SCHEMA: &str = "
    CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);
    CREATE TABLE logins (
        id TEXT PRIMARY KEY, origin BLOB NOT NULL, username BLOB NOT NULL, password BLOB NOT NULL,
        notes BLOB NOT NULL, totp BLOB, created INTEGER NOT NULL, updated INTEGER NOT NULL);
    CREATE TABLE exclusions (id TEXT PRIMARY KEY, origin BLOB NOT NULL);";

fn meta_get(conn: &Connection, key: &str) -> Result<Option<Vec<u8>>> {
    db(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional())
}

fn meta_set(conn: &Connection, key: &str, value: &[u8]) -> Result<()> {
    db(conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
        params![key, value],
    ))
    .map(|_| ())
}

#[cfg(unix)]
fn private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}
#[cfg(not(unix))]
fn private(_: &Path) {}

fn connect(path: &Path, flags: OpenFlags) -> Result<Connection> {
    let conn = db(Connection::open_with_flags(path, flags))?;
    // No WAL: a single file that is whole after every commit.
    db(conn.query_row("PRAGMA journal_mode = DELETE", [], |r| {
        r.get::<_, String>(0)
    }))?;
    Ok(conn)
}

/// An open vault. Holds the key until dropped; has no Debug.
pub struct Vault {
    conn: Connection,
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    header: VaultHeader,
}

/// Writes a new empty vault file at `path` (which must not exist).
fn init_file(
    path: &Path,
    key: &[u8; 32],
    vid: &uuid::Uuid,
    recovery: &[u8],
) -> Result<(Connection, VaultHeader)> {
    let conn = connect(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    private(path);
    let key_check = seal(key, vid, "header", "key_check", KEY_CHECK_PLAIN)?;
    db(conn.execute_batch(SCHEMA))?;
    meta_set(&conn, "format_version", &FORMAT_VERSION.to_le_bytes())?;
    meta_set(&conn, "vault_id", vid.as_bytes())?;
    meta_set(&conn, "key_check", &key_check)?;
    meta_set(&conn, "recovery_wrapped_key", recovery)?;
    let header = VaultHeader {
        format_version: FORMAT_VERSION,
        vault_id: *vid,
        key_check,
        recovery_wrapped_key: recovery.to_vec(),
    };
    Ok((conn, header))
}

fn insert_login(conn: &Connection, key: &[u8; 32], vid: &uuid::Uuid, l: &Login) -> Result<()> {
    let id = l.id.to_string();
    let s = |col: &str, v: &str| seal(key, vid, &id, col, v.as_bytes());
    let totp = l
        .totp
        .as_ref()
        .map(|t| s("totp", t.expose_secret()))
        .transpose()?;
    db(conn.execute(
        "INSERT INTO logins (id, origin, username, password, notes, totp, created, updated) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![id, s("origin", &l.origin)?, s("username", &l.username)?, s("password", l.password.expose_secret())?, s("notes", &l.notes)?, totp, l.created, l.updated],
    ))?;
    Ok(())
}

fn read_logins(conn: &Connection, key: &[u8; 32], vid: &uuid::Uuid) -> Result<Vec<Login>> {
    type Raw = (
        String,
        Vec<u8>,
        Vec<u8>,
        Vec<u8>,
        Vec<u8>,
        Option<Vec<u8>>,
        i64,
        i64,
    );
    let mut st = db(conn.prepare("SELECT id, origin, username, password, notes, totp, created, updated FROM logins ORDER BY rowid"))?;
    let raws: Vec<Raw> = db(db(st.query_map([], |r| {
        Ok((
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
            r.get(6)?,
            r.get(7)?,
        ))
    }))?
    .collect())?;
    raws.into_iter()
        .map(|(id, o, u, p, n, t, created, updated)| {
            let uuid = id.parse().map_err(|_| Error::Corrupt)?;
            Ok(Login {
                id: uuid,
                origin: unseal_string(key, vid, &id, "origin", &o)?,
                username: unseal_string(key, vid, &id, "username", &u)?,
                password: SecretString::from(unseal_string(key, vid, &id, "password", &p)?),
                notes: unseal_string(key, vid, &id, "notes", &n)?,
                totp: t
                    .map(|t| unseal_string(key, vid, &id, "totp", &t).map(SecretString::from))
                    .transpose()?,
                created,
                updated,
            })
        })
        .collect()
}

fn read_exclusions(
    conn: &Connection,
    key: &[u8; 32],
    vid: &uuid::Uuid,
) -> Result<Vec<(String, String)>> {
    let mut st = db(conn.prepare("SELECT id, origin FROM exclusions ORDER BY id"))?;
    let raws: Vec<(String, Vec<u8>)> =
        db(db(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))))?.collect())?;
    raws.into_iter()
        .map(|(id, o)| Ok((unseal_string(key, vid, &id, "origin", &o)?, id)))
        .collect()
}

impl Vault {
    pub fn header(&self) -> &VaultHeader {
        &self.header
    }

    /// Creates a new vault at `path` (which must not exist) sealed with `key`.
    /// `recovery_wrapped_key` is `recovery::wrap(key, code)`.
    pub fn create(path: &Path, key: &[u8; 32], recovery_wrapped_key: &[u8]) -> Result<Vault> {
        if path.exists() {
            return Err(Error::Invalid("a vault already exists"));
        }
        let vid = uuid::Uuid::new_v4();
        let (conn, header) = match init_file(path, key, &vid, recovery_wrapped_key) {
            Ok(x) => x,
            Err(e) => {
                let _ = std::fs::remove_file(path);
                return Err(e);
            }
        };
        Ok(Vault {
            conn,
            path: path.to_owned(),
            key: Zeroizing::new(*key),
            header,
        })
    }

    /// Opens `path` with `key`. A key that does not match the key-check value is `WrongKey`
    /// and is never used on a row; a file newer than this build is refused; altered data is
    /// `Corrupt`, never a panic. An older format is backed up, then migrated.
    pub fn open(path: &Path, key: &[u8; 32]) -> Result<Vault> {
        let conn = connect(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let need = |k: &str| {
            meta_get(&conn, k)
                .map_err(|_| Error::Corrupt)?
                .ok_or(Error::Corrupt)
        };
        let version = u32::from_le_bytes(
            need("format_version")?
                .try_into()
                .map_err(|_| Error::Corrupt)?,
        );
        if version > FORMAT_VERSION {
            return Err(Error::Invalid("this vault was made by a newer Onyx"));
        }
        let vault_id = uuid::Uuid::from_slice(&need("vault_id")?).map_err(|_| Error::Corrupt)?;
        let key_check = need("key_check")?;
        let recovery_wrapped_key = need("recovery_wrapped_key")?;
        match unseal(key, &vault_id, "header", "key_check", &key_check) {
            Ok(p) if p.as_slice() == KEY_CHECK_PLAIN => {}
            _ => return Err(Error::WrongKey),
        }
        let mut v = Vault {
            conn,
            path: path.to_owned(),
            key: Zeroizing::new(*key),
            header: VaultHeader {
                format_version: version,
                vault_id,
                key_check,
                recovery_wrapped_key,
            },
        };
        if version < FORMAT_VERSION {
            v.migrate()?;
        }
        Ok(v)
    }

    /// The recovery-wrapped key of the vault at `path`, read without the vault key: the
    /// recovery path needs it before any key exists. Nothing in the file is decrypted.
    pub fn read_recovery_wrapped_key(path: &Path) -> Result<Vec<u8>> {
        let conn = connect(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        meta_get(&conn, "recovery_wrapped_key")
            .map_err(|_| Error::Corrupt)?
            .ok_or(Error::Corrupt)
    }

    /// Copies the vault file to `<path>.bak-v<version>` before a migration.
    fn backup(&self) -> Result<()> {
        let mut name = self.path.clone().into_os_string();
        name.push(format!(".bak-v{}", self.header.format_version));
        std::fs::copy(&self.path, PathBuf::from(name)).map_err(|_| Error::Storage)?;
        Ok(())
    }

    fn migrate(&mut self) -> Result<()> {
        self.backup()?;
        // One arm per format step, each `from -> from + 1`. None exist yet: 1 is the first format.
        meta_set(&self.conn, "format_version", &FORMAT_VERSION.to_le_bytes())?;
        self.header.format_version = FORMAT_VERSION;
        Ok(())
    }

    fn vid(&self) -> uuid::Uuid {
        self.header.vault_id
    }

    /// Every login, decrypted, oldest first.
    pub fn logins(&self) -> Result<Vec<Login>> {
        read_logins(&self.conn, &self.key, &self.vid())
    }

    pub fn add_login(&self, login: &Login) -> Result<()> {
        insert_login(&self.conn, &self.key, &self.vid(), login)
    }

    /// Replaces everything but the id and creation time; `updated` becomes now.
    pub fn update_login(&self, login: &Login) -> Result<()> {
        let id = login.id.to_string();
        let s = |col: &str, v: &str| seal(&self.key, &self.vid(), &id, col, v.as_bytes());
        let totp = login
            .totp
            .as_ref()
            .map(|t| s("totp", t.expose_secret()))
            .transpose()?;
        let n = db(self.conn.execute(
            "UPDATE logins SET origin=?2, username=?3, password=?4, notes=?5, totp=?6, updated=?7 WHERE id=?1",
            params![id, s("origin", &login.origin)?, s("username", &login.username)?, s("password", login.password.expose_secret())?, s("notes", &login.notes)?, totp, now()],
        ))?;
        if n == 0 {
            Err(Error::Invalid("no such login"))
        } else {
            Ok(())
        }
    }

    pub fn delete_login(&self, id: uuid::Uuid) -> Result<()> {
        let n = db(self
            .conn
            .execute("DELETE FROM logins WHERE id = ?1", [id.to_string()]))?;
        if n == 0 {
            Err(Error::Invalid("no such login"))
        } else {
            Ok(())
        }
    }

    /// The logins for a page, best match first (Exact before SameSite, then oldest first).
    /// Several accounts on one site all come back.
    pub fn find_by_origin(&self, page: &Origin) -> Result<Vec<(Login, MatchTier)>> {
        let mut out: Vec<(Login, MatchTier)> = self
            .logins()?
            .into_iter()
            .filter_map(|l| {
                let saved = Origin::parse(&l.origin).ok()?;
                let t = match_tier(&saved, page)?;
                Some((l, t))
            })
            .collect();
        out.sort_by_key(|(_, t)| *t);
        Ok(out)
    }

    /// Marks a site "never save" (exact origin). Adding twice is fine.
    pub fn add_exclusion(&self, origin: &Origin) -> Result<()> {
        if self.is_excluded(origin)? {
            return Ok(());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let blob = seal(
            &self.key,
            &self.vid(),
            &id,
            "origin",
            origin.to_string().as_bytes(),
        )?;
        db(self.conn.execute(
            "INSERT INTO exclusions (id, origin) VALUES (?1, ?2)",
            params![id, blob],
        ))?;
        Ok(())
    }

    pub fn remove_exclusion(&self, origin: &Origin) -> Result<()> {
        let want = origin.to_string();
        for (o, id) in read_exclusions(&self.conn, &self.key, &self.vid())? {
            if o == want {
                db(self
                    .conn
                    .execute("DELETE FROM exclusions WHERE id = ?1", [id]))?;
            }
        }
        Ok(())
    }

    pub fn is_excluded(&self, origin: &Origin) -> Result<bool> {
        let want = origin.to_string();
        Ok(read_exclusions(&self.conn, &self.key, &self.vid())?
            .iter()
            .any(|(o, _)| *o == want))
    }

    /// The "never save" sites as origin strings.
    pub fn exclusions(&self) -> Result<Vec<String>> {
        Ok(read_exclusions(&self.conn, &self.key, &self.vid())?
            .into_iter()
            .map(|(o, _)| o)
            .collect())
    }

    /// Replaces the recovery-wrapped key (after the user makes a new recovery code).
    pub fn set_recovery_wrapped_key(&mut self, wrapped: &[u8]) -> Result<()> {
        meta_set(&self.conn, "recovery_wrapped_key", wrapped)?;
        self.header.recovery_wrapped_key = wrapped.to_vec();
        Ok(())
    }

    /// Re-encrypts everything under `new_key` into a temp file next to the vault, then swaps
    /// it in with an atomic rename. On any failure the old vault is untouched. The caller
    /// stores `new_key` in the key store only after this returns Ok, and passes the matching
    /// `recovery::wrap(new_key, code)`.
    pub fn rekey(&mut self, new_key: &[u8; 32], new_recovery_wrapped_key: &[u8]) -> Result<()> {
        let vid = self.vid();
        let logins = self.logins()?;
        let exclusions = read_exclusions(&self.conn, &self.key, &vid)?;
        let mut tmp_name = self.path.clone().into_os_string();
        tmp_name.push(".rekey.tmp");
        let tmp = PathBuf::from(tmp_name);
        let _ = std::fs::remove_file(&tmp);
        let build = || -> Result<VaultHeader> {
            let (conn, header) = init_file(&tmp, new_key, &vid, new_recovery_wrapped_key)?;
            db(conn.execute_batch("BEGIN"))?;
            for l in &logins {
                insert_login(&conn, new_key, &vid, l)?;
            }
            for (origin, _) in &exclusions {
                let id = uuid::Uuid::new_v4().to_string();
                let blob = seal(new_key, &vid, &id, "origin", origin.as_bytes())?;
                db(conn.execute(
                    "INSERT INTO exclusions (id, origin) VALUES (?1, ?2)",
                    params![id, blob],
                ))?;
            }
            db(conn.execute_batch("COMMIT"))?;
            Ok(header)
        };
        let header = match build() {
            Ok(h) => h,
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        };
        if std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::Storage);
        }
        self.conn = connect(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        self.key = Zeroizing::new(*new_key);
        self.header = header;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keystore::{MemoryKeyStore, VaultKeyStore};
    use secrecy::ExposeSecret;

    fn tmp() -> tempdir::T {
        tempdir::T::new()
    }

    // A tiny temp-dir helper so the crate needs no extra dev-dependency.
    mod tempdir {
        pub struct T(pub std::path::PathBuf);
        impl T {
            pub fn new() -> T {
                let p = std::env::temp_dir().join(format!("onyx-pw-test-{}", uuid::Uuid::new_v4()));
                std::fs::create_dir_all(&p).unwrap();
                T(p)
            }
            pub fn file(&self) -> std::path::PathBuf {
                self.0.join("passwords.vault")
            }
        }
        impl Drop for T {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    const K1: [u8; 32] = [1; 32];
    const K2: [u8; 32] = [2; 32];

    fn o(u: &str) -> Origin {
        Origin::parse(u).unwrap()
    }

    #[test]
    fn four_key_states() {
        assert_eq!(KeyState::from_presence(false, false), KeyState::Fresh);
        assert_eq!(KeyState::from_presence(true, true), KeyState::Unlock);
        assert_eq!(
            KeyState::from_presence(true, false),
            KeyState::NeedsRecovery
        );
        assert_eq!(KeyState::from_presence(false, true), KeyState::KeyOnly);
        assert!(KeyState::Fresh.may_create_key() && KeyState::KeyOnly.may_create_key());
        assert!(!KeyState::NeedsRecovery.may_create_key() && !KeyState::Unlock.may_create_key());
    }

    #[test]
    fn detect_reads_but_never_writes_the_key_store() {
        let d = tmp();
        let keys = MemoryKeyStore::default();
        assert_eq!(KeyState::detect(&d.file(), &keys).unwrap(), KeyState::Fresh);
        Vault::create(&d.file(), &K1, b"r").unwrap();
        assert_eq!(
            KeyState::detect(&d.file(), &keys).unwrap(),
            KeyState::NeedsRecovery
        );
        assert_eq!(keys.load().unwrap(), None);
    }

    #[test]
    fn create_open_crud_round_trip() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"wrapped").unwrap();
        assert_eq!(v.header().format_version, FORMAT_VERSION);
        let mut a = Login::new("https://example.com", "me", "pw-a");
        a.notes = "note".into();
        a.totp = Some(SecretString::from("JBSWY3DPEHPK3PXP".to_owned()));
        v.add_login(&a).unwrap();
        let b = Login::new("https://example.com", "other", "pw-b");
        v.add_login(&b).unwrap();
        drop(v);

        let mut v = Vault::open(&d.file(), &K1).unwrap();
        assert_eq!(v.header().recovery_wrapped_key, b"wrapped");
        let all = v.logins().unwrap();
        assert_eq!(all.len(), 2);
        let got = all.iter().find(|l| l.id == a.id).unwrap();
        assert_eq!(
            (
                got.username.as_str(),
                got.password.expose_secret(),
                got.notes.as_str()
            ),
            ("me", "pw-a", "note")
        );
        assert_eq!(
            got.totp.as_ref().unwrap().expose_secret(),
            "JBSWY3DPEHPK3PXP"
        );

        let mut edit = got.clone();
        edit.password = SecretString::from("new".to_owned());
        edit.totp = None;
        v.update_login(&edit).unwrap();
        let again = v
            .logins()
            .unwrap()
            .into_iter()
            .find(|l| l.id == a.id)
            .unwrap();
        assert_eq!(again.password.expose_secret(), "new");
        assert!(again.totp.is_none());
        assert_eq!(again.created, a.created);

        v.delete_login(b.id).unwrap();
        assert_eq!(v.logins().unwrap().len(), 1);
        assert!(v.delete_login(b.id).is_err());
        assert!(v.update_login(&b).is_err());
        v.set_recovery_wrapped_key(b"w2").unwrap();
        assert_eq!(
            Vault::open(&d.file(), &K1)
                .unwrap()
                .header()
                .recovery_wrapped_key,
            b"w2"
        );
    }

    #[test]
    fn create_refuses_existing_and_wrong_key_is_detected() {
        let d = tmp();
        Vault::create(&d.file(), &K1, b"r").unwrap();
        assert!(Vault::create(&d.file(), &K2, b"r").is_err());
        assert!(matches!(Vault::open(&d.file(), &K2), Err(Error::WrongKey)));
        assert!(Vault::open(&d.file(), &K1).is_ok());
    }

    #[test]
    fn nothing_readable_on_disk_and_file_is_single_and_private() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.add_login(&Login::new(
            "https://secret-host.example",
            "alice-the-user",
            "hunter2-pw",
        ))
        .unwrap();
        drop(v);
        let raw = std::fs::read(d.file()).unwrap();
        for needle in [&b"secret-host"[..], b"alice-the-user", b"hunter2-pw"] {
            assert!(!raw.windows(needle.len()).any(|w| w == needle));
        }
        let names: Vec<_> = std::fs::read_dir(&d.0)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no journal or wal left: {names:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(d.file()).unwrap().permissions().mode() & 0o077,
                0
            );
        }
    }

    #[test]
    fn nonces_are_fresh_per_write() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        let l = Login::new("https://a.test", "u", "same");
        v.add_login(&l).unwrap();
        let before: Vec<u8> = v
            .conn
            .query_row("SELECT password FROM logins", [], |r| r.get(0))
            .unwrap();
        v.update_login(&l).unwrap();
        let after: Vec<u8> = v
            .conn
            .query_row("SELECT password FROM logins", [], |r| r.get(0))
            .unwrap();
        assert_ne!(before[..12], after[..12]);
        assert_ne!(before, after);
    }

    #[test]
    fn tampering_is_an_error_never_a_panic() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        let (a, b) = (
            Login::new("https://a.test", "u", "pa"),
            Login::new("https://b.test", "u", "pb"),
        );
        v.add_login(&a).unwrap();
        v.add_login(&b).unwrap();
        // 1. flip a byte of a sealed column
        let mut blob: Vec<u8> = v
            .conn
            .query_row(
                "SELECT password FROM logins WHERE id=?1",
                [a.id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        blob[20] ^= 1;
        v.conn
            .execute(
                "UPDATE logins SET password = ?1 WHERE id = ?2",
                params![blob, a.id.to_string()],
            )
            .unwrap();
        assert_eq!(v.logins().err(), Some(Error::Corrupt));
        drop(v);
        assert!(Vault::open(&d.file(), &K1).unwrap().logins().is_err());

        // 2. swap sealed blobs between rows (AAD binds row id)
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.add_login(&a).unwrap();
        v.add_login(&b).unwrap();
        let pa: Vec<u8> = v
            .conn
            .query_row(
                "SELECT password FROM logins WHERE id=?1",
                [a.id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        v.conn
            .execute(
                "UPDATE logins SET password = ?1 WHERE id = ?2",
                params![pa, b.id.to_string()],
            )
            .unwrap();
        assert_eq!(v.logins().err(), Some(Error::Corrupt));

        // 3. swap a column inside one row (AAD binds the column name)
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.add_login(&a).unwrap();
        v.conn
            .execute("UPDATE logins SET username = password", [])
            .unwrap();
        assert_eq!(v.logins().err(), Some(Error::Corrupt));

        // 4. truncated blob, garbage file, tampered key check, missing meta
        v.conn
            .execute("UPDATE logins SET username = x'0102'", [])
            .unwrap();
        assert_eq!(v.logins().err(), Some(Error::Corrupt));
        std::fs::write(
            d.file(),
            b"this is not a database at all, not even close........",
        )
        .unwrap();
        assert!(Vault::open(&d.file(), &K1).is_err());
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.conn
            .execute("UPDATE meta SET value = x'00' WHERE key = 'key_check'", [])
            .unwrap();
        drop(v);
        assert!(matches!(Vault::open(&d.file(), &K1), Err(Error::WrongKey)));
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.conn
            .execute("DELETE FROM meta WHERE key = 'vault_id'", [])
            .unwrap();
        drop(v);
        assert!(matches!(Vault::open(&d.file(), &K1), Err(Error::Corrupt)));
    }

    #[test]
    fn newer_format_is_refused_and_older_is_backed_up_then_migrated() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.add_login(&Login::new("https://a.test", "u", "p"))
            .unwrap();
        meta_set(
            &v.conn,
            "format_version",
            &(FORMAT_VERSION + 1).to_le_bytes(),
        )
        .unwrap();
        drop(v);
        assert!(matches!(
            Vault::open(&d.file(), &K1),
            Err(Error::Invalid(_))
        ));

        let conn = Connection::open(d.file()).unwrap();
        meta_set(&conn, "format_version", &0u32.to_le_bytes()).unwrap();
        drop(conn);
        let v = Vault::open(&d.file(), &K1).unwrap();
        assert_eq!(v.header().format_version, FORMAT_VERSION);
        assert_eq!(v.logins().unwrap().len(), 1);
        let bak = d.0.join("passwords.vault.bak-v0");
        assert!(bak.exists());
        // the backup is the pre-migration file: it still says version 0
        let c = Connection::open(&bak).unwrap();
        assert_eq!(
            meta_get(&c, "format_version").unwrap().unwrap(),
            0u32.to_le_bytes()
        );
    }

    #[test]
    fn find_by_origin_tiers_and_multiple_accounts() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        for (u, n) in [
            ("https://example.com", "main"),
            ("https://example.com", "work"),
            ("https://login.example.com", "sso"),
            ("http://example.com", "plain"),
            ("https://other.test", "x"),
        ] {
            v.add_login(&Login::new(u, n, "p")).unwrap();
        }
        let r = v.find_by_origin(&o("https://example.com/a")).unwrap();
        let names: Vec<_> = r.iter().map(|(l, t)| (l.username.as_str(), *t)).collect();
        assert_eq!(
            names,
            [
                ("main", MatchTier::Exact),
                ("work", MatchTier::Exact),
                ("sso", MatchTier::SameSite)
            ]
        );
        assert!(
            v.find_by_origin(&o("https://nope.test"))
                .unwrap()
                .is_empty()
        );
        let r = v.find_by_origin(&o("https://www.example.com")).unwrap();
        assert_eq!(r.len(), 3);
        assert!(r.iter().all(|(_, t)| *t == MatchTier::SameSite));
    }

    #[test]
    fn exclusions_live_in_the_vault() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        let a = o("https://never.test");
        assert!(!v.is_excluded(&a).unwrap());
        v.add_exclusion(&a).unwrap();
        v.add_exclusion(&a).unwrap();
        assert_eq!(v.exclusions().unwrap(), ["https://never.test"]);
        assert!(!v.is_excluded(&o("https://sub.never.test")).unwrap());
        drop(v);
        let v = Vault::open(&d.file(), &K1).unwrap();
        assert!(v.is_excluded(&a).unwrap());
        v.remove_exclusion(&a).unwrap();
        assert!(v.exclusions().unwrap().is_empty());
        let raw = std::fs::read(d.file()).unwrap();
        assert!(!raw.windows(10).any(|w| w == b"never.test"));
    }

    #[test]
    fn rekey_reencrypts_and_swaps_atomically() {
        let d = tmp();
        let mut v = Vault::create(&d.file(), &K1, b"old").unwrap();
        v.add_login(&Login::new("https://a.test", "u", "pw"))
            .unwrap();
        v.add_exclusion(&o("https://never.test")).unwrap();
        let id = v.header().vault_id;
        v.rekey(&K2, b"new").unwrap();
        assert_eq!(v.logins().unwrap()[0].password.expose_secret(), "pw");
        assert_eq!(v.header().recovery_wrapped_key, b"new");
        assert_eq!(v.header().vault_id, id);
        v.add_login(&Login::new("https://b.test", "u", "pw2"))
            .unwrap();
        drop(v);
        assert!(matches!(Vault::open(&d.file(), &K1), Err(Error::WrongKey)));
        let v = Vault::open(&d.file(), &K2).unwrap();
        assert_eq!(v.logins().unwrap().len(), 2);
        assert!(v.is_excluded(&o("https://never.test")).unwrap());
        let names: Vec<_> = std::fs::read_dir(&d.0).unwrap().collect();
        assert_eq!(names.len(), 1, "temp file is gone");
    }

    #[test]
    fn failed_rekey_leaves_the_old_vault_intact() {
        let d = tmp();
        let mut v = Vault::create(&d.file(), &K1, b"old").unwrap();
        v.add_login(&Login::new("https://a.test", "u", "pw"))
            .unwrap();
        // a directory squatting on the temp name makes the build fail
        std::fs::create_dir(d.0.join("passwords.vault.rekey.tmp")).unwrap();
        assert!(v.rekey(&K2, b"new").is_err());
        assert_eq!(v.logins().unwrap().len(), 1);
        drop(v);
        assert!(Vault::open(&d.file(), &K1).is_ok());
    }

    #[test]
    fn full_flow_with_recovery_code() {
        let d = tmp();
        let code = crate::recovery::generate().unwrap();
        let wrapped = crate::recovery::wrap(&K1, &code).unwrap();
        let v = Vault::create(&d.file(), &K1, &wrapped).unwrap();
        v.add_login(&Login::new("https://a.test", "u", "pw"))
            .unwrap();
        let wrapped = v.header().recovery_wrapped_key.clone();
        drop(v);
        // keychain lost: recover the key from the header and the code
        let key = crate::recovery::unwrap(&wrapped, &code).unwrap();
        assert_eq!(
            Vault::open(&d.file(), &key)
                .unwrap()
                .logins()
                .unwrap()
                .len(),
            1
        );
    }
}
