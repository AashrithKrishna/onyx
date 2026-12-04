//! Basic-auth keys, policy and the credential store seam. Secrets never reach a log.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;

use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthKey {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub realm: String,
    pub profile: Uuid,
}

/// Stable account name: scheme, host, port, realm and profile, so profiles never share logins.
pub fn account(k: &AuthKey) -> String {
    format!(
        "{}://{}:{}/{}#{}",
        k.scheme.to_ascii_lowercase(),
        k.host.to_ascii_lowercase(),
        k.port,
        k.realm,
        k.profile
    )
}

pub trait CredentialStore {
    fn get(&self, account: &str) -> Option<(String, String)>;
    fn put(&self, account: &str, user: &str, pass: &str) -> bool;
    fn delete(&self, account: &str) -> bool;
}

/// A user name and password. `Debug` leaves the password out.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    pub user: String,
    pub pass: String,
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential")
            .field("user", &self.user)
            .field("pass", &"<hidden>")
            .finish()
    }
}

pub struct AuthPolicy;

impl AuthPolicy {
    /// Only when the user ticked "Remember" and the window is not private.
    pub fn may_remember(private: bool, user_ticked: bool) -> bool {
        !private && user_ticked
    }

    /// Whether the saved store may be read for this window.
    pub fn may_read(private: bool) -> bool {
        !private
    }
}

/// Stops asking after three wrong answers in a row for one challenge.
pub fn should_prompt(failed_previous: u32) -> bool {
    failed_previous < 3
}

#[derive(Default)]
pub struct MemoryStore(RefCell<HashMap<String, (String, String)>>);

impl CredentialStore for MemoryStore {
    fn get(&self, account: &str) -> Option<(String, String)> {
        self.0.borrow().get(account).cloned()
    }
    fn put(&self, account: &str, user: &str, pass: &str) -> bool {
        self.0
            .borrow_mut()
            .insert(account.to_owned(), (user.to_owned(), pass.to_owned()));
        true
    }
    fn delete(&self, account: &str) -> bool {
        self.0.borrow_mut().remove(account).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(host: &str, profile: Uuid) -> AuthKey {
        AuthKey {
            scheme: "HTTPS".into(),
            host: host.into(),
            port: 443,
            realm: "Admin".into(),
            profile,
        }
    }

    #[test]
    fn account_includes_profile_and_lowercase_host() {
        let p = Uuid::new_v4();
        let a = account(&key("Example.COM", p));
        assert!(
            a.contains("example.com") && a.contains(&p.to_string()) && a.starts_with("https://")
        );
        assert_ne!(a, account(&key("example.com", Uuid::new_v4())));
        assert_eq!(a, account(&key("example.com", p)));
    }

    #[test]
    fn private_never_remembers() {
        assert!(!AuthPolicy::may_remember(true, true));
        assert!(!AuthPolicy::may_remember(false, false));
        assert!(AuthPolicy::may_remember(false, true));
        assert!(!AuthPolicy::may_read(true));
    }

    #[test]
    fn stops_after_three_failures() {
        assert!(should_prompt(0) && should_prompt(2));
        assert!(!should_prompt(3));
    }

    #[test]
    fn memory_store_round_trips() {
        let s = MemoryStore::default();
        assert!(s.get("a").is_none());
        assert!(s.put("a", "u", "p"));
        assert_eq!(s.get("a"), Some(("u".into(), "p".into())));
        assert!(s.delete("a"));
        assert!(!s.delete("a"));
    }

    #[test]
    fn credential_debug_hides_password() {
        let c = Credential {
            user: "ann".into(),
            pass: "hunter2".into(),
        };
        assert!(!format!("{c:?}").contains("hunter2"));
    }
}
