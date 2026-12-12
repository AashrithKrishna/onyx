//! Reads saved logins out of a Firefox-family profile (Firefox, Zen, Floorp, LibreWolf, Waterfox)
//! without NSS: `key4.db` holds the master key, `logins.json` the encrypted logins.
//! Reimplemented from the published algorithms in firefox_decrypt (GPL-3.0, Onyx is GPL-3.0 too)
//! and firepwd. Keys and plaintexts are zeroized; nothing here logs a secret.

use std::path::Path;

use aes::Aes256;
use base64::Engine;
use cbc::cipher::{BlockCipher, BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
use des::TdesEde3;
use hmac::{Hmac, Mac};
use secrecy::SecretString;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::csv_io::ImportRow;
use crate::origin::Origin;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FirefoxError {
    /// The profile is protected by a primary password and none was given.
    #[error("a primary password is needed")]
    PrimaryPasswordNeeded,
    #[error("the primary password is wrong")]
    WrongPrimaryPassword,
    /// An encryption scheme or file layout this reader does not know.
    #[error("unsupported profile format")]
    Unsupported,
    #[error("could not read the profile")]
    Io,
}

/// The rows, and how many logins could not be decrypted or understood.
pub struct Imported {
    pub rows: Vec<ImportRow>,
    pub skipped: usize,
}

const OID_PBES2: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x05, 0x0D];
const OID_PBKDF2: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x05, 0x0C];
const OID_HMAC_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x02, 0x09];
const OID_AES256_CBC: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x01, 0x2A];
const OID_3DES_CBC: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x03, 0x07];
const OID_PBE_SHA1_3DES: &[u8] = &[
    0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x0C, 0x05, 0x01, 0x03,
];
const MAX_ITERATIONS: u32 = 10_000_000;

/// One DER element: (tag, content), and the bytes after it.
fn tlv(d: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, d) = d.split_first()?;
    let (&l, d) = d.split_first()?;
    let (len, d) = if l < 0x80 {
        (l as usize, d)
    } else {
        let n = (l & 0x7F) as usize;
        if n == 0 || n > 4 || d.len() < n {
            return None;
        }
        (
            d[..n].iter().fold(0usize, |a, &b| a << 8 | b as usize),
            &d[n..],
        )
    };
    (d.len() >= len).then(|| (tag, &d[..len], &d[len..]))
}

fn expect(d: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    tlv(d).filter(|t| t.0 == tag).map(|t| (t.1, t.2))
}

fn int(d: &[u8]) -> Option<u32> {
    (d.len() <= 5).then(|| d.iter().fold(0u32, |a, &b| a << 8 | b as u32))
}

/// An encrypted blob parsed from DER.
enum Blob<'a> {
    /// PBES2: PBKDF2-HMAC-SHA256 then AES-256-CBC.
    Pbes2 {
        salt: &'a [u8],
        iter: u32,
        iv: &'a [u8],
        ct: &'a [u8],
    },
    /// Legacy NSS: SHA-1 derivation then 3DES-CBC.
    Legacy { salt: &'a [u8], ct: &'a [u8] },
}

fn parse_blob(der: &[u8]) -> Result<Blob<'_>, FirefoxError> {
    parse_blob_inner(der).ok_or(FirefoxError::Unsupported)
}

