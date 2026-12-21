//! Feeds the list from the engine, loads the history after the first frame, and saves it
//! (half a second after a change, and on quit). Private downloads are shown while they run and
//! never written.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dispatch2::{DispatchQueue, DispatchTime};
use onyx_downloads::list::{DownloadList, Item, State};
use onyx_downloads::store::DownloadStore;
use onyx_engine::caps::DownloadObserver;
use url::Url;
use uuid::Uuid;

/// Everything the downloads UI shows, one per process.
pub struct Model {
    pub list: DownloadList,
    pub store: DownloadStore,
    /// Finished downloads of a dangerous type the person has not yet kept or deleted.
    pub needs_check: HashSet<Uuid>,
    /// Moved to the Trash from here.
    pub trashed: HashSet<Uuid>,
    /// Finished while nobody looked: the indicator stays until the list is opened.
    pub unseen: HashSet<Uuid>,
    /// Whether each finished download's file is on disk, asked once (not on every redraw).
    exists: std::collections::HashMap<Uuid, bool>,
    /// Whether each failed download can be resumed, asked once like `exists`.
    resumable: std::collections::HashMap<Uuid, bool>,
    data_dir: PathBuf,
    save_pending: bool,
}

thread_local! {
    static MODEL: RefCell<Option<Model>> = const { RefCell::new(None) };
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Starts the model for the data folder (once).
pub fn init(data_dir: &std::path::Path, keep: usize) {
    MODEL.with(|m| {
        m.borrow_mut().get_or_insert_with(|| Model {
            list: DownloadList::new(keep),
            store: DownloadStore::open(data_dir.join("downloads.json"), keep),
            needs_check: HashSet::new(),
            trashed: HashSet::new(),
            unseen: HashSet::new(),
            exists: std::collections::HashMap::new(),
            resumable: std::collections::HashMap::new(),
            data_dir: data_dir.to_path_buf(),
            save_pending: false,
        });
    });
}

/// Runs `f` on the model, if it exists.
pub fn with<R>(f: impl FnOnce(&mut Model) -> R) -> Option<R> {
    MODEL.with(|m| m.borrow_mut().as_mut().map(f))
}

/// Loads the saved history into the list (after the first frame, never before).
pub fn load() {
    with(|m| {
        let items = m.store.load_items();
        m.list.extend_loaded(items);
    });
}

/// Writes the list now. Returns whether it worked.
pub fn save_now() -> bool {
    with(|m| {
        m.save_pending = false;
        let items = m.list.items();
        match m.store.save(&items) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("onyx: couldn't save downloads: {e}");
                false
            }
        }
    })
    .unwrap_or(true)
}

/// Saves half a second after the first of a burst of changes.
pub fn schedule_save() {
    let first = with(|m| !std::mem::replace(&mut m.save_pending, true)).unwrap_or(false);
    if !first {
        return;
    }
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_millis(500)).expect("a short delay"),
        || {
            if with(|m| m.save_pending).unwrap_or(false) {
                save_now();
            }
        },
    );
}

/// Whether a finished file of this name needs a look before it is kept.
pub fn needs_check(name: &str) -> bool {
    matches!(
        onyx_security::downloads::classify(name, None),
        onyx_security::downloads::Danger::Warn(_)
    )
}

/// Hears the engine and keeps the list right.
pub struct Observer {
    /// Told after every change, so the views redraw.
    pub changed: Rc<dyn Fn()>,
    /// Told when a download starts, for the flight animation.
    pub started: Rc<dyn Fn()>,
    /// Told when only the numbers moved: the caller coalesces, and the list is not rebuilt.
    pub ticked: Rc<dyn Fn()>,
}

impl DownloadObserver for Observer {
    fn started(&self, id: Uuid, url: &Url, name: &str, private: bool) {
        with(|m| m.list.start_as(id, url.clone(), name, private, now()));
        (self.started)();
        (self.changed)();
    }

    fn progress(&self, id: Uuid, received: u64, total: Option<u64>) {
        with(|m| m.list.progress(id, received, total, now()));
        (self.ticked)();
    }

    fn finished(&self, id: Uuid, result: Result<PathBuf, String>) {
        let ok = result.is_ok();
        with(|m| {
            m.exists.remove(&id);
            m.resumable.remove(&id);
            match result {
                // A cancel the person asked for is already recorded; this ends nothing new.
                Ok(path) => {
                    if needs_check(&m.list.get(id).map(|i| i.name.clone()).unwrap_or_default()) {
                        m.needs_check.insert(id);
                    }
                    m.list.finish(id, path, now());
                    // Gatekeeper's quarantine is set by the security host; note that it was.
                    m.list.set_quarantined(id, true);
                }
                Err(why) => m.list.fail(id, &why, now()),
            }
            if m.list.get(id).is_some_and(|i| i.state != State::Cancelled) {
                m.unseen.insert(id);
            }
        });
        schedule_save();
        (self.changed)();
        if ok {
            super::on_finished(id);
        }
    }
}

