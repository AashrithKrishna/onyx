//! `downloads.json`: the download history. Private downloads are never written; a download
//! that was running when the app quit comes back as failed ("Interrupted"); URLs lose their
//! query and fragment (they can carry tokens).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::list::{Date, Item, State};

const SCHEMA: u32 = 1;

/// One saved download, as it sits in the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: Uuid,
    pub url: String,
    pub name: String,
    pub path: Option<PathBuf>,
    pub received: u64,
    pub total: Option<u64>,
    /// `done`, `failed`, `cancelled`.
    pub state: String,
    #[serde(default)]
    pub error: Option<String>,
    pub started: Date,
    #[serde(default)]
    pub finished: Option<Date>,
    #[serde(default)]
    pub quarantined: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    schema_version: u32,
    downloads: Vec<serde_json::Value>,
}

/// `url` without query and fragment.
pub fn strip_query(url: &Url) -> String {
    let mut u = url.clone();
    u.set_query(None);
    u.set_fragment(None);
    u.to_string()
}

impl Record {
    /// `None` for a private item.
    pub fn from_item(i: &Item) -> Option<Record> {
        if i.private {
            return None;
        }
        let (state, error) = match &i.state {
            State::Done => ("done", None),
            State::Failed(m) => ("failed", Some(m.clone())),
            State::Cancelled => ("cancelled", None),
            // Moving or paused when saved: the app quit before it ended.
            State::Waiting | State::Running | State::Paused => {
                ("failed", Some("Interrupted".into()))
            }
        };
        Some(Record {
            id: i.id,
            url: strip_query(&i.url),
            name: i.name.clone(),
            path: i.path.clone(),
            received: i.received,
            total: i.total,
            state: state.into(),
            error,
            started: i.started,
            finished: i.finished,
            quarantined: i.quarantined,
        })
    }

    /// The item again; the name is cleaned, and a record never comes back moving.
    pub fn into_item(self) -> Option<Item> {
        let url = Url::parse(&self.url).ok()?;
        let state = match self.state.as_str() {
            "done" => State::Done,
            "cancelled" => State::Cancelled,
            _ => State::Failed(self.error.unwrap_or_else(|| "Interrupted".into())),
        };
        Some(Item {
            id: self.id,
            url,
            name: crate::sanitize_name(&self.name),
            path: self.path,
            received: self.received,
            total: self.total,
            state,
            started: self.started,
            finished: self.finished,
            private: false,
            quarantined: self.quarantined,
        })
    }
}

pub struct DownloadStore {
    path: PathBuf,
    keep: usize,
}

impl DownloadStore {
    pub fn open(path: PathBuf, keep: usize) -> Self {
        DownloadStore {
            path,
            keep: keep.max(1),
        }
    }

    /// The saved records. A missing file is an empty list; a file that does not parse is moved
    /// to `downloads.json.bad` and gives an empty list. A bad record drops only itself.
    pub fn load(&self) -> Vec<Record> {
        let Ok(bytes) = std::fs::read(&self.path) else {
            return Vec::new();
        };
        match serde_json::from_slice::<File>(&bytes) {
            Ok(f) if f.schema_version <= SCHEMA => f
                .downloads
                .into_iter()
                .filter_map(|v| serde_json::from_value::<Record>(v).ok())
                .collect(),
            _ => {
                let mut bad = self.path.clone().into_os_string();
                bad.push(".bad");
                let _ = std::fs::rename(&self.path, PathBuf::from(bad));
                Vec::new()
            }
        }
    }

    /// The items to show after a load: cleaned, never moving.
    pub fn load_items(&self) -> Vec<Item> {
        self.load()
            .into_iter()
            .filter_map(Record::into_item)
            .collect()
    }

