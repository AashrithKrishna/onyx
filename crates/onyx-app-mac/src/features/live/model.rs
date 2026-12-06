//! Live folders' choices and badges, free of AppKit so they can be tested.

use std::collections::HashMap;
use std::time::Duration;

use onyx_core::model::Date;
use onyx_live::{FolderSchedule, LiveError, LiveKind, LiveScheduler};
use uuid::Uuid;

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

/// The credentials a fetch of `kind` gets: only the token its service needs is read (`get` is
/// the Keychain lookup), so a feed never touches the Keychain.
pub fn credentials_for(kind: &LiveKind, get: impl Fn(&str) -> Option<String>) -> onyx_live::Credentials {
    let mut creds = onyx_live::Credentials {
        github: None,
        asana: None,
    };
    match token_for(kind) {
        Some(("live.github", _)) => creds.github = get("live.github"),
        Some(("live.asana", _)) => creds.asana = get("live.asana"),
        _ => {}
    }
    creds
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

/// What the refresh timer remembers per folder: when it last ran, whether it failed, and which
/// folders are being fetched. Nothing is saved: a launch refreshes every folder once.
#[derive(Default)]
pub struct Tracker {
    scheduler: LiveScheduler,
    last: HashMap<Uuid, Date>,
    errors: HashMap<Uuid, LiveError>,
}

impl Tracker {
    /// Folders to fetch now; each is marked in flight, so a slow fetch is never doubled.
    pub fn take_due(&mut self, folders: &[(Uuid, Duration)], now: Date) -> Vec<Uuid> {
        let sched: Vec<_> = folders
            .iter()
            .map(|(id, interval)| {
                let s = FolderSchedule { last_fetched: self.last.get(id).copied(), interval: *interval };
                (*id, s)
            })
            .collect();
        let due = self.scheduler.due(&sched, now);
        due.iter().for_each(|id| self.scheduler.started(*id));
        due
    }

    /// "Refresh now": due on the next tick whatever the interval.
    pub fn request(&mut self, folder: Uuid) {
        self.scheduler.request_refresh(folder);
    }

    /// A fetch ended. A failure is remembered for the badge and is retried on the interval, not
    /// at once.
    pub fn finish(&mut self, folder: Uuid, result: Result<(), LiveError>, now: Date) {
        self.scheduler.finished(folder);
        self.last.insert(folder, now);
        match result {
            Ok(()) => self.errors.remove(&folder),
            Err(e) => self.errors.insert(folder, e),
        };
    }

    pub fn error(&self, folder: Uuid) -> Option<&LiveError> {
        self.errors.get(&folder)
    }
}

/// A feed names its folder only while the folder still has the placeholder name.
pub fn feed_title_to_apply(current: &str, kind: &LiveKind, fetched: Option<&str>) -> Option<String> {
    let t = fetched?.trim();
    (!t.is_empty() && current == kind.placeholder_title()).then(|| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_needed_token_is_read() {
        let asked = std::cell::RefCell::new(Vec::new());
        let get = |a: &str| {
            asked.borrow_mut().push(a.to_string());
            Some(format!("token-{a}"))
        };
        let feed = LiveKind::Feed("https://example.com/rss".parse().unwrap());
        credentials_for(&feed, get);
        assert!(asked.borrow().is_empty());
        let c = credentials_for(&LiveKind::AsanaTasks, get);
        assert_eq!(c.asana.as_deref(), Some("token-live.asana"));
        assert!(c.github.is_none());
        assert_eq!(*asked.borrow(), ["live.asana"]);
    }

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

    #[test]
    fn tracker_fetches_once_then_on_the_interval() {
        let (mut t, id) = (Tracker::default(), Uuid::new_v4());
        let ten = [(id, Duration::from_secs(600))];
        assert_eq!(t.take_due(&ten, 1000.0), [id]);
        assert!(t.take_due(&ten, 1001.0).is_empty(), "in flight");
        t.finish(id, Ok(()), 1002.0);
        assert!(t.take_due(&ten, 1100.0).is_empty());
        assert_eq!(t.take_due(&ten, 1602.0), [id]);
    }

    #[test]
    fn tracker_honours_a_folders_own_interval() {
        let (mut t, id) = (Tracker::default(), Uuid::new_v4());
        let five = [(id, Duration::from_secs(300))];
        t.take_due(&five, 0.0);
        t.finish(id, Ok(()), 0.0);
        assert!(t.take_due(&five, 200.0).is_empty());
        assert_eq!(t.take_due(&five, 301.0), [id]);
    }

    #[test]
    fn tracker_failure_shows_a_badge_until_a_good_fetch_and_waits_for_the_interval() {
        let (mut t, id) = (Tracker::default(), Uuid::new_v4());
        let ten = [(id, Duration::from_secs(600))];
        t.take_due(&ten, 0.0);
        t.finish(id, Err(LiveError::NoToken), 1.0);
        assert_eq!(t.error(id), Some(&LiveError::NoToken));
        assert!(t.take_due(&ten, 30.0).is_empty());
        t.request(id);
        assert_eq!(t.take_due(&ten, 31.0), [id]);
        t.finish(id, Ok(()), 32.0);
        assert_eq!(t.error(id), None);
    }

    #[test]
    fn feed_names_only_a_placeholder_folder() {
        let kind = LiveKind::parse("feed:https://blog.test/rss").unwrap();
        assert_eq!(feed_title_to_apply("blog.test", &kind, Some(" Blog ")).as_deref(), Some("Blog"));
        assert_eq!(feed_title_to_apply("My reading", &kind, Some("Blog")), None);
        assert_eq!(feed_title_to_apply("blog.test", &kind, Some("  ")), None);
        assert_eq!(feed_title_to_apply("blog.test", &kind, None), None);
    }
}
