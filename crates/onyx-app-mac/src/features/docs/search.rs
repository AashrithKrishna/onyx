//! Finding docs from the command bar: each doc's title and plain text sit in a `docs` full-text
//! table in the history database (separate from page text), refreshed on every save.

use std::path::{Path, PathBuf};

use onyx_history::{DocMatch, HistoryDb, PageMatch};

/// The profile docs are filed under (the history database's one profile).
const PROFILE: &str = "default";
const MAX_RESULTS: usize = 5;

fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("History").join("history.db")
}

fn open(data_dir: &Path) -> Option<HistoryDb> {
    HistoryDb::open(&db_path(data_dir), PROFILE).ok()
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn data_dir() -> Option<PathBuf> {
    crate::context::context().map(|cx| cx.data_dir.clone())
}

/// Stores (or replaces) a doc's title and plain text. Call it on save.
pub fn index(uuid: &str, title: &str, text: &str) {
    if let Some(dir) = data_dir() {
        index_in(&dir, uuid, title, text);
    }
}

#[allow(dead_code, reason = "public API for the doc tools and the self-test")]
/// Forgets a doc. Call it when the doc is deleted.
pub fn remove(uuid: &str) {
    if let Some(dir) = data_dir() {
        remove_in(&dir, uuid);
    }
}

pub fn index_in(data_dir: &Path, uuid: &str, title: &str, text: &str) {
    if let Some(mut db) = open(data_dir)
        && let Err(e) = db.index_doc(uuid, title, text, unix_now())
    {
        eprintln!("onyx: docs search could not index {uuid}: {e}");
    }
}

pub fn remove_in(data_dir: &Path, uuid: &str) {
    if let Some(mut db) = open(data_dir) {
        let _ = db.remove_doc(uuid);
    }
}

pub fn find_in(data_dir: &Path, query: &str) -> Vec<DocMatch> {
    open(data_dir)
        .and_then(|db| db.search_docs(query, MAX_RESULTS).ok())
        .unwrap_or_default()
}

/// The command bar's view of the matches: a result titled with the doc and opening `onyx-doc:<uuid>`.
pub fn page_matches(data_dir: &Path, query: &str) -> Vec<PageMatch> {
    find_in(data_dir, query)
        .into_iter()
        .map(|m| PageMatch {
            open_url: format!("onyx-doc:{}", m.uuid),
            url: format!("onyx-doc:{}", m.uuid),
            title: m.title,
            snippet: m.snippet,
        })
        .collect()
}
