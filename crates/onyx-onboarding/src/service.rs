//! Reading the chosen sources (read-only, counts first) and then writing what was read.
//! Every foreign file goes through `onyx_importers::guard`, which refuses cookie, login and
//! password files; Nook's files are read from a temp copy. What is read stays in memory and is
//! dropped when the flow ends. Logs carry categories and counts only.

use std::collections::HashMap;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use onyx_browser::Controller;
use onyx_core::swift_codable::Date;
use onyx_core::tree::TabTree;
use onyx_history::{HistoryDb, ImportedVisit, SearchEngine};
use onyx_importers::convert::{ConvertOptions, MergeReport, merge_into};
use onyx_importers::dry_run::{read_browser_profiles, summarize};
use onyx_importers::{BrowserKind, Env, ImportBundle, ImportError};
use onyx_store::backups;

use crate::msg::Counts;
use crate::nook::merge_nook;
use crate::sources::Source;

/// History entries kept per browser, newest first.
pub const HISTORY_IMPORT_CAP: usize = 50_000;
/// Only history from this many days back (Onyx's own retention).
pub const HISTORY_IMPORT_DAYS: i64 = onyx_history::RETENTION_DAYS;
/// History rows written per transaction.
pub const HISTORY_BATCH: usize = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Ready,
    NeedsFullDiskAccess,
    NotFound,
    Failed,
}

