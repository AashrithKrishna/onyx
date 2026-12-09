//! The vault: one SQLite file (`<data dir>/passwords.vault`, `journal_mode=DELETE`) whose rows
//! have every personal field (host, username, password, notes, TOTP) sealed with AES-256-GCM,
//! a random 96-bit nonce per write and AAD = vault id + row id + column name. Locking drops
//! the key and the decrypted rows. Secrets use `secrecy`/`zeroize` and have no Debug/Display.

use secrecy::SecretString;

use crate::{Error, Result};

/// A saved login. `Debug` is deliberately not derived: it holds secrets.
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

/// The four states of (vault file, Keychain key). Only `Create` and `KeyOnly` may make a key;
/// `VaultOnly` never creates one and asks for the recovery code instead.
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
}

/// An open vault. Stub: the crypto builder (P1) fills in storage and encryption.
pub struct Vault {
    header: VaultHeader,
}

impl Vault {
    pub fn header(&self) -> &VaultHeader {
        &self.header
    }

    /// Opens `path` with `key`. Stub.
    pub fn open(_path: &std::path::Path, _key: &[u8; 32]) -> Result<Vault> {
        Err(Error::Unimplemented)
    }

    /// Every login (decrypted). Empty until implemented.
    pub fn logins(&self) -> Vec<Login> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_key_states() {
        assert_eq!(KeyState::from_presence(false, false), KeyState::Fresh);
        assert_eq!(KeyState::from_presence(true, true), KeyState::Unlock);
        assert_eq!(
            KeyState::from_presence(true, false),
            KeyState::NeedsRecovery
        );
        assert_eq!(KeyState::from_presence(false, true), KeyState::KeyOnly);
    }
}
