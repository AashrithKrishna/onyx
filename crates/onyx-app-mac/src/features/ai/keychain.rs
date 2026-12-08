//! Secrets (AI API keys, live-folder tokens) in the login Keychain as generic passwords.
//! Never in settings JSON. Not exercised by tests: they would touch the user's Keychain.

use onyx_ai::{Error, KeyStore, ProviderKind};
use security_framework::passwords;

const SERVICE: &str = "io.github.aashrithkrishna.onyx";

pub fn get(account: &str) -> Option<String> {
    let bytes = passwords::get_generic_password(SERVICE, account).ok()?;
    String::from_utf8(bytes).ok().filter(|s| !s.is_empty())
}

pub fn set(account: &str, secret: &str) -> Result<(), String> {
    passwords::set_generic_password(SERVICE, account, secret.as_bytes()).map_err(|e| e.to_string())
}

/// Removing a secret that isn't there is fine.
pub fn delete(account: &str) -> Result<(), String> {
    match passwords::delete_generic_password(SERVICE, account) {
        Err(e) if e.code() != -25300 => Err(e.to_string()), // errSecItemNotFound
        _ => Ok(()),
    }
}

/// onyx-ai's key store, backed by the Keychain.
pub struct Keys;

impl KeyStore for Keys {
    fn get(&self, kind: ProviderKind) -> Option<String> {
        get(&super::provider::key_account(kind))
    }
    fn set(&self, kind: ProviderKind, key: &str) -> Result<(), Error> {
        set(&super::provider::key_account(kind), key).map_err(Error::KeyStore)
    }
    fn delete(&self, kind: ProviderKind) -> Result<(), Error> {
        delete(&super::provider::key_account(kind)).map_err(Error::KeyStore)
    }
}
