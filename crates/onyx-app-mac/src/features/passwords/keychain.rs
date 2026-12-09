//! The real `onyx_passwords::keystore::VaultKeyStore` over the login Keychain: one generic
//! password item holding the 256-bit vault key. Creation is add-only (a duplicate item fails,
//! never overwrites). Stub: the glue builder (P3) fills it in; reuse `features/privacy/keychain.rs`.

#![allow(dead_code, reason = "stub until the key store builder uses it")]

/// Release builds.
pub const SERVICE: &str = "io.github.aashrithkrishna.onyx.passwords";
/// Debug and ad hoc builds, so they never touch a release user's key.
pub const SERVICE_DEV: &str = "io.github.aashrithkrishna.onyx.passwords.dev";

/// The service name this build uses. Self-test uses an in-memory store and never reaches this.
pub fn service() -> &'static str {
    if cfg!(debug_assertions) { SERVICE_DEV } else { SERVICE }
}

#[cfg(test)]
mod tests {
    #[test]
    fn debug_builds_use_the_dev_service() {
        assert_eq!(super::service(), super::SERVICE_DEV);
        assert!(super::SERVICE_DEV.starts_with(super::SERVICE));
    }
}
