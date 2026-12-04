//! Live folders' choices and badges, free of AppKit so they can be tested.

use onyx_live::{LiveError, LiveKind};

/// The built-in sources, as (raw value, menu title). A feed is added through "RSS or Atom feed…".
pub const SOURCES: [(&str, &str); 4] = [
    ("githubPulls", "GitHub pull requests"),
    ("githubIssues", "GitHub issues"),
    ("githubNotifications", "GitHub notifications"),
    ("asanaTasks", "Asana tasks"),
];

/// The raw value the feed menu item carries.
pub const FEED: &str = "feed";

/// Which service's token a source needs, as (Keychain account, service name).
pub fn token_for(kind: &LiveKind) -> Option<(&'static str, &'static str)> {
    match kind {
        LiveKind::GithubPulls | LiveKind::GithubIssues | LiveKind::GithubNotifications => {
            Some(("live.github", "GitHub"))
        }
        LiveKind::AsanaTasks => Some(("live.asana", "Asana")),
        LiveKind::Feed(_) => None,
    }
}

/// A typed feed address as a source raw value: `https://` is assumed when no scheme is given;
/// only http(s) URLs with a host pass.
pub fn feed_source(input: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let url = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    LiveKind::parse(&format!("feed:{url}")).map(|k| k.raw())
}

/// The row badge (shown, spoken) for a live folder.
pub fn badge(unread: usize, error: Option<&LiveError>) -> Option<(String, String)> {
    match error {
        Some(LiveError::SignedOut | LiveError::NoToken) => {
            Some(("!".into(), "needs a valid token".into()))
        }
        Some(_) => Some(("!".into(), "last refresh failed".into())),
        None if unread == 0 => None,
        None => {
            let shown = if unread > 99 { "99+".into() } else { unread.to_string() };
            Some((shown, format!("{unread} unread")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_source_parses_and_needs_a_token() {
        for (raw, _) in SOURCES {
            let kind = LiveKind::parse(raw).unwrap();
            assert!(token_for(&kind).is_some());
        }
        let feed = LiveKind::parse("feed:https://example.com/rss").unwrap();
        assert_eq!(token_for(&feed), None);
        assert_eq!(token_for(&LiveKind::AsanaTasks).unwrap().0, "live.asana");
    }

    #[test]
    fn feed_addresses() {
        assert_eq!(
            feed_source(" example.com/feed.xml ").as_deref(),
            Some("feed:https://example.com/feed.xml")
        );
        assert_eq!(
            feed_source("http://blog.test/atom").as_deref(),
            Some("feed:http://blog.test/atom")
        );
        assert_eq!(feed_source("file:///etc/passwd"), None);
        assert_eq!(feed_source("javascript://x"), None);
        assert_eq!(feed_source("  "), None);
    }

    #[test]
    fn badges() {
        assert_eq!(badge(0, None), None);
        assert_eq!(badge(3, None), Some(("3".into(), "3 unread".into())));
        assert_eq!(badge(120, None).unwrap().0, "99+");
        assert_eq!(badge(5, Some(&LiveError::SignedOut)).unwrap().0, "!");
        assert_eq!(
            badge(0, Some(&LiveError::Failed("HTTP 500".into())))
                .unwrap()
                .1,
            "last refresh failed"
        );
    }
}
