//! The app shell: NSApplication subclass, app delegate, launch, quit and the main menu.

mod menu;
pub mod recent;
pub mod single_instance;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use dispatch2::{
    _dispatch_source_type_signal, DispatchObject, DispatchQueue, DispatchRetained, DispatchSource,
};
use onyx_browser::sleeper;
use onyx_store::pages::PageCache;
use uuid::Uuid;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSEvent, NSMenu,
};
use objc2_foundation::{NSArray, NSNotification, NSURL};
use onyx_browser::import_nook::{import_if_first_launch, nook_tabs_dir};
use onyx_browser::{Controller, ImportResult};
use onyx_core::swift_codable::now;
use onyx_settings::Registry as Settings;
use onyx_store::tabs::TabStore;

use crate::context::{Typography, context};
use crate::features::FEATURES;
use crate::features::favicons::Favicons;
use crate::features::sleeper::watch_memory_pressure;
use crate::features::window::{Browser, Launch, SyncKind, WindowKind, persists, windows};
use single_instance::{Forwarder, Listener};

pub enum Mode {
    /// The first instance; `None` when the lock could not be taken at all.
    Primary(Option<Listener>),
    /// Another instance is running: forward our URLs to it and quit.
    Secondary(Forwarder),
}

define_class!(
    // SAFETY: NSApplication may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSApplication))]
    #[name = "OnyxApplication"]
    pub struct OnyxApplication;

    impl OnyxApplication {
        /// Offers every event to the features (`Feature::on_event`), then to AppKit.
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if let Some(cx) = context()
                && FEATURES.iter().any(|f| f.on_event(&cx, event))
            {
                return;
            }
            // SAFETY: forwards to NSApplication's implementation with the same argument.
            unsafe { msg_send![super(self), sendEvent: event] }
        }
    }
);

#[derive(Default)]
struct DelegateIvars {
    mode: RefCell<Option<Mode>>,
    /// URLs that arrived before the window exists.
    pending: RefCell<Vec<String>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAppDelegate"]
    #[ivars = DelegateIvars]
    struct AppDelegate;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for AppDelegate {}

    // SAFETY: the method signatures match NSApplicationDelegate.
    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            self.finish_launching();
        }

        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _application: &NSApplication, urls: &NSArray<NSURL>) {
            let urls: Vec<String> = urls
                .iter()
                .filter_map(|u| u.absoluteString())
                .map(|s| s.to_string())
                .collect();
            match crate::features::window::front_normal() {
                Some(b) => b.open_urls(&urls),
                None => self.ivars().pending.borrow_mut().extend(urls),
            }
        }

        #[unsafe(method_id(applicationDockMenu:))]
        fn dock_menu(&self, _application: &NSApplication) -> Option<Retained<NSMenu>> {
            crate::features::system::dock_menu(self.mtm())
        }

        #[unsafe(method(applicationDidResignActive:))]
        fn did_resign_active(&self, _notification: &NSNotification) {
            for b in windows() {
                b.on_background();
            }
            crate::features::memory::purge();
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _sender: &NSApplication) -> NSApplicationTerminateReply {
            // SIGTERM (logout, `kill`, the bench) never waits for an answer.
            let ask = !NO_PROMPT_QUIT.with(std::cell::Cell::get) && !system_quit();
            let ok = !ask || context().is_none_or(|cx| FEATURES.iter().all(|f| f.should_quit(&cx)));
            if ok && ask && !QUIT_WAITING.with(std::cell::Cell::get) {
                // Typed text and media positions are read from the pages first (at most 1.5 s).
                let n: usize = windows().iter().map(|b| b.quit_capture_count()).sum();
                if n > 0 {
                    QUIT_WAITING.with(|q| q.set(true));
                    crate::features::page_area::when_all(
                        n,
                        std::time::Duration::from_millis(1500),
                        |tick| windows().iter().for_each(|b| b.capture_all_for_quit(&tick)),
                        move || {
                            let mtm = MainThreadMarker::new().expect("main thread");
                            NSApplication::sharedApplication(mtm)
                                .replyToApplicationShouldTerminate(true);
                        },
                    );
                    return NSApplicationTerminateReply::TerminateLater;
                }
            }
            if QUIT_WAITING.with(std::cell::Cell::get) {
                NSApplicationTerminateReply::TerminateLater
            } else if ok {
                NSApplicationTerminateReply::TerminateNow
            } else {
                NSApplicationTerminateReply::TerminateCancel
            }
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            for b in windows() {
                b.flush();
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _sender: &NSApplication) -> bool {
            true
        }
    }
);

