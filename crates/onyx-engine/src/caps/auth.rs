//! HTTP basic and digest authentication challenges.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthChallenge {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub realm: Option<String>,
    pub proxy: bool,
    /// Wrong answers already given to this challenge.
    pub previous_failures: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub enum AuthAnswer {
    /// Use these for this session. `persist` asks the app to save them (the engine does not).
    Credentials {
        user: String,
        pass: String,
        persist: bool,
    },
    Cancel,
    /// Let the engine do what it would without a host.
    Default,
}

impl fmt::Debug for AuthAnswer {
    // The password never appears in debug output.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthAnswer::Credentials { user, persist, .. } => f
                .debug_struct("Credentials")
                .field("user", user)
                .field("pass", &"<hidden>")
                .field("persist", persist)
                .finish(),
            AuthAnswer::Cancel => f.write_str("Cancel"),
            AuthAnswer::Default => f.write_str("Default"),
        }
    }
}

pub trait AuthHost {
    /// Answers `c` through `reply`, now or later. A reply that never comes leaves the page
    /// waiting, so the host must always answer.
    fn challenge(&self, c: AuthChallenge, reply: Box<dyn FnOnce(AuthAnswer)>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_the_password() {
        let a = AuthAnswer::Credentials {
            user: "ann".into(),
            pass: "hunter2".into(),
            persist: false,
        };
        assert!(!format!("{a:?}").contains("hunter2"));
    }
}
