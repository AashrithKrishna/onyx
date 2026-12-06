//! Bookmarks: pages the user saved on purpose, listed in the Library. Plain data, one JSON file.
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::url_command::is_same_page;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: Uuid,
    pub url: Url,
    pub title: String,
    /// Unix seconds.
    pub added: i64,
}

impl Bookmark {
    /// The title, or the host when the page has none.
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            self.url.host_str().unwrap_or(self.url.as_str())
        } else {
            &self.title
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    New(Uuid),
    /// The page was already saved; its entry is untouched.
    Exists(Uuid),
    /// Not a page worth saving (not http or https).
    Refused,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmarks {
    /// Newest first.
    items: Vec<Bookmark>,
}

impl Bookmarks {
    pub fn items(&self) -> &[Bookmark] {
        &self.items
    }

    pub fn find(&self, url: &Url) -> Option<&Bookmark> {
        self.items.iter().find(|b| is_same_page(&b.url, url))
    }

    pub fn add(&mut self, url: Url, title: &str, now: i64) -> Added {
        if !matches!(url.scheme(), "http" | "https") {
            return Added::Refused;
        }
        if let Some(b) = self.find(&url) {
            return Added::Exists(b.id);
        }
        let id = Uuid::new_v4();
        self.items.insert(
            0,
            Bookmark {
                id,
                url,
                title: title.trim().to_owned(),
                added: now,
            },
        );
        Added::New(id)
    }

    pub fn remove(&mut self, id: Uuid) -> bool {
        let n = self.items.len();
        self.items.retain(|b| b.id != id);
        self.items.len() != n
    }

    pub fn rename(&mut self, id: Uuid, title: &str) -> bool {
        match self.items.iter_mut().find(|b| b.id == id) {
            Some(b) => {
                b.title = title.trim().to_owned();
                true
            }
            None => false,
        }
    }

    /// Bookmarks whose title or address contains every word of `query` (any case). An empty
    /// query lists all.
    pub fn search(&self, query: &str) -> Vec<&Bookmark> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.items
            .iter()
            .filter(|b| {
                let hay = format!("{} {}", b.title, b.url).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .collect()
    }

    /// Reads a saved file; anything unreadable is an empty list (the caller keeps the bad file).
    pub fn from_json(bytes: &[u8]) -> Option<Bookmarks> {
        serde_json::from_slice(bytes).ok()
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn add_dedups_by_page_and_refuses_non_web() {
        let mut b = Bookmarks::default();
        let Added::New(id) = b.add(u("https://a.test/x"), " A ", 1) else {
            panic!()
        };
        assert_eq!(
            b.add(u("https://A.test/x/#frag"), "again", 2),
            Added::Exists(id)
        );
        assert_eq!(b.add(u("file:///etc/hosts"), "", 3), Added::Refused);
        assert_eq!(b.add(u("javascript:alert(1)"), "", 3), Added::Refused);
        assert_eq!(b.items().len(), 1);
        assert_eq!(b.items()[0].title, "A");
    }

    #[test]
    fn newest_first_rename_remove_and_search() {
        let mut b = Bookmarks::default();
        let Added::New(a) = b.add(u("https://a.test/"), "Alpha page", 1) else {
            panic!()
        };
        let Added::New(c) = b.add(u("https://c.test/rust"), "", 2) else {
            panic!()
        };
        assert_eq!(b.items()[0].id, c);
        assert_eq!(b.items()[0].display_title(), "c.test");
        assert!(b.rename(c, "Rust notes"));
        assert_eq!(b.search("rust notes").len(), 1);
        assert_eq!(b.search("ALPHA").len(), 1);
        assert_eq!(b.search("alpha rust").len(), 0);
        assert_eq!(b.search("").len(), 2);
        assert!(b.remove(a));
        assert!(!b.remove(a));
        assert_eq!(b.items().len(), 1);
    }

    #[test]
    fn json_round_trips_and_bad_json_is_none() {
        let mut b = Bookmarks::default();
        b.add(u("https://a.test/"), "A", 1);
        assert_eq!(Bookmarks::from_json(&b.to_json()), Some(b));
        assert_eq!(Bookmarks::from_json(b"nope"), None);
    }
}
