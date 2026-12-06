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

/// What a folder's Options sheet edits, as saved (`live-options.json`, by folder id). A folder
/// with no entry uses [`StoredOptions::for_kind`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StoredOptions {
    pub author_me: bool,
    pub assigned_me: bool,
    pub review_requested: bool,
    pub include_drafts: bool,
    /// `owner/repo` names, one per line or comma separated.
    pub repo_excludes: String,
    /// Feeds only: how many days back; 0 is all time.
    pub range_days: u32,
    pub max_items: usize,
    pub interval_mins: u32,
}

impl Default for StoredOptions {
    fn default() -> Self {
        let o = LiveOptions::default();
        Self {
            author_me: o.author_me,
            assigned_me: o.assigned_me,
            review_requested: o.review_requested,
            include_drafts: o.include_drafts,
            repo_excludes: String::new(),
            range_days: 0,
            max_items: o.max_items,
            interval_mins: 10,
        }
    }
}

impl StoredOptions {
    /// The defaults for a source: feeds keep 10 items, everything else the old 25.
    pub fn for_kind(kind: &crate::LiveKind) -> Self {
        let max_items = if matches!(kind, crate::LiveKind::Feed(_)) {
            10
        } else {
            25
        };
        Self {
            max_items,
            ..Self::default()
        }
    }

    pub fn to_live(&self) -> LiveOptions {
        LiveOptions {
            author_me: self.author_me,
            assigned_me: self.assigned_me,
            review_requested: self.review_requested,
            include_drafts: self.include_drafts,
            repo_excludes: self
                .repo_excludes
                .split([',', '\n', ' '])
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_owned)
                .collect(),
            time_range: Duration::from_secs(u64::from(self.range_days) * 86_400),
            max_items: self.max_items.clamp(1, 100),
        }
    }

    /// How often the folder refreshes: at least the scheduler's floor.
    pub fn interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.interval_mins) * 60).max(crate::schedule::MIN_INTERVAL)
    }
}

const FILE: &str = "live-options.json";

/// Every folder's saved options; a missing or unreadable file is empty.
pub fn load_all(dir: &std::path::Path) -> std::collections::HashMap<uuid::Uuid, StoredOptions> {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_all(
    dir: &std::path::Path,
    all: &std::collections::HashMap<uuid::Uuid, StoredOptions>,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(all).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(FILE), bytes)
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
    fn stored_options_round_trip_and_convert() {
        let dir = std::env::temp_dir().join(format!("onyx-live-opts-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let id = uuid::Uuid::new_v4();
        let o = StoredOptions {
            author_me: true,
            repo_excludes: "a/b, c/d\ne/f".into(),
            range_days: 7,
            max_items: 500,
            interval_mins: 1,
            ..StoredOptions::default()
        };
        save_all(&dir, &[(id, o.clone())].into()).unwrap();
        let back = load_all(&dir);
        assert_eq!(back[&id], o);
        let l = o.to_live();
        assert!(l.author_me);
        assert_eq!(l.repo_excludes.len(), 3);
        assert_eq!(l.time_range, Duration::from_secs(7 * 86_400));
        assert_eq!(l.max_items, 100);
        assert_eq!(o.interval(), crate::schedule::MIN_INTERVAL);
        std::fs::remove_dir_all(dir).unwrap();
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
