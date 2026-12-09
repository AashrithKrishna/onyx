//! One-time codes (RFC 6238: HMAC-SHA1/256/512, 6-8 digits, 30 s step) and `otpauth://` URIs.

use crate::{Error, Result};

/// A parsed TOTP secret.
pub struct Totp {
    pub secret: Vec<u8>,
    pub digits: u32,
    pub period: u64,
}

/// Parses an `otpauth://totp/...` URI or a bare base32 secret. Stub.
pub fn parse(_input: &str) -> Result<Totp> {
    Err(Error::Unimplemented)
}

/// The code at Unix time `at`. Stub: empty.
pub fn code(_t: &Totp, _at: u64) -> String {
    String::new()
}
