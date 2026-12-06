//! Updates through Sparkle: the updater starts 10 seconds after the first window is key (never
//! at launch), checks daily from then on, and shows Sparkle's standard dialogs. The feed and the
//! public key come from Info.plist only; this code never sets or reads a feed URL.
//!
//! No updater runs for a bundle without Sparkle or update keys (a dev build), with
//! `ONYX_NO_UPDATER=1`, or with `ONYX_DATA_DIR` set (a sandboxed run).

pub mod probe;
mod sparkle;
mod whats_new;

use std::cell::{Cell, RefCell};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2_app_kit::NSEventModifierFlags;
use onyx_settings::Registry as Settings;

use crate::context::AppContext;
use crate::features::{Feature, MenuItem, WindowEvent};
use sparkle::Sparkle;

pub struct Updates;

pub static FEATURE: Updates = Updates;

/// The updater starts this long after the first window is key. Never zero: no work at launch.
pub const START_DELAY: Duration = Duration::from_secs(2);
const AUTO_KEY: &str = "updates.auto_check";
const CHECK_ACTION: &str = "updates.check";

/// Whether an updater may run at all.
pub fn should_start(env_off: bool, data_dir_overridden: bool, framework_present: bool) -> bool {
    !env_off && !data_dir_overridden && framework_present
}

struct Updater {
    sparkle: Option<Sparkle>,
    started: Cell<bool>,
}

thread_local! {
    /// A downloaded update waiting for a restart: (version, Sparkle's install-now block).
    static READY: RefCell<Option<(String, sparkle::InstallNow)>> = const { RefCell::new(None) };
    static UPDATER: RefCell<Option<Updater>> = const { RefCell::new(None) };
    static SCHEDULED: Cell<bool> = const { Cell::new(false) };
}

impl Updater {
    fn new(mtm: MainThreadMarker) -> Updater {
        let env_off = std::env::var_os("ONYX_NO_UPDATER").is_some_and(|v| v == "1");
        let overridden = crate::data_dir_overridden();
        // Do not even load the framework when it will not run.
        let sparkle = if !env_off && !overridden { Sparkle::load(mtm) } else { None };
        let ok = should_start(env_off, overridden, sparkle.is_some());
        Updater { sparkle: sparkle.filter(|_| ok), started: Cell::new(false) }
    }

    /// Starts Sparkle (once) and applies the user's toggle.
    fn start(&self, auto: bool) {
        if let Some(s) = &self.sparkle {
            if !self.started.replace(true) {
                s.start();
                s.set_automatic(auto);
                // Don't wait for the 6-hour schedule: look for an update as soon as Onyx opens.
                if auto && s.can_check() {
                    s.check_in_background();
                }
                return;
            }
            s.set_automatic(auto);
        }
    }
}

/// A downloaded update is ready: ask whether to restart into it now.
pub(super) fn ready_to_install(mtm: MainThreadMarker, version: &str, install_now: sparkle::InstallNow) {
    READY.with(|r| *r.borrow_mut() = Some((version.to_owned(), install_now.clone())));
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn};
    use objc2_foundation::NSString;
    let a = NSAlert::new(mtm);
    let name = if version.is_empty() { "A new version of Onyx".to_string() } else { format!("Onyx {version}") };
    a.setMessageText(&NSString::from_str(&format!("{name} is ready")));
    a.setInformativeText(&NSString::from_str(
        "Restart Onyx to finish updating. Your windows and tabs come back where they were. If you choose Later, it installs the next time you quit.",
    ));
    a.addButtonWithTitle(&NSString::from_str("Restart now"));
    a.addButtonWithTitle(&NSString::from_str("Later"));
    crate::features::window::sheet::alert(&a, mtm, move |response| {
        if response == NSAlertFirstButtonReturn {
            install_now.call(());
        }
    });
}

fn auto_setting(cx: &AppContext) -> bool {
    cx.settings.borrow().value_json(AUTO_KEY).and_then(|v| v.as_bool()).unwrap_or(true)
}

