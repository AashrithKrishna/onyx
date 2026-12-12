//! Chrome, Brave, Edge, Vivaldi, Opera and the Chromium parts of Arc, Dia and Ardia.
//! Bookmarks (JSON), History (SQLite copy), Preferences (search engine, extensions) and the
//! session file (SNSS, best effort).

use crate::guard;
use crate::model::*;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CHROME_EPOCH_OFFSET: i64 = 11_644_473_600;

pub fn read(env: &Env, kind: BrowserKind) -> Result<ImportBundle> {
    read_filtered(env, kind, None)
}

/// `only`: the profile folder names to read (None: all).
pub fn read_filtered(
    env: &Env,
    kind: BrowserKind,
    only: Option<&[String]>,
) -> Result<ImportBundle> {
    let roots = env.data_dirs(kind);
    let mut bundle = ImportBundle::new(kind);
    let mut first_error = None;
    for root in &roots {
        let base = user_data_dir(root);
        let state = local_state(&base);
        let dirs = match profile_dirs(&base) {
            Ok(d) => d,
            Err(e) => {
                first_error = first_error.or(Some(e));
                continue;
            }
        };
        for (dir_name, dir) in dirs {
            if only.is_some_and(|o| !o.contains(&dir_name)) {
                continue;
            }
            let name = state
                .names
                .get(&dir_name)
                .cloned()
                .unwrap_or_else(|| dir_name.clone());
            // One unreadable profile must not hide the others.
            match read_profile(&dir, &name) {
                Ok(mut p) => {
                    p.id = dir_name;
                    bundle.profiles.push(p)
                }
                Err(e) => {
                    bundle.notes.push(format!(
                        "Profile \u{201c}{name}\u{201d} was skipped: {}.",
                        e.plain()
                    ));
                    first_error = first_error.or(Some(e));
                }
            }
        }
    }
    if bundle.profiles.is_empty() {
        return Err(first_error.unwrap_or(ImportError::NotFound(kind.name())));
    }
    Ok(bundle)
}

/// The profiles a person can pick from, by the name they gave them; the last used is flagged.
pub fn list_profiles(env: &Env, kind: BrowserKind) -> Result<Vec<ProfileInfo>> {
    let mut out = Vec::new();
    for root in env.data_dirs(kind) {
        let base = user_data_dir(&root);
        let state = local_state(&base);
        for (id, _) in profile_dirs(&base)? {
            out.push(ProfileInfo {
                name: state.names.get(&id).cloned().unwrap_or_else(|| id.clone()),
                last_used: state.last_used.as_deref() == Some(id.as_str()),
                id,
            });
        }
    }
    Ok(out)
}

/// Arc, Dia and Ardia keep Chromium's folder in `User Data`; Opera keeps profile files in the root.
pub fn user_data_dir(root: &Path) -> PathBuf {
    let ud = root.join("User Data");
    if ud.is_dir() { ud } else { root.to_path_buf() }
}

fn has_profile_files(dir: &Path) -> bool {
    ["Bookmarks", "History", "Preferences"]
        .iter()
        .any(|f| dir.join(f).is_file())
}

/// Profile folders: "Default", "Profile N", and any other folder `Local State` lists as a profile.
pub fn profile_dirs(base: &Path) -> Result<Vec<(String, PathBuf)>> {
    let listed = local_state(base).names;
    let mut out: Vec<(String, PathBuf)> = guard::list_dir(base)?
        .into_iter()
        .filter(|p| p.is_dir())
        .filter_map(|p| {
            let n = p.file_name()?.to_str()?.to_owned();
            ((n == "Default" || n.starts_with("Profile ") || listed.contains_key(&n))
                && has_profile_files(&p))
            .then_some((n, p))
        })
        .collect();
    if out.is_empty() && has_profile_files(base) {
        out.push(("Default".to_owned(), base.to_path_buf()));
    }
    Ok(out)
}