impl RowState {
    /// The id the page shows.
    pub fn id(self) -> &'static str {
        match self {
            RowState::Ready => "ready",
            RowState::NeedsFullDiskAccess => "needsFullDiskAccess",
            RowState::NotFound => "notFound",
            RowState::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CountRow {
    pub source_id: String,
    pub spaces: usize,
    pub tabs: usize,
    pub folders: usize,
    pub bookmarks: usize,
    pub history: usize,
    pub extensions: usize,
    pub state: RowState,
    /// Why a source couldn't be read, in plain words for the person (no paths or titles).
    pub reason: Option<&'static str>,
    /// Names of the profiles read (a browser with one profile lists none).
    pub profiles: Vec<String>,
    /// History entries dropped as older than Onyx keeps or beyond the cap.
    pub history_trimmed: usize,
    /// What could not be read and why, one sentence each (no paths or titles).
    pub notes: Vec<String>,
}

impl CountRow {
    pub fn empty(source: Source, state: RowState) -> Self {
        CountRow {
            source_id: source.id(),
            spaces: 0,
            tabs: 0,
            folders: 0,
            bookmarks: 0,
            history: 0,
            extensions: 0,
            state,
            reason: None,
            profiles: Vec::new(),
            history_trimmed: 0,
            notes: Vec::new(),
        }
    }

    pub fn counts(&self) -> Counts {
        Counts {
            spaces: self.spaces,
            tabs: self.tabs,
            bookmarks: self.bookmarks,
            history: self.history,
        }
    }
}

/// One source, read and counted, waiting to be written.
pub struct Prepared {
    pub source: Source,
    pub bundle: Option<ImportBundle>,
    pub nook: Option<TabTree>,
    pub row: CountRow,
}

/// Reads each source in turn. Never panics: a reader that fails (or panics) gives a `Failed`
/// row. History beyond [`HISTORY_IMPORT_CAP`] or older than [`HISTORY_IMPORT_DAYS`] before
/// `now_unix` is dropped as soon as it is read.
pub fn read_selected(
    env: &Env,
    nook_dir: &Path,
    selected: &[Source],
    now_unix: i64,
    progress: &dyn Fn(&CountRow),
) -> Vec<Prepared> {
    read_selected_with(env, nook_dir, selected, &HashMap::new(), now_unix, progress)
}

/// The profile ids (from `onyx_importers::dry_run::list_profiles`) chosen per source. A source
/// not in the map is read whole.
pub type ProfileChoice = HashMap<Source, Vec<String>>;

/// [`read_selected`] with a choice of profiles.
pub fn read_selected_with(
    env: &Env,
    nook_dir: &Path,
    selected: &[Source],
    choice: &ProfileChoice,
    now_unix: i64,
    progress: &dyn Fn(&CountRow),
) -> Vec<Prepared> {
    selected
        .iter()
        .map(|&source| {
            let only = choice.get(&source).map(Vec::as_slice);
            let p = catch_unwind(AssertUnwindSafe(|| {
                read_one(env, nook_dir, source, only, now_unix)
            }))
            .unwrap_or_else(|_| {
                eprintln!("onyx: import reader panicked");
                failed(source, RowState::Failed)
            });
            progress(&p.row);
            p
        })
        .collect()
}

fn failed(source: Source, state: RowState) -> Prepared {
    let reason = match state {
        RowState::NotFound => Some("no data was found on this Mac. Open it once, then try again"),
        RowState::Failed => Some("its data couldn't be read"),
        _ => None,
    };
    failed_because(source, state, reason)
}

fn failed_because(source: Source, state: RowState, reason: Option<&'static str>) -> Prepared {
    Prepared {
        source,
        bundle: None,
        nook: None,
        row: CountRow {
            reason,
            ..CountRow::empty(source, state)
        },
    }
}

fn read_one(
    env: &Env,
    nook_dir: &Path,
    source: Source,
    only: Option<&[String]>,
    now_unix: i64,
) -> Prepared {
    match source {
        Source::Nook => match onyx_browser::import_nook::load_copy(nook_dir) {
            Ok(tree) => {
                let live: Vec<_> = tree
                    .items
                    .iter()
                    .filter(|i| i.deleted_at.is_none())
                    .collect();
                let folders = live.iter().filter(|i| i.is_folder()).count();
                let row = CountRow {
                    spaces: tree.ordered_spaces().len(),
                    tabs: live.len() - folders,
                    folders,
                    ..CountRow::empty(source, RowState::Ready)
                };
                Prepared {
                    source,
                    bundle: None,
                    nook: Some(tree),
                    row,
                }
            }
            Err(onyx_browser::ImportResult::NookNotFound) => failed(source, RowState::NotFound),
            Err(_) => {
                eprintln!("onyx: couldn't read Nook's tabs");
                failed(source, RowState::Failed)
            }
        },
        Source::Browser(kind) => match read_browser_profiles(env, kind, only) {
            Ok(bundle) if only.is_some() && bundle.profiles.is_empty() => failed_because(
                source,
                RowState::Failed,
                Some("the profile you chose couldn't be found, so nothing was imported"),
            ),
            Ok(mut bundle) => {
                let found: usize = bundle.profiles.iter().map(|p| p.history.len()).sum();
                trim_history(&mut bundle, now_unix);
                let s = summarize(&bundle);
                let notes = bundle
                    .profiles
                    .iter()
                    .flat_map(|p| {
                        let name = p.name.clone();
                        p.notes.iter().map(move |n| {
                            if name.is_empty() {
                                n.clone()
                            } else {
                                format!("{name}: {n}")
                            }
                        })
                    })
                    .chain(bundle.notes.iter().cloned())
                    .collect();
                let row = CountRow {
                    spaces: s.spaces,
                    tabs: s.tabs,
                    folders: s.folders,
                    bookmarks: s.bookmarks,
                    history: s.history,
                    extensions: s.extensions,
                    history_trimmed: found - s.history,
                    profiles: if bundle.profiles.len() > 1 {
                        bundle.profiles.iter().map(|p| p.name.clone()).collect()
                    } else {
                        Vec::new()
                    },
                    notes,
                    ..CountRow::empty(source, RowState::Ready)
                };
                Prepared {
                    source,
                    bundle: Some(bundle),
                    nook: None,
                    row,
                }
            }
            Err(e) if e.is_permission() => failed_because(
                source,
                RowState::NeedsFullDiskAccess,
                Some(
                    "macOS wouldn't let Onyx read its files. Allow Onyx in Full Disk Access, then try again",
                ),
            ),
            Err(ImportError::NotFound(_)) if only.is_some() => failed_because(
                source,
                RowState::Failed,
                Some("the profile you chose couldn't be found, so nothing was imported"),
            ),
            Err(ImportError::NotFound(_)) => failed(source, RowState::NotFound),
            Err(e) => {
                eprintln!("onyx: couldn't read {}: {}", kind.name(), category(&e));
                failed_because(source, RowState::Failed, Some(advice(&e)))
            }
        },
    }
}

/// An error's kind, never its text (which can hold a path or a title).
fn category(e: &ImportError) -> &'static str {
    match e {
        ImportError::NotFound(_) => "not found",
        ImportError::NeedsFullDiskAccess => "needs Full Disk Access",
        ImportError::Forbidden(_) => "refused a credential file",
        ImportError::Io { .. } => "read error",
        ImportError::Malformed { .. } => "unreadable data",
        ImportError::Sqlite(_) => "database error",
        ImportError::Scratch(_) => "no scratch folder",
    }
}

/// What to tell the person about an error: what went wrong and what to try.
fn advice(e: &ImportError) -> &'static str {
    match e {
        ImportError::Sqlite(_) | ImportError::Io { .. } => {
            "its files were busy or unreadable. Quit that browser completely and try again"
        }
        ImportError::Malformed { .. } => "its data is in a format Onyx doesn't understand yet",
        ImportError::Forbidden(_) => "Onyx never reads that file",
        ImportError::Scratch(_) => {
            "Onyx couldn't make a temporary folder in its own data folder. Check that your disk isn't full"
        }
        _ => category(e),
    }
}

