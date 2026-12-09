//! CSV import and export: Chrome, Safari, Firefox, 1Password and Bitwarden column layouts,
//! duplicate detection for the import preview, and the Onyx export format.

use crate::{Error, Result};

/// One row read from a CSV, before it is merged into the vault.
pub struct ImportRow {
    pub origin: String,
    pub username: String,
    pub password: secrecy::SecretString,
    pub notes: String,
}

/// Parses an exported CSV in any supported layout. Stub.
pub fn import(_data: &[u8]) -> Result<Vec<ImportRow>> {
    Err(Error::Unimplemented)
}

/// Writes the logins as CSV (the caller has asked for Touch ID and shown the warning). Stub.
pub fn export(_rows: &[ImportRow]) -> Result<Vec<u8>> {
    Err(Error::Unimplemented)
}
