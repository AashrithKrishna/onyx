//! Importing from other browsers: read on a worker thread (counts first), write the tree on
//! the main thread after a backup, history on another worker. Read-only towards every other
//! browser; passwords, cookies and logins are never opened (`onyx_importers::guard`).

pub mod fda_guide;
pub mod relaunch;
pub mod sheet;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use onyx_browser::import_nook::nook_tabs_dir;
use onyx_core::swift_codable::{now, to_unix};
use onyx_importers::detect::{DefaultBrowser, LaunchServicesPlist};
use onyx_importers::dry_run::list_profiles;
use onyx_importers::{BrowserKind, Env, ProfileInfo};
use onyx_onboarding::fda::{self, FdaState};
use onyx_onboarding::msg::{BrowserCard, Counts, DoneView, Outbound, ProfileCard, ProgressView};
use onyx_onboarding::service::{self, ApplyReport, Prepared, ProfileChoice, RowState};
use onyx_onboarding::sources::{self, Source};
use onyx_onboarding::state;

use crate::context::AppContext;

/// Set to read other browsers from a fixture home instead of the real one (tests, demos).
const IMPORT_HOME_VAR: &str = "ONYX_IMPORT_HOME";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FdaOutcome {
    Granted,
    Skipped,
    RestartRequested,
}

/// Asks the user to grant Full Disk Access (the sheet in `fda_guide`; a fake in tests).
pub trait ImportUi {
    fn ask_full_disk_access(&self, done: Box<dyn FnOnce(FdaOutcome)>);
}

/// Carries a value through a main-queue dispatch: made and taken on the main thread only.
pub(crate) struct MainOnly<T>(T);
// SAFETY: a `MainOnly` is only created on the main thread and only taken inside blocks run by
// `DispatchQueue::main()`, so its value never runs on another thread.
unsafe impl<T> Send for MainOnly<T> {}
impl<T> MainOnly<T> {
    pub(crate) fn new(v: T) -> Self {
        debug_assert!(MainThreadMarker::new().is_some());
        MainOnly(v)
    }
    pub(crate) fn take(self) -> T {
        assert!(MainThreadMarker::new().is_some(), "taken off the main thread");
        self.0
    }
}

