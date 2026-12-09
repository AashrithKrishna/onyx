//! Options that need app code beyond the Settings window: what is in front at startup, which
//! tabs load then, the warning before quitting, what a new tab shows, the Home action and the
//! download folder. The keys are registered in `onyx-settings/src/wired.rs`; the pure parts
//! (and their tests) are in `model`.

#[cfg(debug_assertions)]
pub(crate) mod debug;
pub mod model;

use std::path::PathBuf;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSEventModifierFlags};
use objc2_foundation::NSString;
use onyx_engine::PageView;
use url::Url;

use crate::context::AppContext;
use crate::features::window::{browser, find, for_context, windows};
use crate::features::{Feature, MenuItem};
use model::{NewTabPage, Startup};

/// `session.max_backups` and `session.backup_hours` to this window's tab store.
fn apply_backup_policy(cx: &AppContext) {
    let n = |k: &str, d: u64| cx.settings.borrow().value_json(k).and_then(|v| v.as_u64()).unwrap_or(d);
    let (keep, hours) = (n("session.max_backups", 7), n("session.backup_hours", 24));
    // A 1 saved before the minimum became 2 is raised, so the stepper shows what applies.
    let keep = if keep < 2 {
        crate::features::settings_ui::set(cx, "session.max_backups", 2.into());
        2
    } else {
        keep
    };
    if let Ok(c) = cx.controller.try_borrow() {
        c.set_backup_policy(keep as usize, hours as u32);
    }
}

pub struct Options;

pub static FEATURE: Options = Options;

const HOME: &str = "options.home";

/// Debug builds with `ONYX_DEBUG_HEADLESS` set run without ever showing a window or taking
/// focus: an Accessory app, every window offscreen and transparent. For driving the app from
/// `ONYX_DEBUG_SCRIPT` on a machine somebody is using.
pub fn headless() -> bool {
    // The frame test (release builds too) is always headless.
    crate::frame_test_mode()
        || cfg!(debug_assertions) && std::env::var_os("ONYX_DEBUG_HEADLESS").is_some()
        || bench_headless()
}

/// The memory bench (release builds): hidden only for a sandboxed instance, i.e. with
/// `ONYX_HEADLESS` set and `ONYX_DATA_DIR` pointing somewhere other than the real data folder.
fn bench_headless() -> bool {
    let var = std::env::var_os(crate::DATA_DIR_VAR).filter(|d| !d.is_empty());
    let home = std::env::home_dir();
    var.is_some_and(|d| {
        std::env::var_os("ONYX_HEADLESS").is_some()
            && !crate::same_dir(std::path::Path::new(&d), &crate::data_dir_from(None, home))
    })
}

/// Headless runs: makes every way of putting a window on screen a no-op, so no window is ever
/// shown, not even for a frame before the hide timer runs. Windows still lay out and draw
/// (`cacheDisplayInRect` works), they just are never ordered in.
///
/// Not under `--self-test`: its checks put sheets on windows, ask whether a window is visible and
/// close sheets, and none of that works on a window that was never ordered in. The self-test's
/// own hiding (`self_test::hide`) parks every window far off screen, makes it transparent, puts
/// it back after each ordering and stops the run if one ever shows on a screen.
pub fn block_window_ordering() {
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::sel;
    extern "C" fn nothing(_this: *mut AnyObject, _cmd: Sel) {}
    if !headless() || std::env::args().any(|a| a == "--self-test") {
        return;
    }
    for s in [
        sel!(orderFront:),
        sel!(makeKeyAndOrderFront:),
        sel!(orderFrontRegardless),
        sel!(orderWindow:relativeTo:),
        sel!(makeMainWindow),
        sel!(setIsVisible:),
    ] {
        if let Some(m) = objc2::class!(NSWindow).instance_method(s) {
            // SAFETY: the replacement ignores its arguments (the caller cleans up under the
            // arm64 and x86-64 C ABIs) and returns nothing, like every selector replaced.
            unsafe { m.set_implementation(std::mem::transmute::<extern "C" fn(*mut AnyObject, Sel), Imp>(nothing)) };
        }
    }
}

thread_local! {
    /// Tabs the user muted. A page is made again when its tab wakes, so the mute is kept here and
    /// applied to each new page.
    static MUTED: std::cell::RefCell<std::collections::HashSet<uuid::Uuid>> = std::cell::RefCell::default();
}

/// Remembers (or forgets) that the user muted `tab`.
pub fn remember_muted(tab: uuid::Uuid, muted: bool) {
    MUTED.with(|m| {
        if muted {
            m.borrow_mut().insert(tab);
        } else {
            m.borrow_mut().remove(&tab);
        }
    });
}

/// Whether the user muted `tab` (its page may be asleep).
pub fn remembered_muted(tab: uuid::Uuid) -> bool {
    MUTED.with(|m| m.borrow().contains(&tab))
}

/// Whether `tab` is muted at the page level, the one mute the tab menu and the Now Playing card
/// share: the live page's state, or the remembered one while the tab sleeps.
pub fn tab_muted(tab: uuid::Uuid, view: Option<&objc2_web_kit::WKWebView>) -> bool {
    view.and_then(onyx_engine_webkit::private::is_audio_muted).unwrap_or_else(|| remembered_muted(tab))
}