/// Keeps the newest [`HISTORY_IMPORT_CAP`] entries inside the window, across all profiles.
fn trim_history(bundle: &mut ImportBundle, now_unix: i64) {
    let cutoff = now_unix - HISTORY_IMPORT_DAYS * 86_400;
    for p in &mut bundle.profiles {
        p.history.retain(|h| h.last_visit >= cutoff);
        p.history.sort_by_key(|h| std::cmp::Reverse(h.last_visit));
        p.history.truncate(HISTORY_IMPORT_CAP);
    }
    let total: usize = bundle.profiles.iter().map(|p| p.history.len()).sum();
    if total <= HISTORY_IMPORT_CAP {
        return;
    }
    // The visit time the cap-th newest entry has, and how many entries at exactly it fit.
    let mut times: Vec<i64> = bundle
        .profiles
        .iter()
        .flat_map(|p| p.history.iter().map(|h| h.last_visit))
        .collect();
    times.sort_unstable_by(|a, b| b.cmp(a));
    let edge = times[HISTORY_IMPORT_CAP - 1];
    let mut at_edge = times[..HISTORY_IMPORT_CAP]
        .iter()
        .filter(|&&t| t == edge)
        .count();
    for p in &mut bundle.profiles {
        p.history.retain(|h| {
            if h.last_visit > edge {
                true
            } else if h.last_visit == edge && at_edge > 0 {
                at_edge -= 1;
                true
            } else {
                false
            }
        });
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApplyReport {
    /// The backup folder made first, under `<tabs>/Backups`.
    pub backup: Option<String>,
    pub merged: MergeReport,
    pub nook_spaces: usize,
    pub nook_added: usize,
    pub history_rows: usize,
    /// An `onyx_history::SearchEngine` id.
    pub search_engine: Option<&'static str>,
    pub extensions_listed: usize,
    /// Source ids written.
    pub imported: Vec<String>,
}

#[derive(Debug)]
pub enum ApplyError {
    /// A private window, or files from a newer Onyx.
    CannotImport,
    /// The backup failed, so nothing was written.
    Backup(io::Error),
    History(onyx_history::Error),
}

/// Writes the tree part of every `Ready` source: a `pre-import-<unix>` backup of the tab files
/// first (a failure aborts before any write), then one `apply_import`. History is separate
/// ([`apply_history`]) so the app can run it on a worker thread.
pub fn apply_tree(
    controller: &mut Controller,
    tabs_dir: &Path,
    prepared: &[Prepared],
    default: Option<BrowserKind>,
    now: Date,
) -> Result<ApplyReport, ApplyError> {
    let ready: Vec<&Prepared> = prepared
        .iter()
        .filter(|p| p.row.state == RowState::Ready)
        .collect();
    let mut report = ApplyReport {
        search_engine: pick_engine(prepared, default),
        imported: ready.iter().map(|p| p.source.id()).collect(),
        ..Default::default()
    };
    if ready.is_empty() {
        return Ok(report);
    }
    if !controller.can_import() {
        return Err(ApplyError::CannotImport);
    }
    controller.flush();
    let name = backups::pre_import_name(onyx_core::swift_codable::to_unix(now) as i64);
    backups::copy_into(tabs_dir, &name).map_err(ApplyError::Backup)?;
    report.backup = Some(name);
    let opts = ConvertOptions::default();
    let r = &mut report;
    controller
        .apply_import(now, |tree, now| {
            for p in &ready {
                if let Some(b) = &p.bundle {
                    let m = merge_into(tree, b, &opts, now);
                    r.merged.spaces_created += m.spaces_created;
                    r.merged.tabs += m.tabs;
                    r.merged.folders += m.folders;
                    r.merged.skipped += m.skipped;
                    r.merged.routing_rules.extend(m.routing_rules);
                    r.extensions_listed += p.row.extensions;
                }
                if let Some(n) = &p.nook {
                    let m = merge_nook(tree, n, now);
                    r.nook_spaces += m.spaces;
                    r.nook_added += m.items;
                }
            }
        })
        .ok_or(ApplyError::CannotImport)?;
    Ok(report)
}

/// Writes every `Ready` source's history, [`HISTORY_BATCH`] rows per transaction.
pub fn apply_history(
    db: &mut HistoryDb,
    prepared: &[Prepared],
    now_unix: i64,
) -> Result<usize, ApplyError> {
    let mut stored = 0;
    for p in prepared.iter().filter(|p| p.row.state == RowState::Ready) {
        let Some(b) = &p.bundle else { continue };
        for profile in &b.profiles {
            for chunk in profile.history.chunks(HISTORY_BATCH) {
                let rows: Vec<ImportedVisit> = chunk
                    .iter()
                    .map(|h| ImportedVisit {
                        url: &h.url,
                        title: &h.title,
                        visit_count: h.visit_count,
                        last_visit: h.last_visit,
                    })
                    .collect();
                stored += db
                    .import_history(&rows, now_unix, HISTORY_IMPORT_DAYS)
                    .map_err(ApplyError::History)?;
            }
        }
    }
    Ok(stored)
}

/// Both halves on this thread: the tree, then history when a database is given.
pub fn apply(
    controller: &mut Controller,
    history: Option<&mut HistoryDb>,
    tabs_dir: &Path,
    prepared: Vec<Prepared>,
    default: Option<BrowserKind>,
    now: Date,
) -> Result<ApplyReport, ApplyError> {
    let mut report = apply_tree(controller, tabs_dir, &prepared, default, now)?;
    if let Some(db) = history
        && report.backup.is_some()
    {
        let now_unix = onyx_core::swift_codable::to_unix(now) as i64;
        report.history_rows = apply_history(db, &prepared, now_unix)?;
    }
    Ok(report)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} {}", if n == 1 { one } else { many })
}

/// What an import did, one sentence per line: for each source what came over (bookmarks,
/// history, tabs and spaces) and what was left behind and why. `report` is None when nothing
/// could be written. Counts, browser names and profile names only: never a title or address.
pub fn summary_lines(prepared: &[Prepared], report: Option<&ApplyReport>) -> Vec<String> {
    let mut out = Vec::new();
    let mut any_browser = false;
    for p in prepared {
        let r = &p.row;
        let name = match (&p.source, r.profiles.is_empty()) {
            (_, true) => p.source.name().to_owned(),
            (_, false) => format!("{} ({})", p.source.name(), r.profiles.join(", ")),
        };
        any_browser |= matches!(p.source, Source::Browser(_));
        match r.state {
            RowState::Ready if report.is_none() => out.push(format!(
                "{name}: nothing was added. Onyx can't change your tabs in this window. Try again from a normal window."
            )),
            RowState::Ready => {
                let mut parts = Vec::new();
                if r.bookmarks > 0 {
                    parts.push(plural(r.bookmarks, "bookmark", "bookmarks"));
                }
                if r.history > 0 {
                    parts.push(plural(r.history, "history entry", "history entries"));
                }
                if r.tabs > 0 {
                    let mut t = plural(r.tabs, "tab", "tabs");
                    if r.spaces > 0 {
                        t = format!("{t} in {}", plural(r.spaces, "space", "spaces"));
                    }
                    parts.push(t);
                }
                out.push(match parts.len() {
                    0 => format!("{name}: nothing to bring over. It has no bookmarks, history or open tabs."),
                    1 => format!("{name}: {}.", parts[0]),
                    n => format!("{name}: {} and {}.", parts[..n - 1].join(", "), parts[n - 1]),
                });
                if r.history_trimmed > 0 {
                    out.push(format!(
                        "{name}: {} weren't brought over (Onyx keeps the last {HISTORY_IMPORT_DAYS} days, up to {}).",
                        plural(r.history_trimmed, "older history entry", "older history entries"),
                        plural(HISTORY_IMPORT_CAP, "entry", "entries"),
                    ));
                }
                out.extend(r.notes.iter().map(|n| format!("{name}: {n}")));
            }
            RowState::NeedsFullDiskAccess => out.push(format!(
                "{name}: macOS blocked access. Allow Onyx in System Settings > Privacy & Security > Full Disk Access, then import again."
            )),
            RowState::NotFound => out.push(format!(
                "{name}: nothing was found on this Mac. Open it once, then try again."
            )),
            RowState::Failed => out.push(format!(
                "{name}: {}.",
                r.reason.unwrap_or("its data couldn't be read")
            )),
        }
    }
    if let Some(rep) = report
        && rep.merged.skipped > 0
    {
        out.push(format!(
            "{} weren't added because they aren't web pages.",
            plural(rep.merged.skipped, "item", "items")
        ));
    }
    if any_browser {
        out.push("Passwords aren't part of this import. To bring them over, open Passwords and choose Import from another browser.".into());
    }
    out
}

/// A heading for [`summary_lines`].
pub fn summary_title(prepared: &[Prepared], report: Option<&ApplyReport>) -> &'static str {
    let ready = |p: &&Prepared| p.row.state == RowState::Ready;
    let brought = report.is_some()
        && prepared.iter().filter(ready).any(|p| {
            let r = &p.row;
            r.bookmarks + r.history + r.tabs + r.spaces > 0
        });
    let problems = prepared
        .iter()
        .any(|p| p.row.state != RowState::Ready || !p.row.notes.is_empty());
    match (brought, problems) {
        (true, false) => "Import finished",
        (true, true) => "Import finished, with a few things left out",
        (false, _) => "Nothing was imported",
    }
}