#[derive(Default)]
pub struct LocalState {
    /// Directory name -> the name the person gave the profile.
    pub names: BTreeMap<String, String>,
    pub last_used: Option<String>,
}

/// `Local State`: only the profile names and the last used profile are kept.
pub fn local_state(base: &Path) -> LocalState {
    #[derive(serde::Deserialize, Default)]
    struct State {
        #[serde(default)]
        profile: Prof,
    }
    #[derive(serde::Deserialize, Default)]
    struct Prof {
        #[serde(default)]
        info_cache: BTreeMap<String, Info>,
        last_used: Option<String>,
    }
    #[derive(serde::Deserialize, Default)]
    struct Info {
        name: Option<String>,
    }
    let state: State = guard::read_opt(&base.join("Local State"))
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    LocalState {
        names: state
            .profile
            .info_cache
            .into_iter()
            .filter_map(|(k, v)| v.name.filter(|n| !n.is_empty()).map(|n| (k, n)))
            .collect(),
        last_used: state.profile.last_used,
    }
}

/// Directory name -> the name the person gave the profile, from `Local State`.
pub fn profile_names(base: &Path) -> BTreeMap<String, String> {
    local_state(base).names
}

pub fn read_profile(dir: &Path, name: &str) -> Result<ImportedProfile> {
    let mut p = ImportedProfile {
        name: name.to_owned(),
        ..Default::default()
    };
    match guard::read_opt(&dir.join("Bookmarks")) {
        Ok(Some(b)) => match parse_bookmarks(&b) {
            Ok(n) => p.bookmarks = n,
            Err(e) => p
                .notes
                .push(format!("Bookmarks were skipped: {}.", e.plain())),
        },
        Ok(None) => {}
        Err(e) if e.is_permission() => return Err(e),
        Err(e) => p
            .notes
            .push(format!("Bookmarks were skipped: {}.", e.plain())),
    }
    match read_history(&dir.join("History")) {
        Ok(h) => p.history = h,
        Err(e) if e.is_permission() => return Err(e),
        Err(e) => p.notes.push(format!("History was skipped: {}.", e.plain())),
    }
    let mut prefs = Vec::new();
    for f in ["Secure Preferences", "Preferences"] {
        match guard::read_opt(&dir.join(f)) {
            Ok(Some(b)) => prefs.push(b),
            Ok(None) => {}
            Err(e) if e.is_permission() => return Err(e),
            Err(_) => p.notes.push(
                "Search engine and extensions were skipped: a settings file was busy.".into(),
            ),
        }
    }
    p.extension_ids = extension_ids(&prefs);
    p.search_engine = prefs.iter().rev().find_map(|b| search_engine(b));
    let tabs = session_tabs(dir);
    if !tabs.is_empty() {
        p.spaces.push(ImportedSpace {
            name: name.to_owned(),
            tabs,
            ..Default::default()
        });
    }
    Ok(p)
}

pub fn parse_bookmarks(bytes: &[u8]) -> Result<Vec<Node>> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| ImportError::Malformed {
        what: "Bookmarks",
        detail: e.to_string(),
    })?;
    fn node(v: &Value) -> Option<Node> {
        let title = v["name"].as_str().unwrap_or("");
        // A node without a "type" but with a url is still a bookmark.
        let kind = v["type"]
            .as_str()
            .or_else(|| v["url"].is_string().then_some("url"))?;
        match kind {
            "url" => {
                let url = v["url"].as_str()?;
                is_web_url(url).then(|| Node::tab(url, title))
            }
            "folder" => Some(Node::folder(
                title,
                v["children"]
                    .as_array()
                    .map(|c| c.iter().filter_map(node).collect())
                    .unwrap_or_default(),
            )),
            _ => None,
        }
    }
    let mut out = Vec::new();
    for (key, fallback) in [
        ("bookmark_bar", "Bookmarks bar"),
        ("other", "Other bookmarks"),
        ("synced", "Mobile bookmarks"),
    ] {
        if let Some(Node::Folder { title, children }) = node(&v["roots"][key])
            && !children.is_empty()
        {
            out.push(Node::folder(
                if title.is_empty() { fallback } else { &title },
                children,
            ));
        }
    }
    Ok(out)
}

