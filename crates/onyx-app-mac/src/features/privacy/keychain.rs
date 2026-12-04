//! Basic-auth credentials in the login Keychain: generic password items under one service,
//! one account per site, realm and profile, holding a small JSON payload. Values are never
//! logged; a missing Keychain or a denied access reads as "nothing saved".

use onyx_privacy::auth::CredentialStore;
use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};
use serde::{Deserialize, Serialize};

pub const SERVICE: &str = "io.github.aashrithkrishna.onyx.basicauth";

#[derive(Serialize, Deserialize)]
struct Payload {
    u: String,
    p: String,
}

pub fn encode(user: &str, pass: &str) -> Vec<u8> {
    serde_json::to_vec(&Payload { u: user.into(), p: pass.into() }).unwrap_or_default()
}

pub fn decode(bytes: &[u8]) -> Option<(String, String)> {
    let p: Payload = serde_json::from_slice(bytes).ok()?;
    Some((p.u, p.p))
}

pub struct KeychainStore {
    service: String,
}

impl KeychainStore {
    pub fn new() -> KeychainStore {
        KeychainStore { service: SERVICE.to_owned() }
    }

    /// A store under another service name (for the by-hand test).
    #[cfg(test)]
    pub fn with_service(service: &str) -> KeychainStore {
        KeychainStore { service: service.to_owned() }
    }
}

impl CredentialStore for KeychainStore {
    fn get(&self, account: &str) -> Option<(String, String)> {
        decode(&get_generic_password(&self.service, account).ok()?)
    }

    fn put(&self, account: &str, user: &str, pass: &str) -> bool {
        set_generic_password(&self.service, account, &encode(user, pass)).is_ok()
    }

    fn delete(&self, account: &str) -> bool {
        delete_generic_password(&self.service, account).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keychain_payload_round_trip() {
        let bytes = encode("ann", "p\"w\\d é");
        assert_eq!(decode(&bytes), Some(("ann".into(), "p\"w\\d é".into())));
        assert_eq!(decode(b"not json"), None);
        assert_eq!(decode(b"{\"u\":\"x\"}"), None);
    }

    #[test]
    fn service_name_is_the_bundle_scoped_one() {
        assert_eq!(SERVICE, "io.github.aashrithkrishna.onyx.basicauth");
    }

    /// Run by hand: touches the real login Keychain under a throwaway service name.
    #[test]
    #[ignore = "uses the real Keychain"]
    fn real_keychain_round_trip() {
        let s = KeychainStore::with_service("io.github.aashrithkrishna.onyx.test-basicauth");
        let account = "https://127.0.0.1:1/realm#test";
        assert!(s.put(account, "ann", "secret"));
        assert_eq!(s.get(account), Some(("ann".into(), "secret".into())));
        assert!(s.delete(account));
        assert_eq!(s.get(account), None);
    }
}
