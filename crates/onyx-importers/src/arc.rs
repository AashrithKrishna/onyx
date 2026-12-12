//! Arc: `StorableSidebar.json` (spaces, pinned, favourites, folders), Air Traffic Control rules,
//! plus Chromium's own files for history, extensions and the search engine.
//! Ported from Nook's `ImportManager/Arc.swift`.

use crate::chromium;
use crate::guard;
use crate::model::*;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Default)]
pub struct ArcSidebar {
    pub spaces: Vec<ArcSpace>,
    /// By Arc profile key: `default` or the profile folder name.
    pub favourites: BTreeMap<String, Vec<Node>>,
}

#[derive(Debug, Clone)]
pub struct ArcSpace {
    pub id: String,
    pub title: String,
    pub emoji: Option<String>,
    pub accent: Option<String>,
    pub profile: String,
    pub pinned: Vec<Node>,
    pub unpinned: Vec<Node>,
}

#[derive(Debug, Default, PartialEq)]
pub struct ArcRouting {
    /// (pattern, Arc space id)
    pub routes: Vec<(String, String)>,
    pub skipped: usize,
}

fn objects(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(a) => a.iter().filter(|x| x.is_object()).collect(),
        Value::Object(o) => o.values().collect(),
        _ => Vec::new(),
    }
}

/// A string, a tagged object (`{"pinned": {}}`), or a custom profile (`{"custom":{"_0":{"directoryBasename":..}}}`).
fn key(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_owned());
    }
    let o = v.as_object()?;
    let tag = o.keys().next()?;
    Some(
        o.get("custom")
            .and_then(|c| c["_0"]["directoryBasename"].as_str())
            .unwrap_or(tag)
            .to_owned(),
    )
}

/// `[key, id, key, id]`.
fn pairs(v: &Value) -> Vec<(String, String)> {
    let Some(a) = v.as_array() else {
        return Vec::new();
    };
    a.as_chunks::<2>()
        .0
        .iter()
        .filter_map(|c| Some((key(&c[0])?, c[1].as_str()?.to_owned())))
        .collect()
}

