//! Safari: `~/Library/Safari/Bookmarks.plist` and `History.db`. Both need Full Disk Access.

use crate::guard;
use crate::model::*;
use rusqlite::Connection;

const COCOA_TO_UNIX: i64 = 978_307_200;

/// A macOS privacy refusal looks like a plain permission error.
fn fda(e: ImportError) -> ImportError {
    match e {
        ImportError::Io { source, .. } if source.kind() == std::io::ErrorKind::PermissionDenied => {
            ImportError::NeedsFullDiskAccess
        }
        other => other,
    }
}

/// The folder holding Safari's files: `~/Library/Safari`, or the same folder inside Safari's container.
/// A refusal by macOS is `NeedsFullDiskAccess`, never "no Safari data".
fn data_dir(env: &Env) -> Result<std::path::PathBuf> {
    let mut denied = false;
    for dir in env.safari_dirs() {
        for f in ["Bookmarks.plist", "History.db"] {
            match std::fs::metadata(dir.join(f)) {
                Ok(_) => return Ok(dir),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => denied = true,
                Err(_) => {}
            }
        }
    }
    Err(if denied {
        ImportError::NeedsFullDiskAccess
    } else {
        ImportError::NotFound("Safari")
    })
}

/// The id of the profile Safari starts with (its own name for it is "Personal").
pub const DEFAULT_PROFILE: &str = "DefaultProfile";

/// A Safari profile (Sonoma and later). The default profile's files are in Safari's main folder;
/// each other profile has a folder named by its UUID under `Profiles` in Safari's container.
struct SafariProfile {
    id: String,
    name: String,
    /// Folders that may hold this profile's `History.db` (named by external uuid or server id).
    keys: Vec<String>,
    /// SafariTabs.db row id, to find its tab groups.
    row: Option<i64>,
}

fn tabs_db(env: &Env) -> Result<Option<guard::SqliteCopy>> {
    for dir in env.safari_dirs() {
        if let Some(db) = guard::open_sqlite_copy(&dir.join("SafariTabs.db")).map_err(fda)? {
            return Ok(Some(db));
        }
    }
    Ok(None)
}

/// Profiles named in SafariTabs.db: `bookmarks` rows with parent 0, type 1, subtype 2. A missing
/// or changed table means no extra profiles, never an error.
fn named_profiles(conn: &Connection) -> Vec<SafariProfile> {
    let q = |sql: &str| -> rusqlite::Result<Vec<SafariProfile>> {
        let mut st = conn.prepare(sql)?;
        let rows = st.query_map([], |r| {
            let title: Option<String> = r.get(1)?;
            let ext: Option<String> = r.get(2)?;
            let srv: Option<String> = r.get(3)?;
            // Joined onto a path below, so only ordinary folder names are kept.
            let keys: Vec<String> = [ext, srv]
                .into_iter()
                .flatten()
                .filter(|k| guard::safe_component(k))
                .collect();
            Ok(SafariProfile {
                id: keys.first().cloned().unwrap_or_default(),
                name: title
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Profile".into()),
                keys,
                row: r.get(0)?,
            })
        })?;
        Ok(rows
            .filter_map(|r| r.ok())
            .filter(|p| !p.id.is_empty())
            .collect())
    };
    q("SELECT id, title, external_uuid, server_id FROM bookmarks WHERE parent = 0 AND type = 1 AND subtype = 2 ORDER BY id")
        .or_else(|_| q("SELECT id, title, external_uuid, NULL FROM bookmarks WHERE parent = 0 AND type = 1 AND subtype = 2 ORDER BY id"))
        .unwrap_or_default()
}

