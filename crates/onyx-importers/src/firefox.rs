//! Firefox and Zen: `places.sqlite` (bookmarks, history), session files in mozLz4 (open tabs; for Zen
//! also spaces, essentials, pinned tabs and folders), `extensions.json`, the search engine.

use crate::guard;
use crate::model::*;
use crate::mozlz4;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn read(env: &Env, kind: BrowserKind) -> Result<ImportBundle> {
    let mut bundle = ImportBundle::new(kind);
    for root in env.data_dirs(kind) {
        for dir in guard::list_dir(&root.join("Profiles"))?
            .into_iter()
            .filter(|p| p.is_dir())
        {
            if !(dir.join("places.sqlite").is_file()
                || dir.join("sessionstore.jsonlz4").is_file()
                || dir.join("zen-sessions.jsonlz4").is_file())
            {
                continue;
            }
            let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let name = dir_name
                .split_once('.')
                .map_or(dir_name, |(_, n)| n)
                .to_owned();
            bundle
                .profiles
                .push(read_profile(&dir, &name, kind == BrowserKind::Zen)?);
        }
    }
    if bundle.profiles.is_empty() {
        return Err(ImportError::NotFound(kind.name()));
    }
    Ok(bundle)
}

pub fn read_profile(dir: &Path, name: &str, zen: bool) -> Result<ImportedProfile> {
    let mut p = ImportedProfile {
        name: name.to_owned(),
        ..Default::default()
    };
    if let Some(db) = guard::open_sqlite_copy(&dir.join("places.sqlite"))? {
        p.bookmarks = bookmarks(&db.conn).unwrap_or_default();
        p.history = history(&db.conn).unwrap_or_default();
    }
    p.extension_ids = guard::read_opt(&dir.join("extensions.json"))?
        .map(|b| extension_ids(&b))
        .unwrap_or_default();
    p.search_engine =
        guard::read_opt(&dir.join("search.json.mozlz4"))?.and_then(|b| search_engine(&b));
    if zen {
        let candidates = [
            dir.join("zen-sessions.jsonlz4"),
            dir.join("zen-sessions-backup").join("recovery.baklz4"),
        ];
        for f in candidates {
            if let Some(v) = read_json_lz4(&f) {
                p.spaces = parse_zen_sessions(&v, name);
                if !p.spaces.is_empty() {
                    return Ok(p);
                }
            }
        }
    }
    let tabs = session_files(dir)
        .iter()
        .find_map(|f| read_json_lz4(f))
        .map(|v| firefox_tabs(&v))
        .unwrap_or_default();
    if !(tabs.0.is_empty() && tabs.1.is_empty()) {
        p.spaces.push(ImportedSpace {
            name: name.to_owned(),
            pinned: tabs.0,
            tabs: tabs.1,
            ..Default::default()
        });
    }
    Ok(p)
}

fn session_files(dir: &Path) -> Vec<PathBuf> {
    let b = dir.join("sessionstore-backups");
    vec![
        dir.join("sessionstore.jsonlz4"),
        b.join("recovery.jsonlz4"),
        b.join("previous.jsonlz4"),
        b.join("recovery.baklz4"),
    ]
}

fn read_json_lz4(path: &Path) -> Option<Value> {
    let bytes = guard::read_opt(path).ok().flatten()?;
    serde_json::from_slice(&mozlz4::decode(&bytes).ok()?).ok()
}

