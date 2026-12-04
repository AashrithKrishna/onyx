//! First-launch import of Nook's tabs. Nook's directory is only ever read: its two files are
//! copied into a temp directory, cleaned there, loaded with `TabStore` and saved as Onyx's.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use onyx_core::model::Item;
use onyx_core::swift_codable::now;
use onyx_core::tree::TabTree;
use onyx_store::tabs::{LoadOutcome, Loaded, TabStore};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportResult {
    /// `skipped` counts items dropped because they did not decode (say, a URL `url` rejects).
    Imported {
        spaces: usize,
        items: usize,
        skipped: usize,
    },
    AlreadyHaveData,
    NookNotFound,
    Unreadable(String),
}

/// `~/Library/Application Support/com.gstudios.nook/Tabs`.
pub fn nook_tabs_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Library/Application Support/com.gstudios.nook/Tabs")
}

pub fn import_if_first_launch(store_dir: &Path, nook_dir: &Path) -> ImportResult {
    // Onyx always writes both files; a lone `structure.json` is an import cut short.
    if store_dir.join("structure.json").exists() && store_dir.join("device.json").exists() {
        return ImportResult::AlreadyHaveData;
    }
    let (loaded, skipped) = match load_cleaned(nook_dir) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let target = TabStore::open(store_dir.to_path_buf());
    target.save(&loaded.tree, &loaded.device);
    target.flush();
    if let Some(e) = target.last_error() {
        return ImportResult::Unreadable(format!("could not save the imported tabs: {e}"));
    }
    ImportResult::Imported {
        spaces: loaded.tree.ordered_spaces().len(),
        items: loaded
            .tree
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none())
            .count(),
        skipped,
    }
}

/// Nook's tab tree, read from a cleaned temp copy of its files. Nook's directory is only read.
pub fn load_copy(nook_dir: &Path) -> Result<TabTree, ImportResult> {
    load_cleaned(nook_dir).map(|(loaded, _)| loaded.tree)
}

/// Reads Nook's two files, drops records that don't decode, and loads them from a temp copy.
fn load_cleaned(nook_dir: &Path) -> Result<(Loaded, usize), ImportResult> {
    // `fs::read` opens read-only; nothing here ever opens `nook_dir` for writing.
    let structure = match fs::read(nook_dir.join("structure.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(ImportResult::NookNotFound),
        Err(e) => return Err(ImportResult::Unreadable(e.to_string())),
    };
    let device = match fs::read(nook_dir.join("device.json")) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(ImportResult::Unreadable(e.to_string())),
    };
    cleaned_copy(&structure, device.as_deref()).map_err(ImportResult::Unreadable)
}

fn cleaned_copy(structure: &[u8], device: Option<&[u8]>) -> Result<(Loaded, usize), String> {
    let copy = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut skipped = 0;
    let mut files = vec![("structure.json", structure)];
    files.extend(device.map(|d| ("device.json", d)));
    for (name, bytes) in files {
        let mut json: Value = serde_json::from_slice(bytes).map_err(|e| format!("{name}: {e}"))?;
        skipped += drop_undecodable_items(&mut json);
        let cleaned = serde_json::to_vec(&json).map_err(|e| e.to_string())?;
        fs::write(copy.path().join(name), cleaned).map_err(|e| e.to_string())?;
    }

    let loaded = TabStore::open(copy.path().to_path_buf()).load(now());
    if loaded.outcome == LoadOutcome::Fresh {
        return Err("Nook's tabs have no space Onyx can read".into());
    }
    Ok((loaded, skipped))
}