    /// Writes the newest `keep` non-private items, oldest first.
    pub fn save(&self, items: &[&Item]) -> std::io::Result<()> {
        let mut records: Vec<Record> = items.iter().filter_map(|i| Record::from_item(i)).collect();
        records.sort_by(|a, b| a.started.total_cmp(&b.started));
        let skip = records.len().saturating_sub(self.keep);
        let file = File {
            schema_version: SCHEMA,
            downloads: records
                .into_iter()
                .skip(skip)
                .map(|r| serde_json::to_value(r).expect("a record is plain data"))
                .collect(),
        };
        let bytes = serde_json::to_vec_pretty(&file).expect("a file is plain data");
        onyx_store::atomic::write(&self.path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::DownloadList;

    fn item(name: &str, private: bool, state: State, started: f64) -> Item {
        Item {
            id: Uuid::new_v4(),
            url: Url::parse("https://example.com/a/b.zip?token=SECRET#frag").unwrap(),
            name: name.into(),
            path: Some("/tmp/x".into()),
            received: 5,
            total: Some(10),
            state,
            started,
            finished: None,
            private,
            quarantined: Some(true),
        }
    }

    fn store(dir: &tempfile::TempDir) -> DownloadStore {
        DownloadStore::open(dir.path().join("downloads.json"), 200)
    }

    #[test]
    fn store_skips_private_items() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        let a = item("public.zip", false, State::Done, 1.0);
        let b = item("secret.zip", true, State::Done, 2.0);
        s.save(&[&a, &b]).unwrap();
        let text = std::fs::read_to_string(dir.path().join("downloads.json")).unwrap();
        assert!(text.contains("public.zip") && !text.contains("secret.zip"));
    }

    #[test]
    fn store_strips_query_and_fragment() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        s.save(&[&item("a.zip", false, State::Done, 1.0)]).unwrap();
        let text = std::fs::read_to_string(dir.path().join("downloads.json")).unwrap();
        assert!(!text.contains("SECRET") && !text.contains("frag"));
        assert_eq!(s.load()[0].url, "https://example.com/a/b.zip");
    }

    #[test]
    fn running_item_loads_as_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        s.save(&[&item("a.zip", false, State::Running, 1.0)])
            .unwrap();
        let loaded = s.load_items();
        assert_eq!(loaded[0].state, State::Failed("Interrupted".into()));
        let mut l = DownloadList::new(10);
        l.extend_loaded(loaded);
        assert_eq!(l.active(), 0);
    }

    #[test]
    fn corrupt_store_kept_aside_and_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("downloads.json"), "{not json").unwrap();
        let s = store(&dir);
        assert!(s.load().is_empty());
        assert!(dir.path().join("downloads.json.bad").exists());
        assert!(!dir.path().join("downloads.json").exists());
        assert!(
            DownloadStore::open(dir.path().join("none.json"), 5)
                .load()
                .is_empty()
        );
    }

    #[test]
    fn save_is_atomic_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        let a = item("a.zip", false, State::Done, 1.0);
        let b = item("b.zip", false, State::Failed("boom".into()), 2.0);
        s.save(&[&a, &b]).unwrap();
        let back = s.load_items();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].id, a.id);
        assert_eq!(back[1].state, State::Failed("boom".into()));
        // No temporary file is left behind.
        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn loaded_names_are_resanitised() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        s.save(&[&item("x", false, State::Done, 1.0)]).unwrap();
        let path = dir.path().join("downloads.json");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\"x\"", "\"../a\\u202egpj.exe\"");
        std::fs::write(&path, text).unwrap();
        let name = s.load_items().remove(0).name;
        assert!(!name.contains('/') && !name.contains('\u{202e}'), "{name}");
    }

    #[test]
    fn capped_at_keep_newest() {
        let dir = tempfile::tempdir().unwrap();
        let s = DownloadStore::open(dir.path().join("downloads.json"), 2);
        let items: Vec<Item> = (0..4)
            .map(|n| item(&format!("f{n}"), false, State::Done, f64::from(n)))
            .collect();
        let refs: Vec<&Item> = items.iter().collect();
        s.save(&refs).unwrap();
        let names: Vec<_> = s.load().into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["f2", "f3"]);
    }

    #[test]
    fn a_bad_record_drops_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("downloads.json"),
            r#"{"schemaVersion":1,"downloads":[{"nonsense":1}]}"#,
        )
        .unwrap();
        assert!(store(&dir).load().is_empty());
        assert!(dir.path().join("downloads.json").exists());
    }
}
