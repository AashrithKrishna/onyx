//! Bookmarks: pages the user saved on purpose, listed in the Library, each in at most one folder
//! (folders are names; a bookmark without one is listed under "Other bookmarks"). Plain data, one
//! JSON file.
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
    /// The folder it is in; files from before folders have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

/// Characters kept of a folder name.
pub const FOLDER_CHARS: usize = 40;

/// A folder name tidied: one line, single spaces, at most `FOLDER_CHARS`; `None` when empty.
pub fn folder_name(name: &str) -> Option<String> {
    let name: String = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(FOLDER_CHARS)
        .collect();
    let name = name.trim().to_owned();
    (!name.is_empty()).then_some(name)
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

/// Where bookmarks were before an organize, so it can be undone.
pub type Placement = Vec<(Uuid, Option<String>)>;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmarks {
    /// Newest first.
    items: Vec<Bookmark>,
    /// The folders before the last organize (not saved: it lasts until Onyx quits).
    #[serde(skip)]
    undo: Option<Placement>,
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
                folder: None,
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

    /// Puts a bookmark in a folder (an existing one is matched in any case), or in none.
    pub fn set_folder(&mut self, id: Uuid, folder: Option<&str>) -> bool {
        let folder = folder.and_then(folder_name).map(|f| self.existing_name(&f));
        match self.items.iter_mut().find(|b| b.id == id) {
            Some(b) if b.folder != folder => {
                b.folder = folder;
                // Moved by hand since the last organize: undoing that leaves it where it is.
                if let Some(undo) = &mut self.undo {
                    undo.retain(|(i, _)| *i != id);
                }
                true
            }
            _ => false,
        }
    }

    /// `name` as an existing folder spells it, else as given.
    fn existing_name(&self, name: &str) -> String {
        let lower = name.to_lowercase();
        self.folders()
            .into_iter()
            .find(|f| f.to_lowercase() == lower)
            .unwrap_or_else(|| name.to_owned())
    }

    /// The folder names in use, A to Z (any case).
    pub fn folders(&self) -> Vec<String> {
        let mut names: Vec<String> = vec![];
        for f in self.items.iter().filter_map(|b| b.folder.as_ref()) {
            if !names.iter().any(|n| n == f) {
                names.push(f.clone());
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    /// Moves each listed bookmark into its group's folder, in one step that `undo_organize`
    /// takes back. Unknown ids are skipped. Returns how many bookmarks moved.
    pub fn organize(&mut self, groups: &[(String, Vec<Uuid>)]) -> usize {
        let before: Placement = self
            .items
            .iter()
            .map(|b| (b.id, b.folder.clone()))
            .collect();
        let mut moved = 0;
        for (name, ids) in groups {
            for id in ids {
                if self.set_folder(*id, Some(name)) {
                    moved += 1;
                }
            }
        }
        if moved > 0 {
            let changed = |(id, was): &(Uuid, Option<String>)| {
                self.items.iter().any(|b| b.id == *id && b.folder != *was)
            };
            self.undo = Some(before.into_iter().filter(changed).collect());
        }
        moved
    }

    pub fn can_undo_organize(&self) -> bool {
        self.undo.as_ref().is_some_and(|u| !u.is_empty())
    }

    /// Puts the bookmarks the last organize moved back in the folders they had.
    pub fn undo_organize(&mut self) -> bool {
        let Some(before) = self.undo.take() else {
            return false;
        };
        for (id, folder) in before {
            if let Some(b) = self.items.iter_mut().find(|b| b.id == id) {
                b.folder = folder;
            }
        }
        true
    }

    /// Bookmarks whose title or address contains every word of `query` (any case). An empty
    /// query lists all.
    pub fn search(&self, query: &str) -> Vec<&Bookmark> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.items
            .iter()
            .filter(|b| {
                let folder = b.folder.as_deref().unwrap_or("");
                let hay = format!("{} {} {folder}", b.title, b.url).to_lowercase();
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

    #[test]
    fn folders_organize_and_undo() {
        let mut b = Bookmarks::default();
        let Added::New(a) = b.add(u("https://a.test/"), "Rust book", 1) else {
            panic!()
        };
        let Added::New(c) = b.add(u("https://c.test/"), "Pasta", 2) else {
            panic!()
        };
        assert!(b.set_folder(a, Some("  coding\n stuff ")));
        assert_eq!(b.items()[1].folder.as_deref(), Some("coding stuff"));
        // An existing folder keeps its spelling; the same folder again changes nothing.
        assert!(b.set_folder(c, Some("Coding Stuff")));
        assert_eq!(b.items()[0].folder.as_deref(), Some("coding stuff"));
        assert!(!b.set_folder(c, Some("CODING STUFF")));
        assert_eq!(b.folders(), ["coding stuff"]);
        assert_eq!(b.search("coding").len(), 2);
        assert!(b.set_folder(c, Some("   ")));
        assert_eq!(b.items()[0].folder, None);
        assert!(!b.can_undo_organize());
        let moved = b.organize(&[
            ("Recipes".into(), vec![c, Uuid::new_v4()]),
            ("Zed".into(), vec![a]),
        ]);
        assert_eq!(moved, 2);
        assert_eq!(b.folders(), ["Recipes", "Zed"]);
        assert!(b.undo_organize());
        assert_eq!(b.items()[0].folder, None);
        assert_eq!(b.items()[1].folder.as_deref(), Some("coding stuff"));
        assert!(!b.undo_organize());
        // Folders are saved; the undo step is not; old files read without folders.
        let back = Bookmarks::from_json(&b.to_json()).unwrap();
        assert_eq!(back.items()[1].folder.as_deref(), Some("coding stuff"));
        let old = br#"{"items":[{"id":"6f0c1c9e-8a9e-4c33-9d2e-1f4f7f2a0b11","url":"https://x.test/","title":"X","added":1}]}"#;
        assert_eq!(Bookmarks::from_json(old).unwrap().items()[0].folder, None);
    }
}
