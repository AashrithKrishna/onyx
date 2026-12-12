//! Dia: `StorableProfileContainers.json` (favourites and window tabs per profile) plus its Chromium data.
//! Ported from Nook's `ImportManager/Dia.swift`.

use crate::chromium;
use crate::guard;
use crate::model::*;
use serde_json::Value;

#[derive(Debug, PartialEq)]
pub struct DiaProfile {
    pub profile_id: String,
    pub favourites: Vec<Node>,
    pub window_tabs: Vec<Node>,
}

pub fn parse(bytes: &[u8]) -> Result<Vec<DiaProfile>> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| ImportError::Malformed {
        what: "StorableProfileContainers.json",
        detail: e.to_string(),
    })?;
    let mut out: Vec<DiaProfile> = Vec::new();
    for c in v["containers"].as_array().into_iter().flatten() {
        let profile_id = c["id"]["profileID"]
            .as_str()
            .unwrap_or("Default")
            .to_owned();
        let tabs: Vec<Node> = c["tabs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let d = &t["contents"][0]["variant"]["webContent"]["_0"];
                let url = d["url"]
                    .as_str()
                    .filter(|u| !u.is_empty() && is_web_url(u))?;
                Some(Node::tab(url, d["title"].as_str().unwrap_or(url)))
            })
            .collect();
        let kind = &c["id"]["container"];
        let idx = match out.iter().position(|p| p.profile_id == profile_id) {
            Some(i) => i,
            None => {
                out.push(DiaProfile {
                    profile_id,
                    favourites: vec![],
                    window_tabs: vec![],
                });
                out.len() - 1
            }
        };
        if kind.get("favorites").is_some() {
            out[idx].favourites.extend(tabs);
        } else if kind.get("window").is_some() {
            out[idx].window_tabs.extend(tabs);
        }
    }
    Ok(out)
}

/// Dia's profiles, named as the person named them.
pub fn list_profiles(env: &Env) -> Result<Vec<ProfileInfo>> {
    let root = env
        .data_dirs(BrowserKind::Dia)
        .into_iter()
        .next()
        .ok_or(ImportError::NotFound("Dia"))?;
    let bytes = guard::read_opt(&root.join("StorableProfileContainers.json"))?
        .ok_or(ImportError::NotFound("Dia"))?;
    let state = chromium::local_state(&chromium::user_data_dir(&root));
    Ok(parse(&bytes)?
        .into_iter()
        .map(|d| ProfileInfo {
            name: state
                .names
                .get(&d.profile_id)
                .cloned()
                .unwrap_or_else(|| "Dia".to_owned()),
            last_used: state.last_used.as_deref() == Some(d.profile_id.as_str()),
            id: d.profile_id,
        })
        .collect())
}

pub fn read(env: &Env) -> Result<ImportBundle> {
    let root = env
        .data_dirs(BrowserKind::Dia)
        .into_iter()
        .next()
        .ok_or(ImportError::NotFound("Dia"))?;
    let bytes = guard::read_opt(&root.join("StorableProfileContainers.json"))?
        .ok_or(ImportError::NotFound("Dia"))?;
    let base = chromium::user_data_dir(&root);
    let names = chromium::profile_names(&base);
    let mut bundle = ImportBundle::new(BrowserKind::Dia);
    for d in parse(&bytes)? {
        let name = names
            .get(&d.profile_id)
            .cloned()
            .unwrap_or_else(|| "Dia".to_owned());
        let dir = base.join(&d.profile_id);
        let mut p = if !guard::safe_component(&d.profile_id) {
            ImportedProfile {
                notes: vec!["Its history and bookmarks were skipped: the profile's folder name isn't valid.".into()],
                ..Default::default()
            }
        } else if dir.is_dir() {
            match chromium::read_profile(&dir, &name) {
                Ok(p) => p,
                Err(e) if e.is_permission() => return Err(e),
                Err(e) => ImportedProfile {
                    notes: vec![format!(
                        "History and bookmarks were skipped: {}.",
                        e.plain()
                    )],
                    ..Default::default()
                },
            }
        } else {
            ImportedProfile::default()
        };
        p.id = d.profile_id.clone();
        p.name = name.clone();
        p.spaces = vec![ImportedSpace {
            name,
            favourites: d.favourites,
            tabs: d.window_tabs,
            ..Default::default()
        }];
        bundle.profiles.push(p);
    }
    Ok(bundle)
}