fn parse_blob_inner(der: &[u8]) -> Option<Blob<'_>> {
    let (outer, _) = expect(der, 0x30)?;
    let (algo, rest) = expect(outer, 0x30)?;
    let (ct, _) = expect(rest, 0x04)?;
    let (oid, params) = expect(algo, 0x06)?;
    let (params, _) = expect(params, 0x30)?;
    if oid == OID_PBE_SHA1_3DES {
        let (salt, _) = expect(params, 0x04)?;
        return Some(Blob::Legacy { salt, ct });
    }
    if oid != OID_PBES2 {
        return None;
    }
    let (kdf, enc) = expect(params, 0x30)?;
    let (kdf_oid, kdf_params) = expect(kdf, 0x06)?;
    let (kdf_params, _) = expect(kdf_params, 0x30)?;
    let (salt, r) = expect(kdf_params, 0x04)?;
    let (iter, r) = expect(r, 0x02)?;
    let iter = int(iter).filter(|&i| (1..=MAX_ITERATIONS).contains(&i))?;
    // Optional key length, then the PRF (HMAC-SHA256).
    let r = expect(r, 0x02).map_or(r, |(_, after)| after);
    let (prf, _) = expect(r, 0x30)?;
    let (prf_oid, _) = expect(prf, 0x06)?;
    let (enc_algo, _) = expect(enc, 0x30)?;
    let (enc_oid, enc_rest) = expect(enc_algo, 0x06)?;
    let (iv, _) = expect(enc_rest, 0x04)?;
    (kdf_oid == OID_PBKDF2 && prf_oid == OID_HMAC_SHA256 && enc_oid == OID_AES256_CBC)
        .then_some(Blob::Pbes2 { salt, iter, iv, ct })
}

fn pbkdf2_sha256(pw: &[u8], salt: &[u8], iter: u32) -> Zeroizing<[u8; 32]> {
    let prf = Hmac::<Sha256>::new_from_slice(pw).expect("hmac takes any key length");
    let mut mac = prf.clone();
    mac.update(salt);
    mac.update(&1u32.to_be_bytes());
    let mut u = mac.finalize().into_bytes();
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&u);
    for _ in 1..iter {
        let mut mac = prf.clone();
        mac.update(&u);
        u = mac.finalize().into_bytes();
        out.iter_mut().zip(u.iter()).for_each(|(o, b)| *o ^= b);
    }
    u.zeroize();
    out
}

fn hmac_sha1(key: &[u8], parts: &[&[u8]]) -> [u8; 20] {
    let mut m = Hmac::<Sha1>::new_from_slice(key).expect("hmac takes any key length");
    parts.iter().for_each(|p| m.update(p));
    m.finalize().into_bytes().into()
}

/// CBC decrypt with no padding removed (a wrong key must not be told apart by a padding error).
fn cbc_raw<C: BlockDecryptMut + BlockCipher + cbc::cipher::KeyInit>(
    key: &[u8],
    iv: &[u8],
    ct: &[u8],
) -> Option<Zeroizing<Vec<u8>>> {
    let mut buf = Zeroizing::new(ct.to_vec());
    cbc::Decryptor::<C>::new_from_slices(key, iv)
        .ok()?
        .decrypt_padded_mut::<NoPadding>(&mut buf)
        .ok()?;
    Some(buf)
}

fn aes_raw(key: &[u8], iv: &[u8], ct: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    // Firefox stores a 14-byte IV and NSS prefixes 0x04 0x0e (a DER OCTET STRING header).
    let iv16 = if iv.len() == 14 {
        [&[4u8, 14][..], iv].concat()
    } else {
        iv.to_vec()
    };
    cbc_raw::<Aes256>(key, &iv16, ct)
}

fn tdes_raw(key: &[u8], iv: &[u8], ct: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    cbc_raw::<TdesEde3>(key, iv, ct)
}

fn pkcs7_unpad(mut v: Zeroizing<Vec<u8>>) -> Option<Zeroizing<Vec<u8>>> {
    let n = *v.last()? as usize;
    if n == 0 || n > v.len() || n > 16 || !v[v.len() - n..].iter().all(|&b| b as usize == n) {
        return None;
    }
    let keep = v.len() - n;
    v.truncate(keep);
    Some(v)
}