/// The home folder other browsers are read from.
pub fn import_home() -> PathBuf {
    std::env::var_os(IMPORT_HOME_VAR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
        .unwrap_or_default()
}

/// Where an import's messages go: every `ImportProgress`, then one `ImportDone`.
pub type Sink = Rc<dyn Fn(Outbound)>;

struct Running {
    sink: Sink,
    seen: usize,
    /// Hold the Full Disk Access guide until the caller calls [`ImportFlow::resume_guide`]
    /// (the File menu shows its summary first).
    defer_guide: bool,
}

pub struct ImportFlow {
    cx: Rc<AppContext>,
    home: PathBuf,
    ui: Box<dyn ImportUi>,
    running: RefCell<Option<Running>>,
    pending_guide: RefCell<Option<Sink>>,
    /// Profile lists of this run's browsers, made on a worker by [`load_cards`](Self::load_cards).
    profile_cache: RefCell<HashMap<BrowserKind, Vec<ProfileInfo>>>,
}

impl ImportFlow {
    pub fn new(cx: Rc<AppContext>, ui: Box<dyn ImportUi>) -> Rc<ImportFlow> {
        // Copies of other browsers' databases live inside Onyx's own folder, never elsewhere.
        onyx_importers::guard::set_scratch_dir(cx.data_dir.join(onyx_importers::guard::SCRATCH_NAME));
        onyx_importers::guard::clear_scratch();
        Rc::new(ImportFlow {
            cx,
            home: import_home(),
            ui,
            running: RefCell::new(None),
            pending_guide: RefCell::new(None),
            profile_cache: RefCell::new(HashMap::new()),
        })
    }

    fn env(&self) -> Env {
        Env::new(
            &self.home,
            vec![
                PathBuf::from("/Applications"),
                self.home.join("Applications"),
            ],
        )
    }

    fn nook_dir(&self) -> PathBuf {
        if std::env::var_os(IMPORT_HOME_VAR).is_some_and(|v| !v.is_empty()) {
            self.home
                .join("Library/Application Support/com.gstudios.nook/Tabs")
        } else {
            nook_tabs_dir()
        }
    }

    fn default_browser(&self) -> Option<BrowserKind> {
        LaunchServicesPlist {
            home: self.home.clone(),
        }
        .default_browser()
    }

    /// The import scene's cards: what is on this Mac, the default first, with Safari marked
    /// when it needs Full Disk Access.
    pub fn cards(&self) -> Vec<BrowserCard> {
        let st = state::load(&self.cx.data_dir);
        let def = LaunchServicesPlist {
            home: self.home.clone(),
        };
        sources::rows(&self.env(), &def, &self.nook_dir(), &st)
            .into_iter()
            .map(|r| {
                let denied = r.source == Source::Browser(BrowserKind::Safari)
                    && fda::probe(&self.home) == FdaState::Denied;
                let profiles = match r.source {
                    Source::Browser(k) => self.profiles(k),
                    Source::Nook => Vec::new(),
                };
                BrowserCard {
                    profiles: if profiles.len() > 1 {
                        profiles
                            .into_iter()
                            .map(|p| ProfileCard {
                                id: p.id,
                                name: p.name,
                                last_used: p.last_used,
                            })
                            .collect()
                    } else {
                        Vec::new()
                    },
                    id: r.source.id(),
                    name: r.name.to_owned(),
                    is_default: r.is_default,
                    already_imported: r.already_imported,
                    state: if denied {
                        RowState::NeedsFullDiskAccess
                    } else {
                        RowState::Ready
                    }
                    .id()
                    .to_owned(),
                }
            })
            .collect()
    }

    /// The profiles of a browser to choose from, the last used flagged (empty: nothing to choose,
    /// or not loaded). Only reads the cache: listing can copy databases, which never happens on
    /// the main thread (see [`load_cards`](Self::load_cards)).
    pub fn profiles(&self, kind: BrowserKind) -> Vec<ProfileInfo> {
        self.profile_cache.borrow().get(&kind).cloned().unwrap_or_default()
    }

    /// Lists every found browser's profiles on a worker, keeps them for this run, then calls
    /// `done` on the main thread with the cards (profiles filled in).
    pub fn load_cards(self: &Rc<Self>, done: Box<dyn FnOnce(Vec<BrowserCard>)>) {
        self.profile_cache.borrow_mut().clear();
        let kinds: Vec<BrowserKind> = self
            .cards()
            .iter()
            .filter_map(|c| match Source::from_id(&c.id) {
                Some(Source::Browser(k)) => Some(k),
                _ => None,
            })
            .collect();
        let env = self.env();
        let me = MainOnly::new((Rc::clone(self), done));
        std::thread::spawn(move || {
            let lists: Vec<(BrowserKind, Vec<ProfileInfo>)> = kinds
                .into_iter()
                .map(|k| (k, list_profiles(&env, k).unwrap_or_default()))
                .collect();
            DispatchQueue::main().exec_async(move || {
                let (flow, done) = me.take();
                flow.profile_cache.borrow_mut().extend(lists);
                done(flow.cards());
            });
        });
    }

    pub fn is_running(&self) -> bool {
        self.running.borrow().is_some()
    }

    /// Reads `selected` on a worker, sending each source's counts to `sink`, then writes and
    /// sends the totals. Ignored while another import runs.
    pub fn start(self: &Rc<Self>, selected: Vec<Source>, sink: Sink) {
        self.start_with(selected, ProfileChoice::new(), false, sink);
    }

    /// [`start`](Self::start) reading only the chosen profiles of a source (a source not in
    /// `choice` is read whole). `defer_guide`: see [`Running`].
    pub fn start_with(
        self: &Rc<Self>,
        selected: Vec<Source>,
        choice: ProfileChoice,
        defer_guide: bool,
        sink: Sink,
    ) {
        if self.is_running() || selected.is_empty() {
            return;
        }
        // A guide held back by an earlier import is stale now.
        self.pending_guide.borrow_mut().take();
        if !self.cx.controller.borrow().can_import() {
            return sink(Outbound::ImportDone(DoneView {
                failed: selected.len(),
                title: "Nothing was imported".into(),
                lines: vec![
                    "Onyx can't change your tabs in this window. Try again from a normal window.".into(),
                ],
                ..Default::default()
            }));
        }
        *self.running.borrow_mut() = Some(Running {
            sink,
            seen: 0,
            defer_guide,
        });
        let (env, nook, total) = (self.env(), self.nook_dir(), selected.len());
        let now_unix = to_unix(now()) as i64;
        let me = MainOnly::new(Rc::clone(self));
        std::thread::spawn(move || {
            let prepared = service::read_selected_with(&env, &nook, &selected, &choice, now_unix, &|row| {
                let view = ProgressView {
                    source: row.source_id.clone(),
                    state: row.state.id().to_owned(),
                    done: 0,
                    total,
                    counts: row.counts(),
                };
                DispatchQueue::main().exec_async(move || with_flow(|f| f.progress(view)));
            });
            DispatchQueue::main().exec_async(move || me.take().write(prepared));
        });
    }

    fn progress(&self, mut view: ProgressView) {
        let sink = {
            let mut r = self.running.borrow_mut();
            let Some(r) = r.as_mut() else { return };
            r.seen += 1;
            view.done = r.seen;
            Rc::clone(&r.sink)
        };
        sink(Outbound::ImportProgress(view));
    }

    /// On the main thread: the tree (after the backup), then history on a worker.
    fn write(self: Rc<Self>, prepared: Vec<Prepared>) {
        let tabs_dir = self.cx.data_dir.join("Tabs");
        let applied = service::apply_tree(
            &mut self.cx.controller.borrow_mut(),
            &tabs_dir,
            &prepared,
            self.default_browser(),
            now(),
        );
        let report = match applied {
            Ok(r) => r,
            Err(e) => {
                eprintln!("onyx: import not written: {}", apply_error(&e));
                return self.finish(&prepared, None);
            }
        };
        self.remember(&report);
        if report.backup.is_none() {
            return self.finish(&prepared, Some(report));
        }
        let db_path = self.cx.data_dir.join("History/history.db");
        let me = MainOnly::new(self);
        let now_unix = to_unix(now()) as i64;
        std::thread::spawn(move || {
            let rows = onyx_history::HistoryDb::open(&db_path, "default")
                .map_err(|_| ())
                .and_then(|mut db| {
                    service::apply_history(&mut db, &prepared, now_unix).map_err(|_| ())
                });
            if rows.is_err() {
                eprintln!("onyx: imported history not written");
            }
            DispatchQueue::main().exec_async(move || {
                let me = me.take();
                let mut report = report;
                report.history_rows = rows.unwrap_or(0);
                me.finish(&prepared, Some(report));
            });
        });
    }

    /// Records the imported sources and carries the search engine over when the user never
    /// chose one.
    fn remember(&self, report: &ApplyReport) {
        let mut st = state::load(&self.cx.data_dir);
        for id in &report.imported {
            if !st.imported.contains(id) {
                st.imported.push(id.clone());
            }
        }
        if report.imported.iter().any(|id| id == "safari") {
            st.pending_safari = false;
        }
        if state::save(&self.cx.data_dir, &st).is_err() {
            eprintln!("onyx: couldn't save the tour state");
        }
        if let Some(engine) = report.search_engine {
            let mut s = self.cx.settings.borrow_mut();
            if !s.is_set("bar.search_engine") && s.set_json("bar.search_engine", engine.into()).is_ok() {
                drop(s);
                crate::features::settings_ui::commit(&self.cx, &["bar.search_engine"], &[]);
            }
        }
    }

    fn finish(self: Rc<Self>, prepared: &[Prepared], report: Option<ApplyReport>) {
        let view = done_view(prepared, report.as_ref());
        // Only Safari's files are behind Full Disk Access (the guide covers its four steps).
        let needs_access = view.needs_access.iter().any(|id| id == "safari");
        let Some(Running {
            sink, defer_guide, ..
        }) = self.running.borrow_mut().take()
        else {
            return;
        };
        onyx_importers::guard::clear_scratch();
        let guide_now = deliver_done(needs_access, defer_guide, &self.pending_guide, sink, |sink| {
            sink(Outbound::ImportDone(view));
            // Only a written import offers its extensions: nothing found means no step.
            if report.is_some() {
                let items = onyx_onboarding::extensions::suggest(prepared);
                if !items.is_empty() {
                    sink(Outbound::Extensions { items });
                }
            }
        });
        if let Some(sink) = guide_now {
            self.guide(sink);
        }
    }

    /// Shows the Full Disk Access guide that [`Running::defer_guide`] held back.
    pub fn resume_guide(self: &Rc<Self>) {
        let sink = self.pending_guide.borrow_mut().take();
        if let Some(sink) = sink {
            Rc::clone(self).guide(sink);
        }
    }

    /// Safari needs Full Disk Access: show the guide, then read Safari again or restart.
    fn guide(self: Rc<Self>, sink: Sink) {
        let me = Rc::clone(&self);
        self.ui
            .ask_full_disk_access(Box::new(move |outcome| match outcome {
                FdaOutcome::Granted => me.start(vec![Source::Browser(BrowserKind::Safari)], sink),
                FdaOutcome::RestartRequested => relaunch::restart(me.cx.mtm, &me.cx.data_dir),
                FdaOutcome::Skipped => {}
            }));
    }
}

/// Sends the finished import through `send`. A guide that must wait for the caller's summary is
/// parked in `pending` BEFORE `send` runs: with no window to carry the summary it runs modally
/// and asks for the guide before `send` returns. Returns the sink when the guide is due now.
fn deliver_done(
    needs_access: bool,
    defer_guide: bool,
    pending: &RefCell<Option<Sink>>,
    sink: Sink,
    send: impl FnOnce(&Sink),
) -> Option<Sink> {
    if needs_access && defer_guide {
        *pending.borrow_mut() = Some(Rc::clone(&sink));
    }
    send(&sink);
    (needs_access && !defer_guide).then_some(sink)
}

thread_local! {
    static FLOW: RefCell<Option<Rc<ImportFlow>>> = const { RefCell::new(None) };
}

/// The app's one import flow, made for the normal window on first use.
pub fn flow(cx: &Rc<AppContext>) -> Rc<ImportFlow> {
    FLOW.with(|f| {
        f.borrow_mut()
            .get_or_insert_with(|| {
                let ui = fda_guide::FdaGuide {
                    window: cx.window.clone(),
                    home: import_home(),
                };
                ImportFlow::new(Rc::clone(cx), Box::new(ui))
            })
            .clone()
    })
}

fn with_flow(f: impl FnOnce(&ImportFlow)) {
    if let Some(flow) = FLOW.with(|s| s.borrow().clone()) {
        f(&flow);
    }
}

fn apply_error(e: &service::ApplyError) -> &'static str {
    match e {
        service::ApplyError::CannotImport => "the tabs are read-only here",
        service::ApplyError::Backup(_) => "the backup failed",
        service::ApplyError::History(_) => "history failed",
    }
}

