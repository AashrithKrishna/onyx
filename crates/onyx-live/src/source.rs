//! What fills a live folder: Nook's raw `LiveSource` strings and the URLs each source owns.

use url::Url;

/// One page a source reports.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LiveEntry {
    pub url: Url,
    pub title: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LiveError {
    #[error("signed out or token rejected")]
    SignedOut,
    #[error("no token set for this source")]
    NoToken,
    #[error("every filter is off")]
    NoFilter,
    #[error("fetch failed: {0}")]
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LiveKind {
    GithubPulls,
    GithubIssues,
    GithubNotifications,
    AsanaTasks,
    Feed(Url),
}

impl LiveKind {
    /// Parses Nook's raw string; unknown values (a newer build's source) are `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "githubPulls" => Some(Self::GithubPulls),
            "githubIssues" => Some(Self::GithubIssues),
            "githubNotifications" => Some(Self::GithubNotifications),
            "asanaTasks" => Some(Self::AsanaTasks),
            _ => {
                let url = Url::parse(raw.strip_prefix("feed:")?).ok()?;
                (matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
                    .then_some(Self::Feed(url))
            }
        }
    }

    pub fn raw(&self) -> String {
        match self {
            Self::GithubPulls => "githubPulls".into(),
            Self::GithubIssues => "githubIssues".into(),
            Self::GithubNotifications => "githubNotifications".into(),
            Self::AsanaTasks => "asanaTasks".into(),
            Self::Feed(url) => format!("feed:{url}"),
        }
    }

    /// The folder's name until a feed supplies its own title.
    pub fn placeholder_title(&self) -> String {
        match self {
            Self::GithubPulls => "Pull requests".into(),
            Self::GithubIssues => "Issues".into(),
            Self::GithubNotifications => "Notifications".into(),
            Self::AsanaTasks => "My tasks".into(),
            Self::Feed(url) => url.host_str().unwrap_or_default().into(),
        }
    }

    /// Whether the source manages a tab at `url`. A feed owns its own host and the hosts of
    /// `folder_urls` (shortcut: host match, so a hand-added tab on an item's host is managed too).
    pub fn owns(&self, url: &Url, folder_urls: &[Url]) -> bool {
        match self {
            Self::GithubPulls => github_thread(url, &["pull"]),
            Self::GithubIssues => github_thread(url, &["issues"]),
            Self::GithubNotifications => github_notification(url),
            Self::AsanaTasks => asana_task(url),
            Self::Feed(feed) => url.host_str().is_some_and(|host| {
                std::iter::once(feed)
                    .chain(folder_urls)
                    .any(|u| u.host_str() == Some(host))
            }),
        }
    }
}

fn segments(url: &Url) -> Vec<&str> {
    url.path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default()
}

/// github.com/<owner>/<repo>/<kind>/<number>.
pub(crate) fn github_thread(url: &Url, kinds: &[&str]) -> bool {
    let p = segments(url);
    url.host_str() == Some("github.com")
        && p.len() == 4
        && kinds.contains(&p[2])
        && p[3].parse::<u64>().is_ok()
}

fn github_notification(url: &Url) -> bool {
    if github_thread(url, &["issues", "pull", "discussions"]) {
        return true;
    }
    let p = segments(url);
    url.host_str() == Some("github.com")
        && ((p.len() == 4 && p[2] == "commit")
            || (p.len() == 5 && p[2] == "releases" && p[3] == "tag"))
}

/// app.asana.com/1/<ws>/…/task/<gid>, or the older /0/<project>/<gid>; a trailing `f` is the focus view.
pub(crate) fn asana_task(url: &Url) -> bool {
    let mut p = segments(url);
    if p.last() == Some(&"f") {
        p.pop();
    }
    let Some(last) = p.last() else { return false };
    if url.host_str() != Some("app.asana.com")
        || last.is_empty()
        || !last.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    match p[0] {
        "1" => p.len() >= 4 && p[p.len() - 2] == "task",
        "0" => p.len() == 3,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn parse_builtin_raw_values() {
        assert_eq!(LiveKind::parse("githubPulls"), Some(LiveKind::GithubPulls));
        assert_eq!(
            LiveKind::parse("githubIssues"),
            Some(LiveKind::GithubIssues)
        );
        assert_eq!(
            LiveKind::parse("githubNotifications"),
            Some(LiveKind::GithubNotifications)
        );
        assert_eq!(LiveKind::parse("asanaTasks"), Some(LiveKind::AsanaTasks));
    }

    #[test]
    fn parse_feed_roundtrips_raw() {
        let k = LiveKind::parse("feed:https://example.com/a.xml").unwrap();
        assert_eq!(k, LiveKind::Feed(u("https://example.com/a.xml")));
        assert_eq!(k.raw(), "feed:https://example.com/a.xml");
    }

    #[test]
    fn feed_rejects_non_http_and_hostless() {
        assert_eq!(LiveKind::parse("feed:file:///etc/passwd"), None);
        assert_eq!(LiveKind::parse("feed:javascript:alert(1)"), None);
        assert_eq!(LiveKind::parse("feed:"), None);
    }

    #[test]
    fn unknown_raw_is_none() {
        assert_eq!(LiveKind::parse("somethingNew"), None);
    }

    #[test]
    fn github_owns_matches_nook_url_shapes() {
        let pulls = LiveKind::GithubPulls;
        assert!(pulls.owns(&u("https://github.com/o/r/pull/3"), &[]));
        assert!(!pulls.owns(&u("https://github.com/o/r/issues/3"), &[]));
        assert!(!pulls.owns(&u("https://github.com/o/r/pull/x"), &[]));
        assert!(LiveKind::GithubIssues.owns(&u("https://github.com/o/r/issues/3"), &[]));
        let n = LiveKind::GithubNotifications;
        assert!(n.owns(&u("https://github.com/o/r/discussions/9"), &[]));
        assert!(n.owns(&u("https://github.com/o/r/commit/abc"), &[]));
        assert!(n.owns(&u("https://github.com/o/r/releases/tag/v1"), &[]));
        assert!(!n.owns(&u("https://github.com/o/r"), &[]));
    }

    #[test]
    fn asana_owns_tasks_not_projects() {
        let a = LiveKind::AsanaTasks;
        assert!(a.owns(&u("https://app.asana.com/1/111/project/222/task/333"), &[]));
        assert!(a.owns(&u("https://app.asana.com/0/222/333"), &[]));
        assert!(a.owns(&u("https://app.asana.com/0/222/333/f"), &[]));
        assert!(!a.owns(&u("https://app.asana.com/0/222/list"), &[]));
        assert!(!a.owns(&u("https://app.asana.com/1/111/project/222"), &[]));
    }

    #[test]
    fn feed_owns_source_host_and_folder_hosts() {
        let k = LiveKind::Feed(u("https://blog.example.com/feed"));
        let held = [u("https://other.org/post")];
        assert!(k.owns(&u("https://blog.example.com/x"), &[]));
        assert!(k.owns(&u("https://other.org/y"), &held));
        assert!(!k.owns(&u("https://other.org/y"), &[]));
    }
}