/// Decrypts an item2 / a11 blob with the global salt and primary password. The result still
/// carries its padding.
fn decrypt_blob(blob: &Blob<'_>, global_salt: &[u8], primary: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let mut h = Sha1::new();
    h.update(global_salt);
    h.update(primary);
    let hp = Zeroizing::new(<[u8; 20]>::from(h.finalize()));
    match blob {
        Blob::Pbes2 { salt, iter, iv, ct } => {
            let key = pbkdf2_sha256(&*hp, salt, *iter);
            aes_raw(&*key, iv, ct)
        }
        Blob::Legacy { salt, ct } => {
            let chp = Zeroizing::new(<[u8; 20]>::from(
                Sha1::new().chain_update(*hp).chain_update(salt).finalize(),
            ));
            let mut pes = [0u8; 20];
            pes[..salt.len().min(20)].copy_from_slice(&salt[..salt.len().min(20)]);
            let k1 = hmac_sha1(&*chp, &[&pes, salt]);
            let tk = hmac_sha1(&*chp, &[&pes]);
            let k2 = hmac_sha1(&*chp, &[&tk, salt]);
            let mut k = Zeroizing::new([0u8; 40]);
            k[..20].copy_from_slice(&k1);
            k[20..].copy_from_slice(&k2);
            tdes_raw(&k[..24], &k[32..], ct)
        }
    }
}

/// The master keys in `key4.db`, as (key id, key), after the primary password checks out.
type KeyList = Vec<(Vec<u8>, Zeroizing<Vec<u8>>)>;

