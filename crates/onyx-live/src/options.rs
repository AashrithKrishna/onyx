//! Zen's per-folder options and the tokens a fetch needs.

use std::collections::BTreeSet;
use std::fmt;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveOptions {
    /// GitHub: Zen's defaults are assigned on, author and review-requested off.
    pub author_me: bool,
    pub assigned_me: bool,
    pub review_requested: bool,
    pub include_drafts: bool,
    pub repo_excludes: BTreeSet<String>,
    /// RSS: zero means all time.
    pub time_range: Duration,
    pub max_items: usize,
}

impl Default for LiveOptions {
    fn default() -> Self {
        Self {
            author_me: false,
            assigned_me: true,
            review_requested: false,
            include_drafts: true,
            repo_excludes: BTreeSet::new(),
            time_range: Duration::ZERO,
            max_items: 10,
        }
    }
}

/// Tokens passed in by the app (read from the Keychain there). `Debug` never prints them.
#[derive(Clone, Default)]
pub struct Credentials {
    pub github: Option<String>,
    pub asana: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("github", &self.github.as_ref().map(|_| "<redacted>"))
            .field("asana", &self.asana.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_zen() {
        let o = LiveOptions::default();
        assert!(o.assigned_me && !o.author_me && !o.review_requested && o.include_drafts);
        assert_eq!((o.max_items, o.time_range), (10, Duration::ZERO));
    }

    #[test]
    fn debug_of_credentials_hides_token() {
        let c = Credentials {
            github: Some("ghp_fake123".into()),
            asana: None,
        };
        assert!(!format!("{c:?}").contains("ghp_fake123"));
    }
}
