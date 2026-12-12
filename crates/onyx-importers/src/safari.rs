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

pub fn read(env: &Env) -> Result<ImportBundle> {
    let dir = data_dir(env)?;
    let mut p = ImportedProfile {
        name: "Safari".to_owned(),
        ..Default::default()
    };
    let mut first_error = None;
    let mut readable = false;
    if let Some(b) = guard::read_opt(&dir.join("Bookmarks.plist")).map_err(fda)? {
        match parse_bookmarks(&b) {
            Ok(n) => (p.bookmarks, readable) = (n, true),
            Err(e) => {
                p.notes
                    .push(format!("Bookmarks were skipped: {}.", e.plain()));
                first_error = Some(e);
            }
        }
    }
    if let Some(db) = guard::open_sqlite_copy(&dir.join("History.db")).map_err(fda)? {
        match history(&db.conn) {
            Ok(h) => (p.history, readable) = (h, true),
            Err(e) => {
                p.notes.push(format!("History was skipped: {}.", e.plain()));
                first_error = first_error.or(Some(e));
            }
        }
    }
    if !readable {
        return Err(first_error.unwrap_or(ImportError::NotFound("Safari")));
    }
    let mut bundle = ImportBundle::new(BrowserKind::Safari);
    bundle.profiles.push(p);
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