/// Tab groups of a profile as spaces: each group's title and its tabs (`bookmarks` rows of
/// type 0 whose parent is the group). `profile_row` None is the default profile (groups whose
/// parent is not another profile).
fn tab_groups(
    conn: &Connection,
    profile_row: Option<i64>,
    profile_rows: &[i64],
) -> Vec<ImportedSpace> {
    let groups = (|| -> rusqlite::Result<Vec<(i64, String, i64)>> {
        let mut st = conn.prepare("SELECT id, COALESCE(title, ''), parent FROM bookmarks WHERE type = 1 AND subtype = 0 AND title IS NOT NULL AND title != '' ORDER BY id")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })()
    .unwrap_or_default();
    let mut out = Vec::new();
    for (id, title, parent) in groups {
        let mine = match profile_row {
            Some(row) => parent == row,
            None => !profile_rows.contains(&parent),
        };
        if !mine {
            continue;
        }
        let tabs: Vec<Node> = (|| -> rusqlite::Result<Vec<Node>> {
            let mut st = conn.prepare("SELECT COALESCE(title, ''), url FROM bookmarks WHERE type = 0 AND parent = ?1 AND url IS NOT NULL ORDER BY order_index")
                .or_else(|_| conn.prepare("SELECT COALESCE(title, ''), url FROM bookmarks WHERE type = 0 AND parent = ?1 AND url IS NOT NULL"))?;
            let rows = st.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            Ok(rows
                .filter_map(|r| r.ok())
                .filter(|(_, u)| is_web_url(u))
                .map(|(t, u)| Node::tab(&u, &t))
                .collect())
        })()
        .unwrap_or_default();
        if !tabs.is_empty() {
            out.push(ImportedSpace {
                name: title,
                tabs,
                ..Default::default()
            });
        }
    }
    out
}

fn profile_history_db(env: &Env, p: &SafariProfile) -> std::path::PathBuf {
    for dir in env.safari_dirs() {
        for k in &p.keys {
            let f = dir.join("Profiles").join(k).join("History.db");
            if f.is_file() {
                return f;
            }
        }
    }
    // Not found: a path that does not exist, so the profile reads as empty.
    env.safari_dir()
        .join("Profiles")
        .join(&p.id)
        .join("History.db")
}

/// The profiles to choose from. Safari without profiles lists none (nothing to choose).
pub fn list_profiles(env: &Env) -> Result<Vec<ProfileInfo>> {
    let Some(db) = tabs_db(env)? else {
        return Ok(Vec::new());
    };
    let named = named_profiles(&db.conn);
    if named.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = vec![ProfileInfo {
        id: DEFAULT_PROFILE.into(),
        name: "Personal".into(),
        last_used: true,
    }];
    out.extend(named.into_iter().map(|p| ProfileInfo {
        id: p.id,
        name: p.name,
        last_used: false,
    }));
    Ok(out)
}

/// One profile's bookmarks and history from a folder (the default's is Safari's main folder).
fn read_folder(
    p: &mut ImportedProfile,
    bookmarks: Option<&std::path::Path>,
    history_db: &std::path::Path,
) -> Result<(bool, Option<ImportError>)> {
    let mut first_error = None;
    let mut readable = false;
    if let Some(path) = bookmarks
        && let Some(b) = guard::read_opt(path).map_err(fda)?
    {
        match parse_bookmarks(&b) {
            Ok(n) => (p.bookmarks, readable) = (n, true),
            Err(e) => {
                p.notes
                    .push(format!("Bookmarks were skipped: {}.", e.plain()));
                first_error = Some(e);
            }
        }
    }
    if let Some(db) = guard::open_sqlite_copy(history_db).map_err(fda)? {
        match history(&db.conn) {
            Ok(h) => (p.history, readable) = (h, true),
            Err(e) => {
                p.notes.push(format!("History was skipped: {}.", e.plain()));
                first_error = first_error.or(Some(e));
            }
        }
    }
    Ok((readable, first_error))
}