pub fn bookmarks(conn: &rusqlite::Connection) -> Result<Vec<Node>> {
    struct Row {
        id: i64,
        kind: i64,
        parent: i64,
        title: String,
        url: Option<String>,
        guid: String,
    }
    let mut stmt = conn.prepare(
        "SELECT b.id, b.type, b.parent, COALESCE(b.title, ''), p.url, b.guid
         FROM moz_bookmarks b LEFT JOIN moz_places p ON b.fk = p.id ORDER BY b.parent, b.position",
    )?;
    let rows: Vec<Row> = stmt
        .query_map([], |r| {
            Ok(Row {
                id: r.get(0)?,
                kind: r.get(1)?,
                parent: r.get(2)?,
                title: r.get(3)?,
                url: r.get(4)?,
                guid: r.get(5)?,
            })
        })?
        .filter_map(|r| r.ok())
        .collect();
    let root = rows.iter().find(|r| r.guid == "root________").map(|r| r.id);
    let mut kids: HashMap<i64, Vec<&Row>> = HashMap::new();
    for r in &rows {
        kids.entry(r.parent).or_default().push(r);
    }
    fn build(id: i64, kids: &HashMap<i64, Vec<&Row>>, depth: usize) -> Vec<Node> {
        if depth > 32 {
            return Vec::new();
        }
        kids.get(&id)
            .into_iter()
            .flatten()
            .filter_map(|r| match r.kind {
                1 => r
                    .url
                    .as_deref()
                    .filter(|u| is_web_url(u))
                    .map(|u| Node::tab(u, &r.title)),
                2 => Some(Node::folder(&r.title, build(r.id, kids, depth + 1))),
                _ => None,
            })
            .collect()
    }
    let mut out = Vec::new();
    for top in kids.get(&root.unwrap_or(1)).into_iter().flatten() {
        let title = match top.guid.as_str() {
            "tags________" => continue,
            "menu________" => "Bookmarks menu",
            "toolbar_____" => "Bookmarks toolbar",
            "unfiled_____" => "Other bookmarks",
            "mobile______" => "Mobile bookmarks",
            _ => top.title.as_str(),
        };
        let children = build(top.id, &kids, 1);
        if !children.is_empty() {
            out.push(Node::folder(title, children));
        }
    }
    Ok(out)
}

pub fn history(conn: &rusqlite::Connection) -> Result<Vec<HistoryEntry>> {
    let mut stmt = conn.prepare("SELECT url, title, visit_count, last_visit_date FROM moz_places WHERE visit_count > 0 AND last_visit_date IS NOT NULL")?;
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
        .map(|(url, title, c, t)| HistoryEntry {
            url,
            title: title.unwrap_or_default(),
            visit_count: c.clamp(0, u32::MAX as i64) as u32,
            last_visit: t / 1_000_000,
        })
        .collect())
}

pub fn extension_ids(bytes: &[u8]) -> Vec<String> {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return Vec::new();
    };
    v["addons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| {
            a["type"] == "extension" && a["active"] == true && a["location"] == "app-profile"
        })
        .filter_map(|a| a["id"].as_str().map(str::to_owned))
        .collect()
}

pub fn search_engine(bytes: &[u8]) -> Option<SearchEngine> {
    let v: Value = serde_json::from_slice(&mozlz4::decode(bytes).ok()?).ok()?;
    let meta = &v["metaData"];
    let wanted = meta["defaultEngineId"]
        .as_str()
        .or_else(|| meta["current"].as_str())
        .or_else(|| meta["defaultEngineName"].as_str())?;
    let engine = v["engines"]
        .as_array()?
        .iter()
        .find(|e| e["id"] == wanted || e["_name"] == wanted);
    let name = engine.and_then(|e| e["_name"].as_str()).unwrap_or(wanted);
    Some(SearchEngine {
        name: name.to_owned(),
        url_template: None,
    })
}

/// The page a session tab is on: `entries[index - 1]`.
fn tab_page(tab: &Value) -> Option<Node> {
    let entries = tab["entries"].as_array()?;
    let idx = tab["index"]
        .as_u64()
        .map_or(entries.len(), |i| i as usize)
        .clamp(1, entries.len().max(1));
    let e = entries.get(idx - 1)?;
    let url = e["url"].as_str().filter(|u| is_web_url(u))?;
    Some(Node::tab(url, e["title"].as_str().unwrap_or("")))
}

/// (pinned, other) tabs of every window in a Firefox session.
pub fn firefox_tabs(v: &Value) -> (Vec<Node>, Vec<Node>) {
    let mut pinned = Vec::new();
    let mut rest = Vec::new();
    for w in v["windows"].as_array().into_iter().flatten() {
        for t in w["tabs"].as_array().into_iter().flatten() {
            if let Some(n) = tab_page(t) {
                if t["pinned"] == true {
                    pinned.push(n)
                } else {
                    rest.push(n)
                }
            }
        }
    }
    (pinned, rest)
}

