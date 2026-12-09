//! The real `onyx_passwords::keystore::VaultKeyStore` over the login Keychain: one generic
//! password item holding the 256-bit vault key. Creation is add-only (`SecItemAdd`; a duplicate
//! item fails with `KeyExists`, nothing is ever updated or replaced). Delete is only for the
//! explicit "reset" path. Under `--self-test` and in unit tests `store()` is in memory.

#![allow(dead_code, reason = "round 2 wires these into the page, the save bar and the fill menu")]

use std::sync::OnceLock;

use core_foundation::data::CFData;
use onyx_passwords::keystore::{MemoryKeyStore, VaultKeyStore};
use onyx_passwords::{Error, Result};
use security_framework::item::{ItemAddOptions, ItemAddValue, ItemClass};
use security_framework::passwords::{delete_generic_password, get_generic_password};
use zeroize::Zeroize;

/// Release builds.
pub const SERVICE: &str = "io.github.aashrithkrishna.onyx.passwords";
/// Debug and ad hoc builds, so they never touch a release user's key.
pub const SERVICE_DEV: &str = "io.github.aashrithkrishna.onyx.passwords.dev";
const ACCOUNT: &str = "vault-key";

const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;

/// Is this process signed with the stable "Onyx Signing" identity? Checked at run time because
/// xtask signs after cargo has built the binary, so a build-time flag cannot know. An ad hoc
/// release build (a friend building from source) is not, and must not touch the release item.
fn signed_with_onyx_identity() -> bool {
    use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};
    let Ok(req) = r#"certificate leaf[subject.CN] = "Onyx Signing""#.parse::<SecRequirement>() else { return false };
    SecCode::for_self(Flags::NONE).and_then(|c| c.check_validity(Flags::NONE, &req)).is_ok()
}

/// The service name this build uses: the release one only for a release build signed with the
/// Onyx identity. Self-test uses an in-memory store and never reaches this.
pub fn service() -> &'static str {
    static RELEASE: OnceLock<bool> = OnceLock::new();
    if !cfg!(debug_assertions) && *RELEASE.get_or_init(signed_with_onyx_identity) { SERVICE } else { SERVICE_DEV }
}

pub struct KeychainKeyStore {
    service: String,
}

impl KeychainKeyStore {
    pub fn new() -> KeychainKeyStore {
        KeychainKeyStore { service: service().to_owned() }
    }

    /// Another service name (for the by-hand test).
    #[cfg(test)]
    fn with_service(service: &str) -> KeychainKeyStore {
        KeychainKeyStore { service: service.to_owned() }
    }
}

impl VaultKeyStore for KeychainKeyStore {
    fn load(&self) -> Result<Option<[u8; 32]>> {
        let mut bytes = match get_generic_password(&self.service, ACCOUNT) {
            Ok(b) => b,
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => return Ok(None),
            Err(_) => return Err(Error::Storage),
        };
        let key = <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| Error::Storage);
        bytes.zeroize();
        key.map(Some)
    }

    fn create_new_add_only(&self, key: &[u8; 32]) -> Result<()> {
        let mut add = ItemAddOptions::new(ItemAddValue::Data {
            class: ItemClass::generic_password(),
            data: CFData::from_buffer(key),
        });
        add.set_service(&self.service).set_account_name(ACCOUNT).set_label("Onyx password vault key");
        match add.add() {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERR_SEC_DUPLICATE_ITEM => Err(Error::KeyExists),
            Err(_) => Err(Error::Storage),
        }
    }

    /// Only from an explicit user "reset" path.
    fn delete(&self) -> Result<()> {
        match delete_generic_password(&self.service, ACCOUNT) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err(Error::Storage),
        }
    }
}

/// Which store a run uses: memory under `--self-test` and in unit tests, the Keychain otherwise.
fn use_memory(self_test: bool, unit_test: bool) -> bool {
    self_test || unit_test
}

/// The key store for this run. Never the real Keychain under `--self-test` or in tests.
pub fn store() -> &'static dyn VaultKeyStore {
    static MEM: OnceLock<MemoryKeyStore> = OnceLock::new();
    static REAL: OnceLock<KeychainKeyStore> = OnceLock::new();
    if use_memory(crate::features::self_test::instant(), cfg!(test)) {
        MEM.get_or_init(MemoryKeyStore::default)
    } else {
        REAL.get_or_init(KeychainKeyStore::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_builds_use_the_dev_service() {
        assert_eq!(service(), SERVICE_DEV);
        assert!(SERVICE_DEV.starts_with(SERVICE));
    }

    #[test]
    fn an_unsigned_binary_is_not_the_onyx_identity() {
        // the test binary is ad hoc signed (or unsigned): it must never pick the release item
        assert!(!signed_with_onyx_identity());
        assert_eq!(service(), SERVICE_DEV);
    }

    #[test]
    fn memory_store_is_chosen_under_self_test_and_tests() {
        assert!(use_memory(true, false) && use_memory(false, true));
        assert!(!use_memory(false, false));
    }

    #[test]
    fn store_in_tests_is_add_only_memory() {
        let s = store();
        let _ = s.delete();
        s.create_new_add_only(&[7; 32]).unwrap();
        assert_eq!(s.create_new_add_only(&[8; 32]), Err(Error::KeyExists));
        assert_eq!(s.load(), Ok(Some([7; 32])));
        s.delete().unwrap();
    }

    /// Run by hand: touches the real login Keychain under a throwaway service name.
    #[test]
    #[ignore = "uses the real Keychain"]
    fn real_keychain_round_trip() {
        let s = KeychainKeyStore::with_service("io.github.aashrithkrishna.onyx.test-passwords");
        let _ = s.delete();
        assert_eq!(s.load(), Ok(None));
        s.create_new_add_only(&[3; 32]).unwrap();
        assert_eq!(s.create_new_add_only(&[4; 32]), Err(Error::KeyExists));
        assert_eq!(s.load(), Ok(Some([3; 32])));
        s.delete().unwrap();
        assert_eq!(s.load(), Ok(None));
    }
}