pub fn read(env: &Env) -> Result<ImportBundle> {
    let dir = data_dir(env)?;
    // Profiles and tab groups live in SafariTabs.db; without it Safari is one profile.
    let tabs = tabs_db(env).ok().flatten();
    let named = tabs
        .as_ref()
        .map(|d| named_profiles(&d.conn))
        .unwrap_or_default();
    let rows: Vec<i64> = named.iter().filter_map(|p| p.row).collect();
    let multi = !named.is_empty();
    let mut p = ImportedProfile {
        id: if multi {
            DEFAULT_PROFILE.into()
        } else {
            String::new()
        },
        name: if multi { "Personal" } else { "Safari" }.to_owned(),
        ..Default::default()
    };
    let (mut readable, first_error) = read_folder(
        &mut p,
        Some(&dir.join("Bookmarks.plist")),
        &dir.join("History.db"),
    )?;
    if let Some(t) = &tabs {
        p.spaces = tab_groups(&t.conn, None, &rows);
    }
    readable |= !p.spaces.is_empty();
    if !readable && !multi {
        return Err(first_error.unwrap_or(ImportError::NotFound("Safari")));
    }
    let mut bundle = ImportBundle::new(BrowserKind::Safari);
    bundle.profiles.push(p);
    for sp in &named {
        let mut q = ImportedProfile {
            id: sp.id.clone(),
            name: sp.name.clone(),
            ..Default::default()
        };
        let folder = profile_history_db(env, sp);
        let bookmarks = folder.with_file_name("Bookmarks.plist");
        match read_folder(&mut q, Some(&bookmarks), &folder) {
            Ok(_) => {}
            Err(e) if e.is_permission() => return Err(e),
            Err(e) => q.notes.push(format!("Could not be read: {}.", e.plain())),
        }
        if let Some(t) = &tabs {
            q.spaces = tab_groups(&t.conn, sp.row, &rows);
        }
        bundle.profiles.push(q);
    }
    Ok(bundle)
}

pub fn parse_bookmarks(bytes: &[u8]) -> Result<Vec<Node>> {
    let v: plist::Value = plist::from_bytes(bytes).map_err(|e| ImportError::Malformed {
        what: "Bookmarks.plist",
        detail: e.to_string(),
    })?;
    fn node(d: &plist::Dictionary) -> Option<Node> {
        match d.get("WebBookmarkType")?.as_string()? {
            "WebBookmarkTypeLeaf" => {
                let url = d.get("URLString")?.as_string().filter(|u| is_web_url(u))?;
                let title = d
                    .get("URIDictionary")
                    .and_then(|u| u.as_dictionary())
                    .and_then(|u| u.get("title"))
                    .and_then(|t| t.as_string())
                    .unwrap_or("");
                Some(Node::tab(url, title))
            }
            "WebBookmarkTypeList" => {
                let title = d.get("Title").and_then(|t| t.as_string()).unwrap_or("");
                let title = match title {
                    "BookmarksBar" => "Favorites",
                    "BookmarksMenu" => "Bookmarks menu",
                    t => t,
                };
                let children = d
                    .get("Children")
                    .and_then(|c| c.as_array())
                    .map(|c| {
                        c.iter()
                            .filter_map(|x| x.as_dictionary().and_then(node))
                            .collect()
                    })
                    .unwrap_or_default();
                Some(Node::folder(title, children))
            }
            _ => None,
        }
    }
    let root = v.as_dictionary().ok_or_else(|| ImportError::Malformed {
        what: "Bookmarks.plist",
        detail: "not a dictionary".into(),
    })?;
    let mut out = Vec::new();
    for c in root
        .get("Children")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
    {
        let Some(d) = c.as_dictionary() else { continue };
        if d.get("Title").and_then(|t| t.as_string()) == Some("com.apple.ReadingList") {
            continue;
        }
        if let Some(Node::Folder { title, children }) = node(d) {
            if !children.is_empty() {
                out.push(Node::folder(&title, children));
            }
        } else if let Some(n) = node(d) {
            out.push(n);
        }
    }
    Ok(out)
}

pub fn history(conn: &Connection) -> Result<Vec<HistoryEntry>> {
    let mut stmt = conn.prepare(
        "SELECT i.url, i.visit_count,
                (SELECT v.title FROM history_visits v WHERE v.history_item = i.id AND v.title IS NOT NULL ORDER BY v.visit_time DESC LIMIT 1),
                (SELECT MAX(v.visit_time) FROM history_visits v WHERE v.history_item = i.id)
         FROM history_items i",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<f64>>(3)?,
        ))
    })?;
    Ok(rows
        .filter_map(|r| r.ok())
        .filter(|(u, ..)| is_web_url(u))
        .map(|(url, c, title, t)| HistoryEntry {
            url,
            title: title.unwrap_or_default(),
            visit_count: c.clamp(0, u32::MAX as i64) as u32,
            last_visit: t.map_or(0, |t| t as i64 + COCOA_TO_UNIX),
        })
        .collect())
}