fn zen_colour(theme: &Value) -> Option<String> {
    let first = theme["gradientColors"].as_array()?.first()?;
    if let Some(s) = first.as_str() {
        return s.starts_with('#').then(|| s.to_owned());
    }
    let c = first["c"].as_array()?;
    let b = |i: usize| {
        c.get(i)
            .and_then(Value::as_f64)
            .map(|v| v.clamp(0.0, 255.0) as u8)
    };
    Some(format!("#{:02X}{:02X}{:02X}", b(0)?, b(1)?, b(2)?))
}

/// Zen's `zen-sessions.jsonlz4`: `spaces`, `tabs` (with `zenWorkspace`, `zenEssential`, `pinned`,
/// `groupId`) and `groups` (folders, nested through `parentGroupId`). Unknown shapes yield fewer
/// spaces, never an error.
pub fn parse_zen_sessions(v: &Value, fallback_name: &str) -> Vec<ImportedSpace> {
    let spaces = v["spaces"].as_array().cloned().unwrap_or_default();
    if spaces.is_empty() {
        return Vec::new();
    }
    let uuid_of = |s: &Value| s["uuid"].as_str().unwrap_or("").to_owned();
    let first_uuid = uuid_of(&spaces[0]);
    let tabs = v["tabs"].as_array().cloned().unwrap_or_default();
    let groups = v["groups"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<ImportedSpace> = Vec::new();
    for (i, s) in spaces.iter().enumerate() {
        let uuid = uuid_of(s);
        let owns = |t: &Value| match t["zenWorkspace"].as_str() {
            Some(w) => w == uuid,
            None => uuid == first_uuid,
        };
        let space_tabs: Vec<&Value> = tabs
            .iter()
            .filter(|t| owns(t) && t["zenEssential"] != true)
            .collect();
        let tab_group = |t: &Value| t["groupId"].as_str().map(str::to_owned);
        let in_space_group = |g: &Value| {
            let gid = g["id"].as_str().unwrap_or("");
            space_tabs
                .iter()
                .any(|t| tab_group(t).as_deref() == Some(gid))
                || g["workspaceId"].as_str() == Some(uuid.as_str())
        };
        let my_groups: Vec<&Value> = groups.iter().filter(|g| in_space_group(g)).collect();
        let group_pinned = |g: &Value| {
            let gid = g["id"].as_str().unwrap_or("");
            g["pinned"] == true
                || space_tabs
                    .iter()
                    .any(|t| tab_group(t).as_deref() == Some(gid) && t["pinned"] == true)
        };
        fn folder(g: &Value, groups: &[&Value], tabs: &[&Value]) -> Node {
            let gid = g["id"].as_str().unwrap_or("");
            let mut children: Vec<Node> = groups
                .iter()
                .filter(|c| c["parentGroupId"].as_str() == Some(gid))
                .map(|c| folder(c, groups, tabs))
                .collect();
            children.extend(
                tabs.iter()
                    .filter(|t| t["groupId"].as_str() == Some(gid))
                    .filter_map(|t| tab_page(t)),
            );
            Node::folder(g["name"].as_str().unwrap_or(""), children)
        }
        let mut pinned = Vec::new();
        let mut rest = Vec::new();
        for g in my_groups.iter().filter(|g| {
            g["parentGroupId"].is_null() || g["parentGroupId"].as_str().is_none_or(str::is_empty)
        }) {
            if group_pinned(g) {
                pinned.push(folder(g, &my_groups, &space_tabs))
            } else {
                rest.push(folder(g, &my_groups, &space_tabs))
            }
        }
        for t in space_tabs.iter().filter(|t| tab_group(t).is_none()) {
            if let Some(n) = tab_page(t) {
                if t["pinned"] == true {
                    pinned.push(n)
                } else {
                    rest.push(n)
                }
            }
        }
        let theme = s.get("theme").filter(|t| !t.is_null()).cloned();
        out.push(ImportedSpace {
            name: s["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .unwrap_or(fallback_name)
                .to_owned(),
            icon: s["icon"]
                .as_str()
                .filter(|n| !n.is_empty())
                .map(str::to_owned),
            colour: theme.as_ref().and_then(zen_colour),
            theme,
            favourites: if i == 0 {
                tabs.iter()
                    .filter(|t| t["zenEssential"] == true)
                    .filter_map(tab_page)
                    .collect()
            } else {
                Vec::new()
            },
            pinned,
            tabs: rest,
        });
    }
    out
}