thread_local! {
    /// A quit is waiting for the pages' typed text (see `applicationShouldTerminate:`).
    static QUIT_WAITING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl AppDelegate {
    fn new(mtm: MainThreadMarker, mode: Mode) -> Retained<Self> {
        let pending = launch_urls(std::env::args().skip(1));
        let this = Self::alloc(mtm).set_ivars(DelegateIvars {
            mode: RefCell::new(Some(mode)),
            pending: RefCell::new(pending),
        });
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    fn finish_launching(&self) {
        let mtm = self.mtm();
        let urls = std::mem::take(&mut *self.ivars().pending.borrow_mut());
        match self.ivars().mode.borrow_mut().take() {
            Some(Mode::Secondary(forwarder)) => {
                // Launch Services delivered our URLs before this point; hand them over and leave.
                let code = match forwarder.send(&urls) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("onyx: could not reach the running Onyx: {e}");
                        1
                    }
                };
                std::process::exit(code);
            }
            Some(Mode::Primary(listener)) => {
                if crate::data_dir_overridden() {
                    onyx_engine_webkit::delete_new_stores_at_exit();
                }
                let data = crate::data_dir();
                let (settings, sleep_keys, saved) = load_settings(&data);
                let tabs_dir = data.join("Tabs");
                // A redirected data dir is a sandbox: it never reads the user's Nook tabs.
                let imported = if crate::data_dir_overridden() {
                    ImportResult::AlreadyHaveData
                } else {
                    import_if_first_launch(&tabs_dir, &nook_tabs_dir())
                };
                let controller = Controller::new(TabStore::open(tabs_dir), now());
                let cache = PageCache::on_disk(data.join("Pages"));
                let keep = known_tabs(&controller);
                let browser = Browser::open(
                    mtm,
                    launch(
                        (settings, sleep_keys, saved),
                        &data,
                        controller,
                        cache.clone(),
                        WindowKind::Normal,
                        SyncKind::Synced,
                    ),
                );
                // After the first frame: drop snapshots and history of tabs that are gone.
                std::thread::spawn(move || cache.prune(&keep));
                watch_memory_pressure();
                quit_on_sigterm();
                match imported {
                    ImportResult::Imported { spaces, items, .. } => browser.toast(&format!(
                        "Brought over {} and {} from Nook",
                        count(spaces, "space"),
                        count(items, "tab")
                    )),
                    ImportResult::Unreadable(e) => {
                        eprintln!("onyx: couldn't read Nook's tabs: {e}")
                    }
                    ImportResult::AlreadyHaveData | ImportResult::NookNotFound => {}
                }
                NSApplication::sharedApplication(mtm)
                    .setMainMenu(Some(&menu::main_menu(mtm, &browser)));
                if let Some(listener) = listener {
                    listener.spawn(on_forwarded);
                }
                browser.open_urls(&urls);
                for f in FEATURES {
                    f.on_launched(&browser.cx, !urls.is_empty());
                }
                if !crate::features::options::headless() {
                    NSApplication::sharedApplication(mtm).activate();
                }
            }
            None => {}
        }
    }
}

/// WebKit freezes a hidden tab (frees its caches, stops its process) after this many seconds
/// instead of its own 4 minutes. Measured 10 Dec: heavy tabs drop 34-57% (YouTube 833 to 360 MB),
/// waking in 28-114 ms. WebKit reads the (undocumented) app default once, before the first web
/// view, so this runs at launch; if the key ever goes away, WebKit simply keeps 4 minutes.
fn set_freeze_delay(secs: u64) {
    let defaults = objc2_foundation::NSUserDefaults::standardUserDefaults();
    let key = objc2_foundation::NSString::from_str("DebugWebProcessSuspensionDelay");
    if secs == 0 {
        defaults.removeObjectForKey(&key);
    } else {
        defaults.setInteger_forKey(secs.clamp(5, 3600) as isize, &key);
    }
}

/// Every registered setting, loaded from the saved file.
fn load_settings(data: &std::path::Path) -> (Settings, sleeper::SleeperKeys, serde_json::Value) {
    let mut settings = Settings::default();
    let sleep_keys = sleeper::register(&mut settings);
    for f in FEATURES {
        f.register_settings(&mut settings);
    }
    let mut saved = read_settings(data);
    onyx_settings::wired::migrate(&mut saved);
    settings.load_json(&saved);
    // The tour's chosen preset fills only the settings the user never set.
    if let Some(p) = onyx_onboarding::state::load(data).preset {
        onyx_onboarding::presets::apply_missing(&mut settings, p);
    }
    // The level sets WebKit's freeze delay unless the user chose one.
    let freeze = if settings.is_set("tabs.freeze_after_secs") {
        settings.get(&sleep_keys.freeze_after_secs)
    } else {
        settings.get(&sleep_keys.saving_level).preset().freeze_after as u64
    };
    set_freeze_delay(freeze);
    (settings, sleep_keys, saved)
}

