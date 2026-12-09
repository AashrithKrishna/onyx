//! Onyx's password manager, the pure part: the vault model, encryption, site matching, the
//! generator, strength, TOTP, CSV import and export, the breach check and the recovery code.
//! No objc2 and no Mac types, so it builds for Windows. Plan: `PLAN-1.3.md` (A1, A2) and its
//! "Revisions after the brutal review".

pub mod breach;
pub mod csv_io;
pub mod generator;
pub mod keystore;
pub mod origin;
pub mod recovery;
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
}

pub type Result<T> = std::result::Result<T, Error>;