/// What a row needs to know about `item` besides the item. The file stat is made once and kept
/// (see [`forget_exists`]), so a progress tick costs no disk access.
pub fn row_ctx(item: &Item) -> super::popover::RowCtx {
    let t = now();
    with(|m| {
        let exists = match item.path.as_deref() {
            None => false,
            Some(p) if item.state.is_active() => p.exists(),
            Some(p) => *m.exists.entry(item.id).or_insert_with(|| p.exists()),
        };
        super::popover::RowCtx {
            exists,
            trashed: m.trashed.contains(&item.id),
            needs_check: m.needs_check.contains(&item.id),
            resumable: matches!(item.state, State::Failed(_))
                && *m
                    .resumable
                    .entry(item.id)
                    .or_insert_with(|| super::resume::usable(&m.data_dir, item.id).is_some()),
            eta: m.list.eta(item.id, t),
        }
    })
    .unwrap_or_default()
}

/// The saved progress of `id`, when its `.part` is still on disk.
pub fn resume_record(id: Uuid) -> Option<onyx_downloads::fast::ResumeState> {
    with(|m| super::resume::usable(&m.data_dir, id)).flatten()
}

/// Drops the finished items and the saved progress of the ones that could have resumed.
pub fn clear_finished() {
    with(|m| m.list.clear_finished());
    sweep_resume();
}

/// Deletes resume records (and their `.part`) that no listed download owns any more.
pub fn sweep_resume() {
    if let Some(dir) = with(|m| m.data_dir.clone()) {
        super::resume::sweep_listed(&dir);
    }
}

/// Asks the disk again about `id`'s file (or every file, with `None`) the next time a row is drawn.
pub fn forget_exists(id: Option<Uuid>) {
    with(|m| match id {
        Some(id) => {
            m.exists.remove(&id);
            m.resumable.remove(&id);
        }
        None => {
            m.exists.clear();
            m.resumable.clear();
        }
    });
}

/// The items a window may show, newest first: private downloads only in a private window.
pub fn items_for(private_window: bool) -> Vec<Item> {
    items().into_iter().filter(|i| private_window || !i.private).collect()
}

/// The items to show, newest first.
pub fn items() -> Vec<Item> {
    with(|m| m.list.items().into_iter().cloned().collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_downloads_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path(), 200);
        let obs = Observer {
            changed: Rc::new(|| {}),
            started: Rc::new(|| {}),
            ticked: Rc::new(|| {}),
        };
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let url = Url::parse("https://example.com/f.zip?token=SECRET").unwrap();
        obs.started(a, &url, "public.zip", false);
        obs.started(b, &url, "secret.zip", true);
        obs.finished(a, Ok("/tmp/public.zip".into()));
        obs.finished(b, Ok("/tmp/secret.zip".into()));
        assert!(save_now());
        let text = std::fs::read_to_string(dir.path().join("downloads.json")).unwrap();
        assert!(text.contains("public.zip") && !text.contains("secret.zip"));
        assert!(!text.contains("SECRET"));
    }

    #[test]
    fn quit_saves_pending_records() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path(), 200);
        let obs = Observer {
            changed: Rc::new(|| {}),
            started: Rc::new(|| {}),
            ticked: Rc::new(|| {}),
        };
        let id = Uuid::new_v4();
        obs.started(id, &Url::parse("https://example.com/q.zip").unwrap(), "q.zip", false);
        obs.finished(id, Ok("/tmp/q.zip".into()));
        // Nothing has been written yet (the save is scheduled); quitting writes it.
        assert!(!dir.path().join("downloads.json").exists());
        assert!(save_now());
        assert!(std::fs::read_to_string(dir.path().join("downloads.json")).unwrap().contains("q.zip"));
    }

    #[test]
    fn keep_records_setting_caps_list() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path(), 200);
        with(|m| m.list.set_keep(3));
        let obs = Observer {
            changed: Rc::new(|| {}),
            started: Rc::new(|| {}),
            ticked: Rc::new(|| {}),
        };
        for n in 0..6 {
            let id = Uuid::new_v4();
            obs.started(id, &Url::parse("https://example.com/x").unwrap(), &format!("f{n}"), false);
            obs.finished(id, Ok(format!("/tmp/f{n}").into()));
        }
        assert!(items().len() <= 3);
    }

    #[test]
    fn private_downloads_show_only_in_a_private_window() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path(), 200);
        let obs = Observer { changed: Rc::new(|| {}), started: Rc::new(|| {}), ticked: Rc::new(|| {}) };
        let url = Url::parse("https://example.com/x").unwrap();
        obs.started(Uuid::new_v4(), &url, "open.zip", false);
        obs.started(Uuid::new_v4(), &url, "hidden.zip", true);
        let names = |private| items_for(private).into_iter().map(|i| i.name).collect::<Vec<_>>();
        assert_eq!(names(false), ["open.zip"]);
        assert_eq!(names(true).len(), 2);
    }

    #[test]
    fn a_dangerous_type_needs_a_check_and_a_pdf_does_not() {
        assert!(needs_check("setup.pkg"));
        assert!(!needs_check("notes.pdf"));
    }

    #[test]
    fn a_cancelled_download_is_not_unseen() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path(), 200);
        let obs = Observer {
            changed: Rc::new(|| {}),
            started: Rc::new(|| {}),
            ticked: Rc::new(|| {}),
        };
        let id = Uuid::new_v4();
        obs.started(id, &Url::parse("https://example.com/c.zip").unwrap(), "c.zip", false);
        with(|m| m.list.cancel(id, now()));
        obs.finished(id, Err("Cancelled".into()));
        assert!(with(|m| !m.unseen.contains(&id)).unwrap());
        assert_eq!(with(|m| m.list.get(id).unwrap().state.clone()).unwrap(), State::Cancelled);
    }
}
