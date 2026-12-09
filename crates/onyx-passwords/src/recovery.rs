//! The recovery code shown once at setup (24 words or 32 characters). It wraps the vault key
//! with Argon2id + AES-256-GCM into the vault header, so a lost Keychain key is recoverable.

use crate::{Error, Result};

/// A new random recovery code, formatted for display and printing. Stub.
pub fn generate() -> Result<String> {
    Err(Error::Unimplemented)
}

/// Normalises what the user typed (case, spaces, dashes) to the canonical code. Stub.
pub fn parse(_input: &str) -> Result<String> {
    Err(Error::Unimplemented)
}

/// Wraps `key` under `code`: salt + Argon2id parameters + nonce + sealed key. Stub.
pub fn wrap(_key: &[u8; 32], _code: &str) -> Result<Vec<u8>> {
    Err(Error::Unimplemented)
}

/// Unwraps a key wrapped by [`wrap`]; a wrong code is `Error::WrongKey`. Stub.
pub fn unwrap(_wrapped: &[u8], _code: &str) -> Result<[u8; 32]> {
    Err(Error::Unimplemented)
}
