//! The password manager's Mac side (1.3). The pure part (vault, crypto, matching, TOTP, CSV)
//! is the `onyx-passwords` crate; this folder is the glue: the Keychain key store, the Touch ID
//! gate, the isolated page script and its message handler, the save bar, the fill menu, the
//! Passwords page and the lock rules. Plan: `PLAN-1.3.md` (A1-A6 plus its revisions).
//!
//! Phase 0 skeleton: every submodule is an empty stub that a builder fills in. Each builder
//! edits only its own file(s); the settings below are shared and already registered.

pub mod direct_import;
pub mod direct_import_firefox;
pub mod fill_menu;
pub mod gate;
pub mod import_guide;
pub mod keychain;
pub mod lock;
pub mod page;
pub mod save_bar;
pub mod script;
pub mod service;

use std::sync::OnceLock;

use onyx_settings::{Info, Key, Registry as Settings, Tab, Widget};

use crate::context::AppContext;
use crate::features::Feature;

/// Opens the Passwords page (the `ShowPasswords` shortcut action and the command bar command).
pub const SHOW: &str = "passwords.show";
/// Fills the focused login form (the `FillPassword` shortcut action).
pub const FILL: &str = "passwords.fill";
/// Opens the guide for importing passwords from another browser.
pub const IMPORT: &str = "passwords.import";

/// Not zero-sized, so `skip_in_overlay` can tell this feature from the others by address.
pub struct Passwords(#[allow(dead_code, reason = "gives the static its own address")] u8);

pub static FEATURE: Passwords = Passwords(0);

/// Peek and the Little window get no password script or fill in 1.3 (fill only in normal tabs).
pub fn skip_in_overlay(f: &dyn Feature) -> bool {
    std::ptr::addr_eq(f as *const dyn Feature, &FEATURE as *const Passwords)
}

/// How long a Touch ID check covers autofill (`passwords.autofill_auth`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutofillAuth {
    EveryTime,
    FiveMin,
    PerLaunch,
    Never,
}

impl AutofillAuth {
    pub fn from_setting(s: &str) -> AutofillAuth {
        match s {
            "every_time" => AutofillAuth::EveryTime,
            "per_launch" => AutofillAuth::PerLaunch,
            "never" => AutofillAuth::Never,
            _ => AutofillAuth::FiveMin,
        }
    }
}

pub struct Keys {
    pub enabled: Key<bool>,
    pub offer_to_save: Key<bool>,
    pub autofill_auth: Key<String>,
    pub breach_check: Key<bool>,
    pub clear_clipboard_secs: Key<u64>,
    pub never_save_sites: Key<Vec<String>>,
    pub idle_lock_mins: Key<u64>,
    /// False: Onyx's prompts are off while a 1Password or Bitwarden extension is on.
    pub with_other_managers: Key<bool>,
    /// True until the one-time "Bring your passwords into Onyx" card has been shown.
    pub offer_import: Key<bool>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

pub fn keys() -> &'static Keys {
    KEYS.get().expect("password settings are registered before install")
}

/// Every password setting as plain values, read once per use.
#[allow(dead_code, reason = "the builders read these; until then the settings audit reads them here")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub enabled: bool,
    pub offer_to_save: bool,
    pub autofill_auth: AutofillAuth,
    pub breach_check: bool,
    pub clear_clipboard_secs: u64,
    pub never_save_sites: Vec<String>,
    pub idle_lock_mins: u64,
    pub with_other_managers: bool,
}

#[allow(dead_code, reason = "the builders read these; until then the settings audit reads them here")]
impl Prefs {
    pub fn read(s: &Settings) -> Prefs {
        let k = keys();
        Prefs {
            enabled: s.get(&k.enabled),
            offer_to_save: s.get(&k.offer_to_save),
            autofill_auth: AutofillAuth::from_setting(&s.get(&k.autofill_auth)),
            breach_check: s.get(&k.breach_check),
            clear_clipboard_secs: s.get(&k.clear_clipboard_secs),
            never_save_sites: s.get(&k.never_save_sites),
            idle_lock_mins: s.get(&k.idle_lock_mins),
            with_other_managers: s.get(&k.with_other_managers),
        }
    }
}

