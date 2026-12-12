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
use hmac::{Hmac, Mac};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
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

/// Length-prefixed `[table, vault id, row, column]`: a sealed value only opens in the exact
/// place it was written, and the parts cannot run together.
fn aad(table: &str, vault_id: &uuid::Uuid, row: &str, column: &str) -> Vec<u8> {
    let mut a = Vec::new();
    for part in [
        table.as_bytes(),
        vault_id.as_bytes(),
        row.as_bytes(),
        column.as_bytes(),
    ] {
        a.extend_from_slice(&(part.len() as u32).to_le_bytes());
        a.extend_from_slice(part);
    }
    a
}

fn seal(
    key: &[u8; 32],
    vid: &uuid::Uuid,
    table: &str,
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
                aad: &aad(table, vid, row, column),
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
    table: &str,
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
                aad: &aad(table, vid, row, column),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| Error::Corrupt)
}

fn unseal_string(
    key: &[u8; 32],
    vid: &uuid::Uuid,
    table: &str,
    row: &str,
    column: &str,
    blob: &[u8],
) -> Result<String> {
    let mut plain = unseal(key, vid, table, row, column, blob)?;
    // Moves the buffer out: no second copy of the secret is left behind.
    String::from_utf8(std::mem::take(&mut *plain)).map_err(|_| Error::Corrupt)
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
    // Deleted and replaced rows are overwritten with zeros, not left in free pages.
    db(conn.execute_batch("PRAGMA secure_delete = ON"))?;
    Ok(conn)
}

/// Appends a length-prefixed field to a hash.
fn put(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u32).to_le_bytes());
    h.update(b);
}

/// A digest of every sealed row (ids, sealed blobs, timestamps), sorted by id. Changing,
/// swapping, adding or dropping a row changes it.
fn row_digest(conn: &Connection) -> Result<[u8; 32]> {
    let mut h = Sha256::new();
    let mut st = db(conn.prepare(
        "SELECT id, origin, username, password, notes, totp, created, updated FROM logins ORDER BY id",
    ))?;
    let mut rows = db(st.query([]))?;
    while let Some(r) = db(rows.next())? {
        put(&mut h, b"L");
        put(&mut h, db(r.get::<_, String>(0))?.as_bytes());
        for i in 1..=4 {
            put(&mut h, &db(r.get::<_, Vec<u8>>(i))?);
        }
        match db(r.get::<_, Option<Vec<u8>>>(5))? {
            Some(t) => {
                put(&mut h, b"1");
                put(&mut h, &t);
            }
            None => put(&mut h, b"0"),
        }
        put(&mut h, &db(r.get::<_, i64>(6))?.to_le_bytes());
        put(&mut h, &db(r.get::<_, i64>(7))?.to_le_bytes());
    }
    let mut st = db(conn.prepare("SELECT id, origin FROM exclusions ORDER BY id"))?;
    let mut rows = db(st.query([]))?;
    while let Some(r) = db(rows.next())? {
        put(&mut h, b"E");
        put(&mut h, db(r.get::<_, String>(0))?.as_bytes());
        put(&mut h, &db(r.get::<_, Vec<u8>>(1))?);
    }
    Ok(h.finalize().into())
}

/// The header MAC: HMAC-SHA256, keyed by a key derived from the vault key, over the format
/// version, vault id, recovery blob and the row digest. It catches an edited header (a forced
/// format downgrade, a swapped recovery blob) and mixed, replaced, added or dropped rows.
/// It cannot catch a rollback of the whole file to an older consistent state: that needs state
/// outside the file (a counter in the Keychain), which this format does not have.
fn header_mac(
    key: &[u8; 32],
    version: u32,
    vid: &uuid::Uuid,
    recovery: &[u8],
    digest: &[u8; 32],
) -> Result<Hmac<Sha256>> {
    let mut kdf = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::Storage)?;
    kdf.update(b"onyx-vault-header-mac-v1");
    let mac_key = Zeroizing::new(<[u8; 32]>::from(kdf.finalize().into_bytes()));
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&*mac_key).map_err(|_| Error::Storage)?;
    m.update(&version.to_le_bytes());
    m.update(vid.as_bytes());
    m.update(&(recovery.len() as u32).to_le_bytes());
    m.update(recovery);
    m.update(digest);
    Ok(m)
}

