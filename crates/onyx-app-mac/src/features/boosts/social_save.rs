//! Social image and video save. The injected script's button posts the media URL to the
//! `nookSocialImageDownload` handler; we check it and start a download through the page's
//! host, so the file is named, checked for danger and quarantined like any other.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use url::Url;

/// The handler the script posts to, in its own isolated world.
pub const HANDLER: &str = onyx_tweaks::sites::SOCIAL_HANDLER;
pub const WORLD: &str = "OnyxSocialImageTweaks";
const MAX_URL: usize = 2048;

/// The URL in a message: the script posts the bare URL; an object with a `url` is accepted too.
/// Only http and https, with a host, at most 2,048 characters.
pub fn parse_message(body: &str) -> Option<Url> {
    let raw = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) if v.is_object() => v.get("url")?.as_str()?.to_string(),
        _ => body.trim().to_string(),
    };
    if raw.is_empty() || raw.len() > MAX_URL {
        return None;
    }
    let url = Url::parse(&raw).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some()).then_some(url)
}

/// Starts downloads. The app's implementation asks the page; a test records.
pub trait Downloader {
    fn download(&self, url: &Url);
}

/// Handles one message from a page on `page` whose host is on `sites`. Returns whether a
/// download started. The page must be on one of the user's sites (or a subdomain).
pub fn handle(body: &str, page: &Url, sites: &[String], downloader: &dyn Downloader) -> bool {
    let host = page.host_str().unwrap_or_default().to_ascii_lowercase();
    let on_site = sites.iter().map(|s| s.trim().to_ascii_lowercase()).any(|d| {
        !d.is_empty() && (host == d || host.ends_with(&format!(".{d}")))
    });
    let Some(url) = parse_message(body).filter(|_| on_site) else {
        return false;
    };
    downloader.download(&url);
    true
}

thread_local! {
    static PENDING: RefCell<HashSet<Url>> = RefCell::default();
    static SAVING: RefCell<HashSet<PathBuf>> = RefCell::default();
}

/// Remembers that `url` was asked for by the save button.
pub fn expect(url: &Url) {
    PENDING.with(|p| p.borrow_mut().insert(url.clone()));
}

/// A download of `url` is starting: true if the save button asked for it.
pub fn take(url: &Url) -> bool {
    PENDING.with(|p| p.borrow_mut().remove(url))
}

/// The save button's download goes to `path`.
pub fn mark(path: PathBuf) {
    SAVING.with(|s| s.borrow_mut().insert(path));
}

/// The text for a finished save, or `None` if `path` was not one (or it failed).
pub fn finished(path: &Path, ok: bool) -> Option<String> {
    let ours = SAVING.with(|s| s.borrow_mut().remove(path));
    (ours && ok).then(|| {
        let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        format!("Saved {name} to Downloads")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(RefCell<Vec<Url>>);
    impl Downloader for Fake {
        fn download(&self, url: &Url) {
            self.0.borrow_mut().push(url.clone());
        }
    }

    #[test]
    fn social_save_message_validated() {
        for bad in ["javascript:alert(1)", "data:text/plain,hi", "file:///etc/passwd", "", "   "] {
            assert_eq!(parse_message(bad), None, "{bad}");
        }
        assert_eq!(parse_message(&format!("https://x.test/{}", "a".repeat(5000))), None);
        assert!(parse_message("https://cdn.test/a.jpg").is_some());
        assert!(parse_message("http://cdn.test/a.jpg").is_some());
        assert!(parse_message(r#"{"url":"https://cdn.test/a.mp4"}"#).is_some());
        assert_eq!(parse_message(r#"{"url":"file:///x"}"#), None);
        assert_eq!(parse_message(r#"{"note":"x"}"#), None);
    }

    #[test]
    fn social_save_uses_download_host_not_direct_fetch() {
        let fake = Fake(RefCell::default());
        let sites = vec!["instagram.com".to_string()];
        let page = Url::parse("https://www.instagram.com/p/x/").unwrap();
        assert!(handle("https://scontent.cdninstagram.com/a.jpg", &page, &sites, &fake));
        assert_eq!(fake.0.borrow().len(), 1);
        // A page off the user's list, or a bad URL, starts nothing.
        let other = Url::parse("https://evil.test/").unwrap();
        assert!(!handle("https://scontent.cdninstagram.com/a.jpg", &other, &sites, &fake));
        assert!(!handle("javascript:1", &page, &sites, &fake));
        assert_eq!(fake.0.borrow().len(), 1);
    }

    #[test]
    fn saved_toast_names_the_file_once() {
        let url = Url::parse("https://cdn.test/a.jpg").unwrap();
        assert!(!take(&url));
        expect(&url);
        assert!(take(&url));
        assert!(!take(&url));
        let p = PathBuf::from("/Users/x/Downloads/a.jpg");
        mark(p.clone());
        assert_eq!(finished(&p, true).as_deref(), Some("Saved a.jpg to Downloads"));
        assert_eq!(finished(&p, true), None);
        mark(p.clone());
        assert_eq!(finished(&p, false), None);
    }
}
