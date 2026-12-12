//! Firefox and Zen: `places.sqlite` (bookmarks, history), session files in mozLz4 (open tabs; for Zen
//! also spaces, essentials, pinned tabs and folders), `extensions.json`, the search engine.

use crate::guard;
use crate::model::*;
use crate::mozlz4;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn read(env: &Env, kind: BrowserKind) -> Result<ImportBundle> {
    read_filtered(env, kind, None)
}

fn has_data(dir: &Path) -> bool {
    dir.join("places.sqlite").is_file()
        || dir.join("sessionstore.jsonlz4").is_file()
        || dir.join("sessionstore-backups").is_dir()
        || dir.join("zen-sessions.jsonlz4").is_file()
}

/// What `profiles.ini` says: folder name -> the name the person sees, and the profile in use.
#[derive(Default)]
struct Ini {
    names: HashMap<String, String>,
    last_used: Option<String>,
}

fn parse_profiles_ini(root: &Path) -> Ini {
    let Some(text) = guard::read_opt(&root.join("profiles.ini"))
        .ok()
        .flatten()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
    else {
        return Ini::default();
    };
    let folder = |p: &str| p.rsplit('/').next().unwrap_or(p).to_owned();
    // Sections in file order, each a list of key=value pairs.
    let mut sections: Vec<(String, Vec<(&str, &str)>)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(sec) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((sec.to_owned(), Vec::new()));
        } else if let (Some((k, v)), Some(last)) = (line.split_once('='), sections.last_mut()) {
            last.1.push((k, v));
        }
    }
    fn get<'a>(kv: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
        kv.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }
    let mut ini = Ini::default();
    let mut flagged = None;
    let mut install_default = None;
    for (sec, kv) in &sections {
        if sec.starts_with("Profile") {
            let Some(path) = get(kv, "Path") else {
                continue;
            };
            if let Some(n) = get(kv, "Name") {
                ini.names.insert(folder(path), n.to_owned());
            }
            if get(kv, "Default") == Some("1") {
                flagged = flagged.or(Some(folder(path)));
            }
        } else if sec.starts_with("Install") {
            install_default = install_default.or(get(kv, "Default").map(folder));
        }
    }
    ini.last_used = install_default.or(flagged);
    ini
}

fn profile_folders(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(guard::list_dir(&root.join("Profiles"))?
        .into_iter()
        .filter(|p| p.is_dir() && has_data(p))
        .collect())
}

fn display_name(ini: &Ini, dir_name: &str) -> String {
    ini.names.get(dir_name).cloned().unwrap_or_else(|| {
        dir_name
            .split_once('.')
            .map_or(dir_name, |(_, n)| n)
            .to_owned()
    })
}

/// The profiles a person can pick from; the one the browser opens by default is flagged.
pub fn list_profiles(env: &Env, kind: BrowserKind) -> Result<Vec<ProfileInfo>> {
    let mut out = Vec::new();
    for root in env.data_dirs(kind) {
        let ini = parse_profiles_ini(&root);
        for dir in profile_folders(&root)? {
            let id = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_owned();
            out.push(ProfileInfo {
                name: display_name(&ini, &id),
                last_used: ini.last_used.as_deref() == Some(id.as_str()),
                id,
            });
        }
    }
    Ok(out)
}