fn write_mac(
    conn: &Connection,
    key: &[u8; 32],
    version: u32,
    vid: &uuid::Uuid,
    recovery: &[u8],
) -> Result<()> {
    let m = header_mac(key, version, vid, recovery, &row_digest(conn)?)?;
    meta_set(conn, "mac", &m.finalize().into_bytes())
}

fn check_mac(
    conn: &Connection,
    key: &[u8; 32],
    version: u32,
    vid: &uuid::Uuid,
    recovery: &[u8],
) -> Result<()> {
    let stored = meta_get(conn, "mac")?.ok_or(Error::Corrupt)?;
    header_mac(key, version, vid, recovery, &row_digest(conn)?)?
        .verify_slice(&stored)
        .map_err(|_| Error::Corrupt)
}

fn sync_file(p: &Path) -> Result<()> {
    std::fs::File::open(p)
        .and_then(|f| f.sync_all())
        .map_err(|_| Error::Storage)
}

/// Makes renames in the vault's folder durable.
fn sync_dir(p: &Path) {
    if let Some(d) = p.parent().and_then(|d| std::fs::File::open(d).ok()) {
        let _ = d.sync_all();
    }
}

/// Deletes the `<vault>.bak-v*` copies (made before a migration; kept only until it succeeds).
fn remove_backups(path: &Path) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    let prefix = format!("{name}.bak-v");
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut n = path.as_os_str().to_owned();
    n.push(suffix);
    PathBuf::from(n)
}

/// An open vault. Holds the key until dropped; has no Debug.
pub struct Vault {
    conn: Connection,
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    header: VaultHeader,
    /// Whether each change rewrites the site hints beside the vault (the app turns it on).
    site_hints: bool,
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
    let key_check = seal(key, vid, "meta", "header", "key_check", KEY_CHECK_PLAIN)?;
    db(conn.execute_batch(SCHEMA))?;
    meta_set(&conn, "format_version", &FORMAT_VERSION.to_le_bytes())?;
    meta_set(&conn, "vault_id", vid.as_bytes())?;
    meta_set(&conn, "key_check", &key_check)?;
    meta_set(&conn, "recovery_wrapped_key", recovery)?;
    write_mac(&conn, key, FORMAT_VERSION, vid, recovery)?;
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
    let s = |col: &str, v: &str| seal(key, vid, "logins", &id, col, v.as_bytes());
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

/// The logins whose origin passes `keep`. The origin is decrypted first; every other column of
/// a row that does not pass stays sealed.
fn read_logins(
    conn: &Connection,
    key: &[u8; 32],
    vid: &uuid::Uuid,
    keep: &dyn Fn(&str) -> bool,
) -> Result<Vec<Login>> {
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
    let mut out = Vec::new();
    for (id, o, u, p, n, t, created, updated) in raws {
        let uuid = id.parse().map_err(|_| Error::Corrupt)?;
        let origin = unseal_string(key, vid, "logins", &id, "origin", &o)?;
        if !keep(&origin) {
            continue;
        }
        out.push(Login {
            id: uuid,
            origin,
            username: unseal_string(key, vid, "logins", &id, "username", &u)?,
            password: SecretString::from(unseal_string(key, vid, "logins", &id, "password", &p)?),
            notes: unseal_string(key, vid, "logins", &id, "notes", &n)?,
            totp: t
                .map(|t| unseal_string(key, vid, "logins", &id, "totp", &t).map(SecretString::from))
                .transpose()?,
            created,
            updated,
        });
    }
    Ok(out)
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
        .map(|(id, o)| {
            Ok((
                unseal_string(key, vid, "exclusions", &id, "origin", &o)?,
                id,
            ))
        })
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
            site_hints: false,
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
        match unseal(key, &vault_id, "meta", "header", "key_check", &key_check) {
            Ok(p) if p.as_slice() == KEY_CHECK_PLAIN => {}
            _ => return Err(Error::WrongKey),
        }
        check_mac(&conn, key, version, &vault_id, &recovery_wrapped_key)?;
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
            site_hints: false,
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
        let bak = sibling(&self.path, &format!(".bak-v{}", self.header.format_version));
        std::fs::copy(&self.path, bak).map_err(|_| Error::Storage)?;
        Ok(())
    }

    fn migrate(&mut self) -> Result<()> {
        // One arm per format step, each `from -> from + 1`. None exist yet: 1 is the first format.
        self.migrate_with(|_| Ok(()))
    }