fn master_keys(db: &rusqlite::Connection, primary: &str) -> Result<KeyList, FirefoxError> {
    let (salt, item2): (Vec<u8>, Vec<u8>) = db
        .query_row(
            "SELECT item1, item2 FROM metaData WHERE id = 'password'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| FirefoxError::Unsupported)?;
    let check = decrypt_blob(&parse_blob(&item2)?, &salt, primary.as_bytes());
    if !check.is_some_and(|c| c.starts_with(b"password-check")) {
        return Err(if primary.is_empty() {
            FirefoxError::PrimaryPasswordNeeded
        } else {
            FirefoxError::WrongPrimaryPassword
        });
    }
    let mut stmt = db
        .prepare("SELECT a11, a102 FROM nssPrivate WHERE a11 IS NOT NULL")
        .map_err(|_| FirefoxError::Unsupported)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map_err(|_| FirefoxError::Unsupported)?;
    let mut keys = Vec::new();
    for (a11, id) in rows.flatten() {
        let Ok(blob) = parse_blob(&a11) else { continue };
        let Some(mut k) = decrypt_blob(&blob, &salt, primary.as_bytes()) else {
            continue;
        };
        // 3DES keys are 24 bytes, AES keys 32; whatever follows is padding.
        let want = if matches!(blob, Blob::Legacy { .. }) {
            24
        } else {
            32
        };
        if k.len() < want {
            continue;
        }
        k.truncate(want);
        keys.push((id, k));
    }
    Ok(keys)
}

/// `{keyId, {algo, iv}, ciphertext}` from a logins.json field, decrypted and unpadded.
fn decrypt_field(b64: &str, keys: &[(Vec<u8>, Zeroizing<Vec<u8>>)]) -> Option<Zeroizing<Vec<u8>>> {
    let der = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let (outer, _) = expect(&der, 0x30)?;
    let (key_id, r) = expect(outer, 0x04)?;
    let (algo, r) = expect(r, 0x30)?;
    let (ct, _) = expect(r, 0x04)?;
    let (oid, r) = expect(algo, 0x06)?;
    let (iv, _) = expect(r, 0x04)?;
    // Prefer the key whose id matches; with a single key, use it regardless.
    let key = keys
        .iter()
        .find(|(id, _)| id == key_id)
        .or(if keys.len() == 1 { keys.first() } else { None })?;
    let plain = if oid == OID_3DES_CBC {
        tdes_raw(&key.1, iv, ct)
    } else if oid == OID_AES256_CBC {
        aes_raw(&key.1, iv, ct)
    } else {
        None
    }?;
    pkcs7_unpad(plain)
}

/// Reads every login of one profile folder (`key4.db` and `logins.json` inside it). The folder
/// is only read: `key4.db` is copied to a private folder inside `scratch` first because Firefox
/// may have it open. The copy still holds only encrypted keys and is deleted on return.
pub fn read_profile(
    dir: &Path,
    primary: Option<&str>,
    scratch: &Path,
) -> Result<Imported, FirefoxError> {
    let json = std::fs::read(dir.join("logins.json")).map_err(|_| FirefoxError::Io)?;
    let json: serde_json::Value =
        serde_json::from_slice(&json).map_err(|_| FirefoxError::Unsupported)?;
    std::fs::create_dir_all(scratch).map_err(|_| FirefoxError::Io)?;
    let tmp = tempfile::Builder::new()
        .prefix("copy-")
        .tempdir_in(scratch)
        .map_err(|_| FirefoxError::Io)?;
    let copy = tmp.path().join("key4.db");
    std::fs::copy(dir.join("key4.db"), &copy).map_err(|_| FirefoxError::Io)?;
    let db =
        rusqlite::Connection::open_with_flags(&copy, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| FirefoxError::Unsupported)?;
    let keys = master_keys(&db, primary.unwrap_or(""))?;
    let logins = json
        .get("logins")
        .and_then(|l| l.as_array())
        .ok_or(FirefoxError::Unsupported)?;
    let (mut rows, mut skipped) = (Vec::new(), 0);
    for l in logins {
        let get = |k: &str| l.get(k).and_then(|v| v.as_str()).unwrap_or("");
        let origin = Origin::parse(get("hostname")).ok().map(|o| o.to_string());
        let user = decrypt_field(get("encryptedUsername"), &keys)
            .and_then(|u| String::from_utf8(u.to_vec()).ok());
        let pass = decrypt_field(get("encryptedPassword"), &keys)
            .and_then(|p| String::from_utf8(p.to_vec()).ok());
        match (origin, user, pass) {
            (Some(origin), Some(username), Some(p)) if !p.is_empty() => rows.push(ImportRow {
                origin,
                username,
                password: SecretString::from(p),
                notes: String::new(),
                totp: None,
            }),
            _ => skipped += 1,
        }
    }
    Ok(Imported { rows, skipped })
}

/// Builds a synthetic profile (key4.db and logins.json) with made-up values. Shared with the
/// app's self-test so the Mac side can import a fake Zen profile.
#[cfg(any(test, feature = "test-fixtures"))]
pub mod fixture {
    use super::*;
    use cbc::cipher::{BlockEncryptMut, block_padding::Pkcs7};

    fn der(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![tag];
        match body.len() {
            n if n < 128 => v.push(n as u8),
            n => v.extend([0x82, (n >> 8) as u8, n as u8]),
        }
        v.extend(body);
        v
    }
    fn seq(parts: &[&[u8]]) -> Vec<u8> {
        der(0x30, &parts.concat())
    }
    fn oct(b: &[u8]) -> Vec<u8> {
        der(0x04, b)
    }
    fn oid(b: &[u8]) -> Vec<u8> {
        der(0x06, b)
    }
    fn small(n: u8) -> Vec<u8> {
        der(0x02, &[n])
    }

    fn cbc_enc<C: cbc::cipher::BlockEncryptMut + BlockCipher + cbc::cipher::KeyInit>(
        key: &[u8],
        iv: &[u8],
        pt: &[u8],
    ) -> Vec<u8> {
        let mut buf = pt.to_vec();
        buf.resize(pt.len() / 16 * 16 + 16, 0);
        let n = cbc::Encryptor::<C>::new_from_slices(key, iv)
            .unwrap()
            .encrypt_padded_mut::<Pkcs7>(&mut buf, pt.len())
            .unwrap()
            .len();
        buf.truncate(n);
        buf
    }

    /// Encrypts `pt` as NSS does for item2 / a11 with the empty or given primary password.
    pub fn encrypt_blob(legacy: bool, global_salt: &[u8], primary: &str, pt: &[u8]) -> Vec<u8> {
        let hp: [u8; 20] = Sha1::new()
            .chain_update(global_salt)
            .chain_update(primary.as_bytes())
            .finalize()
            .into();
        let es: Vec<u8> = (50..70).collect();
        if legacy {
            let chp: [u8; 20] = Sha1::new()
                .chain_update(hp)
                .chain_update(&es)
                .finalize()
                .into();
            let mut pes = [0u8; 20];
            pes.copy_from_slice(&es);
            let k1 = hmac_sha1(&chp, &[&pes, &es]);
            let tk = hmac_sha1(&chp, &[&pes]);
            let k2 = hmac_sha1(&chp, &[&tk, &es]);
            let k = [k1.as_slice(), k2.as_slice()].concat();
            let ct = cbc_enc::<TdesEde3>(&k[..24], &k[32..], pt);
            seq(&[
                &seq(&[&oid(OID_PBE_SHA1_3DES), &seq(&[&oct(&es), &small(1)])]),
                &oct(&ct),
            ])
        } else {
            let key = pbkdf2_sha256(&hp, &es, 3);
            let iv: Vec<u8> = (1..15).collect();
            let full = [&[4u8, 14][..], &iv].concat();
            let ct = cbc_enc::<Aes256>(&*key, &full, pt);
            let kdf = seq(&[
                &oid(OID_PBKDF2),
                &seq(&[
                    &oct(&es),
                    &small(3),
                    &small(32),
                    &seq(&[&oid(OID_HMAC_SHA256)]),
                ]),
            ]);
            let enc = seq(&[&oid(OID_AES256_CBC), &oct(&iv)]);
            seq(&[&seq(&[&oid(OID_PBES2), &seq(&[&kdf, &enc])]), &oct(&ct)])
        }
    }

    fn field(legacy: bool, key: &[u8], id: &[u8], text: &str) -> String {
        let iv: Vec<u8> = (200..216).collect();
        let (o, ct, iv) = if legacy {
            (
                OID_3DES_CBC,
                cbc_enc::<TdesEde3>(&key[..24], &iv[..8], text.as_bytes()),
                &iv[..8],
            )
        } else {
            (
                OID_AES256_CBC,
                cbc_enc::<Aes256>(key, &iv, text.as_bytes()),
                &iv[..],
            )
        };
        let d = seq(&[&oct(id), &seq(&[&oid(o), &oct(iv)]), &oct(&ct)]);
        base64::engine::general_purpose::STANDARD.encode(d)
    }

    /// Writes `key4.db` and `logins.json` into `dir`: (hostname, user, password) logins, plus one
    /// login with a garbage password field (skipped on import).
    pub fn write_profile(dir: &Path, legacy: bool, primary: &str, logins: &[(&str, &str, &str)]) {
        let salt: Vec<u8> = (0..20).collect();
        let master: Vec<u8> = (100..132).collect();
        let key_id = [0xF8u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 7];
        let db = rusqlite::Connection::open(dir.join("key4.db")).unwrap();
        db.execute_batch("CREATE TABLE metaData (id TEXT PRIMARY KEY, item1, item2); CREATE TABLE nssPrivate (a11, a102);").unwrap();
        let item2 = encrypt_blob(legacy, &salt, primary, b"password-check");
        db.execute(
            "INSERT INTO metaData VALUES ('password', ?1, ?2)",
            rusqlite::params![salt, item2],
        )
        .unwrap();
        let a11 = encrypt_blob(
            legacy,
            &salt,
            primary,
            &master[..if legacy { 24 } else { 32 }],
        );
        db.execute(
            "INSERT INTO nssPrivate VALUES (?1, ?2)",
            rusqlite::params![a11, key_id.to_vec()],
        )
        .unwrap();
        let mut list: Vec<serde_json::Value> = logins
            .iter()
            .map(|(h, u, p)| serde_json::json!({"hostname": h, "encryptedUsername": field(legacy, &master, &key_id, u), "encryptedPassword": field(legacy, &master, &key_id, p)}))
            .collect();
        list.push(serde_json::json!({"hostname": "https://bad.example", "encryptedUsername": "AAAA", "encryptedPassword": "AAAA"}));
        std::fs::write(
            dir.join("logins.json"),
            serde_json::json!({"logins": list}).to_string(),
        )
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;

    const LOGINS: &[(&str, &str, &str)] = &[
        ("https://example.com", "ann", "pw-one"),
        ("https://login.test:8443", "bob@x.test", "pw=two"),
    ];

    fn check(legacy: bool) {
        let d = tempfile::tempdir().unwrap();
        fixture::write_profile(d.path(), legacy, "", LOGINS);
        let got = read_profile(d.path(), None, d.path()).unwrap();
        assert_eq!(got.skipped, 1);
        assert_eq!(got.rows.len(), 2);
        assert_eq!(got.rows[0].origin, "https://example.com");
        assert_eq!(got.rows[0].username, "ann");
        assert_eq!(got.rows[0].password.expose_secret(), "pw-one");
        assert_eq!(got.rows[1].origin, "https://login.test:8443");
        assert_eq!(got.rows[1].password.expose_secret(), "pw=two");
    }

    #[test]
    fn pbes2_round_trip() {
        check(false);
    }

    #[test]
    fn legacy_round_trip() {
        check(true);
    }

    fn primary_password(legacy: bool) {
        let d = tempfile::tempdir().unwrap();
        fixture::write_profile(d.path(), legacy, "hunter2", LOGINS);
        assert!(matches!(
            read_profile(d.path(), None, d.path()),
            Err(FirefoxError::PrimaryPasswordNeeded)
        ));
        assert!(matches!(
            read_profile(d.path(), Some("nope"), d.path()),
            Err(FirefoxError::WrongPrimaryPassword)
        ));
        assert_eq!(
            read_profile(d.path(), Some("hunter2"), d.path())
                .unwrap()
                .rows
                .len(),
            2
        );
    }

    #[test]
    fn primary_password_gates_both_schemes() {
        primary_password(false);
        primary_password(true);
    }

    #[test]
    fn missing_files_are_io_errors() {
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(
            read_profile(d.path(), None, d.path()),
            Err(FirefoxError::Io)
        ));
    }

    // Independent vectors made with Python hashlib/hmac and `openssl enc` for the same inputs.
    #[test]
    fn matches_independent_openssl_vectors() {
        let gs: Vec<u8> = (0..20).collect();
        let es: Vec<u8> = (100..120).collect();
        let legacy = Blob::Legacy {
            salt: &es,
            ct: &hex("d7833eb73a9a703abf9a8ac5573a1c73"),
        };
        assert_eq!(
            &decrypt_blob(&legacy, &gs, b"").unwrap()[..],
            b"password-check\x02\x02"
        );
        let es2: Vec<u8> = (50..70).collect();
        let iv: Vec<u8> = (1..15).collect();
        let pbes2 = Blob::Pbes2 {
            salt: &es2,
            iter: 3,
            iv: &iv,
            ct: &hex("ce58f980e9187f1db7368fdc0b1f63bc"),
        };
        assert_eq!(
            &decrypt_blob(&pbes2, &gs, b"").unwrap()[..],
            b"password-check\x02\x02"
        );
    }

    #[test]
    fn pbkdf2_matches_rfc7914_vector() {
        assert_eq!(
            &pbkdf2_sha256(b"passwd", b"salt", 1)[..],
            &hex("55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc")[..]
        );
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }
    #[test]
    fn key_copy_is_made_in_the_given_scratch_folder_and_removed() {
        let d = tempfile::tempdir().unwrap();
        fixture::write_profile(d.path(), false, "", &[("https://a.example", "u", "p")]);
        let scratch = tempfile::tempdir().unwrap();
        let got = read_profile(d.path(), None, scratch.path()).unwrap();
        assert_eq!(got.rows.len(), 1);
        assert_eq!(
            std::fs::read_dir(scratch.path()).unwrap().count(),
            0,
            "no copy left"
        );
    }
}