/// The search engine to carry over: the default browser's when Onyx knows it, else the first
/// imported browser's that Onyx knows.
pub fn pick_engine(prepared: &[Prepared], default: Option<BrowserKind>) -> Option<&'static str> {
    let engine_of = |p: &Prepared| {
        p.bundle
            .iter()
            .flat_map(|b| &b.profiles)
            .filter_map(|pr| pr.search_engine.as_ref()?.url_template.as_deref())
            .find_map(known_engine)
    };
    let ready = || prepared.iter().filter(|p| p.row.state == RowState::Ready);
    ready()
        .find(|p| default.is_some_and(|d| p.source == Source::Browser(d)))
        .and_then(engine_of)
        .or_else(|| ready().find_map(engine_of))
}

fn known_engine(template: &str) -> Option<&'static str> {
    let host = |t: &str| url::Url::parse(t).ok()?.host_str().map(str::to_owned);
    let h = host(template)?;
    SearchEngine::ALL
        .into_iter()
        .find(|e| host(e.template()).as_deref() == Some(h.as_str()))
        .map(SearchEngine::id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_importers::guard;
    use onyx_store::tabs::TabStore;
    use rusqlite::Connection;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    const NOW: i64 = 1_800_000_000;

    fn now_date() -> Date {
        onyx_core::swift_codable::from_unix(NOW as f64)
    }

    struct Home {
        dir: tempfile::TempDir,
    }

    impl Home {
        fn new() -> Home {
            // The app sets this when its import flow starts; the readers refuse to copy without it.
            onyx_importers::guard::set_scratch_dir(std::env::temp_dir().join("Import scratch"));
            Home {
                dir: tempfile::tempdir().unwrap(),
            }
        }
        fn env(&self) -> Env {
            Env::new(self.dir.path(), vec![self.dir.path().join("Applications")])
        }
        fn support(&self, rel: &str) -> PathBuf {
            self.dir
                .path()
                .join("Library/Application Support")
                .join(rel)
        }
        fn write(&self, path: PathBuf, bytes: impl AsRef<[u8]>) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        fn nook(&self) -> PathBuf {
            self.dir.path().join("nook")
        }
    }

    fn chrome_time(unix: i64) -> i64 {
        (unix + 11_644_473_600) * 1_000_000
    }

    /// A Chromium profile with bookmarks, `n` history rows (one a minute back from `NOW`),
    /// a search engine and every credential file Chromium keeps.
    fn chromium(h: &Home, dir: &str, n: usize, engine: &str) {
        let p = h.support(dir).join("Default");
        for f in [
            "Cookies",
            "Login Data",
            "Web Data",
            "key4.db",
            "logins.json",
            "cookies.sqlite",
        ] {
            h.write(p.join(f), "SECRET");
        }
        h.write(
            p.join("Bookmarks"),
            json!({"roots": {"bookmark_bar": {"type":"folder","name":"Bar","children":[
                {"type":"url","name":"Example","url":"https://example.com/"},
                {"type":"folder","name":"Reading","children":[{"type":"url","name":"Wiki","url":"https://example.org/wiki"}]}
            ]}}})
            .to_string(),
        );
        h.write(
            p.join("Preferences"),
            json!({"default_search_provider_data": {"template_url_data": {"short_name": "E", "url": engine}}})
                .to_string(),
        );
        let c = Connection::open(p.join("History")).unwrap();
        c.execute_batch("CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER);")
            .unwrap();
        let tx = c.unchecked_transaction().unwrap();
        for i in 0..n {
            tx.execute(
                "INSERT INTO urls(url,title,visit_count,last_visit_time) VALUES (?1,'',2,?2)",
                rusqlite::params![
                    format!("https://example.com/h{i}"),
                    chrome_time(NOW - 60 * i as i64)
                ],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    fn safari(h: &Home) {
        let mut leaf = plist::Dictionary::new();
        leaf.insert("WebBookmarkType".into(), "WebBookmarkTypeLeaf".into());
        leaf.insert("URLString".into(), "https://example.com/s".into());
        let mut bar = plist::Dictionary::new();
        bar.insert("WebBookmarkType".into(), "WebBookmarkTypeList".into());
        bar.insert("Title".into(), "BookmarksBar".into());
        bar.insert("Children".into(), plist::Value::Array(vec![leaf.into()]));
        let mut root = plist::Dictionary::new();
        root.insert("WebBookmarkType".into(), "WebBookmarkTypeList".into());
        root.insert("Children".into(), plist::Value::Array(vec![bar.into()]));
        let mut out = Vec::new();
        plist::Value::Dictionary(root)
            .to_writer_binary(&mut out)
            .unwrap();
        h.write(h.env().safari_dir().join("Bookmarks.plist"), out);
    }

    fn nook(h: &Home) {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../onyx-core/tests/fixtures");
        fs::create_dir_all(h.nook()).unwrap();
        for (a, b) in [
            ("nook-v2-structure.json", "structure.json"),
            ("nook-v2-device.json", "device.json"),
        ] {
            fs::copy(fixtures.join(a), h.nook().join(b)).unwrap();
        }
    }

    fn all_sources() -> Vec<Source> {
        let mut v = vec![Source::Nook];
        v.extend(crate::sources::BROWSERS.map(Source::Browser));
        v
    }

    fn full_home() -> Home {
        let h = Home::new();
        chromium(
            &h,
            "Google/Chrome",
            3,
            "https://duckduckgo.com/?q={searchTerms}",
        );
        chromium(
            &h,
            "Vivaldi",
            2,
            "https://www.bing.com/search?q={searchTerms}",
        );
        chromium(&h, "Ardia", 1, "https://example.net/?q={searchTerms}");
        safari(&h);
        nook(&h);
        h
    }

    fn read(h: &Home, sources: &[Source]) -> Vec<Prepared> {
        read_selected(&h.env(), &h.nook(), sources, NOW, &|_| {})
    }

    #[test]
    fn a_missing_or_unreadable_browser_says_why() {
        let p = failed(Source::Browser(BrowserKind::Chrome), RowState::NotFound);
        assert!(p.row.reason.is_some_and(|r| r.contains("no data")));
        let busy = advice(&ImportError::Sqlite(rusqlite::Error::InvalidQuery));
        assert!(busy.contains("Quit that browser"));
        assert!(
            failed(Source::Browser(BrowserKind::Chrome), RowState::Ready)
                .row
                .reason
                .is_none()
        );
    }

    fn row<'a>(p: &'a [Prepared], id: &str) -> &'a CountRow {
        &p.iter().find(|p| p.row.source_id == id).unwrap().row
    }

    #[test]
    fn read_selected_counts_each_source() {
        let h = full_home();
        let seen = std::cell::RefCell::new(Vec::new());
        let p = read_selected(
            &h.env(),
            &h.nook(),
            &[
                Source::Nook,
                Source::Browser(BrowserKind::Chrome),
                Source::Browser(BrowserKind::Vivaldi),
                Source::Browser(BrowserKind::Ardia),
                Source::Browser(BrowserKind::Safari),
                Source::Browser(BrowserKind::Firefox),
            ],
            NOW,
            &|r| seen.borrow_mut().push(r.source_id.clone()),
        );
        assert_eq!(seen.borrow().len(), 6);
        let chrome = row(&p, "chrome");
        assert_eq!(
            (chrome.bookmarks, chrome.history, chrome.state),
            (2, 3, RowState::Ready)
        );
        assert_eq!(row(&p, "vivaldi").history, 2);
        assert_eq!(row(&p, "ardia").history, 1);
        assert_eq!(row(&p, "safari").bookmarks, 1);
        assert_eq!(row(&p, "nook").spaces, 1);
        assert_eq!(row(&p, "firefox").state, RowState::NotFound);
    }

    #[test]
    fn never_opens_credential_files_end_to_end() {
        let h = full_home();
        let _ = guard::take_log();
        let p = read(&h, &all_sources());
        let log = guard::take_log();
        assert!(log.len() > 3);
        assert!(log.iter().all(|f| !guard::is_forbidden(f)));
        assert!(p.iter().all(|p| p.row.state != RowState::Failed));
    }

    #[cfg(unix)]
    #[test]
    fn safari_denied_is_needs_full_disk_access_row_not_error() {
        use std::os::unix::fs::PermissionsExt;
        let h = full_home();
        let dir = h.env().safari_dir();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
        let denied = fs::read_dir(&dir).is_err();
        let p = read(&h, &[Source::Browser(BrowserKind::Safari)]);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        if denied {
            assert_eq!(p[0].row.state, RowState::NeedsFullDiskAccess);
            assert!(p[0].bundle.is_none());
        }
    }

    fn controller(dir: &Path) -> Controller {
        Controller::new(TabStore::open(dir.to_path_buf()), now_date())
    }

    fn live_items(c: &Controller) -> usize {
        c.tree()
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none())
            .count()
    }

    #[test]
    fn apply_makes_backup_then_merges() {
        let h = full_home();
        let tabs = tempfile::tempdir().unwrap();
        let mut c = controller(tabs.path());
        c.flush();
        let before = live_items(&c);
        let mut db = HistoryDb::open_in_memory("default").unwrap();
        let p = read(&h, &[Source::Browser(BrowserKind::Chrome), Source::Nook]);
        let r = apply(&mut c, Some(&mut db), tabs.path(), p, None, now_date()).unwrap();
        let backup = r.backup.unwrap();
        assert!(backup.starts_with("pre-import-"));
        assert!(tabs.path().join("Backups").join(&backup).is_dir());
        assert!(r.merged.tabs >= 2 && r.nook_added > 0);
        assert_eq!(r.history_rows, 3);
        assert_eq!(r.search_engine, Some("duckDuckGo"));
        assert_eq!(r.imported, ["chrome", "nook"]);
        assert!(live_items(&c) > before);
    }

    #[test]
    fn apply_twice_adds_nothing_including_history() {
        let h = full_home();
        let tabs = tempfile::tempdir().unwrap();
        let mut c = controller(tabs.path());
        let mut db = HistoryDb::open_in_memory("default").unwrap();
        let sources = all_sources();
        apply(
            &mut c,
            Some(&mut db),
            tabs.path(),
            read(&h, &sources),
            None,
            now_date(),
        )
        .unwrap();
        let tree = c.tree().clone();
        let rows = db.recent(1000, 0).unwrap();
        let r = apply(
            &mut c,
            Some(&mut db),
            tabs.path(),
            read(&h, &sources),
            None,
            now_date(),
        )
        .unwrap();
        assert_eq!(
            (r.merged.tabs, r.merged.folders, r.merged.spaces_created),
            (0, 0, 0)
        );
        assert_eq!(r.nook_added, 0);
        assert_eq!(c.tree(), &tree);
        assert_eq!(db.recent(1000, 0).unwrap(), rows);
        assert!(!c.tree().clone().repair(now_date()));
    }

    #[cfg(unix)]
    #[test]
    fn apply_aborts_without_writing_when_backup_fails() {
        use std::os::unix::fs::PermissionsExt;
        let h = full_home();
        let tabs = tempfile::tempdir().unwrap();
        let mut c = controller(tabs.path());
        let tree = c.tree().clone();
        fs::create_dir_all(tabs.path().join("Backups")).unwrap();
        fs::set_permissions(
            tabs.path().join("Backups"),
            fs::Permissions::from_mode(0o500),
        )
        .unwrap();
        let blocked = fs::create_dir(tabs.path().join("Backups/probe")).is_err();
        let r = apply(
            &mut c,
            None,
            tabs.path(),
            read(&h, &[Source::Browser(BrowserKind::Chrome)]),
            None,
            now_date(),
        );
        fs::set_permissions(
            tabs.path().join("Backups"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        if blocked {
            assert!(matches!(r, Err(ApplyError::Backup(_))));
            assert_eq!(c.tree(), &tree);
        }
    }

    #[test]
    fn apply_skips_rows_that_are_not_ready() {
        let h = full_home();
        let tabs = tempfile::tempdir().unwrap();
        let mut c = controller(tabs.path());
        let mut p = read(&h, &[Source::Browser(BrowserKind::Chrome)]);
        p[0].row.state = RowState::NeedsFullDiskAccess;
        let r = apply(&mut c, None, tabs.path(), p, None, now_date()).unwrap();
        assert_eq!(r.backup, None);
        assert_eq!(r.merged, MergeReport::default());
        assert!(!tabs.path().join("Backups").exists());
    }

    #[test]
    fn history_is_capped_and_newest_first() {
        let h = Home::new();
        chromium(&h, "Google/Chrome", 60_000, "x");
        let p = read(&h, &[Source::Browser(BrowserKind::Chrome)]);
        let hist = &p[0].bundle.as_ref().unwrap().profiles[0].history;
        assert_eq!(hist.len(), HISTORY_IMPORT_CAP);
        assert_eq!(hist[0].last_visit, NOW);
        let oldest_kept = NOW - 60 * (HISTORY_IMPORT_CAP as i64 - 1);
        assert!(hist.iter().all(|e| e.last_visit >= oldest_kept));
    }

    #[test]
    fn history_outside_100_days_is_dropped() {
        let h = Home::new();
        // One a minute: 200,000 minutes is about 139 days.
        chromium(&h, "Google/Chrome", 1, "x");
        let p = h.support("Google/Chrome/Default/History");
        let c = Connection::open(&p).unwrap();
        c.execute(
            "INSERT INTO urls(url,title,visit_count,last_visit_time) VALUES ('https://example.com/old','',1,?1)",
            [chrome_time(NOW - 101 * 86_400)],
        )
        .unwrap();
        drop(c);
        let p = read(&h, &[Source::Browser(BrowserKind::Chrome)]);
        assert_eq!(p[0].row.history, 1);
    }

    #[test]
    fn read_selected_200k_history_stays_bounded() {
        let mut b = ImportBundle::new(BrowserKind::Chrome);
        for k in 0..2 {
            let history = (0..100_000)
                .map(|i| onyx_importers::HistoryEntry {
                    url: format!("https://example.com/{k}/{i}"),
                    title: String::new(),
                    visit_count: 1,
                    last_visit: NOW - (2 * i + k) as i64,
                })
                .collect();
            b.profiles.push(onyx_importers::ImportedProfile {
                history,
                ..Default::default()
            });
        }
        trim_history(&mut b, NOW);
        let kept: Vec<i64> = b
            .profiles
            .iter()
            .flat_map(|p| p.history.iter().map(|h| h.last_visit))
            .collect();
        assert_eq!(kept.len(), HISTORY_IMPORT_CAP);
        assert!(kept.iter().all(|&t| t > NOW - HISTORY_IMPORT_CAP as i64));
    }

    #[test]
    fn pick_engine_prefers_default_browser() {
        let h = full_home();
        let p = read(
            &h,
            &[
                Source::Browser(BrowserKind::Chrome),
                Source::Browser(BrowserKind::Vivaldi),
            ],
        );
        assert_eq!(pick_engine(&p, Some(BrowserKind::Vivaldi)), Some("bing"));
        assert_eq!(pick_engine(&p, None), Some("duckDuckGo"));
    }

    #[test]
    fn unknown_engine_template_is_none() {
        let h = full_home();
        let p = read(&h, &[Source::Browser(BrowserKind::Ardia)]);
        assert_eq!(pick_engine(&p, Some(BrowserKind::Ardia)), None);
    }
    #[test]
    fn summary_says_what_came_over_and_what_was_left_out() {
        let h = full_home();
        // A second Chrome profile, and a history older than Onyx keeps.
        h.write(h.support("Google/Chrome/Profile 1/Bookmarks"), "{not json");
        h.write(
            h.support("Google/Chrome/Local State"),
            json!({"profile": {"info_cache": {"Default": {"name": "Me"}, "Profile 1": {"name": "Work"}}}}).to_string(),
        );
        let p = read_selected(
            &h.env(),
            &h.nook(),
            &[
                Source::Browser(BrowserKind::Chrome),
                Source::Browser(BrowserKind::Firefox),
            ],
            NOW + 400 * 86_400,
            &|_| {},
        );
        let report = ApplyReport {
            merged: MergeReport {
                skipped: 2,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = summary_lines(&p, Some(&report));
        let text = lines.join("\n");
        assert!(
            lines[0].starts_with("Chrome (Me, Work): 2 bookmarks"),
            "{text}"
        );
        assert!(
            text.contains("3 older history entries weren't brought over"),
            "{text}"
        );
        assert!(text.contains("Work: Bookmarks were skipped"), "{text}");
        assert!(
            text.contains("Firefox: nothing was found on this Mac"),
            "{text}"
        );
        assert!(
            text.contains("2 items weren't added because they aren't web pages"),
            "{text}"
        );
        assert!(
            text.ends_with("choose Import from another browser."),
            "{text}"
        );
        assert_eq!(
            summary_title(&p, Some(&report)),
            "Import finished, with a few things left out"
        );
        assert_eq!(summary_title(&p, None), "Nothing was imported");
    }

    #[test]
    fn an_empty_browser_says_so_instead_of_finishing_silently() {
        let h = Home::new();
        h.write(h.support("Google/Chrome/Default/Preferences"), "{}");
        let p = read_selected(
            &h.env(),
            &h.nook(),
            &[Source::Browser(BrowserKind::Chrome)],
            NOW,
            &|_| {},
        );
        let lines = summary_lines(&p, Some(&ApplyReport::default()));
        assert!(
            lines[0].starts_with("Chrome: nothing to bring over"),
            "{lines:?}"
        );
        assert_eq!(
            summary_title(&p, Some(&ApplyReport::default())),
            "Nothing was imported"
        );
    }

    #[test]
    fn a_refused_browser_reads_as_needing_access_with_the_fix() {
        use std::os::unix::fs::PermissionsExt;
        let h = Home::new();
        chromium(
            &h,
            "Google/Chrome",
            1,
            "https://example.com/?q={searchTerms}",
        );
        let hist = h.support("Google/Chrome/Default/History");
        fs::set_permissions(&hist, fs::Permissions::from_mode(0o000)).unwrap();
        let denied = fs::File::open(&hist).is_err();
        let p = read_selected(
            &h.env(),
            &h.nook(),
            &[Source::Browser(BrowserKind::Chrome)],
            NOW,
            &|_| {},
        );
        fs::set_permissions(&hist, fs::Permissions::from_mode(0o600)).unwrap();
        if !denied {
            return; // root reads anything
        }
        assert_eq!(p[0].row.state, RowState::NeedsFullDiskAccess);
        assert!(summary_lines(&p, None)[0].contains("Full Disk Access"));
    }

    #[test]
    fn only_the_chosen_profiles_are_read() {
        let h = Home::new();
        chromium(
            &h,
            "Google/Chrome",
            2,
            "https://example.com/?q={searchTerms}",
        );
        h.write(
            h.support("Google/Chrome/Profile 1/Bookmarks"),
            "{\"roots\":{}}",
        );
        let src = Source::Browser(BrowserKind::Chrome);
        let mut choice = ProfileChoice::new();
        choice.insert(src, vec!["Profile 1".into()]);
        let p = read_selected_with(&h.env(), &h.nook(), &[src], &choice, NOW, &|_| {});
        assert_eq!(p[0].row.history, 0);
        let all = read_selected(&h.env(), &h.nook(), &[src], NOW, &|_| {});
        assert_eq!(all[0].row.history, 2);
        assert_eq!(all[0].row.profiles.len(), 2);
    }
    #[test]
    fn a_choice_that_matches_no_profile_imports_nothing_and_says_so() {
        let h = Home::new();
        chromium(
            &h,
            "Google/Chrome",
            2,
            "https://example.com/?q={searchTerms}",
        );
        let src = Source::Browser(BrowserKind::Chrome);
        for picks in [vec![], vec!["Profile 9".to_string()]] {
            let mut choice = ProfileChoice::new();
            choice.insert(src, picks);
            let p = read_selected_with(&h.env(), &h.nook(), &[src], &choice, NOW, &|_| {});
            assert_eq!(p[0].row.state, RowState::Failed);
            assert_eq!(p[0].row.history, 0);
            assert!(summary_lines(&p, None)[0].contains("profile you chose couldn't be found"));
        }
    }
}