fn launch(
    settings: (Settings, sleeper::SleeperKeys, serde_json::Value),
    data: &std::path::Path,
    controller: Controller,
    cache: PageCache,
    kind: WindowKind,
    sync: SyncKind,
) -> Launch {
    launch_shared(
        settings,
        data,
        Rc::new(RefCell::new(controller)),
        cache,
        kind,
        sync,
    )
}

/// Like [`launch`], over a controller that other windows share.
fn launch_shared(
    (mut settings, sleep_keys, saved): (Settings, sleeper::SleeperKeys, serde_json::Value),
    data: &std::path::Path,
    controller: Rc<RefCell<Controller>>,
    cache: PageCache,
    kind: WindowKind,
    sync: SyncKind,
) -> Launch {
    let typography = Typography::from_settings(&mut settings, &saved);
    let saving_level = settings.get(&sleep_keys.saving_level);
    let preview_delay_ms = settings.get(&sleep_keys.preview_delay_ms);
    let favicons = if persists(kind) {
        Favicons::new(data.join("Favicons"))
    } else {
        Favicons::private(data.join("Favicons"))
    };
    Launch {
        typography,
        settings,
        data_dir: data.to_path_buf(),
        controller,
        cache,
        saving_level,
        favicons,
        preview_delay_ms,
        kind,
        sync,
    }
}

