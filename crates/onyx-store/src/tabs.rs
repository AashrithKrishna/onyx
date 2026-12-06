//! The tab store: loads `structure.json` + `device.json`, recovers from backups, and saves
//! crash-safely, coalescing bursts of `save` calls onto a background thread.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use onyx_core::archive::Archive;
use onyx_core::device::{DeviceFile, DeviceState};
use onyx_core::migrate::{migrate_device, migrate_structure};
use onyx_core::model::{FORMAT_VERSION, Item, Parent, SCHEMA_VERSION, StructureFile};
use onyx_core::swift_codable::{Date, now};
use onyx_core::tree::TabTree;
use url::Url;
use uuid::Uuid;

use crate::{atomic, backups};

pub const COALESCE: Duration = Duration::from_millis(500);
const ARCHIVE_FILE: &str = "archive.json";
const ARCHIVE_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadOutcome {
    Fresh,
    Loaded,
    Recovered { from: String },
    Migrated { from_schema: u32 },
}

pub struct Loaded {
    pub tree: TabTree,
    pub device: DeviceState,
    pub outcome: LoadOutcome,
    /// The files come from a newer Onyx: show them, never write.
    pub read_only: bool,
}

#[derive(Default)]
struct Pending {
    snapshot: Option<(TabTree, DeviceState)>,
    due: Option<Instant>,
    shutdown: bool,
}

struct Shared {
    dir: PathBuf,
    pending: Mutex<Pending>,
    wake: Condvar,
    /// Held across a whole write so two writers never interleave.
    io: Mutex<()>,
    writes: AtomicUsize,
    read_only: AtomicBool,
    last_error: Mutex<Option<String>>,
    /// How many backups to keep, and the hours between them.
    backup_keep: AtomicUsize,
    backup_hours: AtomicUsize,
    /// Ids last written to `structure.json`, to bridge items that leave the synced scope.
    written_synced: Mutex<Option<HashSet<Uuid>>>,
}