pub fn register(r: &mut Settings) {
    let k = Keys {
        enabled: r.register("passwords.enabled", true, "Password manager", &["passwords", "logins", "autofill", "keychain"]),
        offer_to_save: r.register("passwords.offer_to_save", true, "Offer to save passwords", &["passwords", "save", "logins", "prompt"]),
        autofill_auth: r.register(
            "passwords.autofill_auth",
            "five_min".to_owned(),
            "Ask for Touch ID before filling",
            &["passwords", "touch id", "autofill", "authentication", "fill"],
        ),
        breach_check: r.register("passwords.breach_check", false, "Check passwords against known breaches", &["passwords", "breach", "leaked", "pwned", "security check"]),
        clear_clipboard_secs: r.register("passwords.clear_clipboard_secs", 60u64, "Clear copied passwords after", &["passwords", "clipboard", "copy", "clear"]),
        never_save_sites: r.register("passwords.never_save_sites", Vec::<String>::new(), "Sites that never save passwords", &["passwords", "never", "exceptions", "sites"]),
        idle_lock_mins: r.register("passwords.idle_lock_mins", 10u64, "Lock passwords after being idle", &["passwords", "lock", "idle", "minutes"]),
        with_other_managers: r.register(
            "passwords.with_other_managers",
            false,
            "Show Onyx's password prompts with 1Password or Bitwarden",
            &["passwords", "1password", "bitwarden", "extension", "prompts"],
        ),
        offer_import: r.register("passwords.offer_import", true, "Offer to import passwords once", &["passwords", "import", "chrome", "safari", "card"]),
    };
    let info = |widget, help| Info { tab: Tab::Privacy, widget, help, applied: true };
    r.describe("passwords.enabled", info(Widget::Switch, "Turns Onyx's built-in password manager on or off. Saved passwords stay in the vault either way."));
    r.describe("passwords.offer_to_save", info(Widget::Switch, "Asks to save a password after you sign in to a site."));
    r.describe(
        "passwords.autofill_auth",
        info(
            Widget::Popup(&[("every_time", "Every time"), ("five_min", "Once every 5 minutes"), ("per_launch", "Once per launch"), ("never", "Never")]),
            "How often Touch ID or your Mac password is asked before Onyx fills a password. With Never, anyone at your unlocked Mac can sign in as you, as in Chrome. This is a screen lock for Onyx; it does not stop other apps running as you from reading the Keychain.",
        ),
    );
    r.describe("passwords.breach_check", info(Widget::Switch, "Checks saved passwords against a list of leaked ones. Only the first five characters of a one-way hash leave your Mac."));
    r.describe("passwords.clear_clipboard_secs", info(Widget::Stepper { min: 10.0, max: 300.0, step: 10.0 }, "Seconds before a copied password is removed from the clipboard, if you have not copied anything else."));
    r.describe("passwords.never_save_sites", Info { tab: Tab::Advanced, widget: Widget::List, help: "Set from the save bar and the Passwords page.", applied: true });
    r.describe("passwords.idle_lock_mins", info(Widget::Stepper { min: 1.0, max: 120.0, step: 1.0 }, "Minutes of no activity before the vault locks. It also locks when the screen locks, the Mac sleeps or the last window closes."));
    r.describe("passwords.with_other_managers", info(Widget::Switch, "When a 1Password or Bitwarden extension is on, Onyx hides its own save bar and fill menu unless this is on."));
    r.describe("passwords.offer_import", Info { tab: Tab::Advanced, widget: Widget::Switch, help: "Shows the \"Bring your passwords into Onyx\" card once, the first time the password manager opens with nothing saved. It turns itself off after it was shown.", applied: true });
    let _ = KEYS.set(k);
}

/// Settings, Privacy: the Passwords row.
fn settings_card(mtm: objc2::MainThreadMarker) -> objc2::rc::Retained<objc2_app_kit::NSView> {
    use crate::features::boosts::fn_target::FnTarget;
    use crate::features::settings_ui::window as sw;
    use objc2_app_kit::NSAccessibility as _;
    use objc2_foundation::NSString;
    thread_local! {
        static TARGET: std::cell::OnceCell<objc2::rc::Retained<FnTarget>> = const { std::cell::OnceCell::new() };
    }
    // SAFETY: a button whose target and action `FnTarget::bind` sets next.
    let button = unsafe { objc2_app_kit::NSButton::buttonWithTitle_target_action(&NSString::from_str("Open Passwords…"), None, None, mtm) };
    button.setAccessibilityLabel(Some(&NSString::from_str("Open Passwords")));
    TARGET.with(|t| {
        let t = t.get_or_init(|| FnTarget::new(mtm));
        t.bind(&button, |_| {
            if let Some(cx) = crate::context::context() {
                let _ = page::show(&cx);
            }
        });
    });
    let row = sw::simple_row(mtm, "Saved passwords", "See, add, import and export your passwords, and check which ones are weak, reused or leaked.", &[&button]);
    sw::titled_card(mtm, "Passwords", &[row])
}

/// True when Onyx's own fill menu and save prompts may act right now: the manager is on and no
/// other manager is installed (unless the setting allows both). Read live at every entry point.
pub fn active(cx: &AppContext) -> bool {
    let prefs = Prefs::read(&cx.settings.borrow());
    allowed(&prefs, other_manager_installed())
}

