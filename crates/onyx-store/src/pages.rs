//! Per-tab snapshots (JPEG) and WebKit history state blobs, so a sleeping or relaunched tab
//! comes back with its picture and its back/forward list. Private tabs use the RAM-only cache.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use uuid::Uuid;

use crate::atomic;

#[derive(Clone)]
pub struct PageCache {
    inner: Inner,
}

#[derive(Clone)]
enum Inner {
    Disk(PathBuf),
    Ram(Arc<Mutex<RamMap>>),
}

type RamMap = HashMap<(Uuid, Kind), Vec<u8>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Snapshot,
    State,
    Extras,
}

impl Kind {
    fn ext(self) -> &'static str {
        match self {
            Kind::Snapshot => "jpg",
            Kind::State => "state",
            Kind::Extras => "extras",
        }
    }
}

impl PageCache {
    /// Files live in `dir` (created on first write) as `<UUID>.jpg` and `<UUID>.state`.
    pub fn on_disk(dir: PathBuf) -> PageCache {
        PageCache {
            inner: Inner::Disk(dir),
        }
    }

    /// Nothing touches the disk; for private tabs.
    pub fn in_memory() -> PageCache {
        PageCache {
            inner: Inner::Ram(Arc::default()),
        }
    }

    fn path(dir: &std::path::Path, id: Uuid, kind: Kind) -> PathBuf {
        dir.join(format!(
            "{}.{}",
            id.hyphenated().to_string().to_uppercase(),
            kind.ext()
        ))
    }

    fn put(&self, id: Uuid, kind: Kind, bytes: &[u8]) -> std::io::Result<()> {
        match &self.inner {
            Inner::Disk(dir) => {
                std::fs::create_dir_all(dir)?;
                atomic::write(&Self::path(dir, id, kind), bytes)
            }
            Inner::Ram(map) => {
                lock(map).insert((id, kind), bytes.to_vec());
                Ok(())
            }
        }
    }

    fn get(&self, id: Uuid, kind: Kind) -> Option<Vec<u8>> {
        match &self.inner {
            Inner::Disk(dir) => std::fs::read(Self::path(dir, id, kind)).ok(),
            Inner::Ram(map) => lock(map).get(&(id, kind)).cloned(),
        }
    }

    pub fn put_snapshot(&self, id: Uuid, jpeg: &[u8]) -> std::io::Result<()> {
        self.put(id, Kind::Snapshot, jpeg)
    }

    pub fn snapshot(&self, id: Uuid) -> Option<Vec<u8>> {
        self.get(id, Kind::Snapshot)
    }

    /// Whether tab `id` has a snapshot.
    pub fn has_snapshot(&self, id: Uuid) -> bool {
        match &self.inner {
            Inner::Disk(dir) => Self::path(dir, id, Kind::Snapshot).exists(),
            Inner::Ram(map) => lock(map).contains_key(&(id, Kind::Snapshot)),
        }
    }

    /// The snapshot's file, for decoders that read a path; `None` in RAM mode or if missing.
    pub fn snapshot_path(&self, id: Uuid) -> Option<PathBuf> {
        match &self.inner {
            Inner::Disk(dir) => Some(Self::path(dir, id, Kind::Snapshot)).filter(|p| p.exists()),
            Inner::Ram(_) => None,
        }
    }

    pub fn put_state(&self, id: Uuid, state: &[u8]) -> std::io::Result<()> {
        self.put(id, Kind::State, state)
    }

    pub fn state(&self, id: Uuid) -> Option<Vec<u8>> {
        self.get(id, Kind::State)
    }

    /// What typed text, media positions and zoom a tab had when it slept (JSON from
    /// `WebKitPage::capture_extras`). Never written for private tabs (the caller's rule).
    pub fn put_extras(&self, id: Uuid, record: &[u8]) -> std::io::Result<()> {
        self.put(id, Kind::Extras, record)
    }

    pub fn extras(&self, id: Uuid) -> Option<Vec<u8>> {
        self.get(id, Kind::Extras)
    }

    /// Deletes only the extras record (its tab closed; history and picture stay for Reopen).
    pub fn remove_extras(&self, id: Uuid) {
        match &self.inner {
            Inner::Disk(dir) => {
                let _ = std::fs::remove_file(Self::path(dir, id, Kind::Extras));
            }
            Inner::Ram(map) => {
                lock(map).remove(&(id, Kind::Extras));
            }
        }
    }

