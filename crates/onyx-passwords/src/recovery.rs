//! The recovery code shown once at setup. It is 32 base32 characters (160 random bits) shown in
//! groups of four ("ABCD-EFGH-..."): simpler to type and verify than a 24-word list and no
//! wordlist to embed. It wraps the vault key with Argon2id (64 MiB, t=3) + AES-256-GCM.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroizing;

use crate::{Error, Result, random_bytes};

const MEM_KIB: u32 = 64 * 1024;
const TIME: u32 = 3;
const LANES: u32 = 1;
/// A header read from disk is not trusted to ask for unbounded work.
const MAX_MEM_KIB: u32 = 256 * 1024;
const MAX_TIME: u32 = 8;
// layout: salt(16) | mem(4) | time(4) | lanes(4) | nonce(12) | sealed key(32 + 16 tag)
const HDR: usize = 16 + 12 + 12;

/// A new random recovery code, formatted for display and printing.
pub fn generate() -> Result<String> {
    let mut b = [0u8; 20];
    random_bytes(&mut b)?;
    let raw = data_encoding::BASE32_NOPAD.encode(&b);
    Ok(group(&raw))
}

fn group(raw: &str) -> String {
    raw.as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("-")
}

/// Normalises what the user typed (case, spaces, dashes) to the canonical code. A code that is
/// not 32 valid base32 characters is `Error::Invalid`.
pub fn parse(input: &str) -> Result<String> {
    let raw: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if raw.len() != 32 || data_encoding::BASE32_NOPAD.decode(raw.as_bytes()).is_err() {
        return Err(Error::Invalid("recovery code"));
    }
    Ok(group(&raw))
}

fn derive(code: &str, salt: &[u8], mem: u32, time: u32, lanes: u32) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(mem, time, lanes, Some(32)).map_err(|_| Error::Invalid("kdf"))?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(code.as_bytes(), salt, &mut *out)
        .map_err(|_| Error::Invalid("kdf"))?;
    Ok(out)
}

fn wrap_with(key: &[u8; 32], code: &str, mem: u32, time: u32) -> Result<Vec<u8>> {
    let code = parse(code)?;
    let mut hdr = vec![0u8; HDR];
    random_bytes(&mut hdr[..16])?;
    hdr[16..20].copy_from_slice(&mem.to_le_bytes());
    hdr[20..24].copy_from_slice(&time.to_le_bytes());
    hdr[24..28].copy_from_slice(&LANES.to_le_bytes());
    random_bytes(&mut hdr[28..40])?;
    let kek = derive(&code, &hdr[..16], mem, time, LANES)?;
    let sealed = Aes256Gcm::new_from_slice(&*kek)
        .map_err(|_| Error::Storage)?
        .encrypt(
            Nonce::from_slice(&hdr[28..40]),
            Payload {
                msg: key,
                aad: &hdr[..28],
            },
        )
        .map_err(|_| Error::Storage)?;
    hdr.extend_from_slice(&sealed);
    Ok(hdr)
}

/// Wraps `key` under `code`: salt + Argon2id parameters + nonce + sealed key.
pub fn wrap(key: &[u8; 32], code: &str) -> Result<Vec<u8>> {
    wrap_with(key, code, MEM_KIB, TIME)
}

/// Unwraps a key wrapped by [`wrap`]; a wrong code is `Error::WrongKey`, a malformed blob
/// `Error::Corrupt`.
pub fn unwrap(wrapped: &[u8], code: &str) -> Result<[u8; 32]> {
    let code = parse(code)?;
    if wrapped.len() != HDR + 32 + 16 {
        return Err(Error::Corrupt);
    }
    let u32_at = |i: usize| u32::from_le_bytes(wrapped[i..i + 4].try_into().unwrap());
    let (mem, time, lanes) = (u32_at(16), u32_at(20), u32_at(24));
    if mem > MAX_MEM_KIB || time > MAX_TIME || lanes != LANES {
        return Err(Error::Corrupt);
    }
    let kek = derive(&code, &wrapped[..16], mem, time, lanes).map_err(|_| Error::Corrupt)?;
    let plain = Aes256Gcm::new_from_slice(&*kek)
        .map_err(|_| Error::Storage)?
        .decrypt(
            Nonce::from_slice(&wrapped[28..40]),
            Payload {
                msg: &wrapped[HDR..],
                aad: &wrapped[..28],
            },
        )
        .map_err(|_| Error::WrongKey)?;
    let plain = Zeroizing::new(plain);
    plain.as_slice().try_into().map_err(|_| Error::Corrupt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kdf_cost_caps_are_clamped() {
        let code = generate().unwrap();
        let mut w = wrap(&[9; 32], &code).unwrap();
        for (at, v) in [(16, MAX_MEM_KIB + 1), (20, MAX_TIME + 1)] {
            let mut bad = w.clone();
            bad[at..at + 4].copy_from_slice(&v.to_le_bytes());
            assert_eq!(unwrap(&bad, &code), Err(Error::Corrupt));
        }
        // the shipped cost is well inside the caps
        w[16..20].copy_from_slice(&MEM_KIB.to_le_bytes());
        assert_eq!(unwrap(&w, &code), Ok([9; 32]));
    }

    #[test]
    fn code_shape_and_parse() {
        let c = generate().unwrap();
        assert_eq!(c.len(), 39);
        assert_eq!(c.matches('-').count(), 7);
        assert_eq!(parse(&c).unwrap(), c);
        assert_eq!(parse(&c.to_lowercase().replace('-', "  ")).unwrap(), c);
        assert_ne!(generate().unwrap(), c);
        for bad in [
            "",
            "ABCD",
            "1111-1111-1111-1111-1111-1111-1111-1111",
            &format!("{c}A"),
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn wrap_unwrap_round_trip_and_wrong_code() {
        let key = [7u8; 32];
        let code = generate().unwrap();
        let w = wrap(&key, &code).unwrap();
        assert_eq!(unwrap(&w, &code).unwrap(), key);
        assert_eq!(unwrap(&w, &generate().unwrap()), Err(Error::WrongKey));
        // production parameters are in the blob
        assert_eq!(u32::from_le_bytes(w[16..20].try_into().unwrap()), 64 * 1024);
        assert_eq!(u32::from_le_bytes(w[20..24].try_into().unwrap()), 3);
    }

    #[test]
    fn tampered_or_hostile_blob_is_an_error() {
        let key = [9u8; 32];
        let code = generate().unwrap();
        let w = wrap_with(&key, &code, 8, 1).unwrap();
        assert_eq!(unwrap(&w, &code).unwrap(), key);
        for i in [0, 17, 30, 45, w.len() - 1] {
            let mut t = w.clone();
            t[i] ^= 1;
            assert!(unwrap(&t, &code).is_err(), "byte {i}");
        }
        assert_eq!(unwrap(&w[..20], &code), Err(Error::Corrupt));
        let mut huge = w.clone();
        huge[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(unwrap(&huge, &code), Err(Error::Corrupt));
    }
}
