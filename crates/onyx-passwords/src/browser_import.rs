//! Reads the passwords another browser saved, for the one-click import. Chromium family: the
//! `Login Data` SQLite file, each password sealed with AES-128-CBC under a key made from the
//! browser's "Safe Storage" Keychain secret.
//! Pure: the caller fetches the Keychain secret. Nothing here
//! logs; secrets live in `Zeroizing` buffers and `SecretString`s. Tests use synthetic data.

use std::path::{Path, PathBuf};

use aes::Aes128;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use hmac::{Hmac, Mac};
use rusqlite::{Connection, OpenFlags};
use secrecy::SecretString;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::csv_io::{ImportRow, origin_of};
use crate::{Error, Result};

/// What was read, and how many saved entries were skipped (no password, android://, unreadable).
pub type Read = (Vec<ImportRow>, usize);

fn pbkdf2<M: Mac + hmac::digest::KeyInit + Clone>(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    hash_len: usize,
    out: &mut [u8],
) {
    let base = <M as Mac>::new_from_slice(password).expect("HMAC takes any key length");
    for (i, chunk) in out.chunks_mut(hash_len).enumerate() {
        let mut m = base.clone();
        m.update(salt);
        m.update(&(i as u32 + 1).to_be_bytes());
        let mut u = m.finalize().into_bytes();
        let mut t = u.clone();
        for _ in 1..iterations {
            let mut m = base.clone();
            m.update(&u);
            u = m.finalize().into_bytes();
            t.iter_mut().zip(u.iter()).for_each(|(a, b)| *a ^= b);
        }
        chunk.copy_from_slice(&t[..chunk.len()]);
    }
}

macro_rules! cbc_decrypt {
    ($cipher:ty, $pad:ty, $key:expr, $iv:expr, $ct:expr) => {{
        let mut buf = Zeroizing::new($ct.to_vec());
        let n = cbc::Decryptor::<$cipher>::new_from_slices($key, $iv)
            .ok()?
            .decrypt_padded_mut::<$pad>(&mut buf)
            .ok()?
            .len();
        buf.truncate(n);
        Some(buf)
    }};
}

// ---- Chromium family ---------------------------------------------------------------------

/// The AES key for a Safe Storage secret (PBKDF2-HMAC-SHA1, "saltysalt", 1003 rounds).
pub fn chromium_key(secret: &[u8]) -> Zeroizing<[u8; 16]> {
    let mut key = Zeroizing::new([0u8; 16]);
    pbkdf2::<Hmac<Sha1>>(secret, b"saltysalt", 1003, 20, &mut *key);
    key
}

/// Opens one "v10"/"v11" blob. Newer Chrome may put SHA-256 of the site in front of the
/// password; it is removed only when it really matches this row's site.
fn chromium_decrypt(key: &[u8; 16], blob: &[u8], origin_url: &str) -> Option<Zeroizing<Vec<u8>>> {
    let ct = blob
        .strip_prefix(b"v10")
        .or_else(|| blob.strip_prefix(b"v11"))?;
    let plain: Zeroizing<Vec<u8>> = cbc_decrypt!(Aes128, Pkcs7, key, &[0x20u8; 16], ct)?;
    if plain.len() > 32 {
        let host = url::Url::parse(origin_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned));
        let prefix = &plain[..32];
        if [host.as_deref().unwrap_or(""), origin_url]
            .iter()
            .any(|s| prefix == Sha256::digest(s.as_bytes()).as_slice())
        {
            return Some(Zeroizing::new(plain[32..].to_vec()));
        }
    }
    Some(plain)
}

/// Profile folders of a Chromium data folder that hold saved logins. Arc, Dia and Ardia keep
/// them in `User Data`; Opera keeps them in the root.
pub fn chromium_profiles(root: &Path) -> Vec<PathBuf> {
    let base = if root.join("User Data").is_dir() {
        root.join("User Data")
    } else {
        root.to_path_buf()
    };
    let mut out: Vec<PathBuf> = std::fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == "Default" || n.starts_with("Profile "))
        })
        .collect();
    out.sort();
    if !out.contains(&base) && base.join("Login Data").is_file() {
        out.push(base);
    }
    out.retain(|p| LOGIN_FILES.iter().any(|f| p.join(f).is_file()));
    out
}