    /// Tabs that have an extras record on disk (empty in RAM mode, which never holds any).
    pub fn extras_ids(&self) -> Vec<Uuid> {
        let Inner::Disk(dir) = &self.inner else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "extras"))
            .filter_map(|e| Uuid::parse_str(e.path().file_stem()?.to_str()?).ok())
            .collect()
    }

    /// Deletes every extras record (and half-written ones): clearing browsing data.
    pub fn remove_all_extras(dir: &std::path::Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".extras") || name.ends_with(".extras.tmp") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    pub fn remove(&self, id: Uuid) {
        match &self.inner {
            Inner::Disk(dir) => {
                for kind in [Kind::Snapshot, Kind::State, Kind::Extras] {
                    let _ = std::fs::remove_file(Self::path(dir, id, kind));
                }
            }
            Inner::Ram(map) => lock(map).retain(|(k, _), _| *k != id),
        }
    }

    /// Deletes entries of tabs not in `keep`. Returns how many tabs were dropped.
    pub fn prune(&self, keep: &HashSet<Uuid>) -> usize {
        let mut gone = HashSet::new();
        match &self.inner {
            Inner::Disk(dir) => {
                let Ok(entries) = std::fs::read_dir(dir) else {
                    return 0;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    // A half-written file (`<UUID>.extras.tmp`) belongs to its tab too.
                    let named = path.to_string_lossy().into_owned();
                    let base = std::path::Path::new(named.strip_suffix(".tmp").unwrap_or(&named))
                        .to_path_buf();
                    let ext = base.extension().and_then(|e| e.to_str());
                    if !matches!(ext, Some("jpg" | "state" | "extras")) {
                        continue;
                    }
                    let id = base
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .and_then(|s| Uuid::parse_str(s).ok());
                    if let Some(id) = id.filter(|id| !keep.contains(id)) {
                        let _ = std::fs::remove_file(&path);
                        gone.insert(id);
                    }
                }
            }
            Inner::Ram(map) => lock(map).retain(|(id, _), _| {
                let stay = keep.contains(id);
                if !stay {
                    gone.insert(*id);
                }
                stay
            }),
        }
        gone.len()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_round_trip_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let cache = PageCache::on_disk(dir.path().join("Pages"));
        let id = Uuid::new_v4();
        assert!(cache.snapshot(id).is_none());
        cache.put_snapshot(id, b"jpeg").unwrap();
        assert_eq!(cache.snapshot(id).as_deref(), Some(&b"jpeg"[..]));
        assert!(
            cache
                .snapshot_path(id)
                .unwrap()
                .ends_with(format!("{}.jpg", id.to_string().to_uppercase()))
        );
    }

    #[test]
    fn state_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let cache = PageCache::on_disk(dir.path().to_path_buf());
        let id = Uuid::new_v4();
        cache.put_state(id, &[1, 2, 3]).unwrap();
        assert_eq!(cache.state(id), Some(vec![1, 2, 3]));
        cache.remove(id);
        assert!(cache.state(id).is_none());
    }

    #[test]
    fn extras_round_trip_and_close() {
        let dir = tempfile::tempdir().unwrap();
        let cache = PageCache::on_disk(dir.path().to_path_buf());
        let id = Uuid::new_v4();
        cache.put_state(id, b"s").unwrap();
        cache.put_extras(id, b"{}").unwrap();
        assert_eq!(cache.extras(id), Some(b"{}".to_vec()));
        cache.remove_extras(id);
        assert!(cache.extras(id).is_none() && cache.state(id).is_some());
        cache.put_extras(id, b"{}").unwrap();
        std::fs::write(
            dir.path()
                .join(format!("{}.extras.tmp", id.to_string().to_uppercase())),
            "x",
        )
        .unwrap();
        assert_eq!(cache.extras_ids(), vec![id]);
        cache.prune(&HashSet::new());
        assert!(cache.extras(id).is_none());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn clearing_removes_every_extras_record() {
        let dir = tempfile::tempdir().unwrap();
        let cache = PageCache::on_disk(dir.path().to_path_buf());
        let id = Uuid::new_v4();
        cache.put_extras(id, b"{}").unwrap();
        cache.put_state(id, b"s").unwrap();
        PageCache::remove_all_extras(dir.path());
        assert!(cache.extras(id).is_none() && cache.state(id).is_some());
    }

    #[test]
    fn in_memory_writes_no_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = PageCache::in_memory();
        let id = Uuid::new_v4();
        cache.put_snapshot(id, b"x").unwrap();
        cache.put_state(id, b"y").unwrap();
        assert_eq!(cache.snapshot(id), Some(b"x".to_vec()));
        assert!(cache.snapshot_path(id).is_none());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        cache.remove(id);
        assert!(cache.state(id).is_none());
    }

    #[test]
    fn prune_removes_only_closed_tabs() {
        let dir = tempfile::tempdir().unwrap();
        for cache in [
            PageCache::on_disk(dir.path().to_path_buf()),
            PageCache::in_memory(),
        ] {
            let (open, closed) = (Uuid::new_v4(), Uuid::new_v4());
            for id in [open, closed] {
                cache.put_snapshot(id, b"s").unwrap();
                cache.put_state(id, b"t").unwrap();
            }
            std::fs::write(dir.path().join("notes.txt"), "keep").unwrap();
            assert_eq!(cache.prune(&HashSet::from([open])), 1);
            assert!(cache.snapshot(open).is_some() && cache.state(open).is_some());
            assert!(cache.snapshot(closed).is_none() && cache.state(closed).is_none());
            assert!(dir.path().join("notes.txt").exists());
        }
    }

    #[test]
    fn a_private_snapshot_has_no_file() {
        let cache = PageCache::in_memory();
        let id = Uuid::new_v4();
        assert!(!cache.has_snapshot(id));
        cache.put_snapshot(id, b"jpeg").unwrap();
        assert!(cache.has_snapshot(id));
        assert_eq!(cache.snapshot_path(id), None);
    }
}