/// Removes entries of the top-level `items` array that don't decode as an `Item`, so one bad
/// record never fails the whole import. Returns how many went.
fn drop_undecodable_items(json: &mut Value) -> usize {
    let Some(items) = json.get_mut("items").and_then(Value::as_array_mut) else {
        return 0;
    };
    let before = items.len();
    items.retain(|i| serde_json::from_value::<Item>(i.clone()).is_ok());
    before - items.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../onyx-core/tests/fixtures")
            .join(name)
    }

    /// A fake Nook directory holding the synthetic Task 1 fixtures.
    fn fake_nook() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::copy(
            fixture("nook-v2-structure.json"),
            dir.path().join("structure.json"),
        )
        .unwrap();
        fs::copy(
            fixture("nook-v2-device.json"),
            dir.path().join("device.json"),
        )
        .unwrap();
        dir
    }

    fn mtimes(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
        let mut out: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.path(), e.metadata().unwrap().modified().unwrap())
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn import_copies_and_never_writes_nook() {
        let nook = fake_nook();
        let store = tempfile::tempdir().unwrap();
        let before = mtimes(nook.path());
        let result = import_if_first_launch(store.path(), nook.path());
        // One live space (the other is deleted); four live synced items and two device tabs.
        assert_eq!(
            result,
            ImportResult::Imported {
                spaces: 1,
                items: 6,
                skipped: 0
            }
        );
        assert_eq!(mtimes(nook.path()), before);
        let loaded = TabStore::open(store.path().to_path_buf()).load(now());
        assert_eq!(loaded.outcome, LoadOutcome::Loaded);
        assert_eq!(loaded.tree.ordered_spaces().len(), 1);
    }

    #[test]
    fn import_skips_an_unparseable_url() {
        let nook = fake_nook();
        let path = nook.path().join("device.json");
        let text = fs::read_to_string(&path).unwrap();
        let first = text.find("https:").unwrap();
        fs::write(
            &path,
            format!("{}http://[bad{}", &text[..first], &text[first..]),
        )
        .unwrap();
        let store = tempfile::tempdir().unwrap();
        let result = import_if_first_launch(store.path(), nook.path());
        assert_eq!(
            result,
            ImportResult::Imported {
                spaces: 1,
                items: 5,
                skipped: 1
            }
        );
    }

    #[test]
    fn import_skipped_when_data_exists() {
        let nook = fake_nook();
        let store = tempfile::tempdir().unwrap();
        fs::write(store.path().join("structure.json"), b"{}").unwrap();
        fs::write(store.path().join("device.json"), b"{}").unwrap();
        assert_eq!(
            import_if_first_launch(store.path(), nook.path()),
            ImportResult::AlreadyHaveData
        );
        assert_eq!(
            fs::read(store.path().join("structure.json")).unwrap(),
            b"{}"
        );
    }

    #[test]
    fn import_retries_after_a_half_written_store() {
        let nook = fake_nook();
        let store = tempfile::tempdir().unwrap();
        fs::write(store.path().join("structure.json"), b"{}").unwrap();
        assert!(matches!(
            import_if_first_launch(store.path(), nook.path()),
            ImportResult::Imported { items: 6, .. }
        ));
    }

    #[test]
    fn load_copy_reads_the_tree_and_never_writes_nook() {
        let nook = fake_nook();
        let before = mtimes(nook.path());
        let tree = load_copy(nook.path()).unwrap();
        assert_eq!(tree.ordered_spaces().len(), 1);
        assert_eq!(mtimes(nook.path()), before);
        assert_eq!(
            load_copy(&nook.path().join("missing")).unwrap_err(),
            ImportResult::NookNotFound
        );
    }

    #[test]
    fn import_reports_nook_not_found() {
        let nook = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        assert_eq!(
            import_if_first_launch(store.path(), &nook.path().join("missing")),
            ImportResult::NookNotFound
        );
        assert!(!store.path().join("structure.json").exists());
    }

    #[test]
    fn import_reports_unreadable() {
        let nook = tempfile::tempdir().unwrap();
        fs::write(nook.path().join("structure.json"), b"{ garbage").unwrap();
        let store = tempfile::tempdir().unwrap();
        assert!(matches!(
            import_if_first_launch(store.path(), nook.path()),
            ImportResult::Unreadable(_)
        ));
        assert!(!store.path().join("structure.json").exists());
    }

    #[test]
    fn import_rejects_nook_without_a_live_space() {
        let nook = fake_nook();
        let path = nook.path().join("structure.json");
        let mut json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for space in json["spaces"].as_array_mut().unwrap() {
            space["deletedAt"] = 1.0.into();
        }
        fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        let store = tempfile::tempdir().unwrap();
        assert!(matches!(
            import_if_first_launch(store.path(), nook.path()),
            ImportResult::Unreadable(_)
        ));
    }

    /// Reads the user's real files only when `ONYX_REAL_NOOK_TABS` names a directory holding a
    /// copy of them. Prints counts, never titles or URLs.
    #[test]
    fn real_nook_import_dry_run() {
        let Some(dir) = std::env::var_os("ONYX_REAL_NOOK_TABS") else {
            return;
        };
        let store = tempfile::tempdir().unwrap();
        match import_if_first_launch(store.path(), Path::new(&dir)) {
            ImportResult::Imported {
                spaces,
                items,
                skipped,
            } => {
                println!("real Nook import: {spaces} spaces, {items} items, {skipped} skipped");
                assert!(spaces >= 1);
            }
            other => panic!("real Nook import failed: {:?}", discriminant_name(&other)),
        }
    }

    /// The variant only, so an error message never leaks file contents.
    fn discriminant_name(r: &ImportResult) -> &'static str {
        match r {
            ImportResult::Imported { .. } => "Imported",
            ImportResult::AlreadyHaveData => "AlreadyHaveData",
            ImportResult::NookNotFound => "NookNotFound",
            ImportResult::Unreadable(_) => "Unreadable",
        }
    }
}