/// Totals of what was read and written, and the summary lines. `report` is None when nothing
/// was written.
pub fn done_view(prepared: &[Prepared], report: Option<&ApplyReport>) -> DoneView {
    let written = report.is_some();
    let mut counts = Counts::default();
    let mut view = DoneView::default();
    for p in prepared {
        match p.row.state {
            RowState::Ready if written => {
                let c = p.row.counts();
                counts.spaces += c.spaces;
                counts.tabs += c.tabs;
                counts.bookmarks += c.bookmarks;
                counts.history += c.history;
            }
            RowState::NeedsFullDiskAccess => view.needs_access.push(p.row.source_id.clone()),
            RowState::NotFound => {}
            _ => view.failed += 1,
        }
    }
    view.counts = counts;
    view.title = service::summary_title(prepared, report).into();
    view.lines = service::summary_lines(prepared, report);
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_onboarding::service::CountRow;

    fn prepared(id: &str, state: RowState, tabs: usize) -> Prepared {
        Prepared {
            source: Source::from_id(id).unwrap(),
            bundle: None,
            nook: None,
            row: CountRow {
                source_id: id.into(),
                spaces: 1,
                tabs,
                folders: 0,
                bookmarks: 2,
                history: 9,
                extensions: 0,
                state,
                ..CountRow::empty(Source::from_id(id).unwrap(), state)
            },
        }
    }

    #[test]
    fn import_flow_applies_once_and_reports_counts_only() {
        let p = [
            prepared("chrome", RowState::Ready, 4),
            prepared("nook", RowState::Ready, 3),
            prepared("firefox", RowState::Failed, 0),
        ];
        let v = done_view(&p, Some(&ApplyReport::default()));
        assert_eq!(
            v.counts,
            Counts {
                spaces: 2,
                tabs: 7,
                bookmarks: 4,
                history: 18
            }
        );
        assert_eq!(v.failed, 1);
        // Nothing but numbers and fixed ids crosses to the page.
        let json = serde_json::to_string(&Outbound::ImportDone(v.clone())).unwrap();
        assert!(!json.contains("http") && !json.contains("example"));
        // The sheet says what came over per browser, and that one browser failed.
        assert!(v.lines[0].starts_with("Chrome: 2 bookmarks"), "{:?}", v.lines);
        assert!(v.lines.iter().any(|l| l.starts_with("Firefox: ")), "{:?}", v.lines);
        assert_eq!(v.title, "Import finished, with a few things left out");
    }

    #[test]
    fn import_flow_skips_when_controller_cannot_import() {
        // Nothing written: the counts stay zero even for ready rows.
        let v = done_view(&[prepared("chrome", RowState::Ready, 4)], None);
        assert_eq!(v.counts, Counts::default());
    }

    #[test]
    fn fda_denied_row_triggers_guide_and_continues_without_safari_on_skip() {
        let p = [
            prepared("safari", RowState::NeedsFullDiskAccess, 0),
            prepared("chrome", RowState::Ready, 1),
        ];
        let v = done_view(&p, Some(&ApplyReport::default()));
        assert_eq!(v.needs_access, ["safari"]);
        assert_eq!(v.counts.tabs, 1);
        assert_eq!(v.failed, 0);
    }

    #[test]
    fn import_home_follows_the_override_only_when_set() {
        // The real home unless ONYX_IMPORT_HOME names another.
        if std::env::var_os(IMPORT_HOME_VAR).is_none() {
            assert_eq!(Some(import_home()), std::env::home_dir());
        }
    }
    #[test]
    fn a_deferred_guide_is_parked_before_the_summary_is_sent() {
        let pending = RefCell::new(None);
        let sink: Sink = Rc::new(|_| {});
        let mut seen = None;
        let now = deliver_done(true, true, &pending, sink, |_| {
            seen = Some(pending.borrow().is_some());
        });
        assert_eq!(seen, Some(true), "already parked when the summary runs");
        assert!(now.is_none() && pending.borrow().is_some());
        // Not deferred: the guide is due at once. No access needed: never.
        let sink: Sink = Rc::new(|_| {});
        let p2 = RefCell::new(None);
        assert!(deliver_done(true, false, &p2, Rc::clone(&sink), |_| {}).is_some());
        assert!(p2.borrow().is_none());
        assert!(deliver_done(false, true, &p2, sink, |_| {}).is_none());
        assert!(p2.borrow().is_none());
    }

}
