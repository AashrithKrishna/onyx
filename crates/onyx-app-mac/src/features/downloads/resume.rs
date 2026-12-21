//! Records that let a download continue after Onyx quit (or the network gave up): one JSON file
//! per download in `<data dir>/downloads-resume/<id>.json`, next to the `.part` it describes.
//! Private downloads never get one.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use onyx_downloads::fast::ResumeState;
use uuid::Uuid;

/// A record untouched for this long is dropped together with its `.part`.
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

thread_local! {
    /// The record whose Resume button was pressed: the next download of its address continues it.
    static PENDING: RefCell<Option<(Uuid, ResumeState)>> = const { RefCell::new(None) };
}

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("downloads-resume")
}

pub fn record_path(data_dir: &Path, id: Uuid) -> PathBuf {
    dir(data_dir).join(format!("{id}.json"))
}

/// Saves `state` for download `id` (atomically, readable by the owner only: the address may
/// carry a token).
pub fn write(data_dir: &Path, id: Uuid, state: &ResumeState) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir(data_dir))?;
    let path = record_path(data_dir, id);
    let bytes = serde_json::to_vec(state).map_err(std::io::Error::other)?;
    onyx_store::atomic::write(&path, &bytes)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
}

pub fn read(data_dir: &Path, id: Uuid) -> Option<ResumeState> {
    serde_json::from_slice(&std::fs::read(record_path(data_dir, id)).ok()?).ok()
}

/// The record of `id` when its `.part` is still there (so Resume has something to continue).
pub fn usable(data_dir: &Path, id: Uuid) -> Option<ResumeState> {
    read(data_dir, id).filter(|r| r.part_path().exists())
}

pub fn remove(data_dir: &Path, id: Uuid) {
    let _ = std::fs::remove_file(record_path(data_dir, id));
}

/// Deletes the record of `id` and the `.part` it points to.
pub fn discard(data_dir: &Path, id: Uuid) {
    if let Some(r) = read(data_dir, id) {
        let _ = std::fs::remove_file(r.part_path());
    }
    remove(data_dir, id);
}

/// Cleans the folder: drops records that are unreadable, whose `.part` is gone, that belong to
/// no listed download, or that are older than a week (the last two take the `.part` with them).
pub fn sweep(data_dir: &Path, listed: &HashSet<Uuid>, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir(data_dir)) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .filter(|_| path.extension().is_some_and(|x| x == "json"));
        let Some(id) = id else {
            // Our own temp file from a write that was cut short, or something foreign: only the former goes.
            if path.extension().is_some_and(|x| x == "tmp") {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        };
        let age = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .unwrap_or_default();
        match read(data_dir, id) {
            Some(r) if r.part_path().exists() && listed.contains(&id) && age < MAX_AGE => {}
            Some(_) => discard(data_dir, id),
            None => remove(data_dir, id),
        }
    }
}

/// Sweeps with the ids the list holds now.
pub fn sweep_listed(data_dir: &Path) {
    let listed = super::store_io::items().iter().map(|i| i.id).collect();
    sweep(data_dir, &listed, SystemTime::now());
}

/// Remembers that the next download of `state.url` should continue `state` (the record of `id`).
pub fn set_pending(id: Uuid, state: ResumeState) {
    PENDING.with(|p| *p.borrow_mut() = Some((id, state)));
}

/// Takes the pending record when `url` is its address.
pub fn take_pending(url: &url::Url) -> Option<(Uuid, ResumeState)> {
    PENDING.with(|p| {
        let mut p = p.borrow_mut();
        if p.as_ref().is_some_and(|(_, s)| s.url == *url) {
            p.take()
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_downloads::fast::plan::Span;

    fn state(dest: &Path) -> ResumeState {
        ResumeState {
            url: "https://example.com/a.bin?t=1".parse().unwrap(),
            final_url: "https://cdn.example.com/a.bin".parse().unwrap(),
            validator: Some("\"v1\"".into()),
            total: 100,
            dest: dest.to_path_buf(),
            done: vec![Span { start: 0, end: 49 }],
        }
    }

    #[test]
    fn a_record_is_named_by_id_and_kept_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        write(d.path(), id, &state(&d.path().join("a.bin"))).unwrap();
        assert_eq!(
            record_path(d.path(), id),
            d.path().join("downloads-resume").join(format!("{id}.json"))
        );
        let mode = std::fs::metadata(record_path(d.path(), id))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(read(d.path(), id), Some(state(&d.path().join("a.bin"))));
    }

    #[test]
    fn sweep_keeps_good_records_and_drops_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let mk = |name: &str, part: bool| {
            let id = Uuid::new_v4();
            let dest = d.path().join(name);
            write(d.path(), id, &state(&dest)).unwrap();
            if part {
                std::fs::write(onyx_downloads::fast::part_path(&dest), b"x").unwrap();
            }
            (id, dest)
        };
        let (good, good_dest) = mk("good.bin", true);
        let (no_part, _) = mk("nopart.bin", false);
        let (unlisted, unlisted_dest) = mk("unlisted.bin", true);
        let (old, old_dest) = mk("old.bin", true);
        let listed: HashSet<_> = [good, no_part, old].into();
        sweep(d.path(), &listed, SystemTime::now());
        assert!(
            read(d.path(), good).is_some() && onyx_downloads::fast::part_path(&good_dest).exists()
        );
        assert!(read(d.path(), no_part).is_none());
        assert!(
            read(d.path(), unlisted).is_none()
                && !onyx_downloads::fast::part_path(&unlisted_dest).exists()
        );
        // Eight days later everything is old.
        sweep(
            d.path(),
            &listed,
            SystemTime::now() + Duration::from_secs(8 * 24 * 3600),
        );
        assert!(
            read(d.path(), old).is_none() && !onyx_downloads::fast::part_path(&old_dest).exists()
        );
        assert!(
            read(d.path(), good).is_none() && !onyx_downloads::fast::part_path(&good_dest).exists()
        );
    }

    #[test]
    fn pending_resume_is_taken_only_by_its_own_address() {
        let d = tempfile::tempdir().unwrap();
        let s = state(&d.path().join("a.bin"));
        set_pending(Uuid::new_v4(), s.clone());
        assert!(take_pending(&"https://example.com/a.bin".parse().unwrap()).is_none());
        assert!(take_pending(&s.url).is_some());
        assert!(take_pending(&s.url).is_none());
    }
}
