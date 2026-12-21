//! Each tab's `PageHost`: the decisions of `onyx-security` applied to one tab, with the window
//! side (sheets, toasts, the selected tab, the cosmetic engine) behind [`Env`] so the logic is
//! tested without AppKit.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use onyx_engine::{
    Autoplay, DownloadAnswer, DownloadRequest, FilePick, JsDialog, MediaRequest, NavDecision, NavRequest, PageHost,
};
use onyx_security::certs::{CertExceptions, HstsSet};
use onyx_security::downloads::{
    Danger, DownloadGate, classify, sanitized_filename, unique_destination, warning_text,
};
use onyx_security::nav::{NavPolicy, NavSettings};
use onyx_security::permissions::{
    Decision, Limit, Policy, PromptLimiter, PromptQueue, SitePermissions, needed, prompt_text,
};
use url::Url;
use uuid::Uuid;

use super::prompts::CaptureAnswer;

fn sidecar(backup: &Path) -> PathBuf {
    let mut name = backup.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".len");
    backup.with_file_name(name)
}

/// Puts one backup right (see [`recover_orphans`] for the rules); true when it is dealt with.
fn recover_one(backup: &Path, target: &Path, expected: Option<u64>) -> bool {
    let have = std::fs::metadata(target).ok().map(|m| m.len());
    let restored = match (have, expected) {
        (None, _) => std::fs::rename(backup, target).is_ok(),
        (Some(n), Some(e)) if n < e => {
            let _ = std::fs::remove_file(target);
            std::fs::rename(backup, target).is_ok()
        }
        (Some(_), Some(_)) => std::fs::remove_file(backup).is_ok(),
        (Some(_), None) => {
            let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let dir = target.parent().unwrap_or(Path::new("."));
            std::fs::rename(backup, unique_destination(&name, dir)).is_ok()
        }
    };
    if restored {
        let _ = std::fs::remove_file(sidecar(backup));
    }
    restored
}

/// `""` or `-N` (digits): the `.onyx-old` backup names. `-1.len` is a sidecar, not a backup.
fn backup_suffix_ok(suffix: &str) -> bool {
    suffix.is_empty() || suffix.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Puts right what a killed download left in `dir`: a hidden `.<name>.onyx-old` copy of a file
/// it was replacing (`active` are the ones downloads running now are keeping).
/// - target missing, or smaller than the size the download expected (a partial file): the
///   partial goes and the original comes back;
/// - target as big as expected: the download finished, so the old copy is deleted;
/// - size unknown and a target exists: both stay, the original coming back under a free name.
///
/// Returns how many it dealt with.
pub fn recover_orphans(dir: &Path, active: &std::collections::HashSet<PathBuf>) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut done = 0;
    for entry in entries.filter_map(Result::ok) {
        let backup = entry.path();
        let file = entry.file_name().to_string_lossy().into_owned();
        // `.name.onyx-old` or `.name.onyx-old-N`
        let Some(rest) = file.strip_prefix('.') else { continue };
        let Some((name, suffix)) = rest.rsplit_once(".onyx-old") else { continue };
        if !backup_suffix_ok(suffix) || active.contains(&backup) {
            continue;
        }
        let expected: Option<u64> =
            std::fs::read_to_string(sidecar(&backup)).ok().and_then(|t| t.trim().parse().ok());
        if recover_one(&backup, &dir.join(name), expected) {
            done += 1;
        }
    }
    done
}

/// The journal of replacements in flight, in the data folder: a download may be saved in any
/// folder, so scanning Downloads alone would leave a hidden `.onyx-old` file behind for good.
pub const JOURNAL: &str = "download-replacements.json";

#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
struct Replacement {
    target: PathBuf,
    backup: PathBuf,
    expected: Option<u64>,
}