/// "Login Data For Account" holds the logins of a signed-in profile that isn't syncing.
const LOGIN_FILES: [&str; 2] = ["Login Data", "Login Data For Account"];

/// Reads every login file of one profile folder. The browser may hold a lock, so each file is
/// copied (with its journal) to a private folder inside `scratch` (never the system temp folder)
/// and opened read-only; the copy is deleted. Decrypted values stay in memory.
pub fn read_chromium_profile(profile: &Path, key: &[u8; 16], scratch: &Path) -> Result<Read> {
    let mut all: Read = (Vec::new(), 0);
    for name in LOGIN_FILES {
        let src = profile.join(name);
        if !src.is_file() {
            continue;
        }
        // A private (0700) folder inside `scratch`, removed when it goes out of scope.
        std::fs::create_dir_all(scratch).map_err(|_| Error::Storage)?;
        let guard = tempfile::Builder::new()
            .prefix("onyx-import-")
            .tempdir_in(scratch)
            .map_err(|_| Error::Storage)?;
        let dir = guard.path().to_path_buf();
        let copy = dir.join("login-data");
        let result = std::fs::copy(&src, &copy)
            .map_err(|_| Error::Storage)
            .and_then(|_| {
                let _ = std::fs::copy(
                    src.with_file_name(format!("{name}-journal")),
                    dir.join("login-data-journal"),
                );
                read_chromium_file(&copy, key)
            });
        drop(guard);
        let (rows, skipped) = result?;
        all.0.extend(rows);
        all.1 += skipped;
    }
    Ok(all)
}

fn read_chromium_file(path: &Path, key: &[u8; 16]) -> Result<Read> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| Error::Storage)?;
    let mut st = conn
        .prepare("SELECT origin_url, username_value, password_value FROM logins WHERE blacklisted_by_user = 0")
        .map_err(|_| Error::Storage)?;
    let found = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })
        .map_err(|_| Error::Storage)?;
    let (mut rows, mut skipped) = (Vec::new(), 0);
    for (url, user, blob) in found.flatten() {
        let plain = if blob.is_empty() || url.starts_with("android://") {
            None
        } else {
            chromium_decrypt(key, &blob, &url)
        };
        let row = plain
            .and_then(|p| String::from_utf8(p.to_vec()).ok().map(Zeroizing::new))
            .filter(|p| !p.is_empty())
            .zip(origin_of(&url));
        match row {
            Some((password, origin)) => rows.push(row_of(origin, user, &password)),
            None => skipped += 1,
        }
    }
    Ok((rows, skipped))
}

fn row_of(origin: String, username: String, password: &str) -> ImportRow {
    ImportRow {
        origin,
        username,
        password: SecretString::from(password.to_owned()),
        notes: String::new(),
        totp: None,
    }
}

/// Drops repeated (site, user name, password) rows, as when two profiles hold the same login.
pub fn dedupe(rows: &mut Vec<ImportRow>) {
    use secrecy::ExposeSecret;
    let mut seen = std::collections::HashSet::new();
    rows.retain(|r| {
        seen.insert((
            r.origin.clone(),
            r.username.clone(),
            Sha256::digest(r.password.expose_secret().as_bytes()).to_vec(),
        ))
    });
}

/// Synthetic browser data for tests and the self-test (made-up values only).
#[doc(hidden)]
pub mod fixtures {
    use super::*;
    use cbc::cipher::BlockEncryptMut;

    pub fn chromium_seal(key: &[u8; 16], plain: &[u8]) -> Vec<u8> {
        let ct = cbc::Encryptor::<Aes128>::new_from_slices(key, &[0x20; 16])
            .unwrap()
            .encrypt_padded_vec_mut::<Pkcs7>(plain);
        [b"v10".as_slice(), &ct].concat()
    }

