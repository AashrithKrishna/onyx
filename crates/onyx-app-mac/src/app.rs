//! NSApplication subclass, app delegate and main menu.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use dispatch2::{
    _dispatch_source_type_memorypressure, _dispatch_source_type_signal, DispatchObject,
    DispatchQueue, DispatchRetained, DispatchSource, dispatch_source_memorypressure_flags_t,
};
use onyx_browser::sleeper::{self, Level};
use onyx_store::pages::PageCache;
use uuid::Uuid;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSEvent,
    NSEventModifierFlags, NSMenu, NSMenuItem,
};
use objc2_foundation::{NSArray, NSNotification, NSString, NSURL};
use onyx_browser::import_nook::{import_if_first_launch, nook_tabs_dir};
use onyx_browser::{Controller, ImportResult};
use onyx_core::shortcuts::{Action, Registry};
use onyx_core::swift_codable::now;
use onyx_settings::Registry as Settings;
use onyx_store::tabs::TabStore;

use crate::favicons::Favicons;
use crate::single_instance::{Forwarder, Listener};
use crate::window::{Actions, Browser, Typography, browser};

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
        /// Passes every event through; later steps hook global shortcuts here.
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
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
            match browser() {
                Some(b) => b.open_urls(&urls),
                None => self.ivars().pending.borrow_mut().extend(urls),
            }
        }

        #[unsafe(method(applicationDidResignActive:))]
        fn did_resign_active(&self, _notification: &NSNotification) {
            if let Some(b) = browser() {
                b.on_background();
            }
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            if let Some(b) = browser() {
                b.flush();
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _sender: &NSApplication) -> bool {
            true
        }
    }
);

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
                let data = crate::data_dir();
                let mut settings = Settings::default();
                let sleep_keys = sleeper::register(&mut settings);
                let saved = read_settings(&data);
                settings.load_json(&saved);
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
                    Typography::from_settings(&mut settings, &saved),
                    Rc::new(RefCell::new(controller)),
                    cache.clone(),
                    sleep_keys.rules(&settings),
                    Favicons::new(data.join("Favicons")),
                    settings.get(&sleep_keys.preview_delay_ms),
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
                    .setMainMenu(Some(&main_menu(mtm, browser.actions())));
                if let Some(listener) = listener {
                    listener.spawn(on_forwarded);
                }
                browser.open_urls(&urls);
                NSApplication::sharedApplication(mtm).activate();
            }
            None => {}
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

thread_local! {
    static PRESSURE: RefCell<Option<DispatchRetained<DispatchSource>>> = const { RefCell::new(None) };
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
    NSApplication::sharedApplication(mtm).terminate(None);
}

/// Forwards the system's memory-pressure warnings to the sleeper.
fn watch_memory_pressure() {
    let mask = dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_WARN.0
        | dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_CRITICAL.0;
    // SAFETY: a memory-pressure source takes no handle; the mask holds memory-pressure flags;
    // the main queue outlives the source.
    let source = unsafe {
        DispatchSource::new(
            &raw const _dispatch_source_type_memorypressure as *mut _,
            0,
            mask as usize,
            Some(DispatchQueue::main()),
        )
    };
    source.set_event_handler_f(on_memory_pressure);
    source.resume();
    PRESSURE.with(|p| *p.borrow_mut() = Some(source));
}

extern "C" fn on_memory_pressure(_context: *mut std::ffi::c_void) {
    let data = PRESSURE.with(|p| p.borrow().as_ref().map_or(0, |s| s.data()));
    let critical = data
        & dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_CRITICAL.0 as usize
        != 0;
    if let Some(b) = browser() {
        b.on_memory_pressure(if critical {
            Level::Critical
        } else {
            Level::Warning
        });
    }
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
    if let Some(b) = browser() {
        b.open_urls(&urls);
    }
}

