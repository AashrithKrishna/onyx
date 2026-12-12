//! A report of what an import would bring in: counts only, never the data.

use crate::detect::Detected;
use crate::model::*;
use crate::{arc, chromium, dia, firefox, orion, safari};

pub fn read_browser(env: &Env, kind: BrowserKind) -> Result<ImportBundle> {
    read_browser_profiles(env, kind, None)
}

/// `only`: the ids of the profiles to read (from [`list_profiles`]); None reads all of them.
pub fn read_browser_profiles(
    env: &Env,
    kind: BrowserKind,
    only: Option<&[String]>,
) -> Result<ImportBundle> {
    match kind {
        BrowserKind::Orion => orion::read(env),
        BrowserKind::Safari | BrowserKind::Arc | BrowserKind::Dia => {
            let mut b = match kind {
                BrowserKind::Safari => safari::read(env)?,
                BrowserKind::Arc => arc::read(env)?,
                _ => dia::read(env)?,
            };
            if let Some(only) = only {
                b.profiles.retain(|p| only.contains(&p.id));
            }
            Ok(b)
        }
        BrowserKind::Firefox | BrowserKind::Zen => firefox::read_filtered(env, kind, only),
        _ => chromium::read_filtered(env, kind, only),
    }
}

/// The profiles of a browser to choose from, the last used one flagged. Orion, and Safari without
/// profiles, list none (nothing to choose).
pub fn list_profiles(env: &Env, kind: BrowserKind) -> Result<Vec<ProfileInfo>> {
    match kind {
        BrowserKind::Orion => Ok(Vec::new()),
        BrowserKind::Safari => safari::list_profiles(env),
        BrowserKind::Arc => arc::list_profiles(env),
        BrowserKind::Dia => dia::list_profiles(env),
        BrowserKind::Firefox | BrowserKind::Zen => firefox::list_profiles(env, kind),
        _ => chromium::list_profiles(env, kind),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DryRunRow {
    pub kind: Option<BrowserKind>,
    pub profiles: usize,
    pub spaces: usize,
    pub tabs: usize,
    pub folders: usize,
    pub bookmarks: usize,
    pub history: usize,
    pub extensions: usize,
    pub routing_rules: usize,
    pub needs_full_disk_access: bool,
    pub error: Option<String>,
}

pub fn summarize(bundle: &ImportBundle) -> DryRunRow {
    let mut row = DryRunRow {
        kind: Some(bundle.source),
        profiles: bundle.profiles.len(),
        ..Default::default()
    };
    for p in &bundle.profiles {
        row.spaces += p.spaces.len();
        for s in &p.spaces {
            for list in [&s.favourites, &s.pinned, &s.tabs] {
                let (t, f) = count_nodes(list);
                row.tabs += t;
                row.folders += f;
            }
        }
        let (b, f) = count_nodes(&p.bookmarks);
        row.bookmarks += b;
        row.folders += f;
        row.history += p.history.len();
        row.extensions += p.extension_ids.len();
        row.routing_rules += p.routing_rules.len();
    }
    row
}

pub fn dry_run(env: &Env, found: &[Detected]) -> Vec<DryRunRow> {
    found
        .iter()
        .map(|d| match read_browser(env, d.kind) {
            Ok(b) => summarize(&b),
            Err(e) => DryRunRow {
                kind: Some(d.kind),
                needs_full_disk_access: matches!(e, ImportError::NeedsFullDiskAccess),
                error: Some(e.to_string()),
                ..Default::default()
            },
        })
        .collect()
}