thread_local! {
    static PRIVATE_WINDOWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A private window: an in-memory tab tree, RAM-only snapshots, no favicon fetches, and its
/// own throwaway website data store. Nothing it does reaches the disk.
pub fn open_private_window(mtm: MainThreadMarker) -> Rc<Browser> {
    let n = PRIVATE_WINDOWS.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    let data = crate::data_dir();
    Browser::open(
        mtm,
        launch(
            load_settings(&data),
            &data,
            Controller::new_private(now()),
            PageCache::in_memory(),
            WindowKind::Private(n),
            SyncKind::Private,
        ),
    )
}

/// A new window of `kind`. A synced one shares the tab list of the others (and switches to
/// `space` if given); a private one is empty. `None` if the kind can't be opened now.
pub fn open_window(kind: SyncKind, space: Option<Uuid>) -> Option<Rc<Browser>> {
    let mtm = MainThreadMarker::new()?;
    let data = crate::data_dir();
    match kind {
        SyncKind::Private => Some(open_private_window(mtm)),
        SyncKind::Synced => {
            let primary = windows()
                .into_iter()
                .find(|b| persists(b.kind) && b.sync == SyncKind::Synced)?;
            let cache = primary.pages.borrow().cache().clone();
            let controller = primary.controller.clone();
            let b = Browser::open(
                mtm,
                launch_shared(
                    load_settings(&data),
                    &data,
                    controller.clone(),
                    cache,
                    WindowKind::Normal,
                    SyncKind::Synced,
                ),
            );
            if let Some(space) = space {
                let _ = controller.borrow_mut().switch_space(space);
            }
            Some(b)
        }
        SyncKind::Unsynced => {
            // Its own tab list, in memory, over the profile of the space in front.
            let front = crate::features::window::browser()?;
            let (store, accent) = {
                let c = front.controller.borrow();
                let space = c.current_space();
                let accent = c
                    .tree()
                    .space(space)
                    .map(|s| s.accent_hex.clone())
                    .unwrap_or_default();
                (c.tree().store_of(space).unwrap_or(space), accent)
            };
            let b = Browser::open(
                mtm,
                launch(
                    load_settings(&data),
                    &data,
                    Controller::new_unsynced(now(), store, &accent),
                    PageCache::in_memory(),
                    WindowKind::Normal,
                    SyncKind::Unsynced,
                ),
            );
            Some(b)
        }
    }
}

/// Settings saved in the data dir; missing or unreadable means defaults.
fn read_settings(data: &std::path::Path) -> serde_json::Value {
    std::fs::read(onyx_store::settings_file(data))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Tabs whose cached pages are kept: every item, and every closed one Reopen can bring back.
fn known_tabs(c: &Controller) -> HashSet<Uuid> {
    let open = c.tree().items.iter().map(|i| i.id);
    let closed = c
        .device()
        .closed
        .iter()
        .flat_map(|e| e.items.iter().map(|i| i.id));
    open.chain(closed).collect()
}

/// Whether the quit being handled comes from macOS (logout, restart or shutdown), which the quit
/// Apple Event says in its `'why?'` attribute. Never asked a question.
fn system_quit() -> bool {
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
    const WHY: u32 = u32::from_be_bytes(*b"why?");
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else {
        return false;
    };
    // SAFETY: `attributeDescriptorForKeyword:` takes an AEKeyword (a four-char code, u32) and
    // returns a descriptor or nil.
    let why: Option<objc2::rc::Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![&*event, attributeDescriptorForKeyword: WHY] };
    why.is_some_and(|d| crate::features::options::model::is_system_quit_reason(d.enumCodeValue()))
}

thread_local! {
    /// Set by a quit that must go straight through (SIGTERM, a restart), never asking.
    static NO_PROMPT_QUIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TERM: RefCell<Option<DispatchRetained<DispatchSource>>> = const { RefCell::new(None) };
}

/// SIGTERM quits like Cmd-Q, so tabs and their history are saved (logout, `kill`, the bench).
fn quit_on_sigterm() {
    // SAFETY: ignoring the default action lets the dispatch source receive the signal.
    unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    // SAFETY: a signal source's handle is the signal number; the main queue outlives it.
    let source = unsafe {
        DispatchSource::new(
            &raw const _dispatch_source_type_signal as *mut _,
            libc::SIGTERM as usize,
            0,
            Some(DispatchQueue::main()),
        )
    };
    source.set_event_handler_f(on_sigterm);
    source.resume();
    TERM.with(|t| *t.borrow_mut() = Some(source));
}

extern "C" fn on_sigterm(_context: *mut std::ffi::c_void) {
    let mtm = MainThreadMarker::new().expect("signal source runs on the main queue");
    if cfg!(debug_assertions) {
        eprintln!("onyx: SIGTERM received, quitting");
    }
    quit_without_asking(mtm);
}

/// Quits like Cmd-Q (tabs flush) but never shows the quit warning and no feature can veto it:
/// for a quit the app starts itself, such as the restart after Full Disk Access, and for SIGTERM.
pub(crate) fn quit_without_asking(mtm: MainThreadMarker) {
    NO_PROMPT_QUIT.with(|q| q.set(true));
    NSApplication::sharedApplication(mtm).terminate(None);
}

/// "1 tab", "3 tabs".
fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// Runs on the main thread for each message a later launch forwards.
fn on_forwarded(urls: Vec<String>) {
    let mtm = MainThreadMarker::new().expect("dispatched to the main queue");
    NSApplication::sharedApplication(mtm).activate();
    if let Some(b) = crate::features::window::front_normal() {
        b.open_urls(&urls);
    }
}

pub fn run(mtm: MainThreadMarker, mode: Mode) {
    // Registers OnyxApplication before the first `sharedApplication`, so the shared app is ours.
    // SAFETY: `sharedApplication` is a class method returning the (new) shared instance.
    let app: Retained<NSApplication> =
        unsafe { msg_send![OnyxApplication::class(), sharedApplication] };
    // `--self-test` runs windowless to the user: a prohibited app never shows a window, takes
    // focus or gets a Dock icon, yet its views still render for the test's pictures.
    let self_test = std::env::args().any(|a| a == "--self-test");
    if self_test {
        // Before any window exists: park every window off screen and watch that it stays there.
        crate::features::self_test::hide_windows();
    }
    let policy = match mode {
        Mode::Secondary(_) => NSApplicationActivationPolicy::Prohibited,
        Mode::Primary(_) if self_test => NSApplicationActivationPolicy::Prohibited,
        Mode::Primary(_) if crate::features::options::headless() => {
            NSApplicationActivationPolicy::Accessory
        }
        Mode::Primary(_) => NSApplicationActivationPolicy::Regular,
    };
    crate::features::options::block_window_ordering();
    app.setActivationPolicy(policy);
    #[cfg(debug_assertions)]
    if crate::features::options::headless() {
        crate::features::options::debug::hide_windows_when_ordered();
    }
    let delegate = AppDelegate::new(mtm, mode);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

/// URLs from argv, skipping `-psn_…` and `-Key value` pairs such as `-NSDocumentRevisionsDebugMode YES`.
fn launch_urls(args: impl Iterator<Item = String>) -> Vec<String> {
    let mut urls = Vec::new();
    let mut args = args.peekable();
    while let Some(a) = args.next() {
        if a.starts_with("-psn_") {
            continue;
        }
        if a.starts_with('-') {
            args.next_if(|v| !v.starts_with('-'));
            continue;
        }
        urls.push(a);
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::launch_urls;

    #[test]
    fn launch_urls_skip_flags_and_their_values() {
        let args = [
            "-psn_0_1",
            "-NSDocumentRevisionsDebugMode",
            "YES",
            "example.com",
        ];
        assert_eq!(
            launch_urls(args.iter().map(|s| s.to_string())),
            vec!["example.com"]
        );
    }
}
