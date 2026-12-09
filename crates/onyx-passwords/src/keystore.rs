//! Where the 256-bit vault key lives. The Mac app implements this over the login Keychain
//! (`features/passwords/keychain.rs`); tests and `--self-test` use [`MemoryKeyStore`].

use std::sync::Mutex;

use crate::{Error, Result};

pub trait VaultKeyStore: Send + Sync {
    /// The key, or None if there is none (or access was denied).
    fn load(&self) -> Result<Option<[u8; 32]>>;
    /// Stores a new key. Add-only: fails with `Error::KeyExists` if one exists; never overwrites.
    fn create_new_add_only(&self, key: &[u8; 32]) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

/// A new random 256-bit vault key from the OS random source.
pub fn new_key() -> Result<[u8; 32]> {
    let mut k = [0u8; 32];
    crate::random_bytes(&mut k)?;
    Ok(k)
}

#[derive(Default)]
pub struct MemoryKeyStore(Mutex<Option<[u8; 32]>>);

impl VaultKeyStore for MemoryKeyStore {
    fn load(&self) -> Result<Option<[u8; 32]>> {
        Ok(*self.0.lock().map_err(|_| Error::Storage)?)
    }
    fn create_new_add_only(&self, key: &[u8; 32]) -> Result<()> {
        let mut slot = self.0.lock().map_err(|_| Error::Storage)?;
        if slot.is_some() {
            return Err(Error::KeyExists);
        }
        *slot = Some(*key);
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        *self.0.lock().map_err(|_| Error::Storage)? = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_is_add_only() {
        let s = MemoryKeyStore::default();
        assert_eq!(s.load(), Ok(None));
        s.create_new_add_only(&[1; 32]).unwrap();
        assert_eq!(s.create_new_add_only(&[2; 32]), Err(Error::KeyExists));
        assert_eq!(s.load(), Ok(Some([1; 32])));
        s.delete().unwrap();
        assert_eq!(s.load(), Ok(None));
    }
}