/// Flips the page-level mute of `tab`; returns whether it is muted now. A sleeping tab (no
/// `view`) flips the remembered mute, applied when it wakes.
pub fn toggle_tab_mute(tab: uuid::Uuid, view: Option<&objc2_web_kit::WKWebView>) -> bool {
    // Asleep: flip the remembered mute, applied when it wakes.
    let Some(view) = view else {
        let now = !remembered_muted(tab);
        remember_muted(tab, now);
        return now;
    };
    let muted = tab_muted(tab, Some(view));
    if onyx_engine_webkit::private::set_audio_muted(view, !muted) {
        remember_muted(tab, !muted);
        return !muted;
    }
    muted
}

/// The system beep, unless headless (a test instance must make no sound at all).
pub fn beep() {
    if !headless() {
        objc2_app_kit::NSBeep();
    }
}

/// Moves `window` far offscreen (x = -30000) and makes it transparent, when headless.
pub fn hide_if_headless(window: &objc2_app_kit::NSWindow) {
    if headless() {
        window.setAlphaValue(0.0);
        window.setFrameOrigin(objc2_foundation::NSPoint::new(-30000.0, 100.0));
    }
}

fn text(cx: &AppContext, key: &str) -> String {
    cx.settings
        .borrow()
        .value_json(key)
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn flag(cx: &AppContext, key: &str) -> bool {
    cx.settings
        .borrow()
        .value_json(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn number(cx: &AppContext, key: &str, default: usize) -> usize {
    cx.settings
        .borrow()
        .value_json(key)
        .and_then(|v| v.as_u64())
        .map_or(default, |n| n as usize)
}

/// The homepage, if the setting holds a usable address.
fn homepage(cx: &AppContext) -> Option<Url> {
    model::homepage_url(&text(cx, "general.homepage"))
}

/// Where downloads go (`downloads.folder`, else the Downloads folder).
pub fn downloads_dir(cx: &AppContext) -> PathBuf {
    model::downloads_folder(&text(cx, "downloads.folder"), &cx.data_dir)
}

/// [`downloads_dir`] for code with no context in hand.
pub fn downloads_dir_now() -> Option<PathBuf> {
    crate::context::context().map(|cx| downloads_dir(&cx))
}

/// Whether to show a save sheet for each download.
pub fn ask_where_to_save(cx: &AppContext) -> bool {
    flag(cx, "downloads.ask_where")
}

/// Opens the new tab page in `cx`'s window: true when the homepage or a blank page opened, false
/// when the command bar should (it is what "The command bar" means).
fn open_new_tab_page(cx: &AppContext) -> bool {
    let Some(b) = for_context(cx) else {
        return false;
    };
    match NewTabPage::parse(&text(cx, "general.new_tab_page")) {
        NewTabPage::CommandBar => false,
        NewTabPage::Homepage => match homepage(cx) {
            Some(url) => {
                b.open_tab(url);
                true
            }
            None => false,
        },
        NewTabPage::Blank => {
            if let Ok(url) = Url::parse("about:blank") {
                b.open_tab(url);
                b.focus_address();
            }
            true
        }
    }
}

/// Navigate, Home: the homepage in the current tab (or a new one when none shows).
fn go_home(cx: &AppContext) {
    let Some(b) = browser() else { return };
    let Some(url) = homepage(cx) else {
        return b.toast("Set a homepage in Settings first.");
    };
    match b.shown_page() {
        Some(page) => page.load(&url),
        None => b.open_tab(url),
    }
}

/// Brings up the tabs the startup options ask for, one runloop turn at a time so the window
/// stays responsive.
fn wake_startup_tabs(cx: &AppContext) {
    let (all, pinned) = (
        flag(cx, "session.load_all_tabs"),
        flag(cx, "session.load_pinned"),
    );
    let Some(b) = for_context(cx) else { return };
    let tabs = b.controller.borrow().startup_tabs(all, pinned);
    let window = b.id;
    for id in tabs {
        DispatchQueue::main().exec_async(move || {
            if let Some(b) = find(window)
                && !b.is_awake(id)
            {
                let _ = b.page_for(id);
            }
        });
    }
}

fn after(delay: Duration, f: impl FnOnce() + Send + 'static) {
    if let Ok(when) = DispatchTime::try_from(delay) {
        let _ = DispatchQueue::main().after(when, f);
    }
}

/// Brings the app forward so a modal question is seen.
fn mtm_activate(mtm: objc2::MainThreadMarker) {
    objc2_app_kit::NSApplication::sharedApplication(mtm).activate();
}

impl Feature for Options {
    fn install(&self, cx: &AppContext) {
        hide_if_headless(&cx.window);
        apply_backup_policy(cx);
        load_never_sleep(cx);
        #[cfg(debug_assertions)]
        if crate::features::settings_ui::is_main(cx) {
            debug::install(cx);
        }
    }

    fn configure_page(
        &self,
        _b: &crate::features::window::Browser,
        _tab: uuid::Uuid,
        config: &objc2_web_kit::WKWebViewConfiguration,
    ) {
        // Headless: no media may start by itself.
        if headless() {
            // SAFETY: a property setter on a configuration that isn't in use yet.
            unsafe {
                config.setMediaTypesRequiringUserActionForPlayback(
                    objc2_web_kit::WKAudiovisualMediaTypes::All,
                );
            }
        }
    }

    fn on_tab_closed(&self, _cx: &AppContext, tab: uuid::Uuid) {
        remember_muted(tab, false);
    }

    fn page_created(&self, _cx: &AppContext, tab: uuid::Uuid, page: &onyx_engine_webkit::WebKitPage) {
        if headless() || remembered_muted(tab) {
            onyx_engine_webkit::private::set_audio_muted(page.web_view(), true);
        }
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "Navigate",
            title: "Home".into(),
            key: "h".into(),
            modifiers: NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
            action: HOME,
        }]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action == HOME {
            go_home(cx);
            return true;
        }
        if matches!(action, "settings.changed:session.max_backups" | "settings.changed:session.backup_hours") {
            apply_backup_policy(cx);
        }
        if action == "settings.changed:tabs.sleep.never_sites" {
            load_never_sleep(cx);
        }
        if action.starts_with("settings.changed:tabs.sleep.") {
            // Every window's sleeper takes the new rules now (they were read once, at launch).
            if let Some(rules) = onyx_browser::sleeper::current_rules(
                &cx.settings.borrow(),
                crate::features::sleeper::physical_memory(),
            ) {
                for b in windows() {
                    b.pages.borrow_mut().set_rules(rules);
                    b.run_sleeper();
                }
            }
        }
        if action == "settings.changed:tabs.close_button" {
            for b in windows() {
                b.sidebar.reload();
            }
        }
        false
    }

    fn on_new_tab_intent(&self, cx: &AppContext) -> bool {
        open_new_tab_page(cx)
    }

    fn on_launched(&self, cx: &AppContext, opened_urls: bool) {
        // A download killed last time may have left the file it was replacing waiting.
        crate::features::security::host::recover_orphans(
            &downloads_dir(cx),
            &std::collections::HashSet::new(),
        );
        // ...in any folder the user saved to: the journal knows where.
        crate::features::security::host::recover_journal(&cx.data_dir, &std::collections::HashSet::new());
        // After the first frame, so the window comes up showing the selected tab first.
        after(Duration::from_millis(800), || {
            if let Some(cx) = crate::context::context() {
                wake_startup_tabs(&cx);
            }
        });
        if opened_urls {
            return; // links the app was opened with are what the user wants in front
        }
        match Startup::parse(&text(cx, "session.startup")) {
            Startup::Restore => {}
            Startup::NewTab => after(Duration::from_millis(300), || {
                if let Some(cx) = crate::context::context()
                    && !crate::features::new_tab_intent(&cx)
                {
                    crate::features::command_bar::open_bar();
                }
            }),
            Startup::Homepage => {
                if let (Some(url), Some(b)) = (homepage(cx), for_context(cx)) {
                    b.open_tab(url);
                }
            }
        }
    }

    fn should_quit(&self, cx: &AppContext) -> bool {
        if !flag(cx, "session.ask_before_quit") {
            return true;
        }
        let all = windows();
        let loaded: usize = all.iter().map(|b| b.pages.borrow().ids().len()).sum();
        let limit = number(cx, "session.quit_warn_tabs", 5);
        let Some(message) = model::quit_warning(all.len(), loaded, limit) else {
            return true;
        };
        let alert = NSAlert::new(cx.mtm);
        alert.setMessageText(&NSString::from_str("Quit Onyx?"));
        alert.setInformativeText(&NSString::from_str(&format!(
            "{message} Your tabs are saved and come back next time."
        )));
        alert.addButtonWithTitle(&NSString::from_str("Quit"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        hide_if_headless(&alert.window());
        // A sheet on the window, so the other windows stay usable while it is up: this quit is
        // cancelled now and, on "Quit", started again without asking.
        let mtm = cx.mtm;
        // No window on screen to carry a sheet (the last one was just closed, the app is hidden
        // or every window is minimised): ask app-modally here, so quitting cannot hang on a
        // sheet nobody can see.
        if crate::features::window::sheet::parent(mtm).is_none() {
            crate::features::window::assert_modal_ok("the quit alert");
            mtm_activate(mtm);
            return alert.runModal() == NSAlertFirstButtonReturn;
        }
        crate::features::window::sheet::alert(&alert, mtm, move |response| {
            if response == NSAlertFirstButtonReturn {
                crate::features::shell::quit_without_asking(mtm);
            }
        });
        false
    }
}

/// Hands the sleeper the "never sleep these sites" list.
fn load_never_sleep(cx: &AppContext) {
    let list = cx
        .settings
        .borrow()
        .value_json("tabs.sleep.never_sites")
        .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
        .unwrap_or_default();
    crate::features::page_area::pages::set_never_sleep(list);
}
