//! The themes store's catalogue: `index.json` plus `<id>.onyxtheme` and `<id>.png` beside it.
//! Everything here is untrusted input from the network or the cache: the index is size-capped,
//! every id and file name is checked, no URL from the index is ever followed (files are always
//! `<base>/<id>.onyxtheme` and `<base>/<preview>`), and a theme file is accepted only when its
//! SHA-256 matches the index.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_INDEX: usize = 1024 * 1024;
pub const MAX_ENTRIES: usize = 500;
pub const MAX_PREVIEW: usize = 2 * 1024 * 1024;
/// The newest `format` of `index.json` this build reads.
pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub author: String,
    #[serde(default)]
    pub description: String,
    pub version: String,
    pub min_onyx_version: String,
    /// Lower-case hex SHA-256 of the `.onyxtheme` file.
    pub sha256: String,
    /// The preview's file name beside the index.
    pub preview: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// `YYYY-MM-DD`.
    #[serde(default)]
    pub created: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub format: u32,
    pub themes: Vec<Entry>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn safe_preview(name: &str) -> bool {
    name.len() <= 64
        && name.ends_with(".png")
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
}

impl Entry {
    /// The theme file's name beside the index.
    pub fn file(&self) -> String {
        format!("{}.onyxtheme", self.id)
    }

    /// Whether `query` (case-insensitive) is in the name, author, description or a tag, and
    /// the entry has `tag` when one is given.
    pub fn matches(&self, query: &str, tag: Option<&str>) -> bool {
        if tag.is_some_and(|t| !self.tags.iter().any(|x| x.eq_ignore_ascii_case(t))) {
            return false;
        }
        let q = query.trim().to_lowercase();
        q.is_empty()
            || [&self.name, &self.author, &self.description]
                .into_iter()
                .chain(&self.tags)
                .any(|s| s.to_lowercase().contains(&q))
    }

    /// The downloaded theme file is the one the index describes.
    pub fn verify(&self, bytes: &[u8]) -> Result<(), String> {
        if sha256_hex(bytes) == self.sha256 {
            Ok(())
        } else {
            Err("The downloaded theme doesn't match the catalogue, so it wasn't installed.".into())
        }
    }

    /// This entry runs on `app` (its `min_onyx_version` is not newer).
    pub fn runs_on(&self, app: &str) -> bool {
        version_key(app) >= version_key(&self.min_onyx_version)
    }
}

fn version_key(v: &str) -> [u64; 3] {
    let mut out = [0; 3];
    for (i, p) in v.split('.').take(3).enumerate() {
        out[i] = p.trim().parse().unwrap_or(0);
    }
    out
}

impl Index {
    /// Parses and checks an index. Entries with a bad id, hash or file name are dropped, not
    /// trusted; a wrong shape or a newer format is an error.
    pub fn parse(bytes: &[u8]) -> Result<Index, String> {
        if bytes.len() > MAX_INDEX {
            return Err("The theme catalogue is too large.".into());
        }
        let mut idx: Index = serde_json::from_slice(bytes)
            .map_err(|_| "The theme catalogue is not readable.".to_string())?;
        if idx.format > FORMAT {
            return Err("The theme catalogue needs a newer Onyx.".into());
        }
        let mut seen = std::collections::HashSet::new();
        idx.themes.retain(|e| {
            safe_id(&e.id)
                && safe_preview(&e.preview)
                && e.sha256.len() == 64
                && e.sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && !e.name.trim().is_empty()
                && seen.insert(e.id.clone())
        });
        idx.themes.truncate(MAX_ENTRIES);
        for e in &mut idx.themes {
            for s in [&mut e.name, &mut e.author, &mut e.description] {
                s.truncate(s.char_indices().nth(300).map_or(s.len(), |(i, _)| i));
            }
            e.tags.truncate(8);
        }
        Ok(idx)
    }

    /// Every tag used, most common first.
    pub fn tags(&self) -> Vec<String> {
        let mut count: Vec<(String, usize)> = Vec::new();
        for t in self.themes.iter().flat_map(|e| &e.tags) {
            match count.iter_mut().find(|(n, _)| n == t) {
                Some((_, c)) => *c += 1,
                None => count.push((t.clone(), 1)),
            }
        }
        count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        count.into_iter().map(|(t, _)| t).collect()
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.themes.iter().find(|e| e.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, bytes: &[u8]) -> Entry {
        Entry {
            id: id.into(),
            name: "Quiet sand".into(),
            author: "Onyx".into(),
            description: "Warm and calm".into(),
            version: "1.0.0".into(),
            min_onyx_version: "1.3.1".into(),
            sha256: sha256_hex(bytes),
            preview: format!("{id}.png"),
            tags: vec!["light".into(), "minimal".into()],
            created: "2026-12-09".into(),
        }
    }

    #[test]
    fn a_tampered_file_is_refused() {
        let e = entry("sand", b"theme");
        assert!(e.verify(b"theme").is_ok());
        assert!(e.verify(b"theme!").is_err());
    }

    #[test]
    fn bad_entries_are_dropped_and_good_ones_kept() {
        let mut bad_id = entry("../x", b"a");
        bad_id.preview = "x.png".into();
        let mut bad_hash = entry("hash", b"a");
        bad_hash.sha256 = "zz".into();
        let mut bad_preview = entry("pv", b"a");
        bad_preview.preview = "../pv.png".into();
        let dup = entry("sand", b"a");
        let idx = Index {
            format: 1,
            themes: vec![entry("sand", b"a"), bad_id, bad_hash, bad_preview, dup],
        };
        let back = Index::parse(&serde_json::to_vec(&idx).unwrap()).unwrap();
        assert_eq!(back.themes.len(), 1);
        assert!(Index::parse(b"{nope").is_err());
        assert!(Index::parse(br#"{"format":9,"themes":[]}"#).is_err());
    }

    #[test]
    fn search_filters_by_text_and_tag() {
        let e = entry("sand", b"a");
        assert!(e.matches("SAND", None));
        assert!(e.matches("calm", Some("minimal")));
        assert!(e.matches("", Some("Light")));
        assert!(!e.matches("", Some("dark")));
        assert!(!e.matches("forest", None));
    }

    #[test]
    fn versions_compare_by_number() {
        let e = entry("sand", b"a");
        assert!(e.runs_on("1.3.1") && e.runs_on("1.10.0") && !e.runs_on("1.3.0"));
    }

    /// The shipped catalogue in `store/themes/` is consistent: every hash matches its file, every
    /// preview is there, and each theme file parses with the real parser.
    #[test]
    fn the_shipped_catalogue_is_consistent() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../store/themes");
        let Ok(bytes) = std::fs::read(dir.join("index.json")) else {
            return;
        };
        let idx = Index::parse(&bytes).unwrap();
        assert!(!idx.themes.is_empty());
        for e in &idx.themes {
            let file = std::fs::read(dir.join(e.file())).unwrap();
            e.verify(&file).unwrap();
            crate::theme::package::read_zip(&file).unwrap_or_else(|p| panic!("{}: {p:?}", e.id));
            let png = std::fs::read(dir.join(&e.preview)).unwrap();
            assert!(png.starts_with(b"\x89PNG") && png.len() < MAX_PREVIEW);
            assert!(
                e.runs_on(env!("CARGO_PKG_VERSION")),
                "{} needs a newer Onyx",
                e.id
            );
        }
    }
}