pub struct TabStore {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Like [`lock`], but gives up at `deadline` instead of waiting for a holder.
fn lock_until<T>(m: &Mutex<T>, deadline: Instant) -> Option<MutexGuard<'_, T>> {
    loop {
        match m.try_lock() {
            Ok(g) => return Some(g),
            Err(TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

/// Flushes a [`TabStore`] from any thread. Made for a panic hook: the panic may have happened
/// while the store's lock was held, so it waits only a bounded time.
#[derive(Clone)]
pub struct FlushHandle(Arc<Shared>);

impl FlushHandle {
    /// Writes any queued save now, as [`TabStore::flush`] does, but returns `false` (writing
    /// nothing) when the store's locks are not free within `wait`.
    pub fn flush(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        let Some(_io) = lock_until(&self.0.io, deadline) else {
            return false;
        };
        let snapshot = {
            let Some(mut p) = lock_until(&self.0.pending, deadline) else {
                return false;
            };
            p.due = None;
            p.snapshot.take()
        };
        self.0.write_snapshot(snapshot);
        true
    }
}

impl TabStore {
    pub fn open(dir: PathBuf) -> TabStore {
        let shared = Arc::new(Shared {
            dir,
            pending: Mutex::default(),
            wake: Condvar::new(),
            io: Mutex::new(()),
            writes: AtomicUsize::new(0),
            read_only: AtomicBool::new(false),
            last_error: Mutex::new(None),
            backup_keep: AtomicUsize::new(backups::BACKUP_DAYS),
            backup_hours: AtomicUsize::new(24),
            written_synced: Mutex::new(None),
        });
        let worker = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("onyx-store".into())
            .spawn(move || worker.run())
            .ok();
        TabStore {
            shared,
            thread: Mutex::new(thread),
        }
    }

    /// Keeps the newest `keep` backups, one at most every `hours` hours.
    pub fn set_backup_policy(&self, keep: usize, hours: u32) {
        self.shared.backup_keep.store(keep.max(1), Ordering::SeqCst);
        self.shared
            .backup_hours
            .store(hours.max(1) as usize, Ordering::SeqCst);
    }

    /// Number of completed writes (a test hook).
    pub fn writes(&self) -> usize {
        self.shared.writes.load(Ordering::SeqCst)
    }

    /// The last save failure, cleared by the next successful save.
    pub fn last_error(&self) -> Option<String> {
        lock(&self.shared.last_error).clone()
    }

    pub fn is_read_only(&self) -> bool {
        self.shared.read_only.load(Ordering::SeqCst)
    }

    pub fn load(&self, now: Date) -> Loaded {
        let dir = &self.shared.dir;
        if let Some(pair) = decode_pair(&dir.join("structure.json"), &dir.join("device.json")) {
            let mut loaded = finish(pair, LoadOutcome::Loaded, now);
            if let Some(schema) = loaded.migrated_from {
                // Keep the old-schema files apart from the daily backups, which would be
                // overwritten with migrated data.
                if let Err(e) = backups::copy_into(dir, &format!("pre-migrate-v{schema}")) {
                    eprintln!("onyx-store: pre-migrate backup failed: {e}");
                }
                loaded.out.outcome = LoadOutcome::Migrated {
                    from_schema: schema,
                };
            }
            return self.settle(loaded.out);
        }
        for folder in backups::folders(dir) {
            let Some(pair) =
                decode_pair(&folder.join("structure.json"), &folder.join("device.json"))
            else {
                continue;
            };
            let from = folder
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            if let Some(out) = finish_guarded(pair, from, now) {
                return self.settle(out);
            }
        }
        let tree = TabTree::first_launch("Personal", fresh_home(), now);
        self.settle(Loaded {
            tree,
            device: DeviceState::default(),
            outcome: LoadOutcome::Fresh,
            read_only: false,
        })
    }

    fn settle(&self, loaded: Loaded) -> Loaded {
        self.shared
            .read_only
            .store(loaded.read_only, Ordering::SeqCst);
        loaded
    }

    /// Queues a save, written 0.5 s after the last call.
    pub fn save(&self, tree: &TabTree, device: &DeviceState) {
        if self.refuse_if_read_only() {
            return;
        }
        let mut p = lock(&self.shared.pending);
        p.snapshot = Some((tree.clone(), device.clone()));
        p.due = Some(Instant::now() + COALESCE);
        self.shared.wake.notify_all();
        drop(p);
        if lock(&self.thread).is_none() {
            // No worker (spawn failed): write now rather than queue forever.
            self.shared.write_pending();
        }
    }

    /// Writes any queued save now.
    pub fn flush(&self) {
        self.shared.write_pending();
    }

    /// A handle that can flush from another thread, such as a panic hook.
    pub fn flush_handle(&self) -> FlushHandle {
        FlushHandle(Arc::clone(&self.shared))
    }

    /// The Library's archive (`archive.json`). A missing file is empty; an unreadable or newer
    /// one is kept aside as `archive.json.bad` and an empty archive used. Never an error.
    pub fn load_archive(&self, now: Date) -> Archive {
        let path = self.shared.dir.join(ARCHIVE_FILE);
        let Ok(bytes) = fs::read(&path) else {
            return Archive::default();
        };
        let parsed = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .filter(|v| v["formatVersion"].as_u64().unwrap_or(1) <= u64::from(ARCHIVE_VERSION))
            .and_then(|v| serde_json::from_value::<Archive>(v).ok());
        match parsed {
            Some(mut archive) => {
                archive.trim(now);
                archive
            }
            None => {
                let _ = fs::rename(&path, self.shared.dir.join(format!("{ARCHIVE_FILE}.bad")));
                Archive::default()
            }
        }
    }

    /// Writes `archive.json` at once, crash-safely; refused when the store is read-only.
    // shortcut: written synchronously, not coalesced; it changes only on close and restore, so
    // move it onto the store thread if a profile shows it.
    pub fn save_archive(&self, archive: &Archive) {
        if self.refuse_if_read_only() {
            return;
        }
        let file = serde_json::json!({
            "formatVersion": ARCHIVE_VERSION,
            "schemaVersion": ARCHIVE_VERSION,
            "entries": archive.entries,
        });
        let result = serde_json::to_vec(&file)
            .map_err(std::io::Error::other)
            .and_then(|bytes| {
                let _io = lock(&self.shared.io);
                fs::create_dir_all(&self.shared.dir)?;
                atomic::write(&self.shared.dir.join(ARCHIVE_FILE), &bytes)
            });
        if let Err(e) = result {
            *lock(&self.shared.last_error) = Some(format!("saving the archive failed: {e}"));
        }
    }

    fn refuse_if_read_only(&self) -> bool {
        let ro = self.is_read_only();
        if ro {
            *lock(&self.shared.last_error) =
                Some("these tabs were saved by a newer Onyx, so they open read-only".into());
        }
        ro
    }
}

impl Drop for TabStore {
    fn drop(&mut self) {
        lock(&self.shared.pending).shutdown = true;
        self.shared.wake.notify_all();
        if let Some(t) = lock(&self.thread).take() {
            let _ = t.join();
        }
        self.shared.write_pending();
    }
}

impl Shared {
    fn run(&self) {
        let mut p = lock(&self.pending);
        while !p.shutdown {
            match p.due {
                None => p = self.wake.wait(p).unwrap_or_else(PoisonError::into_inner),
                Some(due) => {
                    let left = due.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        drop(p);
                        self.write_pending();
                        p = lock(&self.pending);
                    } else {
                        p = self
                            .wake
                            .wait_timeout(p, left)
                            .unwrap_or_else(PoisonError::into_inner)
                            .0;
                    }
                }
            }
        }
    }

    /// Takes the newest snapshot under the io lock, so an older one never lands after it.
    fn write_pending(&self) {
        let _io = lock(&self.io);
        let snapshot = {
            let mut p = lock(&self.pending);
            p.due = None;
            p.snapshot.take()
        };
        self.write_snapshot(snapshot);
    }

    /// Writes `snapshot` (the caller holds `io`).
    fn write_snapshot(&self, snapshot: Option<(TabTree, DeviceState)>) {
        let Some((tree, device)) = snapshot else {
            return;
        };
        let result = self.write(&tree, &device);
        self.writes.fetch_add(1, Ordering::SeqCst);
        *lock(&self.last_error) = match result {
            Ok(()) => None,
            Err(e) => {
                eprintln!("onyx-store: save failed, keeping the old files: {e}");
                Some(e.to_string())
            }
        };
    }

    fn write(&self, tree: &TabTree, device: &DeviceState) -> std::io::Result<()> {
        if self.read_only.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("read-only store"));
        }
        fs::create_dir_all(&self.dir)?;
        let keep = self.backup_keep.load(Ordering::SeqCst);
        let hours = self.backup_hours.load(Ordering::SeqCst) as u32;
        if let Err(e) = backups::make_every(&self.dir, now(), keep, hours) {
            eprintln!("onyx-store: backup failed: {e}");
        }
        let (synced, local) = split_by_scope(&tree.items);
        let structure = StructureFile {
            format_version: FORMAT_VERSION,
            schema_version: Some(SCHEMA_VERSION),
            spaces: tree.spaces.clone(),
            items: synced,
        };
        let device_file = DeviceFile {
            format_version: FORMAT_VERSION,
            schema_version: Some(SCHEMA_VERSION),
            items: local,
            state: device.clone(),
        };
        let to_io = |e: serde_json::Error| std::io::Error::other(e);
        let structure_path = self.dir.join("structure.json");
        let mut previous = lock(&self.written_synced);
        let previous_ids = previous.take().unwrap_or_else(|| {
            fs::read(&structure_path)
                .ok()
                .and_then(|b| serde_json::from_slice::<StructureFile>(&b).ok())
                .map_or_else(HashSet::new, |f| f.items.iter().map(|i| i.id).collect())
        });
        let synced_ids: HashSet<Uuid> = structure.items.iter().map(|i| i.id).collect();
        // Destination first: items leaving the synced scope stay in structure.json until
        // device.json holds them, so a crash between the two writes leaves a duplicate (load
        // keeps the synced copy), never a loss.
        let leaving: Vec<Item> = device_file
            .items
            .iter()
            .filter(|i| previous_ids.contains(&i.id) && !synced_ids.contains(&i.id))
            .cloned()
            .collect();
        let bridge = StructureFile {
            items: structure
                .items
                .iter()
                .cloned()
                .chain(leaving.iter().cloned())
                .collect(),
            ..structure.clone()
        };
        let result = (|| {
            atomic::write(
                &structure_path,
                &serde_json::to_vec(&bridge).map_err(to_io)?,
            )?;
            atomic::write(
                &self.dir.join("device.json"),
                &serde_json::to_vec(&device_file).map_err(to_io)?,
            )?;
            if !leaving.is_empty() {
                atomic::write(
                    &structure_path,
                    &serde_json::to_vec(&structure).map_err(to_io)?,
                )?;
            }
            Ok(())
        })();
        // After a failure the disk state is unknown, so re-read it on the next write.
        *previous = result.is_ok().then_some(synced_ids);
        result
    }
}

/// Favourites and pinned items (and what sits in their folders) are synced; tabs are device-only.
fn split_by_scope(items: &[Item]) -> (Vec<Item>, Vec<Item>) {
    let by_id: HashMap<Uuid, &Item> = items.iter().map(|i| (i.id, i)).collect();
    let synced = |item: &Item| {
        let mut parent = &item.parent;
        for _ in 0..=items.len() {
            match parent {
                Parent::Favorites { .. } | Parent::Pinned { .. } => return true,
                Parent::Tabs { .. } => return false,
                Parent::Folder { item_id } => match by_id.get(item_id) {
                    Some(p) => parent = &p.parent,
                    None => return false,
                },
            }
        }
        false
    };
    items.iter().cloned().partition(|i| synced(i))
}

fn fresh_home() -> Url {
    Url::parse("about:blank").expect("static url")
}

struct Pair {
    tree: TabTree,
    device: DeviceState,
    structure_schema: Option<u32>,
    device_schema: Option<u32>,
}

/// Both files must parse and structure must hold a live space. A missing `device.json` is a
/// fresh device state; an unreadable one fails the pair.
fn decode_pair(structure: &Path, device: &Path) -> Option<Pair> {
    let (file, structure_schema): (StructureFile, _) =
        decode(&fs::read(structure).ok()?, migrate_structure)?;
    if !file.spaces.iter().any(|s| s.deleted_at.is_none()) {
        return None;
    }
    let (items, state, device_schema) = match fs::read(device) {
        Ok(bytes) => {
            let (f, schema): (DeviceFile, _) = decode(&bytes, migrate_device)?;
            (f.items, f.state, schema)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (vec![], DeviceState::default(), None)
        }
        Err(_) => return None,
    };
    let synced_ids: HashSet<Uuid> = file.items.iter().map(|i| i.id).collect();
    let mut all = file.items;
    all.extend(items.into_iter().filter(|i| !synced_ids.contains(&i.id)));
    Some(Pair {
        tree: TabTree {
            spaces: file.spaces,
            items: all,
        },
        device: state,
        structure_schema,
        device_schema,
    })
}

/// Parses a file, migrating an older schema first. Returns the schema the file was written
/// with (`None` for Nook's files, which have none).
fn decode<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    migrate: fn(serde_json::Value, u32) -> serde_json::Value,
) -> Option<(T, Option<u32>)> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let schema = value
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let value = migrate(value, schema.unwrap_or(0));
    Some((serde_json::from_value(value).ok()?, schema))
}

