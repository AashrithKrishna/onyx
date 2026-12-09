//! One-time codes (RFC 6238: HMAC-SHA1/256/512, 6-8 digits, 30 s step) and `otpauth://` URIs.

use hmac::{Hmac, Mac};
use zeroize::Zeroizing;

use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

/// A parsed TOTP secret. No `Debug`: it holds the secret.
pub struct Totp {
    pub secret: Zeroizing<Vec<u8>>,
    pub digits: u32,
    pub period: u64,
    pub algorithm: Algorithm,
}

fn decode_base32(s: &str) -> Result<Vec<u8>> {
    let clean: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if clean.is_empty() {
        return Err(Error::Invalid("empty secret"));
    }
    data_encoding::BASE32_NOPAD
        .decode(clean.as_bytes())
        .map_err(|_| Error::Invalid("secret is not base32"))
}

/// Parses an `otpauth://totp/...` URI or a bare base32 secret (defaults: SHA-1, 6 digits, 30 s).
pub fn parse(input: &str) -> Result<Totp> {
    let input = input.trim();
    let mut t = Totp {
        secret: Zeroizing::new(Vec::new()),
        digits: 6,
        period: 30,
        algorithm: Algorithm::Sha1,
    };
    if !input.to_ascii_lowercase().starts_with("otpauth:") {
        t.secret = Zeroizing::new(decode_base32(input)?);
        return Ok(t);
    }
    let u = url::Url::parse(input).map_err(|_| Error::Invalid("bad otpauth URI"))?;
    if u.host_str() != Some("totp") {
        return Err(Error::Invalid("only time-based codes are supported"));
    }
    let mut have_secret = false;
    for (k, v) in u.query_pairs() {
        match k.to_ascii_lowercase().as_str() {
            "secret" => {
                t.secret = Zeroizing::new(decode_base32(&v)?);
                have_secret = true;
            }
            "algorithm" => {
                t.algorithm = match v.to_ascii_uppercase().as_str() {
                    "SHA1" => Algorithm::Sha1,
                    "SHA256" => Algorithm::Sha256,
                    "SHA512" => Algorithm::Sha512,
                    _ => return Err(Error::Invalid("unknown algorithm")),
                }
            }
            "digits" => {
                t.digits = v.parse().map_err(|_| Error::Invalid("digits"))?;
                if !(6..=8).contains(&t.digits) {
                    return Err(Error::Invalid("digits must be 6 to 8"));
                }
            }
            "period" => {
                t.period = v.parse().map_err(|_| Error::Invalid("period"))?;
                if !(1..=3600).contains(&t.period) {
                    return Err(Error::Invalid("period"));
                }
            }
            _ => {}
        }
    }
    if !have_secret {
        return Err(Error::Invalid("no secret"));
    }
    Ok(t)
}

fn hmac<M: Mac + hmac::digest::KeyInit>(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut m = <M as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(msg);
    m.finalize().into_bytes().to_vec()
}

/// The code at Unix time `at`, zero-padded to `digits`.
pub fn code(t: &Totp, at: u64) -> String {
    let counter = (at / t.period.max(1)).to_be_bytes();
    let h = match t.algorithm {
        Algorithm::Sha1 => hmac::<Hmac<sha1::Sha1>>(&t.secret, &counter),
        Algorithm::Sha256 => hmac::<Hmac<sha2::Sha256>>(&t.secret, &counter),
        Algorithm::Sha512 => hmac::<Hmac<sha2::Sha512>>(&t.secret, &counter),
    };
    let o = (h[h.len() - 1] & 0xf) as usize;
    let bin = u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]]);
    let n = bin % 10u32.pow(t.digits);
    format!("{n:0width$}", width = t.digits as usize)
}

/// Seconds until the current code changes.
pub fn seconds_remaining(t: &Totp, at: u64) -> u64 {
    let p = t.period.max(1);
    p - at % p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rfc(alg: Algorithm, secret: &[u8]) -> Totp {
        Totp {
            secret: Zeroizing::new(secret.to_vec()),
            digits: 8,
            period: 30,
            algorithm: alg,
        }
    }

    #[test]
    fn rfc6238_vectors() {
        let s1 = b"12345678901234567890".to_vec();
        let s256 = b"12345678901234567890123456789012".to_vec();
        let s512 = b"1234567890123456789012345678901234567890123456789012345678901234".to_vec();
        let rows: [(u64, &str, &str, &str); 6] = [
            (59, "94287082", "46119246", "90693936"),
            (1111111109, "07081804", "68084774", "25091201"),
            (1111111111, "14050471", "67062674", "99943326"),
            (1234567890, "89005924", "91819424", "93441116"),
            (2000000000, "69279037", "90698825", "38618901"),
            (20000000000, "65353130", "77737706", "47863826"),
        ];
        for (at, a, b, c) in rows {
            assert_eq!(code(&rfc(Algorithm::Sha1, &s1), at), a, "sha1 {at}");
            assert_eq!(code(&rfc(Algorithm::Sha256, &s256), at), b, "sha256 {at}");
            assert_eq!(code(&rfc(Algorithm::Sha512, &s512), at), c, "sha512 {at}");
        }
    }

    #[test]
    fn parses_bare_secret_and_uri() {
        let t = parse("gezd gnbv gy3t qojq gezd gnbv gy3t qojq").unwrap();
        assert_eq!(&t.secret[..], b"12345678901234567890");
        assert_eq!((t.digits, t.period, t.algorithm), (6, 30, Algorithm::Sha1));
        assert_eq!(code(&t, 59), "287082");

        let t = parse(
            "otpauth://totp/Ex:me%40a.test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Ex&algorithm=SHA256&digits=8&period=60",
        )
        .unwrap();
        assert_eq!(
            (t.digits, t.period, t.algorithm),
            (8, 60, Algorithm::Sha256)
        );
        assert_eq!(seconds_remaining(&t, 59), 1);
    }

    #[test]
    fn rejects_bad_input() {
        for s in [
            "",
            "not base32!!",
            "otpauth://hotp/x?secret=GEZDGNBV",
            "otpauth://totp/x",
            "otpauth://totp/x?secret=GEZDGNBV&digits=9",
            "otpauth://totp/x?secret=GEZDGNBV&algorithm=MD5",
            "otpauth://totp/x?secret=GEZDGNBV&period=0",
        ] {
            assert!(parse(s).is_err(), "{s}");
        }
    }
}