pub fn read_history(path: &Path) -> Result<Vec<HistoryEntry>> {
    let Some(db) = guard::open_sqlite_copy(path)? else {
        return Ok(Vec::new());
    };
    history_from(&db.conn)
}

pub fn history_from(conn: &rusqlite::Connection) -> Result<Vec<HistoryEntry>> {
    let mut stmt = conn.prepare(
        "SELECT url, title, visit_count, last_visit_time FROM urls WHERE visit_count > 0",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    Ok(rows
        .filter_map(|r| r.ok())
        .filter(|(u, ..)| is_web_url(u))
        .map(|(url, title, count, t)| HistoryEntry {
            url,
            title: title.unwrap_or_default(),
            visit_count: count.clamp(0, u32::MAX as i64) as u32,
            last_visit: t / 1_000_000 - CHROME_EPOCH_OFFSET,
        })
        .collect())
}

/// Web Store extensions that are enabled. Chromium's built-in and unpacked ones are left out.
pub fn extension_ids(prefs: &[Vec<u8>]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for b in prefs {
        let Ok(v) = serde_json::from_slice::<Value>(b) else {
            continue;
        };
        let Some(settings) = v["extensions"]["settings"].as_object() else {
            continue;
        };
        let mut keys: Vec<&String> = settings.keys().collect();
        keys.sort();
        for id in keys {
            let e = &settings[id];
            let disabled = match &e["disable_reasons"] {
                Value::Array(a) => !a.is_empty(),
                Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
                _ => false,
            };
            if e["from_webstore"].as_bool() == Some(true)
                && !disabled
                && e["state"].as_i64() != Some(0)
                && !ids.contains(id)
            {
                ids.push(id.clone());
            }
        }
    }
    ids
}

pub fn search_engine(prefs: &[u8]) -> Option<SearchEngine> {
    let v: Value = serde_json::from_slice(prefs).ok()?;
    let d = &v["default_search_provider_data"]["template_url_data"];
    let name = d["short_name"].as_str().or_else(|| d["keyword"].as_str());
    if let Some(name) = name {
        return Some(SearchEngine {
            name: name.to_owned(),
            url_template: d["url"].as_str().map(str::to_owned),
        });
    }
    let old = &v["default_search_provider"];
    let url = old["search_url"].as_str()?;
    Some(SearchEngine {
        name: old["name"].as_str().unwrap_or(url).to_owned(),
        url_template: Some(url.to_owned()),
    })
}

// MARK: - Session (SNSS)

fn session_tabs(dir: &Path) -> Vec<Node> {
    // Open tabs are optional, so an unreadable Sessions folder just means none.
    let mut files: Vec<PathBuf> = guard::list_dir(&dir.join("Sessions"))
        .unwrap_or_default()
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("Session_"))
        })
        .collect();
    files.push(dir.join("Current Session"));
    files
        .iter()
        .rev()
        .find_map(|f| {
            guard::read_opt(f)
                .ok()
                .flatten()
                .map(|b| parse_snss(&b))
                .filter(|t| !t.is_empty())
        })
        .unwrap_or_default()
}