struct Finished {
    out: Loaded,
    /// The older schema the structure file was written with (0 for Nook's files).
    migrated_from: Option<u32>,
}

fn finish(pair: Pair, outcome: LoadOutcome, now: Date) -> Finished {
    let newest = pair
        .structure_schema
        .into_iter()
        .chain(pair.device_schema)
        .max();
    let mut tree = pair.tree;
    let mut device = pair.device;
    device.first_launch_completed = true;
    let read_only = newest.is_some_and(|v| v > SCHEMA_VERSION);
    if !read_only {
        tree.repair(now);
        tree.adopt_onyx_theme(now);
    }
    Finished {
        migrated_from: Some(pair.structure_schema.unwrap_or(0))
            .filter(|&v| !read_only && v < SCHEMA_VERSION),
        out: Loaded {
            tree,
            device,
            outcome,
            read_only,
        },
    }
}

/// A backup counts only if repair runs on it without panicking.
fn finish_guarded(pair: Pair, from: String, now: Date) -> Option<Loaded> {
    catch_unwind(AssertUnwindSafe(|| {
        finish(pair, LoadOutcome::Recovered { from }, now).out
    }))
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::model::ItemKind;
    use onyx_core::order_key::OrderKey;

    fn tree_with(tabs: usize) -> TabTree {
        let mut tree = TabTree::first_launch("Personal", fresh_home(), 0.0);
        let space_id = tree.spaces[0].id;
        for i in 0..tabs {
            tree.items.push(Item {
                id: Uuid::new_v4(),
                parent: Parent::Tabs { space_id },
                order: OrderKey(format!("V{i}")),
                kind: ItemKind::Tab {
                    url: Url::parse(&format!("https://example.com/{i}")).unwrap(),
                    page_title: format!("Page {i}"),
                },
                custom_title: None,
                custom_icon: None,
                modified_at: 0.0,
                deleted_at: None,
                live: None,
                origin_space: None,
            });
        }
        tree
    }

    fn store(dir: &tempfile::TempDir) -> TabStore {
        TabStore::open(dir.path().to_path_buf())
    }

    fn save_now(s: &TabStore, tree: &TabTree) {
        s.save(tree, &DeviceState::default());
        s.flush();
    }

    #[test]
    fn untouched_grey_default_space_gets_the_onyx_theme_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let mut tree = TabTree::first_launch("Personal", fresh_home(), 0.0);
        tree.spaces[0].theme = None;
        tree.spaces[0].accent_hex = "#7C7C7C".into();
        save_now(&store(&dir), &tree);
        let loaded = store(&dir).load(1.0);
        let space = &loaded.tree.spaces[0];
        assert_eq!(space.theme, Some(onyx_core::theme::presets::onyx_theme()));
    }

    #[test]
    fn fresh_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = store(&dir).load(0.0);
        assert_eq!(loaded.outcome, LoadOutcome::Fresh);
        assert_eq!(loaded.tree.spaces[0].name, "Personal");
        assert!(!loaded.read_only);
    }

    #[test]
    fn loads_what_it_saved() {
        let dir = tempfile::tempdir().unwrap();
        let tree = tree_with(3);
        save_now(&store(&dir), &tree);
        let loaded = store(&dir).load(0.0);
        assert_eq!(loaded.outcome, LoadOutcome::Loaded);
        assert_eq!(loaded.tree.spaces, tree.spaces);
        let ids = |t: &TabTree| t.items.iter().map(|i| i.id).collect::<HashSet<_>>();
        assert_eq!(ids(&loaded.tree), ids(&tree));
    }

    #[test]
    fn corrupt_structure_recovers_from_backup() {
        let dir = tempfile::tempdir().unwrap();
        let tree = tree_with(2);
        let s = store(&dir);
        save_now(&s, &tree);
        save_now(&s, &tree); // the second write backs up the first one's files
        fs::write(dir.path().join("structure.json"), b"{ not json").unwrap();
        let loaded = store(&dir).load(0.0);
        assert!(matches!(loaded.outcome, LoadOutcome::Recovered { .. }));
        assert_eq!(loaded.tree.items.len(), tree.items.len());
    }

    fn write_nook_files(dir: &Path, schema: Option<u32>) {
        let tree = tree_with(1);
        let structure = StructureFile {
            format_version: FORMAT_VERSION,
            schema_version: schema,
            spaces: tree.spaces.clone(),
            items: vec![],
        };
        let device = DeviceFile {
            format_version: FORMAT_VERSION,
            schema_version: schema,
            items: tree.items.clone(),
            state: DeviceState::default(),
        };
        fs::write(
            dir.join("structure.json"),
            serde_json::to_vec(&structure).unwrap(),
        )
        .unwrap();
        fs::write(
            dir.join("device.json"),
            serde_json::to_vec(&device).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn nook_file_without_schema_is_migrated_with_pre_migrate_backup() {
        let dir = tempfile::tempdir().unwrap();
        write_nook_files(dir.path(), None);
        let loaded = store(&dir).load(0.0);
        assert_eq!(loaded.outcome, LoadOutcome::Migrated { from_schema: 0 });
        assert!(!loaded.read_only);
        let backup = backups::backups_dir(dir.path()).join("pre-migrate-v0");
        assert!(backup.join("structure.json").exists() && backup.join("device.json").exists());
    }

    fn archive_with_one() -> Archive {
        let tree = tree_with(1);
        let item = tree
            .items
            .iter()
            .find(|i| matches!(i.parent, Parent::Tabs { .. }) && !i.is_folder())
            .unwrap()
            .clone();
        let closed = onyx_core::device::ClosedEntry {
            section: item.parent.clone(),
            items: vec![item],
            closed_at: 0.0,
            ended_page: None,
            guarded: None,
        };
        let entry = onyx_core::archive::ArchiveEntry::from_closed(
            &closed,
            onyx_core::archive::ArchiveReason::Closed,
            0.0,
        )
        .expect("a tab in a tabs section");
        Archive {
            entries: vec![entry],
        }
    }

    #[test]
    fn archive_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let archive = archive_with_one();
        store(&dir).save_archive(&archive);
        assert_eq!(store(&dir).load_archive(0.0), archive);
    }

    #[test]
    fn corrupt_archive_loads_empty_and_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("archive.json"), b"{not json").unwrap();
        assert!(store(&dir).load_archive(0.0).entries.is_empty());
        assert!(dir.path().join("archive.json.bad").exists());
        fs::write(
            dir.path().join("archive.json"),
            br#"{"formatVersion":99,"entries":[]}"#,
        )
        .unwrap();
        assert!(store(&dir).load_archive(0.0).entries.is_empty());
        assert!(!dir.path().join("archive.json").exists());
    }

    #[test]
    fn read_only_store_refuses_archive_save() {
        let dir = tempfile::tempdir().unwrap();
        write_nook_files(dir.path(), Some(SCHEMA_VERSION + 1));
        let s = store(&dir);
        assert!(s.load(0.0).read_only);
        s.save_archive(&archive_with_one());
        assert!(!dir.path().join("archive.json").exists());
    }

    #[test]
    fn v1_file_migrates_straight_to_current_with_pre_migrate_v1_backup() {
        let dir = tempfile::tempdir().unwrap();
        write_nook_files(dir.path(), Some(1));
        let s = store(&dir);
        let loaded = s.load(0.0);
        assert_eq!(loaded.outcome, LoadOutcome::Migrated { from_schema: 1 });
        assert!(!loaded.read_only);
        let backup = backups::backups_dir(dir.path()).join("pre-migrate-v1");
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(backup.join("structure.json")).unwrap()).unwrap();
        assert_eq!(saved["schemaVersion"], 1);
        assert!(backup.join("device.json").exists());
        save_now(&s, &loaded.tree);
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join("structure.json")).unwrap()).unwrap();
        assert_eq!(written["schemaVersion"], 3);
        assert_eq!(store(&dir).load(0.0).outcome, LoadOutcome::Loaded);
    }

    #[test]
    fn v2_file_with_nook_theme_migrates_to_3_with_pre_migrate_v2_backup() {
        let dir = tempfile::tempdir().unwrap();
        write_nook_files(dir.path(), Some(2));
        // Schema 2 kept Nook's theme as it was.
        let path = dir.path().join("structure.json");
        let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        raw["spaces"][0]["theme"] = serde_json::json!({
            "colorCount": 2, "grain": 0.25, "intensity": 0.5, "mode": "dark",
            "overlay": "sand", "points": [{ "x": 0.448, "y": 0.205 }], "wheel": "complementary"
        });
        fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        let s = store(&dir);
        let loaded = s.load(0.0);
        assert_eq!(loaded.outcome, LoadOutcome::Migrated { from_schema: 2 });
        let backup = backups::backups_dir(dir.path()).join("pre-migrate-v2");
        assert!(backup.join("structure.json").exists() && backup.join("device.json").exists());
        assert!(loaded.tree.spaces[0].theme.is_some());
        save_now(&s, &loaded.tree);
        let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["schemaVersion"], 3);
        assert_eq!(written["spaces"][0]["theme"]["type"], "gradient");
        // A file already at the current schema is not migrated.
        assert_eq!(store(&dir).load(0.0).outcome, LoadOutcome::Loaded);
    }

    #[test]
    fn newer_schema_is_read_only_and_refuses_save() {
        let dir = tempfile::tempdir().unwrap();
        write_nook_files(dir.path(), Some(SCHEMA_VERSION + 1));
        let before = fs::read(dir.path().join("structure.json")).unwrap();
        let s = store(&dir);
        let loaded = s.load(0.0);
        assert!(loaded.read_only);
        s.save(&tree_with(5), &DeviceState::default());
        s.flush();
        assert!(s.last_error().is_some());
        assert_eq!(s.writes(), 0);
        assert_eq!(fs::read(dir.path().join("structure.json")).unwrap(), before);
    }

    #[test]
    fn coalesces_burst_into_one_write() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        let tree = tree_with(1);
        for _ in 0..50 {
            s.save(&tree, &DeviceState::default());
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(s.writes(), 1);
    }

    #[test]
    fn tab_moved_out_of_pinned_survives_a_save() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        let mut tree = tree_with(1);
        let space_id = tree.spaces[0].id;
        tree.items[1].parent = Parent::Pinned { space_id };
        save_now(&s, &tree);
        tree.items[1].parent = Parent::Tabs { space_id };
        save_now(&s, &tree);
        let loaded = store(&dir).load(0.0);
        assert!(loaded.tree.items.iter().any(|i| i.id == tree.items[1].id));
        assert_eq!(loaded.tree.items.len(), tree.items.len());
    }

    #[cfg(unix)]
    #[test]
    fn failed_save_keeps_old_files_and_reports() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        save_now(&s, &tree_with(1));
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
        save_now(&s, &tree_with(4));
        let failed = s.last_error().is_some();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        if failed {
            assert_eq!(store(&dir).load(0.0).tree.items.len(), 2);
        }
    }

    #[test]
    fn flush_handle_returns_false_when_lock_held() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        let handle = s.flush_handle();
        let shared = Arc::clone(&s.shared);
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _io = lock(&shared.io);
            held_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(600));
        });
        held_rx.recv().unwrap();
        let started = Instant::now();
        assert!(!handle.flush(Duration::from_millis(50)));
        assert!(started.elapsed() < Duration::from_millis(200));
        holder.join().unwrap();
    }

    #[test]
    fn flush_handle_writes_the_queued_save() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        s.save(&tree_with(2), &DeviceState::default());
        assert!(s.flush_handle().flush(Duration::from_secs(2)));
        assert!(dir.path().join("structure.json").is_file());
    }
}