fn allowed(prefs: &Prefs, other_manager: bool) -> bool {
    prefs.enabled && (prefs.with_other_managers || !other_manager)
}

/// A 1Password or Bitwarden extension is installed.
fn other_manager_installed() -> bool {
    crate::features::extensions::existing()
        .is_some_and(|c| c.installed().iter().any(|i| fill_menu::is_other_manager(&i.id, &i.name)))
}

impl Feature for Passwords {
    fn register_settings(&self, settings: &mut Settings) {
        register(settings);
    }

    fn install(&self, cx: &AppContext) {
        service::install(cx);
        // The Settings window's Privacy tab gets a button that opens the Passwords window.
        crate::features::settings_ui::contribute(Tab::Privacy, Box::new(|cx| settings_card(cx.mtm)));
    }

    fn page_created(&self, cx: &AppContext, tab: uuid::Uuid, page: &onyx_engine_webkit::WebKitPage) {
        if !active(cx) {
            return;
        }
        let hub = std::rc::Rc::new(fill_menu::Hub { private: cx.controller.borrow().is_private() });
        fill_menu::keep_table(tab, script::install(page, tab, hub));
    }

    fn on_launched(&self, cx: &AppContext, _opened_urls: bool) {
        if !crate::features::self_test::instant() {
            import_guide::offer(cx);
        }
    }

    fn on_quit(&self, _cx: &AppContext) {
        page::clear_copied();
    }

    fn on_tab_closed(&self, _cx: &AppContext, tab: uuid::Uuid) {
        fill_menu::forget_tab(tab);
        save_bar::tab_left(tab, None);
    }

    fn on_page_event(&self, _cx: &AppContext, tab: uuid::Uuid, event: &onyx_engine::PageEvent) {
        if let onyx_engine::PageEvent::UrlChanged(u) = event {
            save_bar::tab_left(tab, u.host_str());
        }
        if matches!(event, onyx_engine::PageEvent::LoadStarted) {
            fill_menu::close_for(tab);
        }
    }

    fn on_controller_event(&self, _cx: &AppContext, event: &onyx_browser::Event) {
        if matches!(event, onyx_browser::Event::SelectionChanged { .. }) {
            // Once the controller is done with the change.
            dispatch2::DispatchQueue::main().exec_async(fill_menu::close_if_hidden);
        }
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        match action {
            SHOW => page::show(cx),
            FILL => fill_menu::fill(cx),
            IMPORT => {
                import_guide::show(cx);
                true
            }
            // Entry points check `active` live; nothing else to undo for pages already open.
            "settings.changed:passwords.idle_lock_mins" => {
                service::apply_settings(cx);
                false
            }
            _ => false,
        }
    }

    fn on_window_event(&self, _cx: &AppContext, event: crate::features::WindowEvent) {
        // The last window closing drops the key (this window is still listed while it closes).
        if event == crate::features::WindowEvent::WillClose && crate::features::window::windows().len() <= 1 {
            lock::on_last_window_closed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_register_with_their_defaults() {
        let mut r = Settings::default();
        register(&mut r);
        let p = Prefs::read(&r);
        assert!(p.enabled && p.offer_to_save && !p.breach_check && !p.with_other_managers);
        assert_eq!(p.autofill_auth, AutofillAuth::FiveMin);
        assert_eq!((p.clear_clipboard_secs, p.idle_lock_mins), (60, 10));
        assert!(p.never_save_sites.is_empty());
        for key in [
            "passwords.enabled",
            "passwords.offer_to_save",
            "passwords.autofill_auth",
            "passwords.breach_check",
            "passwords.clear_clipboard_secs",
            "passwords.never_save_sites",
            "passwords.idle_lock_mins",
            "passwords.with_other_managers",
            "passwords.offer_import",
        ] {
            assert!(r.info(key).applied, "{key}");
        }
    }

    #[test]
    fn disabled_or_other_manager_stops_prompts_unless_allowed() {
        let mut r = Settings::default();
        register(&mut r);
        let mut p = Prefs::read(&r);
        assert!(allowed(&p, false));
        assert!(!allowed(&p, true), "other manager installed, setting off");
        p.with_other_managers = true;
        assert!(allowed(&p, true));
        p.enabled = false;
        assert!(!allowed(&p, false) && !allowed(&p, true));
    }

    #[test]
    fn autofill_auth_reads_each_choice() {
        assert_eq!(AutofillAuth::from_setting("every_time"), AutofillAuth::EveryTime);
        assert_eq!(AutofillAuth::from_setting("per_launch"), AutofillAuth::PerLaunch);
        assert_eq!(AutofillAuth::from_setting("junk"), AutofillAuth::FiveMin);
    }
}
