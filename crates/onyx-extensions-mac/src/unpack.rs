//! Unzip a downloaded package. The archive is untrusted: entries that leave the destination,
//! symlinks and oversized archives fail the whole unpack.

use std::fs;
use std::io::{self, Cursor, Read};
use std::path::Path;

use crate::ExtensionError;

const MAX_ENTRIES: usize = 10_000;
const MAX_BYTES: u64 = 256 << 20;

/// Unpack `zip` into `dest`, which must not exist yet.
pub fn unzip(zip: &[u8], dest: &Path) -> Result<(), ExtensionError> {
    let bad = |why: String| ExtensionError::Unpack(why);
    let mut archive = zip::ZipArchive::new(Cursor::new(zip)).map_err(|e| bad(e.to_string()))?;
    if archive.len() > MAX_ENTRIES {
        return Err(bad("too many files".into()));
    }
    fs::create_dir(dest)?;
    let mut budget = MAX_BYTES;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| bad(e.to_string()))?;
        let name = entry
            .enclosed_name()
            .ok_or_else(|| bad(format!("unsafe path {:?}", entry.name())))?;
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(bad(format!("symlink {:?}", entry.name())));
        }
        let out = dest.join(name);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::File::create(&out)?;
        let written = io::copy(&mut (&mut entry).take(budget + 1), &mut file)?;
        if written > budget {
            return Err(bad("archive too large".into()));
        }
        budget -= written;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    /// A zip holding `files` (name, contents).
    pub(crate) fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in files {
            w.start_file(*name, SimpleFileOptions::default()).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn unzip_writes_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("pkg");
        unzip(
            &zip_of(&[("manifest.json", "{}"), ("a/b/c.js", "x")]),
            &dest,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(dest.join("a/b/c.js")).unwrap(), "x");
    }

    #[test]
    fn unzip_rejects_parent_dir_entry() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("pkg");
        assert!(unzip(&zip_of(&[("../evil.js", "x")]), &dest).is_err());
        assert!(!dir.path().join("evil.js").exists());
    }

    #[test]
    fn unzip_rejects_absolute_entry() {
        let dir = tempfile::tempdir().unwrap();
        let evil = dir.path().join("abs-evil.js");
        let name = evil.to_str().unwrap().to_owned();
        // Either refused or made relative; never written at the absolute path.
        let _ = unzip(&zip_of(&[(&name, "x")]), &dir.path().join("pkg"));
        assert!(!evil.exists());
    }

    #[test]
    fn unzip_rejects_symlink_entry() {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        w.add_symlink("link", "/etc", SimpleFileOptions::default())
            .unwrap();
        let zip = w.finish().unwrap().into_inner();
        let dir = tempfile::tempdir().unwrap();
        assert!(unzip(&zip, &dir.path().join("pkg")).is_err());
    }

    #[test]
    fn unzip_refuses_existing_destination() {
        let dir = tempfile::tempdir().unwrap();
        assert!(unzip(&zip_of(&[("a", "x")]), dir.path()).is_err());
    }
}
