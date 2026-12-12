//! Onyx's password manager, the pure part: the vault model, encryption, site matching, the
//! generator, strength, TOTP, CSV import and export, the breach check and the recovery code.
//! No objc2 and no Mac types, so it builds for Windows. Plan: `PLAN-1.3.md` (A1, A2) and its
//! "Revisions after the brutal review".

pub mod breach;
pub mod browser_import;
pub mod csv_io;
pub mod firefox;
pub mod generator;
pub mod keystore;
pub mod origin;
pub mod recovery;
pub mod site_hints;
pub mod strength;
pub mod totp;
pub mod vault;

/// Every fallible operation in this crate fails with this. Messages never carry secrets.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("not implemented yet")]
    Unimplemented,
    #[error("the vault key is missing")]
    KeyMissing,
    #[error("a vault key already exists")]
    KeyExists,
    #[error("the key does not open this vault")]
    WrongKey,
    #[error("the vault is locked")]
    Locked,
    #[error("bad input: {0}")]
    Invalid(&'static str),
    #[error("storage error")]
    Storage,
    /// A stored value failed its authentication check: the file was altered or damaged.
    #[error("the vault is damaged or was changed")]
    Corrupt,
}

/// Fills `buf` from the OS random source. Failure here is not recoverable for a key or nonce.
pub(crate) fn random_bytes(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|_| Error::Storage)
}

/// A uniform random number in `0..n` (rejection sampling, no modulo bias).
pub(crate) fn random_below(n: usize) -> Result<usize> {
    debug_assert!(n > 0 && n <= u32::MAX as usize);
    let n = n as u32;
    let zone = u32::MAX - (u32::MAX % n);
    loop {
        let mut b = [0u8; 4];
        random_bytes(&mut b)?;
        let v = u32::from_le_bytes(b);
        if v < zone {
            return Ok((v % n) as usize);
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