fn journal_read(file: &Path) -> Vec<Replacement> {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn journal_write(file: &Path, all: &[Replacement]) {
    let result = if all.is_empty() {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        onyx_store::atomic::write(file, &serde_json::to_vec_pretty(all).unwrap_or_default())
    };
    if let Err(e) = result {
        eprintln!("onyx: couldn't save the download journal: {e}");
    }
}

/// Puts right every replacement the journal in `data_dir` still lists, wherever the download
/// was saved (`active` are the backups of downloads running now). Returns how many it dealt with.
pub fn recover_journal(data_dir: &Path, active: &std::collections::HashSet<PathBuf>) -> usize {
    let file = data_dir.join(JOURNAL);
    let all = journal_read(&file);
    if all.is_empty() {
        return 0;
    }
    let (mut keep, mut done) = (Vec::new(), 0);
    for r in all {
        if active.contains(&r.backup) {
            keep.push(r);
        } else if !r.backup.exists() {
            // Already put right (by the folder scan, or by hand).
        } else if recover_one(&r.backup, &r.target, r.expected) {
            done += 1;
        } else {
            keep.push(r);
        }
    }
    journal_write(&file, &keep);
    done
}

/// What a host needs from its window.
pub trait Env {
    fn selected_tab(&self) -> Option<Uuid>;
    fn ask_capture(&self, title: &str, detail: &str, reply: Box<dyn FnOnce(CaptureAnswer)>);
    fn confirm_download(&self, title: &str, detail: &str, reply: Box<dyn FnOnce(bool)>);
    fn allow_more_downloads(&self, host: &str, reply: Box<dyn FnOnce(bool)>);
    fn downloads_dir(&self) -> PathBuf;
    /// Where `file` is saved: by default a free name in `dir`; a window that asks the user
    /// answers with their choice, or `None` for cancel.
    fn choose_destination(
        &self,
        file: &str,
        dir: &Path,
        reply: Box<dyn FnOnce(Option<PathBuf>)>,
    ) {
        reply(Some(unique_destination(file, dir)));
    }
    /// Gives an external download manager a chance to take `req` before Onyx saves it.
    /// Calls `reply(true)` if handed off (Onyx cancels its own WKDownload), or `reply(false)`
    /// to continue downloading in Onyx.
    fn handoff_download(
        &self,
        _req: &DownloadRequest,
        _sanitized_name: &str,
        _dir: &Path,
        _private: bool,
        reply: Box<dyn FnOnce(bool)>,
    ) {
        reply(false);
    }
    /// Offers to run the download of `req` into `path` itself over several connections (the
    /// destination is final and reserved). `reply(true)`: it took over (WebKit is told to
    /// cancel) and `done` hears how it ended (the path the file really ended up at); `reply(false)`: not handled, WebKit saves it.
    fn fast_download(
        &self,
        _req: &DownloadRequest,
        _path: &Path,
        _private: bool,
        _done: Box<dyn FnOnce(Result<PathBuf, String>)>,
        reply: Box<dyn FnOnce(bool)>,
    ) {
        reply(false);
    }
    fn notify(&self, text: &str);
    fn cosmetic(&self, url: &Url, reply: Box<dyn FnOnce(Option<String>)>);
    /// Seconds on a monotonic clock, for the prompt limiter.
    fn now(&self) -> f64;
}

/// Certificate exceptions are kept per window kind: the normal windows share one set (`None`),
/// each private window has its own (its window number), and none outlives the process.
pub type Scope = Option<u64>;

struct Pending {
    req: MediaRequest,
    persist: bool,
    reply: Box<dyn FnOnce(bool)>,
}

/// The state every tab's host shares.
pub struct Shield {
    pub perms: RefCell<SitePermissions>,
    hsts: RefCell<HstsSet>,
    certs: RefCell<HashMap<Scope, CertExceptions>>,
    limiter: RefCell<PromptLimiter>,
    queue: RefCell<PromptQueue<Pending>>,
    gates: RefCell<HashMap<Uuid, DownloadGate>>,
    /// Files a download is replacing: the path, and where the old file waits meanwhile.
    backups: RefCell<HashMap<PathBuf, PathBuf>>,
    /// Where the replacements in flight are listed (see [`JOURNAL`]).
    journal: PathBuf,
    nav: RefCell<NavPolicy>,
}

impl Shield {
    pub fn new(permissions_file: PathBuf, nav: NavSettings) -> Shield {
        Shield {
            journal: permissions_file.with_file_name(JOURNAL),
            perms: RefCell::new(SitePermissions::open(permissions_file)),
            hsts: RefCell::new(HstsSet::new()),
            certs: RefCell::default(),
            limiter: RefCell::new(PromptLimiter::new()),
            queue: RefCell::new(PromptQueue::new()),
            gates: RefCell::default(),
            backups: RefCell::default(),
            nav: RefCell::new(NavPolicy::new(nav)),
        }
    }

    pub fn set_nav(&self, nav: NavSettings) {
        *self.nav.borrow_mut() = NavPolicy::new(nav);
    }

    /// Whether `url` opens in the lighter mode under the settings the shield holds now.
    pub fn lighter(&self, url: &Url) -> bool {
        self.nav.borrow().lighter(url)
    }

    /// Before a download writes to `path`: an existing file there moves aside (a download needs a
    /// free path) and is kept until [`Shield::settle`] says how the download ended. `Err` when it
    /// can't be moved, and the download should not start.
    pub fn reserve(&self, path: &Path, expected_len: Option<u64>, journal: bool) -> std::io::Result<()> {
        if !path.exists() {
            return Ok(());
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let backup = (0..)
            .map(|n| match n {
                0 => path.with_file_name(format!(".{name}.onyx-old")),
                n => path.with_file_name(format!(".{name}.onyx-old-{n}")),
            })
            .find(|b| !b.exists())
            .expect("an unbounded range has a free name");
        std::fs::rename(path, &backup)?;
        // What a finished download weighs, so a later launch can tell it from a partial one.
        if let Some(len) = expected_len {
            let _ = std::fs::write(sidecar(&backup), len.to_string());
        }
        // A private window's download never leaves its target path on disk: no journal entry
        // (a crash mid-download leaves the hidden backup next to the file instead).
        if journal {
            let mut all = journal_read(&self.journal);
            all.push(Replacement { target: path.to_path_buf(), backup: backup.clone(), expected: expected_len });
            journal_write(&self.journal, &all);
        }
        self.backups.borrow_mut().insert(path.to_path_buf(), backup);
        Ok(())
    }

    /// The backup files of downloads running now.
    pub fn active_backups(&self) -> std::collections::HashSet<PathBuf> {
        self.backups.borrow().values().cloned().collect()
    }

    /// A download to `path` ended. A file it replaced is deleted when the download worked; when
    /// it failed or was cancelled, the partial file goes and the original comes back.
    pub fn settle(&self, path: &Path, ok: bool) {
        let Some(backup) = self.backups.borrow_mut().remove(path) else {
            return;
        };
        let _ = std::fs::remove_file(sidecar(&backup));
        let mut all = journal_read(&self.journal);
        all.retain(|r| r.backup != backup);
        journal_write(&self.journal, &all);
        if ok {
            let _ = std::fs::remove_file(backup);
        } else {
            let _ = std::fs::remove_file(path);
            if let Err(e) = std::fs::rename(&backup, path) {
                eprintln!("onyx: couldn't put back {}: {e}", path.display());
            }
        }
    }

    /// Whether the interstitial may offer "Proceed" for `host` (never for HSTS hosts).
    pub fn can_bypass(&self, host: &str) -> bool {
        onyx_security::certs::can_bypass(host, &self.hsts.borrow())
    }

    pub fn allow_cert(&self, scope: Scope, host: &str, port: u16) {
        self.certs
            .borrow_mut()
            .entry(scope)
            .or_default()
            .allow(host, port);
    }

    pub fn flush_perms(&self) {
        if let Err(e) = self.perms.borrow().flush() {
            eprintln!("onyx: couldn't save site permissions: {e}");
        }
    }

    /// Shows the next queued prompt for `env`'s selected tab, if none is showing.
    pub fn pump(self: &Rc<Self>, env: &Rc<dyn Env>) {
        let next = self.queue.borrow_mut().next_for(env.selected_tab());
        let Some(p) = next else { return };
        let (title, detail) = prompt_text(&p.req);
        let (me, env2) = (self.clone(), env.clone());
        env.ask_capture(
            &title,
            &detail,
            Box::new(move |answer| {
                me.answered(p, answer, env2.now());
                me.queue.borrow_mut().finish();
                me.pump(&env2);
            }),
        );
    }

    fn answered(&self, p: Pending, answer: CaptureAnswer, now: f64) {
        let host = &p.req.origin_host;
        let perms = needed(p.req.kind);
        if !answer.allow {
            self.limiter.borrow_mut().record_denied(host, &perms, now);
        }
        if answer.remember {
            let policy = if answer.allow {
                Policy::Allow
            } else {
                Policy::Block
            };
            let mut store = self.perms.borrow_mut();
            for perm in &perms {
                store.set_policy(host, *perm, policy, p.persist);
            }
            drop(store);
            if p.persist {
                self.flush_perms();
            }
        }
        (p.reply)(answer.allow);
    }

    /// A tab closed: answers its queued prompts and forgets its download gate.
    pub fn tab_closed(&self, tab: Uuid) {
        self.cancel_tab(tab);
        self.gates.borrow_mut().remove(&tab);
    }

    /// Denies the tab's queued prompts (it navigated or closed).
    pub fn cancel_tab(&self, tab: Uuid) {
        let gone = self.queue.borrow_mut().cancel_tab(tab);
        for p in gone {
            (p.reply)(false);
        }
    }
}

/// One tab's host.
pub struct TabHost {
    pub tab: Uuid,
    pub scope: Scope,
    /// False in a private window: nothing it answers is written to disk.
    pub persist: bool,
    pub shield: Rc<Shield>,
    pub env: Rc<dyn Env>,
}

impl PageHost for TabHost {
    fn decide_navigation(&self, req: &NavRequest) -> NavDecision {
        if req.main_frame {
            // A new page: its prompts and download count start over.
            self.shield.cancel_tab(self.tab);
            self.shield
                .gates
                .borrow_mut()
                .entry(self.tab)
                .or_default()
                .reset_for_page();
        }
        self.shield.nav.borrow().decide(req)
    }

    fn exempt_from_blocking(&self, url: &Url) -> bool {
        self.shield.nav.borrow().exempt(url)
    }

    fn lighter(&self, url: &Url) -> bool {
        self.shield.nav.borrow().lighter(url)
    }

    fn cosmetic_script(&self, url: &Url, reply: Box<dyn FnOnce(Option<String>)>) {
        self.env.cosmetic(url, reply);
    }

    fn media_capture(&self, req: MediaRequest, reply: Box<dyn FnOnce(bool)>) {
        let perms = needed(req.kind);
        let decision = self.shield.perms.borrow().decide(&req.origin_host, &perms);
        match decision {
            Decision::Grant => reply(true),
            Decision::Deny => reply(false),
            Decision::Prompt => {
                let limit =
                    self.shield
                        .limiter
                        .borrow()
                        .check(&req.origin_host, &perms, self.env.now());
                if limit == Limit::Suppress {
                    return reply(false);
                }
                self.shield.queue.borrow_mut().push(
                    self.tab,
                    Pending {
                        req,
                        persist: self.persist,
                        reply,
                    },
                );
                self.shield.pump(&self.env);
            }
        }
    }

    fn autoplay(&self, url: &Url) -> Autoplay {
        url.host_str()
            .map_or(Autoplay::AllowAll, |h| self.shield.perms.borrow().autoplay(h))
    }

    fn cert_exception(&self, host: &str, port: u16) -> bool {
        self.shield
            .certs
            .borrow()
            .get(&self.scope)
            .is_some_and(|c| c.is_allowed(host, port))
    }

    fn note_hsts(&self, host: &str, header: &str) {
        self.shield.hsts.borrow_mut().note_response(host, header);
    }

    fn download(&self, req: DownloadRequest, reply: Box<dyn FnOnce(DownloadAnswer)>) {
        let name = sanitized_filename(&req.suggested_filename);
        let danger = classify(&name, req.mime.as_deref());
        let dir = self.env.downloads_dir();
        let env = self.env.clone();
        let shield_for_reserve = self.shield.clone();
        let expected = req.expected_len;
        let journal = self.persist;
        let private = !self.persist;
        let clicked = req.clicked;
        let host = req.url.host_str().unwrap_or("This site").to_string();
        // A download killed earlier may have left a file waiting to be put back.
        recover_orphans(&dir, &self.shield.active_backups());
        recover_journal(self.shield.journal.parent().unwrap_or(Path::new(".")), &self.shield.active_backups());
        // After the gate: warn for a dangerous type, offer to external manager, then pick a free name.
        let save = move |ok: bool| {
            if !ok {
                return reply(DownloadAnswer::Cancel);
            }
            let file = name.clone();
            let chooser = env.clone();
            let reserve_in = shield_for_reserve.clone();
            let go = move |yes: bool| {
                if !yes {
                    return reply(DownloadAnswer::Cancel);
                }
                let shield = reserve_in.clone();
                let notifier = chooser.clone();
                let handoff_env = chooser.clone();
                let handoff_name = file.clone();
                let handoff_dir = dir.clone();
                let req_fast = req.clone();
                handoff_env.handoff_download(
                    &req,
                    &handoff_name,
                    &handoff_dir,
                    private,
                    Box::new(move |handled| {
                        if handled {
                            return reply(DownloadAnswer::Cancel);
                        }
                        let chooser2 = notifier.clone();
                        chooser2.choose_destination(
                            &file,
                            &dir,
                            Box::new(move |path| {
                                // A file the user chose to replace waits until the download ends.
                                let path = path.filter(|p| match shield.reserve(p, expected, journal) {
                                    Ok(()) => true,
                                    Err(e) => {
                                        notifier.notify(&format!("Couldn't replace the existing file, so the download was cancelled: {e}"));
                                        false
                                    }
                                });
                                let Some(path) = path else {
                                    return reply(DownloadAnswer::Cancel);
                                };
                                // Several connections when the server allows it: WebKit is then
                                // told to cancel, and the finish handling below runs from here.
                                let (done_shield, done_env, done_path) =
                                    (shield.clone(), notifier.clone(), path.clone());
                                let save_path = path.clone();
                                notifier.fast_download(
                                    &req_fast,
                                    &path,
                                    private,
                                    Box::new(move |r| {
                                        // A resumed download ends at its first destination: what
                                        // this run reserved (a file it would have replaced) goes back.
                                        let end = match &r {
                                            Ok(p) if *p != done_path => {
                                                done_shield.settle(&done_path, false);
                                                p.clone()
                                            }
                                            _ => done_path,
                                        };
                                        finish_download(&done_shield, &*done_env, &end, r.map(|_| ()));
                                    }),
                                    Box::new(move |fast| {
                                        reply(if fast { DownloadAnswer::Cancel } else { DownloadAnswer::Save(save_path) })
                                    }),
                                );
                            }),
                        );
                    }),
                );
            };
            match danger {
                Danger::Safe => go(true),
                Danger::Warn(kind) => {
                    let (title, detail) = warning_text(kind, &name);
                    env.confirm_download(&title, &detail, Box::new(go));
                }
            }
        };
        let free = self
            .shield
            .gates
            .borrow_mut()
            .entry(self.tab)
            .or_default()
            .allow_without_asking(clicked);
        if free {
            return save(true);
        }
        let (shield, tab) = (self.shield.clone(), self.tab);
        self.env.allow_more_downloads(
            &host,
            Box::new(move |yes| {
                if yes {
                    shield.gates.borrow_mut().entry(tab).or_default().allow_more();
                }
                save(yes);
            }),
        );
    }

    fn download_finished(&self, path: &Path, result: Result<(), String>) {
        finish_download(&self.shield, &*self.env, path, result);
    }

    fn pick_files(&self, req: FilePick, reply: Box<dyn FnOnce(Option<Vec<PathBuf>>)>) {
        crate::features::page_area::sheets::pick_files(req, reply);
    }

    fn js_dialog(&self, req: JsDialog, reply: Box<dyn FnOnce(Option<String>)>) {
        crate::features::page_area::sheets::js_dialog(req, reply);
    }
}

/// What happens when a download to `path` ends, however it ran: settle a replaced file, set the
/// quarantine and tell the user.
fn finish_download(shield: &Shield, env: &dyn Env, path: &Path, result: Result<(), String>) {
    shield.settle(path, result.is_ok());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    match result {
        Ok(()) => {
            // Gatekeeper checks a quarantined file before it first opens. Keep the file
            // even if this fails: the user asked for it.
            if let Err(e) = onyx_security::downloads::set_quarantine(path) {
                eprintln!("onyx: couldn't quarantine a download: {e}");
            }
            env.notify(&format!("Downloaded {name}"));
        }
        Err(reason) => env.notify(&format!("Couldn't download {name}: {reason}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_engine::{MediaKind, NavKind};
    use onyx_security::permissions::SitePermission;
    use std::cell::Cell;

    type Done = Box<dyn FnOnce(Result<PathBuf, String>)>;
    type Asked<T> = RefCell<Vec<(String, Box<dyn FnOnce(T)>)>>;

    #[derive(Default)]
    struct FakeEnv {
        selected: Cell<Option<Uuid>>,
        now: Cell<f64>,
        dir: PathBuf,
        capture: Asked<CaptureAnswer>,
        confirms: Asked<bool>,
        more: Asked<bool>,
        notes: RefCell<Vec<String>>,
        /// What `fast_download` answers: `Some(true)` takes the download over.
        fast: Cell<Option<bool>>,
        /// The path and the finish callback of a download the fast path took.
        fast_taken: RefCell<Option<(PathBuf, Done)>>,
        /// What the user picks in "Ask where to save": `None` picks nothing special.
        chosen: RefCell<Option<Option<PathBuf>>>,
    }

    impl Env for FakeEnv {
        fn selected_tab(&self) -> Option<Uuid> {
            self.selected.get()
        }
        fn ask_capture(&self, title: &str, _d: &str, reply: Box<dyn FnOnce(CaptureAnswer)>) {
            self.capture.borrow_mut().push((title.into(), reply));
        }
        fn confirm_download(&self, title: &str, _d: &str, reply: Box<dyn FnOnce(bool)>) {
            self.confirms.borrow_mut().push((title.into(), reply));
        }
        fn allow_more_downloads(&self, _host: &str, reply: Box<dyn FnOnce(bool)>) {
            self.more.borrow_mut().push((String::new(), reply));
        }
        fn downloads_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn choose_destination(
            &self,
            file: &str,
            dir: &Path,
            reply: Box<dyn FnOnce(Option<PathBuf>)>,
        ) {
            match self.chosen.borrow().clone() {
                Some(choice) => reply(choice),
                None => reply(Some(unique_destination(file, dir))),
            }
        }
        fn fast_download(
            &self,
            _req: &DownloadRequest,
            path: &Path,
            _private: bool,
            done: Box<dyn FnOnce(Result<PathBuf, String>)>,
            reply: Box<dyn FnOnce(bool)>,
        ) {
            let taken = self.fast.get() == Some(true);
            if taken {
                *self.fast_taken.borrow_mut() = Some((path.to_path_buf(), done));
            }
            reply(taken);
        }
        fn notify(&self, text: &str) {
            self.notes.borrow_mut().push(text.into());
        }
        fn cosmetic(&self, _url: &Url, reply: Box<dyn FnOnce(Option<String>)>) {
            reply(None)
        }
        fn now(&self) -> f64 {
            self.now.get()
        }
    }

    struct Rig {
        _dir: tempfile::TempDir,
        file: PathBuf,
        env: Rc<FakeEnv>,
        shield: Rc<Shield>,
    }

    fn nav() -> NavSettings {
        NavSettings {
            strip_params: true,
            skip_redirects: true,
            blocking: true,
            allowlist: Vec::new(),
            lighter: Vec::new(),
            auto_lighter: false,
            lighter_off: Vec::new(),
        }
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("site-permissions.json");
        let env = Rc::new(FakeEnv {
            dir: dir.path().to_path_buf(),
            ..FakeEnv::default()
        });
        let shield = Rc::new(Shield::new(file.clone(), nav()));
        Rig {
            _dir: dir,
            file,
            env,
            shield,
        }
    }

    impl Rig {
        fn host(&self, tab: Uuid, persist: bool) -> TabHost {
            TabHost {
                tab,
                scope: None,
                persist,
                shield: self.shield.clone(),
                env: self.env.clone(),
            }
        }
    }

    fn camera(host: &str) -> MediaRequest {
        MediaRequest {
            origin_host: host.into(),
            top: Url::parse(&format!("https://{host}/")).ok(),
            kind: MediaKind::Camera,
        }
    }

    fn ask(h: &TabHost, req: MediaRequest) -> Rc<Cell<Option<bool>>> {
        let out = Rc::new(Cell::new(None));
        let o = out.clone();
        h.media_capture(req, Box::new(move |b| o.set(Some(b))));
        out
    }

    fn answer(r: &Rig, allow: bool, remember: bool) {
        let (_, reply) = r.env.capture.borrow_mut().remove(0);
        reply(CaptureAnswer { allow, remember });
    }

    #[test]
    fn host_denies_capture_for_a_background_tab_until_selected() {
        let r = rig();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        r.env.selected.set(Some(b));
        let got = ask(&r.host(a, true), camera("cam.test"));
        assert!(r.env.capture.borrow().is_empty(), "no prompt for a background tab");
        assert_eq!(got.get(), None);
        r.env.selected.set(Some(a));
        let env: Rc<dyn Env> = r.env.clone();
        r.shield.pump(&env);
        assert_eq!(r.env.capture.borrow().len(), 1);
        answer(&r, true, false);
        assert_eq!(got.get(), Some(true));
    }

    #[test]
    fn host_suppresses_repeat_prompt_inside_cooldown() {
        let r = rig();
        let tab = Uuid::new_v4();
        r.env.selected.set(Some(tab));
        let h = r.host(tab, true);
        let first = ask(&h, camera("cam.test"));
        answer(&r, false, false);
        assert_eq!(first.get(), Some(false));
        r.env.now.set(10.0);
        let second = ask(&h, camera("cam.test"));
        assert_eq!(second.get(), Some(false));
        assert!(r.env.capture.borrow().is_empty(), "silent inside the cooldown");
        r.env.now.set(40.0);
        let _third = ask(&h, camera("cam.test"));
        assert_eq!(r.env.capture.borrow().len(), 1);
    }

    #[test]
    fn host_answers_stored_grant_without_prompting() {
        let r = rig();
        r.shield
            .perms
            .borrow_mut()
            .set_policy("cam.test", SitePermission::Camera, Policy::Allow, true);
        let tab = Uuid::new_v4();
        r.env.selected.set(Some(tab));
        assert_eq!(ask(&r.host(tab, true), camera("cam.test")).get(), Some(true));
        assert!(r.env.capture.borrow().is_empty());
    }

    #[test]
    fn host_never_persists_when_remember_is_off() {
        let r = rig();
        let tab = Uuid::new_v4();
        r.env.selected.set(Some(tab));
        let _ = ask(&r.host(tab, true), camera("cam.test"));
        answer(&r, true, false);
        let reopened = SitePermissions::open(r.file.clone());
        assert_eq!(reopened.policy("cam.test", SitePermission::Camera), Policy::Ask);
        // Remember in a private window: answered for the session, never written.
        let _ = ask(&r.host(tab, false), camera("other.test"));
        answer(&r, true, true);
        let reopened = SitePermissions::open(r.file.clone());
        assert_eq!(reopened.policy("other.test", SitePermission::Camera), Policy::Ask);
        assert_eq!(
            r.shield.perms.borrow().policy("other.test", SitePermission::Camera),
            Policy::Allow
        );
        // Remember in a normal window is written.
        let _ = ask(&r.host(tab, true), camera("third.test"));
        answer(&r, true, true);
        let reopened = SitePermissions::open(r.file.clone());
        assert_eq!(reopened.policy("third.test", SitePermission::Camera), Policy::Allow);
    }

    #[test]
    fn navigation_denies_a_queued_prompt() {
        let r = rig();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        r.env.selected.set(Some(b));
        let h = r.host(a, true);
        let got = ask(&h, camera("cam.test"));
        h.decide_navigation(&NavRequest {
            url: Url::parse("https://next.test/").unwrap(),
            source: None,
            main_frame: true,
            kind: NavKind::LinkClicked,
        });
        assert_eq!(got.get(), Some(false));
    }

    #[test]
    fn closing_a_tab_denies_its_queued_prompt() {
        let r = rig();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        r.env.selected.set(Some(b));
        let got = ask(&r.host(a, true), camera("cam.test"));
        assert_eq!(got.get(), None);
        r.shield.tab_closed(a);
        assert_eq!(got.get(), Some(false));
    }

    fn download(h: &TabHost, name: &str, clicked: bool) -> Rc<RefCell<Option<DownloadAnswer>>> {
        let out: Rc<RefCell<Option<DownloadAnswer>>> = Rc::default();
        let o = out.clone();
        h.download(
            DownloadRequest {
                url: Url::parse("https://files.test/x").unwrap(),
                suggested_filename: name.into(),
                mime: None,
                expected_len: None,
                clicked,
                context: Default::default(),
            },
            Box::new(move |a| *o.borrow_mut() = Some(a)),
        );
        out
    }

    #[test]
    fn download_host_warns_for_dangerous_type_and_cancels_on_no() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        let got = download(&h, "setup.pkg", true);
        assert_eq!(*got.borrow(), None, "waits for the user");
        let (title, reply) = r.env.confirms.borrow_mut().remove(0);
        assert!(title.contains("setup.pkg"));
        reply(false);
        assert_eq!(*got.borrow(), Some(DownloadAnswer::Cancel));
        let got = download(&h, "notes.pdf", true);
        assert!(r.env.confirms.borrow().is_empty());
        assert!(matches!(*got.borrow(), Some(DownloadAnswer::Save(_))));
    }

    #[test]
    fn a_fast_download_tells_webkit_to_cancel_and_finishes_through_the_host() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        r.env.fast.set(Some(true));
        let got = download(&h, "big.bin", true);
        assert_eq!(*got.borrow(), Some(DownloadAnswer::Cancel));
        let (path, done) = r.env.fast_taken.borrow_mut().take().expect("the fast path ran");
        assert_eq!(path, r.env.dir.join("big.bin"));
        std::fs::write(&path, b"x").unwrap();
        done(Ok(path.clone()));
        assert!(r.env.notes.borrow().iter().any(|n| n == "Downloaded big.bin"));
    }

    #[test]
    fn a_resumed_download_finishes_at_its_old_path_and_the_new_name_is_given_back() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        r.env.fast.set(Some(true));
        // A file the person replaces: reserved (moved aside) when the destination was chosen.
        std::fs::write(r.env.dir.join("big.bin"), b"mine").unwrap();
        *r.env.chosen.borrow_mut() = Some(Some(r.env.dir.join("big.bin")));
        let got = download(&h, "big.bin", true);
        assert_eq!(*got.borrow(), Some(DownloadAnswer::Cancel));
        let (path, done) = r.env.fast_taken.borrow_mut().take().expect("the fast path ran");
        assert!(!path.exists(), "the replaced file waits in a backup");
        let old = r.env.dir.join("old-name.bin");
        std::fs::write(&old, b"resumed").unwrap();
        done(Ok(old));
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert!(r.env.notes.borrow().iter().any(|n| n == "Downloaded old-name.bin"));
    }

    #[test]
    fn a_download_the_fast_path_does_not_take_is_saved_by_webkit() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        r.env.fast.set(Some(false));
        let got = download(&h, "big.bin", true);
        assert_eq!(*got.borrow(), Some(DownloadAnswer::Save(r.env.dir.join("big.bin"))));
        assert!(r.env.fast_taken.borrow().is_none());
    }

    #[test]
    fn download_destination_can_be_chosen_or_cancelled() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        let picked = r.env.dir.join("elsewhere").join("renamed.pdf");
        *r.env.chosen.borrow_mut() = Some(Some(picked.clone()));
        let got = download(&h, "notes.pdf", true);
        assert_eq!(*got.borrow(), Some(DownloadAnswer::Save(picked)));
        *r.env.chosen.borrow_mut() = Some(None);
        let got = download(&h, "notes.pdf", true);
        assert_eq!(*got.borrow(), Some(DownloadAnswer::Cancel));
    }

    #[test]
    fn a_replaced_file_survives_until_the_download_works() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        let target = r.env.dir.join("report.pdf");
        std::fs::write(&target, b"precious").unwrap();
        *r.env.chosen.borrow_mut() = Some(Some(target.clone()));
        let got = download(&h, "report.pdf", true);
        assert_eq!(*got.borrow(), Some(DownloadAnswer::Save(target.clone())));
        // The path is free for WebKit, and the old file is not gone: it waits beside it.
        assert!(!target.exists());
        let backup = r.env.dir.join(".report.pdf.onyx-old");
        assert_eq!(std::fs::read(&backup).unwrap(), b"precious");
        // The connection drops: the partial file goes and the original returns.
        std::fs::write(&target, b"half").unwrap();
        h.download_finished(&target, Err("network".into()));
        assert_eq!(std::fs::read(&target).unwrap(), b"precious");
        assert!(!backup.exists());
        // Next time it works: the new file stays and the old one is deleted.
        let _ = download(&h, "report.pdf", true);
        std::fs::write(&target, b"new").unwrap();
        h.download_finished(&target, Ok(()));
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(!backup.exists());
    }

    #[test]
    fn orphaned_copies_are_put_right_after_a_killed_download() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let none = std::collections::HashSet::new();
        let put = |name: &str, body: &str| std::fs::write(d.join(name), body).unwrap();
        // 1: killed before anything was written: the original comes back.
        put(".a.txt.onyx-old", "orig-a");
        // 2: a partial file (smaller than the 10 expected bytes): partial goes, original back.
        put(".b.txt.onyx-old", "orig-b");
        put(".b.txt.onyx-old.len", "10");
        put("b.txt", "part");
        // 3: it had finished (size matches): the new file stays, the old copy is deleted.
        put(".c.txt.onyx-old", "orig-c");
        put(".c.txt.onyx-old.len", "3");
        put("c.txt", "new");
        // 4: size unknown and a file is there: nothing is lost, the original gets a free name.
        put(".e.txt.onyx-old", "orig-e");
        put("e.txt", "who knows");
        // 5: a download running now keeps its copy.
        put(".f.txt.onyx-old", "orig-f");
        let active = std::iter::once(d.join(".f.txt.onyx-old")).collect();
        assert_eq!(recover_orphans(d, &active), 4);
        let read = |n: &str| std::fs::read_to_string(d.join(n)).unwrap();
        assert_eq!(read("a.txt"), "orig-a");
        assert_eq!(read("b.txt"), "orig-b");
        assert_eq!(read("c.txt"), "new");
        assert_eq!(read("e.txt"), "who knows");
        assert_eq!(read("e (1).txt"), "orig-e");
        assert!(d.join(".f.txt.onyx-old").exists());
        for gone in [".a.txt.onyx-old", ".b.txt.onyx-old", ".b.txt.onyx-old.len", ".c.txt.onyx-old", ".c.txt.onyx-old.len", ".e.txt.onyx-old"] {
            assert!(!d.join(gone).exists(), "{gone}");
        }
        // Running it again finds nothing new.
        assert_eq!(recover_orphans(d, &none.union(&active).cloned().collect()), 0);
    }

    #[test]
    fn a_replacement_outside_downloads_is_recovered_from_the_journal() {
        let r = rig();
        let elsewhere = tempfile::tempdir().unwrap();
        let target = elsewhere.path().join("report.pdf");
        std::fs::write(&target, b"precious").unwrap();
        r.shield.reserve(&target, Some(10), true).unwrap();
        std::fs::write(&target, b"half").unwrap();
        // The app is killed here: a new launch (no downloads running) finds the journal.
        let none = std::collections::HashSet::new();
        // Running downloads keep their copy.
        assert_eq!(recover_journal(r._dir.path(), &r.shield.active_backups()), 0);
        assert_eq!(std::fs::read(&target).unwrap(), b"half");
        assert_eq!(recover_journal(r._dir.path(), &none), 1);
        assert_eq!(std::fs::read(&target).unwrap(), b"precious");
        assert!(!r._dir.path().join(JOURNAL).exists());
        // A download that ends well or badly leaves nothing in the journal.
        r.shield.reserve(&target, None, true).unwrap();
        r.shield.settle(&target, true);
        assert!(!r._dir.path().join(JOURNAL).exists());
        assert_eq!(recover_journal(r._dir.path(), &none), 0);
    }

    #[test]
    fn a_private_replacement_is_never_journaled() {
        let r = rig();
        let target = r._dir.path().join("private.pdf");
        std::fs::write(&target, b"mine").unwrap();
        r.shield.reserve(&target, Some(10), false).unwrap();
        assert!(!r._dir.path().join(JOURNAL).exists());
        // It still settles normally: the original comes back when the download fails.
        std::fs::write(&target, b"half").unwrap();
        r.shield.settle(&target, false);
        assert_eq!(std::fs::read(&target).unwrap(), b"mine");
    }

    #[test]
    fn a_sidecar_is_never_taken_for_a_backup() {
        for ok in ["", "-1", "-23"] {
            assert!(backup_suffix_ok(ok), "{ok}");
        }
        for bad in ["-1.len", "-", "-x", ".len", "x"] {
            assert!(!backup_suffix_ok(bad), "{bad}");
        }
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join(".a.pdf.onyx-old-1.len"), "5").unwrap();
        assert_eq!(recover_orphans(d, &Default::default()), 0);
        assert!(!d.join("a.pdf").exists() && !d.join("a (1).pdf").exists());
    }

    #[test]
    fn a_replacement_that_cannot_be_set_aside_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        let sub = r.env.dir.join("locked");
        std::fs::create_dir(&sub).unwrap();
        let target = sub.join("report.pdf");
        std::fs::write(&target, b"precious").unwrap();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
        *r.env.chosen.borrow_mut() = Some(Some(target.clone()));
        let got = download(&h, "report.pdf", true);
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(*got.borrow(), Some(DownloadAnswer::Cancel));
        assert!(r.env.notes.borrow().iter().any(|n| n.contains("Couldn't replace")));
        assert_eq!(std::fs::read(&target).unwrap(), b"precious");
    }

    #[test]
    fn download_host_names_files_safely() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        std::fs::write(r.env.dir.join("a.txt"), b"old").unwrap();
        let got = download(&h, "a.txt", true);
        assert_eq!(
            *got.borrow(),
            Some(DownloadAnswer::Save(r.env.dir.join("a (1).txt")))
        );
        let got = download(&h, "../../evil\u{202E}txt.sh", true);
        // A dangerous name still warns; say yes and check where it lands.
        let (_, reply) = r.env.confirms.borrow_mut().remove(0);
        reply(true);
        let Some(DownloadAnswer::Save(p)) = got.borrow().clone() else {
            panic!("saved")
        };
        assert_eq!(p.parent(), Some(r.env.dir.as_path()));
        assert!(!p.to_string_lossy().contains('\u{202E}'));
    }

    #[test]
    fn many_unclicked_downloads_ask_once() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        assert!(download(&h, "1.txt", false).borrow().is_some());
        let second = download(&h, "2.txt", false);
        assert!(second.borrow().is_none());
        (r.env.more.borrow_mut().remove(0).1)(true);
        assert!(matches!(*second.borrow(), Some(DownloadAnswer::Save(_))));
        assert!(download(&h, "3.txt", false).borrow().is_some());
        assert!(r.env.more.borrow().is_empty());
    }

    #[test]
    fn finished_download_is_quarantined() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        let path = r.env.dir.join("done.txt");
        std::fs::write(&path, b"x").unwrap();
        h.download_finished(&path, Ok(()));
        let out = std::process::Command::new("xattr")
            .args(["-p", "com.apple.quarantine"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("0083;"));
        assert_eq!(r.env.notes.borrow().len(), 1);
    }

    #[test]
    fn cert_proceed_reloads_and_second_host_still_errors() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        assert!(!h.cert_exception("a.test", 443));
        r.shield.allow_cert(None, "a.test", 443);
        assert!(h.cert_exception("a.test", 443));
        assert!(!h.cert_exception("b.test", 443));
        assert!(!h.cert_exception("a.test", 8443));
        // Another window kind does not share it.
        let private = TabHost {
            scope: Some(1),
            ..r.host(Uuid::new_v4(), false)
        };
        assert!(!private.cert_exception("a.test", 443));
    }

    #[test]
    fn allowlisted_site_is_exempt() {
        let r = rig();
        let h = r.host(Uuid::new_v4(), true);
        let u = Url::parse("https://news.test/").unwrap();
        assert!(!h.exempt_from_blocking(&u));
        r.shield.set_nav(NavSettings {
            allowlist: vec!["news.test".into()],
            lighter: Vec::new(),
            auto_lighter: false,
            lighter_off: Vec::new(),
            ..nav()
        });
        assert!(h.exempt_from_blocking(&u));
    }
}