    /// A `Login Data` file in `profile` holding these (url, user name, password) rows.
    pub fn chromium_login_data(profile: &Path, secret: &[u8], rows: &[(&str, &str, &str)]) {
        let key = chromium_key(secret);
        std::fs::create_dir_all(profile).unwrap();
        let db = Connection::open(profile.join("Login Data")).unwrap();
        db.execute_batch("CREATE TABLE logins (origin_url TEXT, username_value TEXT, password_value BLOB, blacklisted_by_user INTEGER)").unwrap();
        for (u, n, p) in rows {
            db.execute(
                "INSERT INTO logins VALUES (?1, ?2, ?3, 0)",
                rusqlite::params![u, n, chromium_seal(&key, p.as_bytes())],
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;
    use secrecy::ExposeSecret;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("onyx-bi-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn pbkdf2_matches_the_published_vectors() {
        let mut k = [0u8; 20];
        pbkdf2::<Hmac<Sha1>>(b"password", b"salt", 2, 20, &mut k);
        assert_eq!(
            data_encoding::HEXLOWER.encode(&k),
            "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957"
        );
        let mut k = [0u8; 32];
        pbkdf2::<Hmac<Sha256>>(b"password", b"salt", 2, 32, &mut k);
        assert_eq!(
            data_encoding::HEXLOWER.encode(&k),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );
    }

    #[test]
    fn chromium_login_data_is_read_and_filtered() {
        let key = chromium_key(b"made-up secret");
        let home = tmp();
        let profile = home.join("Default");
        std::fs::create_dir_all(&profile).unwrap();
        let db = Connection::open(profile.join("Login Data")).unwrap();
        db.execute_batch("CREATE TABLE logins (origin_url TEXT, username_value TEXT, password_value BLOB, blacklisted_by_user INTEGER)").unwrap();
        let mut host_prefixed = Sha256::digest(b"new.example.com").to_vec();
        host_prefixed.extend_from_slice(b"prefixed-pw");
        let rows: Vec<(&str, &str, Vec<u8>, i32)> = vec![
            (
                "https://example.com/login",
                "ann",
                chromium_seal(&key, b"pw-one"),
                0,
            ),
            (
                "https://new.example.com/",
                "bob",
                chromium_seal(&key, &host_prefixed),
                0,
            ),
            (
                "android://abc@com.app/",
                "cy",
                chromium_seal(&key, b"pw"),
                0,
            ),
            ("https://never.example.com/", "", Vec::new(), 1),
            (
                "https://blocked.example.com/",
                "",
                chromium_seal(&key, b"x"),
                1,
            ),
            ("https://empty.example.com/", "di", Vec::new(), 0),
            (
                "https://bad.example.com/",
                "ed",
                b"v10garbage-garbage-garbage".to_vec(),
                0,
            ),
        ];
        for (u, n, b, bl) in rows {
            db.execute(
                "INSERT INTO logins VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![u, n, b, bl],
            )
            .unwrap();
        }
        drop(db);
        assert_eq!(chromium_profiles(&home), vec![profile.clone()]);
        let (got, skipped) = read_chromium_profile(&profile, &key, &home).unwrap();
        let got: Vec<_> = got
            .iter()
            .map(|r| {
                (
                    r.origin.as_str(),
                    r.username.as_str(),
                    r.password.expose_secret().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("https://example.com", "ann", "pw-one".to_owned()),
                ("https://new.example.com", "bob", "prefixed-pw".to_owned())
            ]
        );
        assert_eq!(
            skipped, 3,
            "android, empty and undecryptable; blacklisted ones are not counted"
        );
        assert!(
            std::fs::read_dir(&home)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with("onyx-import-")),
            "scratch copy is removed"
        );
        assert!(
            read_chromium_profile(&profile, &chromium_key(b"other"), &home)
                .unwrap()
                .0
                .is_empty()
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn dedupe_keeps_one_of_each_login() {
        let mut rows = vec![
            row_of("https://a.com".into(), "u".into(), "p"),
            row_of("https://a.com".into(), "u".into(), "p"),
            row_of("https://a.com".into(), "u".into(), "q"),
        ];
        dedupe(&mut rows);
        assert_eq!(rows.len(), 2);
    }
}