fn hex(c: &Value) -> Option<String> {
    let b = |k: &str| {
        c[k].as_f64()
            .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    Some(format!(
        "#{:02X}{:02X}{:02X}",
        b("red")?,
        b("green")?,
        b("blue")?
    ))
}

pub fn parse_sidebar(bytes: &[u8]) -> Result<ArcSidebar> {
    let root: Value = serde_json::from_slice(bytes).map_err(|e| ImportError::Malformed {
        what: "StorableSidebar.json",
        detail: e.to_string(),
    })?;
    let containers = root["sidebar"]["containers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let Some(container) = containers.iter().find(|c| c.get("spaces").is_some()) else {
        return Ok(ArcSidebar::default());
    };
    let items: HashMap<&str, &Value> = objects(&container["items"])
        .into_iter()
        .filter_map(|i| Some((i["id"].as_str()?, i)))
        .collect();
    let mut visited: HashSet<String> = HashSet::new();

    fn child_ids(item: &Value) -> Vec<String> {
        item["childrenIds"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }
    fn nodes(
        ids: &[String],
        items: &HashMap<&str, &Value>,
        visited: &mut HashSet<String>,
        depth: usize,
    ) -> Vec<Node> {
        let mut out = Vec::new();
        // Flat id chains can nest far deeper than JSON allows; stop before the stack does.
        if depth > 64 {
            return out;
        }
        for id in ids {
            if !visited.insert(id.clone()) {
                continue;
            }
            let Some(item) = items.get(id.as_str()) else {
                continue;
            };
            if !item["data"].is_object() {
                continue;
            }
            let name = item["title"].as_str().filter(|s| !s.is_empty());
            let children = nodes(&child_ids(item), items, visited, depth + 1);
            let data = &item["data"];
            if let Some(tab) = data["tab"].as_object() {
                let url = ["savedURL", "currentURL"].iter().find_map(|k| {
                    tab.get(*k)
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                });
                if let Some(url) = url {
                    let saved = tab.get("savedTitle").and_then(Value::as_str);
                    out.push(Node::Tab {
                        url: url.to_owned(),
                        title: saved.unwrap_or("").to_owned(),
                        custom_title: name.filter(|n| Some(*n) != saved).map(str::to_owned),
                    });
                }
                out.extend(children);
            } else if data.get("list").is_some() {
                out.push(Node::folder(name.unwrap_or(""), children));
            } else {
                // Split views and other groupings keep their tabs in place.
                out.extend(children);
            }
        }
        out
    }
    let mut contents = |container_id: Option<&String>| -> Vec<Node> {
        let Some(item) = container_id.and_then(|id| items.get(id.as_str())) else {
            return Vec::new();
        };
        nodes(&child_ids(item), &items, &mut visited, 0)
    };

    let mut result = ArcSidebar::default();
    let mut tops = pairs(&container["topAppsContainerIDs"]);
    if tops.is_empty() {
        tops = pairs(&root["sidebarSyncState"]["container"]["value"]["topAppsContainerIDs"]);
    }
    for (profile, id) in tops {
        let n = contents(Some(&id));
        result.favourites.entry(profile).or_default().extend(n);
    }
    for space in objects(&container["spaces"]) {
        let ids = if space.get("containerIDs").is_some() {
            &space["containerIDs"]
        } else {
            &space["newContainerIDs"]
        };
        let mut sections: HashMap<String, String> = HashMap::new();
        for (k, v) in pairs(ids) {
            sections.entry(k).or_insert(v);
        }
        let custom = &space["customInfo"];
        result.spaces.push(ArcSpace {
            id: space["id"].as_str().unwrap_or("").to_owned(),
            title: space["title"].as_str().unwrap_or("").to_owned(),
            emoji: custom["iconType"]["emoji_v2"].as_str().map(str::to_owned),
            accent: hex(&custom["windowTheme"]["primaryColorPalette"]["midTone"]),
            profile: key(&space["profile"]).unwrap_or_else(|| "default".to_owned()),
            pinned: contents(sections.get("pinned")),
            unpinned: contents(sections.get("unpinned")),
        });
    }
    Ok(result)
}

pub fn parse_routing(bytes: &[u8]) -> ArcRouting {
    let mut r = ArcRouting::default();
    let Ok(root) = serde_json::from_slice::<Value>(bytes) else {
        return r;
    };
    for rule in root["rules"].as_array().into_iter().flatten() {
        let parts = rule["sourceComponents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let m = &parts
            .first()
            .map(|p| p["componentType"]["urlMatch"].clone())
            .unwrap_or(Value::Null);
        let target = rule["destination"]["space"]["_0"]["space"]["_0"].as_str();
        let contains = m["_0"]
            .as_object()
            .and_then(|o| o.keys().next())
            .map(String::as_str)
            == Some("contains");
        match (parts.len() == 1 && contains, m["_1"].as_str(), target) {
            (true, Some(p), Some(t)) => r.routes.push((p.to_owned(), t.to_owned())),
            _ => r.skipped += 1,
        }
    }
    r
}

fn valid_host(h: &str) -> bool {
    let parts: Vec<&str> = h.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn valid_path(p: &str) -> bool {
    p.is_empty()
        || (p.starts_with('/')
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._~%/-".contains(&b)))
}

/// A host with an optional path, sent to a space that came in. Anything else counts as skipped;
/// a second rule for the same domain and path is dropped.
pub fn site_rules(
    routing: &ArcRouting,
    space_names: &HashMap<String, String>,
) -> (Vec<RoutingRule>, usize) {
    let mut rules: Vec<RoutingRule> = Vec::new();
    let mut skipped = routing.skipped;
    for (pattern, space_id) in &routing.routes {
        let mut text = pattern.trim();
        for scheme in ["https://", "http://"] {
            if let Some(head) = text.get(..scheme.len())
                && head.eq_ignore_ascii_case(scheme)
            {
                text = &text[scheme.len()..];
            }
        }
        let (host, path) = text
            .find('/')
            .map_or((text, ""), |i| (&text[..i], &text[i..]));
        let host = host.to_ascii_lowercase();
        let Some(space) = space_names.get(space_id) else {
            skipped += 1;
            continue;
        };
        if !valid_host(&host) || !valid_path(path) {
            skipped += 1;
            continue;
        }
        let path_prefix = (path.len() > 1).then(|| path.to_owned());
        if rules
            .iter()
            .any(|r| r.domain == host && r.path_prefix == path_prefix)
        {
            continue;
        }
        rules.push(RoutingRule {
            domain: host,
            path_prefix,
            space: space.clone(),
        });
    }
    (rules, skipped)
}

/// The Chromium profile keys the sidebar refers to, in first-seen order ("default" is `Default`).
fn profile_keys(sidebar: &ArcSidebar) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for k in sidebar
        .spaces
        .iter()
        .map(|s| &s.profile)
        .chain(sidebar.favourites.keys())
    {
        if !keys.contains(k) {
            keys.push(k.clone());
        }
    }
    keys
}

/// Arc's profiles (each holds its own spaces), named as the person named them.
pub fn list_profiles(env: &Env) -> Result<Vec<ProfileInfo>> {
    let root = env
        .data_dirs(BrowserKind::Arc)
        .into_iter()
        .next()
        .ok_or(ImportError::NotFound("Arc"))?;
    let bytes =
        guard::read_opt(&root.join("StorableSidebar.json"))?.ok_or(ImportError::NotFound("Arc"))?;
    let sidebar = parse_sidebar(&bytes)?;
    let state = chromium::local_state(&chromium::user_data_dir(&root));
    Ok(profile_keys(&sidebar)
        .into_iter()
        .map(|k| {
            let dir = if k == "default" {
                "Default"
            } else {
                k.as_str()
            };
            ProfileInfo {
                name: state.names.get(dir).cloned().unwrap_or_else(|| {
                    if k == "default" {
                        "Arc".to_owned()
                    } else {
                        k.clone()
                    }
                }),
                last_used: state.last_used.as_deref() == Some(dir),
                id: k,
            }
        })
        .collect())
}

pub fn read(env: &Env) -> Result<ImportBundle> {
    let root = env
        .data_dirs(BrowserKind::Arc)
        .into_iter()
        .next()
        .ok_or(ImportError::NotFound("Arc"))?;
    let sidebar_bytes =
        guard::read_opt(&root.join("StorableSidebar.json"))?.ok_or(ImportError::NotFound("Arc"))?;
    let sidebar = parse_sidebar(&sidebar_bytes)?;
    let routing = guard::read_opt(&root.join("StorableLinkRouting.json"))?
        .map(|b| parse_routing(&b))
        .unwrap_or_default();
    let base = chromium::user_data_dir(&root);
    let names = chromium::profile_names(&base);

    let keys = profile_keys(&sidebar);
    let mut bundle = ImportBundle::new(BrowserKind::Arc);
    let mut space_names: HashMap<String, String> = HashMap::new();
    let mut by_key: Vec<(String, ImportedProfile)> = Vec::new();
    for k in &keys {
        let dir_name = if k == "default" {
            "Default"
        } else {
            k.as_str()
        };
        let name = names.get(dir_name).cloned().unwrap_or_else(|| {
            if k == "default" {
                "Arc".to_owned()
            } else {
                k.clone()
            }
        });
        let unsafe_key = !guard::safe_component(dir_name);
        let read = if unsafe_key {
            Ok(ImportedProfile {
                name: name.clone(),
                notes: vec![
                    "Its history was skipped: the profile's folder name isn't valid.".into(),
                ],
                ..Default::default()
            })
        } else {
            chromium::read_profile(&base.join(dir_name), &name)
        };
        let mut p = match read {
            Ok(p) => p,
            Err(e) if e.is_permission() => return Err(e),
            Err(e) => ImportedProfile {
                name: name.clone(),
                notes: vec![format!("History was skipped: {}.", e.plain())],
                ..Default::default()
            },
        };
        p.id = k.clone();
        // Arc has no bookmarks or Chromium session of its own; the sidebar replaces them.
        p.bookmarks.clear();
        p.spaces.clear();
        for s in sidebar.spaces.iter().filter(|s| &s.profile == k) {
            space_names.insert(s.id.clone(), s.title.clone());
            p.spaces.push(ImportedSpace {
                name: s.title.clone(),
                icon: s.emoji.clone(),
                colour: s.accent.clone(),
                pinned: s.pinned.clone(),
                tabs: s.unpinned.clone(),
                ..Default::default()
            });
        }
        if let Some(fav) = sidebar.favourites.get(k).filter(|f| !f.is_empty()) {
            if p.spaces.is_empty() {
                p.spaces.push(ImportedSpace {
                    name: name.clone(),
                    ..Default::default()
                });
            }
            p.spaces[0].favourites = fav.clone();
        }
        by_key.push((k.clone(), p));
    }
    let (rules, skipped) = site_rules(&routing, &space_names);
    bundle.skipped_routing_rules = skipped;
    for rule in rules {
        if let Some((_, p)) = by_key
            .iter_mut()
            .find(|(_, p)| p.spaces.iter().any(|s| s.name == rule.space))
        {
            p.routing_rules.push(rule);
        }
    }
    bundle.profiles = by_key.into_iter().map(|(_, p)| p).collect();
    Ok(bundle)
}