/// `only`: the profile folder names to read (None: all).
pub fn read_filtered(
    env: &Env,
    kind: BrowserKind,
    only: Option<&[String]>,
) -> Result<ImportBundle> {
    let mut bundle = ImportBundle::new(kind);
    let mut first_error = None;
    for root in env.data_dirs(kind) {
        let ini = parse_profiles_ini(&root);
        let dirs = match profile_folders(&root) {
            Ok(d) => d,
            Err(e) => {
                first_error = first_error.or(Some(e));
                continue;
            }
        };
        for dir in dirs {
            let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if only.is_some_and(|o| !o.iter().any(|x| x == dir_name)) {
                continue;
            }
            let name = display_name(&ini, dir_name);
            match read_profile(&dir, &name, kind == BrowserKind::Zen) {
                Ok(mut p) => {
                    p.id = dir_name.to_owned();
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

pub fn read_profile(dir: &Path, name: &str, zen: bool) -> Result<ImportedProfile> {
    let mut p = ImportedProfile {
        name: name.to_owned(),
        ..Default::default()
    };
    let mut zen_db_spaces = Vec::new();
    match guard::open_sqlite_copy(&dir.join("places.sqlite")) {
        Ok(Some(db)) => {
            if zen {
                // Older Zen keeps its spaces and pinned tabs in places.sqlite; missing tables are fine.
                zen_db_spaces = zen_places_spaces(&db.conn, name);
            }
            match bookmarks(&db.conn) {
                Ok(b) => p.bookmarks = b,
                Err(e) => p
                    .notes
                    .push(format!("Bookmarks were skipped: {}.", e.plain())),
            }
            match history(&db.conn) {
                Ok(h) => p.history = h,
                Err(e) => p.notes.push(format!("History was skipped: {}.", e.plain())),
            }
        }
        Ok(None) => {}
        Err(e) if e.is_permission() => return Err(e),
        Err(e) => p.notes.push(format!(
            "Bookmarks and history were skipped: {}.",
            e.plain()
        )),
    }
    p.extension_ids = guard::read_opt(&dir.join("extensions.json"))
        .ok()
        .flatten()
        .map(|b| extension_ids(&b))
        .unwrap_or_default();
    p.search_engine = guard::read_opt(&dir.join("search.json.mozlz4"))
        .ok()
        .flatten()
        .and_then(|b| search_engine(&b));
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
        if !zen_db_spaces.is_empty() {
            let live = session_files(dir).iter().find_map(|f| read_json_lz4(f));
            if let Some(v) = live {
                add_zen_open_tabs(&mut zen_db_spaces, &v);
            }
            p.spaces = zen_db_spaces.into_iter().map(|(_, s)| s).collect();
            return Ok(p);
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

/// Session files, newest first. While Firefox runs `recovery.jsonlz4` is the live one; after a
/// clean quit it is `previous.jsonlz4`; `sessionstore.jsonlz4` is only an old leftover.
fn session_files(dir: &Path) -> Vec<PathBuf> {
    let b = dir.join("sessionstore-backups");
    let mut v = vec![
        b.join("recovery.jsonlz4"),
        b.join("previous.jsonlz4"),
        dir.join("sessionstore.jsonlz4"),
        b.join("recovery.baklz4"),
    ];
    // Stable sort: ties and missing files keep the order above.
    v.sort_by_key(|f| std::cmp::Reverse(std::fs::metadata(f).and_then(|m| m.modified()).ok()));
    v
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
    // Zen keeps folders as tab groups; some versions also list them under `folders`.
    let groups: Vec<Value> = ["groups", "folders"]
        .iter()
        .flat_map(|k| v[*k].as_array().cloned().unwrap_or_default())
        .collect();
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

/// Zen before its own session file: `zen_workspaces` and `zen_pins` in places.sqlite. Pins become
/// pinned tabs and folders (`is_group`, nested by `folder_parent_uuid`); essentials go to the
/// first space. Unknown or missing tables and columns give fewer spaces, never an error.
pub fn zen_places_spaces(
    conn: &rusqlite::Connection,
    fallback_name: &str,
) -> Vec<(String, ImportedSpace)> {
    struct Pin {
        uuid: String,
        title: String,
        url: Option<String>,
        space: Option<String>,
        essential: bool,
        group: bool,
        parent: Option<String>,
    }
    let spaces: Vec<(String, ImportedSpace)> = (|| -> rusqlite::Result<_> {
        let mut st = conn
            .prepare("SELECT * FROM zen_workspaces ORDER BY created_at ASC")
            .or_else(|_| conn.prepare("SELECT * FROM zen_workspaces"))?;
        let cols: Vec<String> = st.column_names().map(|c| c.to_string()).collect();
        let col = |r: &rusqlite::Row, n: &str| -> Option<String> {
            let i = cols.iter().position(|c| c == n)?;
            r.get::<_, Option<String>>(i).ok().flatten()
        };
        let rows = st.query_map([], |r| {
            let theme = col(r, "theme_type").filter(|t| !t.is_empty()).map(|t| {
                serde_json::json!({
                    "type": t,
                    "gradientColors": col(r, "theme_colors")
                        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
                        .unwrap_or(Value::Null),
                })
            });
            let name = col(r, "name").filter(|n| !n.is_empty());
            Ok((
                col(r, "uuid").unwrap_or_default(),
                ImportedSpace {
                    name: name.unwrap_or_else(|| fallback_name.to_owned()),
                    icon: col(r, "icon").filter(|i| !i.is_empty()),
                    colour: theme.as_ref().and_then(zen_colour),
                    theme,
                    ..Default::default()
                },
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })()
    .unwrap_or_default();
    if spaces.is_empty() {
        return Vec::new();
    }
    let pins: Vec<Pin> = (|| -> rusqlite::Result<_> {
        let mut st = conn
            .prepare("SELECT * FROM zen_pins ORDER BY position ASC")
            .or_else(|_| conn.prepare("SELECT * FROM zen_pins"))?;
        let cols: Vec<String> = st.column_names().map(|c| c.to_string()).collect();
        let text = |r: &rusqlite::Row, n: &str| -> Option<String> {
            let i = cols.iter().position(|c| c == n)?;
            r.get::<_, Option<String>>(i)
                .ok()
                .flatten()
                .filter(|s| !s.is_empty())
        };
        let flag = |r: &rusqlite::Row, n: &str| -> bool {
            cols.iter()
                .position(|c| c == n)
                .and_then(|i| r.get::<_, Option<i64>>(i).ok().flatten())
                .is_some_and(|v| v != 0)
        };
        let rows = st.query_map([], |r| {
            Ok(Pin {
                uuid: text(r, "uuid").unwrap_or_default(),
                title: text(r, "title").unwrap_or_default(),
                url: text(r, "url"),
                space: text(r, "workspace_uuid"),
                essential: flag(r, "is_essential"),
                group: flag(r, "is_group"),
                parent: text(r, "folder_parent_uuid"),
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })()
    .unwrap_or_default();
    /// Folders nest by `folder_parent_uuid`. A folder is built once (so a pin that names itself or a
    /// loop of folders can't recurse for ever) and the whole space is capped.
    fn build(
        parent: Option<&str>,
        pins: &[Pin],
        seen: &mut std::collections::HashSet<String>,
        budget: &mut usize,
    ) -> Vec<Node> {
        let mut out = Vec::new();
        for p in pins
            .iter()
            .filter(|p| !p.essential && p.parent.as_deref() == parent)
        {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            if p.group {
                if seen.insert(p.uuid.clone()) {
                    out.push(Node::folder(
                        &p.title,
                        build(Some(&p.uuid), pins, seen, budget),
                    ));
                }
            } else if let Some(u) = p.url.as_deref().filter(|u| is_web_url(u)) {
                out.push(Node::tab(u, &p.title));
            }
        }
        out
    }
    let first = spaces[0].0.clone();
    spaces
        .into_iter()
        .map(|(uuid, mut sp)| {
            let id = uuid.clone();
            let mine: Vec<&Pin> = pins
                .iter()
                .filter(|p| p.space.as_deref().unwrap_or(&first) == uuid)
                .collect();
            let owned: Vec<Pin> = mine
                .iter()
                .map(|p| Pin {
                    uuid: p.uuid.clone(),
                    title: p.title.clone(),
                    url: p.url.clone(),
                    space: p.space.clone(),
                    essential: p.essential,
                    group: p.group,
                    parent: p.parent.clone(),
                })
                .collect();
            sp.pinned = build(None, &owned, &mut Default::default(), &mut 50_000);
            if uuid == first {
                sp.favourites = pins
                    .iter()
                    .filter(|p| p.essential && !p.group)
                    .filter_map(|p| {
                        p.url
                            .as_deref()
                            .filter(|u| is_web_url(u))
                            .map(|u| Node::tab(u, &p.title))
                    })
                    .collect();
            }
            (id, sp)
        })
        .collect()
}

/// Open (unpinned) tabs from a Firefox session, by the `zenWorkspace` each carries (a tab with
/// none goes to the first space).
fn add_zen_open_tabs(spaces: &mut [(String, ImportedSpace)], session: &Value) {
    for w in session["windows"].as_array().into_iter().flatten() {
        for t in w["tabs"].as_array().into_iter().flatten() {
            if t["pinned"] == true || t["zenEssential"] == true {
                continue;
            }
            let ws = t["zenWorkspace"].as_str();
            let Some(n) = tab_page(t) else { continue };
            if let Some((_, sp)) = spaces
                .iter_mut()
                .find(|(u, _)| Some(u.as_str()) == ws)
                .or(None)
            {
                sp.tabs.push(n);
            } else if let Some((_, sp)) = spaces.first_mut() {
                sp.tabs.push(n);
            }
        }
    }
}