pub fn run(mtm: MainThreadMarker, mode: Mode) {
    // Registers OnyxApplication before the first `sharedApplication`, so the shared app is ours.
    // SAFETY: `sharedApplication` is a class method returning the (new) shared instance.
    let app: Retained<NSApplication> =
        unsafe { msg_send![OnyxApplication::class(), sharedApplication] };
    let policy = match mode {
        Mode::Secondary(_) => NSApplicationActivationPolicy::Prohibited,
        Mode::Primary(_) => NSApplicationActivationPolicy::Regular,
    };
    app.setActivationPolicy(policy);
    let delegate = AppDelegate::new(mtm, mode);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

fn main_menu(mtm: MainThreadMarker, actions: &Actions) -> Retained<NSMenu> {
    let bar = NSMenu::new(mtm);
    let app_menu = submenu(mtm, &bar, "Onyx");
    add(mtm, &app_menu, "Hide Onyx", Some(sel!(hide:)), "h", None);
    add(
        mtm,
        &app_menu,
        "Quit Onyx",
        Some(sel!(terminate:)),
        "q",
        None,
    );

    let edit = submenu(mtm, &bar, "Edit");
    let navigate = submenu(mtm, &bar, "Navigate");
    for (action, binding) in Registry::defaults().bindings() {
        let (menu, title, selector, target) = match action {
            Action::FocusAddress => (
                &navigate,
                "Open location",
                sel!(focusAddress:),
                Some(actions),
            ),
            Action::Back => (&navigate, "Back", sel!(goBack:), Some(actions)),
            Action::Forward => (&navigate, "Forward", sel!(goForward:), Some(actions)),
            Action::Reload => (&navigate, "Reload page", sel!(reload:), Some(actions)),
            Action::NewTab => (&navigate, "New tab", sel!(newTab:), Some(actions)),
            Action::CloseTab => (&navigate, "Close tab", sel!(closeTab:), Some(actions)),
            Action::ReopenClosed => (
                &navigate,
                "Reopen closed tab",
                sel!(reopenClosed:),
                Some(actions),
            ),
            Action::Undo => (&edit, "Undo", sel!(undoTabs:), Some(actions)),
            Action::Redo => (&edit, "Redo", sel!(redoTabs:), Some(actions)),
            Action::ToggleSidebar => (
                &navigate,
                "Show or hide sidebar",
                sel!(toggleSidebar:),
                Some(actions),
            ),
            Action::CloseWindow => (&navigate, "Close window", sel!(performClose:), None),
        };
        let item = add(
            mtm,
            menu,
            title,
            Some(selector),
            &binding.key.to_string(),
            target,
        );
        let mut mask = NSEventModifierFlags::empty();
        for (on, flag) in [
            (binding.cmd, NSEventModifierFlags::Command),
            (binding.opt, NSEventModifierFlags::Option),
            (binding.ctrl, NSEventModifierFlags::Control),
            (binding.shift, NSEventModifierFlags::Shift),
        ] {
            if on {
                mask |= flag;
            }
        }
        item.setKeyEquivalentModifierMask(mask);
    }
    for (title, action, key) in [
        ("Cut", sel!(cut:), "x"),
        ("Copy", sel!(copy:), "c"),
        ("Paste", sel!(paste:), "v"),
        ("Select all", sel!(selectAll:), "a"),
    ] {
        add(mtm, &edit, title, Some(action), key, None);
    }

    bar
}

fn submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    let item = NSMenuItem::new(mtm);
    item.setSubmenu(Some(&menu));
    bar.addItem(&item);
    menu
}

/// Adds an item; a `None` target sends the action up the responder chain.
fn add(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    title: &str,
    action: Option<Sel>,
    key: &str,
    target: Option<&Actions>,
) -> Retained<NSMenuItem> {
    // SAFETY: the selectors are implemented by `Actions` or by AppKit responders.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    };
    // SAFETY: menu item targets are weak; `Actions` lives as long as the browser window.
    unsafe { item.setTarget(target.map(|t| t as &objc2::runtime::AnyObject)) };
    menu.addItem(&item);
    item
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
