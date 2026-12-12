//! Orion (WebKit based). Its layout is not documented, so this looks for a `history` SQLite file and
//! `favourites.plist` under `Orion/Defaults` or `Orion`, and fails soft: whatever cannot be read is skipped.

use crate::guard;
use crate::model::*;
use crate::safari;

pub fn read(env: &Env) -> Result<ImportBundle> {
    let root = env
        .data_dirs(BrowserKind::Orion)
        .into_iter()
        .next()
        .ok_or(ImportError::NotFound("Orion"))?;
    let dir = if root.join("Defaults").is_dir() {
        root.join("Defaults")
    } else {
        root
    };
    let mut p = ImportedProfile {
        name: "Orion".to_owned(),
        ..Default::default()
    };
    match guard::open_sqlite_copy(&dir.join("history")) {
        Ok(Some(db)) => {
            match safari::history(&db.conn).or_else(|_| crate::chromium::history_from(&db.conn)) {
                Ok(h) => p.history = h,
                Err(e) => p.notes.push(format!("History was skipped: {}.", e.plain())),
            }
        }
        Ok(None) => {}
        Err(e) if e.is_permission() => return Err(e),
        Err(e) => p.notes.push(format!("History was skipped: {}.", e.plain())),
    }
    let favourites = match guard::read_opt(&dir.join("favourites.plist")) {
        Ok(b) => b,
        Err(e) if e.is_permission() => return Err(e),
        Err(e) => {
            p.notes
                .push(format!("Favourites were skipped: {}.", e.plain()));
            None
        }
    };
    if let Some(b) = favourites {
        match plist::from_bytes::<plist::Value>(&b) {
            Ok(v) => import_favourites(&v, &mut p),
            Err(_) => p.notes.push(
                "Favourites were skipped: it is in a format Onyx doesn't understand yet.".into(),
            ),
        }
    }
    let mut bundle = ImportBundle::new(BrowserKind::Orion);
    bundle.profiles.push(p);
    Ok(bundle)
}

fn import_favourites(v: &plist::Value, p: &mut ImportedProfile) {
    let mut found = Vec::new();
    collect_urls(v, &mut found, 0);
    if !found.is_empty() {
        p.spaces.push(ImportedSpace {
            name: "Orion".to_owned(),
            favourites: found,
            ..Default::default()
        });
    }
}

/// Any dictionary with a web `url`/`URL` string, wherever it sits.
fn collect_urls(v: &plist::Value, out: &mut Vec<Node>, depth: usize) {
    if depth > 16 {
        return;
    }
    match v {
        plist::Value::Dictionary(d) => {
            let get = |names: &[&str]| {
                d.iter()
                    .find(|(k, _)| names.contains(&k.to_ascii_lowercase().as_str()))
                    .and_then(|(_, v)| v.as_string())
            };
            if let Some(url) = get(&["url", "urlstring"]).filter(|u| is_web_url(u)) {
                out.push(Node::tab(url, get(&["title", "name"]).unwrap_or("")));
            } else {
                d.iter().for_each(|(_, x)| collect_urls(x, out, depth + 1));
            }
        }
        plist::Value::Array(a) => a.iter().for_each(|x| collect_urls(x, out, depth + 1)),
        _ => {}
    }
}
