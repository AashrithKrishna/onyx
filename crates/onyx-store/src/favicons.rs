//! Favicons on disk as small PNGs, one file per site key (see `onyx_browser::favicons::key`).

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::atomic;

pub struct FaviconDisk {
    dir: PathBuf,
}

impl FaviconDisk {
    pub fn open(dir: PathBuf) -> FaviconDisk {
        FaviconDisk { dir }
    }

    /// Keys are hosts with an optional `_port`; anything else would escape the folder.
    fn path(&self, key: &str) -> Option<PathBuf> {
        let ok = !key.is_empty()
            && !key.starts_with('.')
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        ok.then(|| self.dir.join(format!("{key}.png")))
    }

    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(key)?).ok()
    }

    pub fn put(&self, key: &str, png: &[u8]) -> std::io::Result<()> {
        let path = self
            .path(key)
            .ok_or_else(|| std::io::Error::other("bad favicon key"))?;
        std::fs::create_dir_all(&self.dir)?;
        atomic::write(&path, png)
    }

    /// True when the stored icon is older than `max_age`, or missing.
    pub fn is_stale(&self, key: &str, max_age: Duration) -> bool {
        let modified = self
            .path(key)
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        modified
            .and_then(|m| SystemTime::now().duration_since(m).ok())
            .is_none_or(|age| age >= max_age)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favicon_disk_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let disk = FaviconDisk::open(dir.path().join("Favicons"));
        assert!(disk.get("example.com").is_none());
        disk.put("example.com_8080", b"png").unwrap();
        assert_eq!(disk.get("example.com_8080"), Some(b"png".to_vec()));
        assert!(disk.put("../escape", b"x").is_err());
        assert!(disk.get("..").is_none());
    }

    #[test]
    fn stale_after_max_age() {
        let dir = tempfile::tempdir().unwrap();
        let disk = FaviconDisk::open(dir.path().to_path_buf());
        assert!(disk.is_stale("example.com", Duration::from_secs(60)));
        disk.put("example.com", b"png").unwrap();
        assert!(!disk.is_stale("example.com", Duration::from_secs(60)));
        assert!(disk.is_stale("example.com", Duration::ZERO));
    }
}