    /// Backs up, runs `steps`, bumps the version and re-signs. The backup is deleted only after
    /// all of that succeeded; a failure leaves it (and the untouched file) in place.
    fn migrate_with(&mut self, steps: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.backup()?;
        steps(self)?;
        let tx = db(self.conn.unchecked_transaction())?;
        meta_set(&self.conn, "format_version", &FORMAT_VERSION.to_le_bytes())?;
        self.header.format_version = FORMAT_VERSION;
        self.sign()?;
        db(tx.commit())?;
        remove_backups(&self.path);
        Ok(())
    }

    /// Re-signs the header MAC over the current rows.
    fn sign(&self) -> Result<()> {
        write_mac(
            &self.conn,
            &self.key,
            self.header.format_version,
            &self.header.vault_id,
            &self.header.recovery_wrapped_key,
        )
    }

    /// Runs a change and re-signs, all in one transaction: the file never holds rows the MAC
    /// does not cover.
    fn write<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let tx = db(self.conn.unchecked_transaction())?;
        let r = f()?;
        self.sign()?;
        db(tx.commit())?;
        if self.site_hints {
            self.refresh_site_hints();
        }
        Ok(r)
    }

    /// Makes every later change also rewrite the site hints (see `site_hints`).
    pub fn keep_site_hints(mut self) -> Vault {
        self.site_hints = true;
        self
    }

    /// Rewrites the outside-the-vault hints of which sites have a login (see `site_hints`).
    pub fn refresh_site_hints(&self) {
        let seen = std::cell::RefCell::new(Vec::new());
        let keep = |o: &str| {
            seen.borrow_mut().push(o.to_owned());
            false
        };
        if read_logins(&self.conn, &self.key, &self.vid(), &keep).is_ok() {
            crate::site_hints::refresh(&self.path, &seen.borrow());
        }
    }

    fn vid(&self) -> uuid::Uuid {
        self.header.vault_id
    }

    /// Every login, decrypted, oldest first.
    pub fn logins(&self) -> Result<Vec<Login>> {
        read_logins(&self.conn, &self.key, &self.vid(), &|_| true)
    }

    pub fn add_login(&self, login: &Login) -> Result<()> {
        self.write(|| insert_login(&self.conn, &self.key, &self.vid(), login))
    }

    /// Replaces everything but the id and creation time; `updated` becomes now.
    pub fn update_login(&self, login: &Login) -> Result<()> {
        let id = login.id.to_string();
        let s = |col: &str, v: &str| seal(&self.key, &self.vid(), "logins", &id, col, v.as_bytes());
        let totp = login
            .totp
            .as_ref()
            .map(|t| s("totp", t.expose_secret()))
            .transpose()?;
        let n = self.write(|| {
            db(self.conn.execute(
                "UPDATE logins SET origin=?2, username=?3, password=?4, notes=?5, totp=?6, updated=?7 WHERE id=?1",
                params![id, s("origin", &login.origin)?, s("username", &login.username)?, s("password", login.password.expose_secret())?, s("notes", &login.notes)?, totp, now()],
            ))
        })?;
        if n == 0 {
            Err(Error::Invalid("no such login"))
        } else {
            Ok(())
        }
    }

    pub fn delete_login(&self, id: uuid::Uuid) -> Result<()> {
        let n = self.write(|| {
            db(self
                .conn
                .execute("DELETE FROM logins WHERE id = ?1", [id.to_string()]))
        })?;
        if n == 0 {
            Err(Error::Invalid("no such login"))
        } else {
            Ok(())
        }
    }

    /// The logins for a page, best match first (Exact before SameSite, then oldest first).
    /// Several accounts on one site all come back. Only matching rows are decrypted past their
    /// origin, so a lookup does not bring every password into memory.
    pub fn find_by_origin(&self, page: &Origin) -> Result<Vec<(Login, MatchTier)>> {
        let tier = |o: &str| {
            Origin::parse(o)
                .ok()
                .and_then(|saved| match_tier(&saved, page))
        };
        let mut out: Vec<(Login, MatchTier)> =
            read_logins(&self.conn, &self.key, &self.vid(), &|o| tier(o).is_some())?
                .into_iter()
                .filter_map(|l| {
                    let t = tier(&l.origin)?;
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
            "exclusions",
            &id,
            "origin",
            origin.to_string().as_bytes(),
        )?;
        self.write(|| {
            db(self.conn.execute(
                "INSERT INTO exclusions (id, origin) VALUES (?1, ?2)",
                params![id, blob],
            ))
        })?;
        Ok(())
    }

    pub fn remove_exclusion(&self, origin: &Origin) -> Result<()> {
        let want = origin.to_string();
        for (o, id) in read_exclusions(&self.conn, &self.key, &self.vid())? {
            if o == want {
                self.write(|| {
                    db(self
                        .conn
                        .execute("DELETE FROM exclusions WHERE id = ?1", [id]))
                })?;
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

    /// Keeps the recovery code itself inside the vault, sealed with the vault key like every
    /// other secret, so "Show recovery code" can display it again. Only the vault key opens it.
    pub fn set_recovery_code(&self, code: &str) -> Result<()> {
        let blob = seal(
            &self.key,
            &self.vid(),
            "meta",
            "header",
            "recovery_code",
            code.as_bytes(),
        )?;
        self.write(|| meta_set(&self.conn, "recovery_code", &blob))
    }

    /// The stored recovery code (None for a vault made before it was kept).
    pub fn recovery_code(&self) -> Result<Option<String>> {
        meta_get(&self.conn, "recovery_code")?
            .map(|b| {
                unseal_string(
                    &self.key,
                    &self.vid(),
                    "meta",
                    "header",
                    "recovery_code",
                    &b,
                )
            })
            .transpose()
    }

    /// Replaces the recovery-wrapped key (after the user makes a new recovery code). The stored
    /// code no longer matches it, so it is dropped: call `set_recovery_code` with the new one.
    pub fn set_recovery_wrapped_key(&mut self, wrapped: &[u8]) -> Result<()> {
        let old = std::mem::replace(&mut self.header.recovery_wrapped_key, wrapped.to_vec());
        let r = self.write(|| {
            db(self
                .conn
                .execute("DELETE FROM meta WHERE key = 'recovery_code'", []))?;
            meta_set(&self.conn, "recovery_wrapped_key", wrapped)
        });
        if r.is_err() {
            self.header.recovery_wrapped_key = old;
        }
        r
    }

    /// Rekey, phase 1. Builds the whole vault under `new_key` in `<path>.rekey.tmp` and fsyncs
    /// it. The live file is not touched, so the disk is never ahead of the key store.
    ///
    /// The caller's order: show and confirm the new recovery code, `rekey_prepare`, store
    /// `new_key` in the key store, then `rekey_commit` (or `rekey_abort` if the key store write
    /// failed). Write nothing to the vault in between. After a crash, `recover_rekey` at
    /// startup finishes or undoes it, whichever matches the key the key store holds.
    pub fn rekey_prepare(
        &self,
        new_key: &[u8; 32],
        new_recovery_wrapped_key: &[u8],
    ) -> Result<RekeyHandle> {
        let vid = self.vid();
        let logins = self.logins()?;
        let exclusions = read_exclusions(&self.conn, &self.key, &vid)?;
        let tmp = sibling(&self.path, ".rekey.tmp");
        let _ = std::fs::remove_file(&tmp);
        let build = || -> Result<VaultHeader> {
            let (conn, header) = init_file(&tmp, new_key, &vid, new_recovery_wrapped_key)?;
            db(conn.execute_batch("BEGIN"))?;
            for l in &logins {
                insert_login(&conn, new_key, &vid, l)?;
            }
            for (origin, _) in &exclusions {
                let id = uuid::Uuid::new_v4().to_string();
                let blob = seal(
                    new_key,
                    &vid,
                    "exclusions",
                    &id,
                    "origin",
                    origin.as_bytes(),
                )?;
                db(conn.execute(
                    "INSERT INTO exclusions (id, origin) VALUES (?1, ?2)",
                    params![id, blob],
                ))?;
            }
            write_mac(
                &conn,
                new_key,
                FORMAT_VERSION,
                &vid,
                new_recovery_wrapped_key,
            )?;
            db(conn.execute_batch("COMMIT"))?;
            drop(conn);
            sync_file(&tmp)?;
            Ok(header)
        };
        match build() {
            Ok(header) => Ok(RekeyHandle {
                tmp,
                old: sibling(&self.path, ".rekey-old"),
                key: Zeroizing::new(*new_key),
                header,
                digest: row_digest(&self.conn)?,
            }),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    /// Rekey, phase 2: call only after the key store holds the new key. Moves the live file to
    /// `<path>.rekey-old`, renames the new one in, reconnects and only then deletes the old file
    /// and any `.bak-v*`. A failure at any step puts the old file back and returns Err.
    pub fn rekey_commit(&mut self, h: RekeyHandle) -> Result<()> {
        if row_digest(&self.conn)? != h.digest {
            let _ = std::fs::remove_file(&h.tmp);
            return Err(Error::Invalid("the vault changed during the rekey"));
        }
        let undo = |path: &Path, h: &RekeyHandle| {
            let _ = std::fs::rename(path, &h.tmp);
            let _ = std::fs::rename(&h.old, path);
        };
        std::fs::rename(&self.path, &h.old).map_err(|_| Error::Storage)?;
        if std::fs::rename(&h.tmp, &self.path).is_err() {
            let _ = std::fs::rename(&h.old, &self.path);
            return Err(Error::Storage);
        }
        sync_dir(&self.path);
        let conn = match connect(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            Ok(c) => c,
            Err(e) => {
                undo(&self.path, &h);
                return Err(e);
            }
        };
        self.conn = conn;
        self.key = h.key;
        self.header = h.header;
        let _ = std::fs::remove_file(&h.old);
        remove_backups(&self.path);
        sync_dir(&self.path);
        Ok(())
    }

    /// Rekey, undo: the key store write failed. Drops the new file; if a failed commit left the
    /// live file missing, puts the old one back.
    pub fn rekey_abort(&mut self, h: RekeyHandle) -> Result<()> {
        let _ = std::fs::remove_file(&h.tmp);
        if !self.path.exists() && h.old.exists() {
            std::fs::rename(&h.old, &self.path).map_err(|_| Error::Storage)?;
        }
        sync_dir(&self.path);
        Ok(())
    }

    /// Startup repair after a crash during a rekey. `key` is what the key store holds now.
    /// Whichever of the live file, `.rekey.tmp` and `.rekey-old` opens with it becomes the live
    /// file and the others are deleted. None opens: Err(WrongKey) and nothing is touched.
    pub fn recover_rekey(path: &Path, key: &[u8; 32]) -> Result<()> {
        let (tmp, old) = (sibling(path, ".rekey.tmp"), sibling(path, ".rekey-old"));
        if !tmp.exists() && !old.exists() {
            return Ok(());
        }
        let opens = |p: &Path| p.exists() && Vault::open(p, key).is_ok();
        if opens(path) {
            // Nothing to promote; the rest is stale.
        } else if opens(&tmp) {
            std::fs::rename(&tmp, path).map_err(|_| Error::Storage)?;
        } else if opens(&old) {
            std::fs::rename(&old, path).map_err(|_| Error::Storage)?;
        } else {
            return Err(Error::WrongKey);
        }
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(&old);
        sync_dir(path);
        Ok(())
    }
}

/// A prepared rekey (see [`Vault::rekey_prepare`]). Holds the new key; has no Debug.
pub struct RekeyHandle {
    tmp: PathBuf,
    old: PathBuf,
    key: Zeroizing<[u8; 32]>,
    header: VaultHeader,
    digest: [u8; 32],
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
    fn site_hints_follow_each_change_once_asked() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r")
            .unwrap()
            .keep_site_hints();
        let site = Origin::parse("https://shop.example.com").unwrap();
        assert!(!crate::site_hints::has_login(&d.file(), &site));
        let l = Login::new("https://shop.example.com", "u", "pw");
        v.add_login(&l).unwrap();
        assert!(crate::site_hints::has_login(&d.file(), &site));
        v.delete_login(l.id).unwrap();
        assert!(!crate::site_hints::has_login(&d.file(), &site));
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
        assert_eq!(Vault::open(&d.file(), &K1).err(), Some(Error::Corrupt));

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

    /// Makes `path` look like a legitimately written older-format vault (valid MAC, version 0).
    fn forge_old_version(path: &Path, key: &[u8; 32]) {
        let conn = Connection::open(path).unwrap();
        meta_set(&conn, "format_version", &0u32.to_le_bytes()).unwrap();
        let hdr = Vault::open_raw_header(&conn);
        write_mac(&conn, key, 0, &hdr.0, &hdr.1).unwrap();
    }

    impl Vault {
        fn open_raw_header(conn: &Connection) -> (uuid::Uuid, Vec<u8>) {
            (
                uuid::Uuid::from_slice(&meta_get(conn, "vault_id").unwrap().unwrap()).unwrap(),
                meta_get(conn, "recovery_wrapped_key").unwrap().unwrap(),
            )
        }
    }

    #[test]
    fn newer_format_is_refused_and_downgrade_is_caught() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.add_login(&Login::new("https://a.test", "u", "p"))
            .unwrap();
        // an unsigned edit of the version (a forced downgrade, or "newer") is detected
        meta_set(&v.conn, "format_version", &0u32.to_le_bytes()).unwrap();
        drop(v);
        assert_eq!(Vault::open(&d.file(), &K1).err(), Some(Error::Corrupt));
        let conn = Connection::open(d.file()).unwrap();
        meta_set(&conn, "format_version", &(FORMAT_VERSION + 1).to_le_bytes()).unwrap();
        drop(conn);
        assert!(matches!(
            Vault::open(&d.file(), &K1),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn older_format_is_backed_up_migrated_and_the_backup_goes_after_success() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.add_login(&Login::new("https://a.test", "u", "p"))
            .unwrap();
        drop(v);
        forge_old_version(&d.file(), &K1);
        let v = Vault::open(&d.file(), &K1).unwrap();
        assert_eq!(v.header().format_version, FORMAT_VERSION);
        assert_eq!(v.logins().unwrap().len(), 1);
        assert!(
            !d.0.join("passwords.vault.bak-v0").exists(),
            "backup deleted after success"
        );
        drop(v);
        assert!(
            Vault::open(&d.file(), &K1).is_ok(),
            "re-signed at the new version"
        );

        // a failing step keeps the backup (and the file is unchanged)
        forge_old_version(&d.file(), &K1);
        let conn = connect(&d.file(), OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        let (vid, rec) = Vault::open_raw_header(&conn);
        let mut v = Vault {
            conn,
            path: d.file(),
            key: Zeroizing::new(K1),
            header: VaultHeader {
                format_version: 0,
                vault_id: vid,
                key_check: vec![],
                recovery_wrapped_key: rec,
            },
            site_hints: false,
        };
        assert!(v.migrate_with(|_| Err(Error::Storage)).is_err());
        assert!(d.0.join("passwords.vault.bak-v0").exists());
    }

    #[test]
    fn header_and_row_edits_are_caught_by_the_mac() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"recovery").unwrap();
        let (a, b) = (
            Login::new("https://a.test", "u", "pa"),
            Login::new("https://b.test", "u", "pb"),
        );
        v.add_login(&a).unwrap();
        v.add_login(&b).unwrap();
        drop(v);
        let edit = |sql: &str| {
            let c = Connection::open(d.file()).unwrap();
            c.execute(sql, []).unwrap();
        };
        // swapped recovery blob
        edit("UPDATE meta SET value = x'00' WHERE key = 'recovery_wrapped_key'");
        assert_eq!(Vault::open(&d.file(), &K1).err(), Some(Error::Corrupt));
        edit("UPDATE meta SET value = CAST('recovery' AS BLOB) WHERE key = 'recovery_wrapped_key'");
        assert!(Vault::open(&d.file(), &K1).is_ok());
        // a dropped row
        edit("DELETE FROM logins WHERE rowid = 1");
        assert_eq!(Vault::open(&d.file(), &K1).err(), Some(Error::Corrupt));
    }

    #[test]
    fn old_blob_under_the_same_id_is_caught() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        let mut l = Login::new("https://a.test", "u", "old-pw");
        v.add_login(&l).unwrap();
        let old: Vec<u8> = v
            .conn
            .query_row("SELECT password FROM logins", [], |r| r.get(0))
            .unwrap();
        l.password = SecretString::from("new-pw".to_owned());
        v.update_login(&l).unwrap();
        // restoring the old sealed password (valid AAD) is a rollback of one column
        v.conn
            .execute("UPDATE logins SET password = ?1", [old])
            .unwrap();
        drop(v);
        assert_eq!(Vault::open(&d.file(), &K1).err(), Some(Error::Corrupt));
    }

    #[test]
    fn aad_binds_the_table() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        v.add_exclusion(&o("https://never.test")).unwrap();
        let l = Login::new("https://a.test", "u", "p");
        v.add_login(&l).unwrap();
        // an exclusion's sealed origin moved into a login with the same id fails to open
        let (eid, blob): (String, Vec<u8>) = v
            .conn
            .query_row("SELECT id, origin FROM exclusions", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        v.conn
            .execute("UPDATE exclusions SET id = ?1", [l.id.to_string()])
            .unwrap();
        v.conn
            .execute("UPDATE logins SET origin = ?1", [blob.clone()])
            .unwrap();
        assert_eq!(v.logins().err(), Some(Error::Corrupt));
        assert_eq!(
            read_exclusions(&v.conn, &v.key, &v.vid()).err(),
            Some(Error::Corrupt)
        );
        let _ = eid;
    }

    #[test]
    fn deleted_rows_are_overwritten_in_the_file() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        let l = Login::new("https://a.test", "u", "p");
        v.add_login(&l).unwrap();
        let blob: Vec<u8> = v
            .conn
            .query_row("SELECT password FROM logins", [], |r| r.get(0))
            .unwrap();
        v.delete_login(l.id).unwrap();
        let raw = std::fs::read(d.file()).unwrap();
        assert!(!raw.windows(blob.len()).any(|w| w == blob.as_slice()));
    }

    #[test]
    fn find_by_origin_decrypts_only_matches() {
        let d = tmp();
        let v = Vault::create(&d.file(), &K1, b"r").unwrap();
        let (a, b) = (
            Login::new("https://a.test", "u", "pa"),
            Login::new("https://b.test", "u", "pb"),
        );
        v.add_login(&a).unwrap();
        v.add_login(&b).unwrap();
        // b's password is damaged: only a lookup that decrypts it would notice
        v.conn
            .execute(
                "UPDATE logins SET password = x'00' WHERE id = ?1",
                [b.id.to_string()],
            )
            .unwrap();
        let r = v.find_by_origin(&o("https://a.test")).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].0.password.expose_secret(), "pa");
        assert!(v.logins().is_err());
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

    fn seeded(d: &tempdir::T) -> Vault {
        let v = Vault::create(&d.file(), &K1, b"old").unwrap();
        v.add_login(&Login::new("https://a.test", "u", "pw"))
            .unwrap();
        v.add_exclusion(&o("https://never.test")).unwrap();
        v
    }

    fn opens_with(d: &tempdir::T, k: &[u8; 32]) -> bool {
        Vault::open(&d.file(), k).is_ok_and(|v| {
            v.logins().unwrap().len() == 1 && v.is_excluded(&o("https://never.test")).unwrap()
        })
    }

    fn files(d: &tempdir::T) -> usize {
        std::fs::read_dir(&d.0).unwrap().count()
    }

    #[test]
    fn rekey_two_phase_happy_path() {
        let d = tmp();
        let mut v = seeded(&d);
        std::fs::write(d.0.join("passwords.vault.bak-v0"), b"x").unwrap();
        let id = v.header().vault_id;
        let h = v.rekey_prepare(&K2, b"new").unwrap();
        // crash point 1: after prepare the disk is still the old key
        assert!(opens_with(&d, &K1));
        assert!(Vault::open(&d.file(), &K2).is_err());
        v.rekey_commit(h).unwrap();
        assert_eq!(v.logins().unwrap()[0].password.expose_secret(), "pw");
        assert_eq!(v.header().recovery_wrapped_key, b"new");
        assert_eq!(v.header().vault_id, id);
        v.add_login(&Login::new("https://b.test", "u", "pw2"))
            .unwrap();
        drop(v);
        assert!(matches!(Vault::open(&d.file(), &K1), Err(Error::WrongKey)));
        assert_eq!(
            Vault::open(&d.file(), &K2).unwrap().logins().unwrap().len(),
            2
        );
        assert_eq!(files(&d), 1, "temp, old-key copy and .bak are gone");
    }

    #[test]
    fn rekey_crash_after_prepare_keeps_the_old_key_working() {
        let d = tmp();
        let v = seeded(&d);
        let h = v.rekey_prepare(&K2, b"new").unwrap();
        drop((v, h)); // crash: key store never written
        Vault::recover_rekey(&d.file(), &K1).unwrap();
        assert!(opens_with(&d, &K1));
        assert_eq!(files(&d), 1);
    }

    #[test]
    fn rekey_crash_after_key_store_write_is_finished_at_startup() {
        let d = tmp();
        let v = seeded(&d);
        let h = v.rekey_prepare(&K2, b"new").unwrap();
        drop((v, h)); // crash: key store has K2, vault still K1
        assert!(Vault::open(&d.file(), &K2).is_err());
        Vault::recover_rekey(&d.file(), &K2).unwrap();
        assert!(opens_with(&d, &K2));
        assert_eq!(files(&d), 1);
    }

    #[test]
    fn rekey_crash_mid_commit_recovers_either_way() {
        for (key, new) in [(K2, true), (K1, false)] {
            let d = tmp();
            let v = seeded(&d);
            let h = v.rekey_prepare(&K2, b"new").unwrap();
            drop(v);
            // crash between the two renames: live file moved aside, new one not in yet
            std::fs::rename(d.file(), &h.old).unwrap();
            assert!(!d.file().exists());
            drop(h);
            Vault::recover_rekey(&d.file(), &key).unwrap();
            assert!(opens_with(&d, &key), "new={new}");
            assert_eq!(files(&d), 1);
        }
    }

    #[test]
    fn rekey_crash_before_old_is_deleted_leaves_no_stale_copy() {
        let d = tmp();
        let mut v = seeded(&d);
        let h = v.rekey_prepare(&K2, b"new").unwrap();
        let old = h.old.clone();
        v.rekey_commit(h).unwrap();
        drop(v);
        // crash: the old-key file is still there
        std::fs::copy(d.file(), &old).unwrap();
        Vault::recover_rekey(&d.file(), &K2).unwrap();
        assert!(opens_with(&d, &K2));
        assert_eq!(files(&d), 1);
    }

    #[test]
    fn rekey_commit_failure_restores_the_old_vault() {
        let d = tmp();
        let mut v = seeded(&d);
        let h = v.rekey_prepare(&K2, b"new").unwrap();
        std::fs::remove_file(&h.tmp).unwrap(); // the second rename will fail
        assert!(v.rekey_commit(h).is_err());
        assert_eq!(v.logins().unwrap().len(), 1);
        drop(v);
        assert!(opens_with(&d, &K1));
        assert_eq!(files(&d), 1);
    }

    #[test]
    fn rekey_abort_removes_the_temp_and_changed_vault_is_refused() {
        let d = tmp();
        let mut v = seeded(&d);
        let h = v.rekey_prepare(&K2, b"new").unwrap();
        v.rekey_abort(h).unwrap();
        assert_eq!(files(&d), 1);
        let h = v.rekey_prepare(&K2, b"new").unwrap();
        v.add_login(&Login::new("https://b.test", "u", "x"))
            .unwrap();
        assert!(matches!(v.rekey_commit(h), Err(Error::Invalid(_))));
        assert_eq!(files(&d), 1);
        assert_eq!(v.logins().unwrap().len(), 2);
    }

    #[test]
    fn failed_prepare_leaves_the_old_vault_intact() {
        let d = tmp();
        let v = seeded(&d);
        // a directory squatting on the temp name makes the build fail
        std::fs::create_dir(d.0.join("passwords.vault.rekey.tmp")).unwrap();
        assert!(v.rekey_prepare(&K2, b"new").is_err());
        drop(v);
        assert!(opens_with(&d, &K1));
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

    #[test]
    fn the_recovery_code_is_kept_sealed_and_dropped_with_a_new_wrapped_key() {
        let d = tmp();
        let mut v = Vault::create(&d.file(), &K1, b"w1").unwrap();
        assert_eq!(v.recovery_code().unwrap(), None);
        v.set_recovery_code("ABCD-EFGH").unwrap();
        assert_eq!(v.recovery_code().unwrap().as_deref(), Some("ABCD-EFGH"));
        let raw = std::fs::read(d.file()).unwrap();
        assert!(
            !raw.windows(9).any(|w| w == b"ABCD-EFGH"),
            "not stored in the clear"
        );
        let v2 = Vault::open(&d.file(), &K1).unwrap();
        assert_eq!(v2.recovery_code().unwrap().as_deref(), Some("ABCD-EFGH"));
        v.set_recovery_wrapped_key(b"w2").unwrap();
        assert_eq!(v.recovery_code().unwrap(), None);
    }
}