/// Best effort: the current page of each open tab, from the navigation commands in the file.
/// Anything unexpected ends the parse with what was read so far; this never panics.
pub fn parse_snss(data: &[u8]) -> Vec<Node> {
    const UPDATE_NAV: u8 = 6;
    const SELECTED_NAV: u8 = 7;
    const TAB_CLOSED: u8 = 16;
    if data.len() < 8 || &data[..4] != b"SNSS" {
        return Vec::new();
    }
    let mut order: Vec<i32> = Vec::new();
    let mut navs: BTreeMap<i32, BTreeMap<i32, (String, String)>> = BTreeMap::new();
    let mut selected: BTreeMap<i32, i32> = BTreeMap::new();
    let mut closed: Vec<i32> = Vec::new();
    let mut pos = 8;
    while pos + 3 <= data.len() {
        let size = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        if size == 0 || pos + 2 + size > data.len() {
            break;
        }
        let id = data[pos + 2];
        let payload = &data[pos + 3..pos + 2 + size];
        pos += 2 + size;
        let i32_at = |o: usize| {
            payload
                .get(o..o + 4)
                .map(|b| i32::from_le_bytes(b.try_into().expect("4 bytes")))
        };
        match id {
            UPDATE_NAV => {
                // A pickle: its own size, tab id, index, url (len + bytes), title (len + UTF-16).
                let (Some(tab), Some(index), Some(ulen)) = (i32_at(4), i32_at(8), i32_at(12))
                else {
                    continue;
                };
                let Ok(ulen) = usize::try_from(ulen) else {
                    continue;
                };
                let Some(url) = payload
                    .get(16..16 + ulen)
                    .and_then(|b| std::str::from_utf8(b).ok())
                else {
                    continue;
                };
                let tpos = 16 + ulen.div_ceil(4) * 4;
                let title = i32_at(tpos)
                    .and_then(|n| usize::try_from(n).ok())
                    .and_then(|n| payload.get(tpos + 4..tpos + 4 + n * 2))
                    .map(|b| {
                        String::from_utf16_lossy(
                            &b.as_chunks::<2>()
                                .0
                                .iter()
                                .map(|c| u16::from_le_bytes(*c))
                                .collect::<Vec<_>>(),
                        )
                    })
                    .unwrap_or_default();
                if !order.contains(&tab) {
                    order.push(tab);
                }
                navs.entry(tab)
                    .or_default()
                    .insert(index, (url.to_owned(), title));
            }
            SELECTED_NAV => {
                if let (Some(tab), Some(index)) = (i32_at(0), i32_at(4)) {
                    selected.insert(tab, index);
                }
            }
            TAB_CLOSED => {
                if let Some(tab) = i32_at(0) {
                    closed.push(tab);
                }
            }
            _ => {}
        }
    }
    order
        .into_iter()
        .filter(|t| !closed.contains(t))
        .filter_map(|t| {
            let n = &navs[&t];
            let (url, title) = selected
                .get(&t)
                .and_then(|i| n.get(i))
                .or_else(|| n.values().next_back())?;
            is_web_url(url).then(|| Node::tab(url, title))
        })
        .collect()
}

/// Test helper: builds a minimal SNSS file the parser above reads.
#[cfg(test)]
pub fn build_snss(tabs: &[(i32, &str, &str)], closed: &[i32]) -> Vec<u8> {
    fn cmd(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.extend(((payload.len() + 1) as u16).to_le_bytes());
        out.push(id);
        out.extend(payload);
    }
    let mut out = b"SNSS".to_vec();
    out.extend(3i32.to_le_bytes());
    for (tab, url, title) in tabs {
        let mut p = vec![0u8; 4];
        p.extend(tab.to_le_bytes());
        p.extend(0i32.to_le_bytes());
        p.extend((url.len() as i32).to_le_bytes());
        p.extend(url.as_bytes());
        p.resize(p.len().div_ceil(4) * 4, 0);
        let units: Vec<u16> = title.encode_utf16().collect();
        p.extend((units.len() as i32).to_le_bytes());
        for u in units {
            p.extend(u.to_le_bytes());
        }
        cmd(&mut out, 6, &p);
    }
    for t in closed {
        let mut p = t.to_le_bytes().to_vec();
        p.extend(0i64.to_le_bytes());
        cmd(&mut out, 16, &p);
    }
    out
}