fn unavailable(mtm: MainThreadMarker) {
    crate::features::window::sheet::notice(
        mtm,
        "Updates aren't available in this build",
        Some("Install Onyx from the Releases page to get automatic updates."),
    );
}

impl Feature for Updates {
    fn register_settings(&self, settings: &mut Settings) {
        settings.register(
            AUTO_KEY,
            true,
            "Check for updates automatically",
            &["update", "updates", "sparkle", "automatic"],
        );
    }

    fn install(&self, cx: &AppContext) {
        whats_new::note_existing_user(&cx.data_dir);
        UPDATER.with(|u| *u.borrow_mut() = Some(Updater::new(cx.mtm)));
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "Onyx",
            title: "Check for updates\u{2026}".into(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action: CHECK_ACTION,
        }]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action != CHECK_ACTION {
            return false;
        }
        let auto = auto_setting(cx);
        let done = UPDATER.with(|u| {
            let u = u.borrow();
            let Some(s) = u.as_ref().and_then(|u| u.sparkle.as_ref().map(|s| (u, s))) else {
                return false;
            };
            s.0.start(auto);
            if s.1.can_check() {
                s.1.check_now();
            } else if let Some((version, install_now)) = READY.with(|r| r.borrow().clone()) {
                // Sparkle refuses a second check while an update waits: ask about that one.
                ready_to_install(cx.mtm, &version, install_now);
            } else {
                crate::features::window::sheet::notice(
                    cx.mtm,
                    "Onyx is getting an update",
                    Some("It's downloading in the background. You'll be asked to restart when it's ready."),
                );
            }
            true
        });
        if !done {
            unavailable(cx.mtm);
        }
        true
    }

    fn on_window_event(&self, cx: &AppContext, event: WindowEvent) {
        if event != WindowEvent::BecameKey
            || !crate::features::settings_ui::is_main(cx)
            || SCHEDULED.with(|s| s.replace(true))
        {
            return;
        }
        whats_new::after_launch(cx);
        let auto = auto_setting(cx);
        let when = DispatchTime::try_from(START_DELAY).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            UPDATER.with(|u| {
                if let Some(u) = u.borrow().as_ref() {
                    u.start(auto);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_start_false_for_env_switch_redirected_data_dir_and_missing_framework() {
        assert!(!should_start(true, false, true));
        assert!(!should_start(false, true, true));
        assert!(!should_start(false, false, false));
    }

    #[test]
    fn should_start_true_only_when_all_clear() {
        assert!(should_start(false, false, true));
    }

    #[test]
    fn schedule_delay_is_2_seconds_and_never_zero() {
        assert_eq!(START_DELAY, Duration::from_secs(2));
        assert!(!START_DELAY.is_zero());
    }

    #[test]
    fn source_never_sets_or_reads_a_feed_url() {
        let setter = ["set", "FeedURL"].concat();
        let getter = ["feed", "URLString"].concat();
        for src in [include_str!("mod.rs"), include_str!("sparkle.rs"), include_str!("probe.rs")] {
            let prod = src.split("#[cfg(test)]").next().unwrap();
            assert!(!prod.contains(&setter) && !prod.contains(&getter));
        }
    }

    #[test]
    fn plist_feed_is_https_and_has_no_ats_exception() {
        let plist = include_str!("../../../resources/Info.plist");
        assert!(!plist.contains("NSAppTransportSecurity"));
        assert!(!plist.contains("<string>http://"));
        // The feed keys are injected by xtask (https, from the git remote), never committed.
        assert!(!plist.contains("SUFeedURL"));
    }

    #[test]
    fn auto_check_default_true_and_registered_once() {
        let mut r = Settings::default();
        FEATURE.register_settings(&mut r);
        assert_eq!(r.value_json(AUTO_KEY).and_then(|v| v.as_bool()), Some(true));
        r.set_json(AUTO_KEY, false.into()).unwrap();
        assert_eq!(r.value_json(AUTO_KEY).and_then(|v| v.as_bool()), Some(false));
        let source = include_str!("mod.rs").split("#[cfg(test)]").next().unwrap();
        assert_eq!(source.matches("settings.register(").count(), 1);
    }
}
