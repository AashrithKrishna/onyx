//! The "Save password?" sheet attached to the window: Save, Never for this site, Not now, with
//! the username and password editable before saving. Also the decision of what to offer (save,
//! update, or nothing) and the 60-second memory of a two-step login's username.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility as _, NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSButton,
    NSColor, NSLayoutAttribute, NSTextAlignment, NSSecureTextField, NSStackView, NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Text, Weight};
use onyx_passwords::origin::{MatchTier, Origin};
use onyx_passwords::vault::Login;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use super::fill_menu::browser_of;
use super::gate::Action;
use super::script::{Frame, SaveCandidate};
use super::service::{self, Status};
use super::{AutofillAuth, keychain, lock};
use crate::context::Typography;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::sheet;

const LABEL_W: f64 = 76.0;
const FIELD_W: f64 = 280.0;
const TOGGLE_W: f64 = 60.0;
const STEP_TTL: Duration = Duration::from_secs(60);

/// What a submitted form should lead to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    Nothing,
    Save,
    /// Replace the password of the saved login with this username.
    Update { username: String },
}

/// `existing` are the saved (username, password) pairs for the exact origin. A change-password
/// form (`old` set) updates the entry whose password is `old`, else the only saved one, else the
/// one with the typed username; otherwise the typed username picks the entry.
pub fn decide(existing: &[(&str, &str)], user: &str, pass: &str, old: Option<&str>) -> Offer {
    let judge = |(u, p): &(&str, &str)| if *p == pass { Offer::Nothing } else { Offer::Update { username: (*u).to_owned() } };
    if let Some(old) = old {
        let hit = existing
            .iter()
            .find(|(_, p)| *p == old)
            .or_else(|| (existing.len() == 1).then(|| &existing[0]))
            .or_else(|| existing.iter().find(|(u, _)| *u == user));
        if let Some(h) = hit {
            return judge(h);
        }
    }
    existing.iter().find(|(u, _)| *u == user).map_or(Offer::Save, judge)
}

pub fn title_for(offer: &Offer, host: &str) -> String {
    match offer {
        Offer::Update { .. } => format!("Update password for {host}?"),
        _ => format!("Save password for {host}?"),
    }
}

/// A test's answer to the sheet.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    /// 0 save or update, 1 never for this site, 2 not now.
    pub button: usize,
    pub username: Option<String>,
    pub password: Option<String>,
}

thread_local! {
    static STEPS: RefCell<HashMap<Uuid, (String, SecretString, Instant)>> = RefCell::default();
    static SHEETS: RefCell<Vec<(String, Retained<NSView>)>> = const { RefCell::new(Vec::new()) };
    static ANSWERS: RefCell<Vec<Answer>> = const { RefCell::new(Vec::new()) };
    static TARGET: RefCell<Option<Retained<FnTarget>>> = const { RefCell::new(None) };
    /// Windows with a save sheet showing: further candidates from their pages are dropped.
    static SHOWING: RefCell<HashSet<u64>> = RefCell::default();
    /// A Touch ID prompt for a save is in flight.
    static AUTH_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Takes the one sheet slot of `window`; false when it is already taken.
fn claim(set: &RefCell<HashSet<u64>>, window: u64) -> bool {
    set.borrow_mut().insert(window)
}

fn testing() -> bool {
    crate::features::self_test::instant()
}

pub fn remember_step(tab: Uuid, origin: &str, username: SecretString) {
    STEPS.with(|s| s.borrow_mut().insert(tab, (origin.to_owned(), username, Instant::now())));
}

fn take_step(tab: Uuid, origin: &str) -> Option<SecretString> {
    let (o, u, at) = STEPS.with(|s| s.borrow_mut().remove(&tab))?;
    (o == origin && at.elapsed() < STEP_TTL).then_some(u)
}

struct Req {
    tab: Uuid,
    origin: Origin,
    user: String,
    pass: SecretString,
    old: Option<SecretString>,
}

/// A form was submitted in `frame`. Never in a private window, never when saving is off or the
/// site is on the never list.
pub fn on_candidate(tab: Uuid, frame: &Frame, private: bool, c: SaveCandidate) {
    if private {
        return;
    }
    let Some(cx) = crate::context::context() else { return };
    let prefs = super::Prefs::read(&cx.settings.borrow());
    if !prefs.enabled || !prefs.offer_to_save {
        return;
    }
    let Ok(origin) = Origin::from_parts(&frame.origin.scheme, &frame.origin.host, frame.origin.port) else { return };
    if prefs.never_save_sites.iter().any(|s| *s == origin.to_string() || *s == origin.host) {
        return;
    }
    let mut user = c.username.expose_secret().to_owned();
    if user.is_empty()
        && let Some(u) = take_step(tab, &frame.origin_string())
    {
        user = u.expose_secret().to_owned();
    }
    start(Req { tab, origin, user, pass: c.password, old: c.old_password });
}

fn start(req: Req) {
    let Some(cx) = crate::context::context() else { return };
    if lock::is_unlocked() {
        let offer = service::with_vault(|v| {
            if v.is_excluded(&req.origin).unwrap_or(false) {
                return Offer::Nothing;
            }
            let found = v.find_by_origin(&req.origin).unwrap_or_default();
            let pairs: Vec<(&str, &str)> =
                found.iter().filter(|(_, t)| *t == MatchTier::Exact).map(|(l, _)| (l.username.as_str(), l.password.expose_secret())).collect();
            decide(&pairs, &req.user, req.pass.expose_secret(), req.old.as_ref().map(|o| o.expose_secret()))
        });
        return match offer {
            Some(o) if o != Offer::Nothing => present(req, o),
            _ => {}
        };
    }
    // Locked: the vault's own exclusions and saved logins can't be read without Touch ID, so
    // the sheet comes first (the settings list was checked in `on_candidate`) and Touch ID
    // is asked only if the person presses Save.
    let path = service::vault_path(&cx.data_dir);
    if let Status::Ready(_) = service::status_with(&path, keychain::store()) {
        present(req, Offer::Save);
    }
}

fn present(req: Req, offer: Offer) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let window = browser_of(req.tab).map_or(0, |(b, _)| b.id);
    if !testing() && !SHOWING.with(|s| claim(s, window)) {
        return;
    }
    let host = req.origin.host.clone();
    let title = title_for(&offer, &host);
    let update = matches!(offer, Offer::Update { .. });
    let username = match &offer {
        Offer::Update { username } => username.clone(),
        _ => req.user.clone(),
    };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&title));
    alert.setInformativeText(&NSString::from_str(if update {
        "The saved password for this account will be replaced."
    } else {
        "Saved in Onyx's encrypted password vault."
    }));
    let icon = browser_of(req.tab)
        .zip(url::Url::parse(&req.origin.to_string()).ok())
        .and_then(|((b, _), u)| b.favicons().image(&u))
        .or_else(|| objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("key.fill"), None));
    if let Some(i) = icon {
        i.setSize(NSSize::new(48.0, 48.0));
        // SAFETY: an image with a size, set on an alert we own.
        unsafe { alert.setIcon(Some(&i)) };
    }
    alert.addButtonWithTitle(&NSString::from_str(if update { "Update" } else { "Save" }));
    alert.addButtonWithTitle(&NSString::from_str("Never for this site"));
    alert.addButtonWithTitle(&NSString::from_str("Not now"));

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(8.0);
    let field = |value: &str, a11y: &str| -> Retained<NSTextField> {
        let f = NSTextField::textFieldWithString(&NSString::from_str(value), mtm);
        f.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
        f.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
        f.widthAnchor().constraintEqualToConstant(FIELD_W).setActive(true);
        f
    };
    let user_field = field(&username, "Username");
    user_field.setEditable(!update);
    user_field.setPlaceholderString(Some(&NSString::from_str("Username")));
    let secure = NSSecureTextField::new(mtm);
    secure.setStringValue(&NSString::from_str(req.pass.expose_secret()));
    secure.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    secure.setAccessibilityLabel(Some(&NSString::from_str("Password")));
    secure.widthAnchor().constraintEqualToConstant(FIELD_W - TOGGLE_W - 8.0).setActive(true);
    let plain = field(req.pass.expose_secret(), "Password, shown");
    plain.widthAnchor().constraintEqualToConstant(FIELD_W - TOGGLE_W - 8.0).setActive(true);
    plain.setHidden(true);
    // SAFETY: a button with no target or action yet; `FnTarget::bind` sets them.
    let toggle = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Show"), None, None, mtm) };
    toggle.setAccessibilityLabel(Some(&NSString::from_str("Show or hide the password")));
    toggle.widthAnchor().constraintEqualToConstant(TOGGLE_W).setActive(true);
    let row = NSStackView::new(mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setSpacing(8.0);
    row.addArrangedSubview(&secure);
    row.addArrangedSubview(&plain);
    row.addArrangedSubview(&toggle);
    let labelled = |name: &str, body: &NSView| {
        let l = NSTextField::labelWithString(&NSString::from_str(name), mtm);
        l.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
        l.setTextColor(Some(&NSColor::secondaryLabelColor()));
        l.setAlignment(NSTextAlignment::Right);
        l.widthAnchor().constraintEqualToConstant(LABEL_W).setActive(true);
        let r = NSStackView::new(mtm);
        r.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        r.setAlignment(NSLayoutAttribute::CenterY);
        r.setSpacing(8.0);
        r.addArrangedSubview(&l);
        r.addArrangedSubview(body);
        r
    };
    stack.addArrangedSubview(&labelled("User name", &user_field));
    stack.addArrangedSubview(&labelled("Password", &row));
    let fit = stack.fittingSize();
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(LABEL_W + 8.0 + FIELD_W, fit.height)));
    alert.setAccessoryView(Some(&stack));
    {
        let (secure, plain) = (secure.clone(), plain.clone());
        TARGET.with(|t| {
            let t = t.borrow_mut().get_or_insert_with(|| FnTarget::new(mtm)).clone();
            t.bind(&toggle, move |b| {
                let show = secure.isHidden();
                if show {
                    secure.setHidden(false);
                    plain.setHidden(true);
                    secure.setStringValue(&plain.stringValue());
                } else {
                    plain.setStringValue(&secure.stringValue());
                    plain.setHidden(false);
                    secure.setHidden(true);
                }
                if let Some(b) = b.downcast_ref::<NSButton>() {
                    b.setTitle(&NSString::from_str(if show { "Show" } else { "Hide" }));
                }
            });
        });
    }

    let origin = req.origin.clone();
    let tab = req.tab;
    let finish = move |button: usize, user: String, pass: String| match button {
        0 => save(tab, &origin, &user, &pass, update),
        1 => never(&origin),
        _ => {}
    };
    if testing() {
        SHEETS.with(|s| s.borrow_mut().push((title, Retained::into_super(stack.clone()))));
        let a = ANSWERS.with(|a| {
            let mut a = a.borrow_mut();
            (!a.is_empty()).then(|| a.remove(0))
        });
        if let Some(a) = a {
            finish(a.button, a.username.unwrap_or(username), a.password.unwrap_or_else(|| req.pass.expose_secret().to_owned()));
        }
        return;
    }
    sheet::alert(&alert, mtm, move |r| {
        SHOWING.with(|s| s.borrow_mut().remove(&window));
        let button = if r == NSAlertFirstButtonReturn {
            0
        } else if r == NSAlertSecondButtonReturn {
            1
        } else {
            2
        };
        let pass = if secure.isHidden() { plain.stringValue() } else { secure.stringValue() };
        finish(button, user_field.stringValue().to_string(), pass.to_string());
    });
}

fn save(tab: Uuid, origin: &Origin, user: &str, pass: &str, update: bool) {
    if pass.is_empty() {
        return;
    }
    let login = Login::new(&origin.to_string(), user, pass);
    let excluded = origin.clone();
    let done = move || {
        if service::with_vault(|v| v.is_excluded(&excluded).unwrap_or(false)) == Some(true) {
            return;
        }
        let res = service::save_login(&login);
        if let (Some(Ok(was_update)), Some((b, _))) = (res, browser_of(tab)) {
            b.toast(if was_update || update { "Password updated" } else { "Password saved" });
        }
    };
    if lock::is_unlocked() {
        return done();
    }
    let Some(cx) = crate::context::context() else { return };
    let mode = AutofillAuth::from_setting(&cx.settings.borrow().get(&super::keys().autofill_auth));
    if AUTH_BUSY.with(|b| b.replace(true)) {
        return;
    }
    service::ensure_unlocked(Action::Fill, mode, move |ok| {
        AUTH_BUSY.with(|b| b.set(false));
        if ok {
            done();
        }
    });
}

/// "Never for this site": in the vault when it is open, and always in the settings list so
/// the locked vault's sheet is skipped without Touch ID (the Passwords page shows both).
fn never(origin: &Origin) {
    let _ = service::add_exclusion(origin);
    if let Some(cx) = crate::context::context() {
        let k = &super::keys().never_save_sites;
        let mut list = cx.settings.borrow().get(k);
        let o = origin.to_string();
        if !list.contains(&o) {
            list.push(o);
            cx.settings.borrow_mut().set(k, list);
        }
    }
}

// ---- self-test hooks ---------------------------------------------------------------------

pub fn test_answers(a: Vec<Answer>) {
    ANSWERS.with(|v| *v.borrow_mut() = a);
}

pub fn test_sheets() -> Vec<(String, Retained<NSView>)> {
    SHEETS.with(|s| s.borrow().clone())
}

/// A save candidate as the page would report it (for the private-window check).
pub fn test_candidate(tab: Uuid, frame: &Frame, private: bool, user: &str, pass: &str) {
    let c = SaveCandidate { username: SecretString::from(user.to_owned()), password: SecretString::from(pass.to_owned()), old_password: None };
    on_candidate(tab, frame, private, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_username_is_saved_a_changed_password_is_updated_the_same_one_is_ignored() {
        let saved = [("ann", "pw-a"), ("bob", "pw-b")];
        assert_eq!(decide(&saved, "cy", "pw-c", None), Offer::Save);
        assert_eq!(decide(&saved, "ann", "pw-new", None), Offer::Update { username: "ann".into() });
        assert_eq!(decide(&saved, "ann", "pw-a", None), Offer::Nothing);
        assert_eq!(decide(&[], "ann", "pw-a", None), Offer::Save);
    }

    #[test]
    fn a_change_password_form_updates_the_entry_with_the_old_password() {
        let saved = [("ann", "pw-a"), ("bob", "pw-b")];
        assert_eq!(decide(&saved, "", "pw-new", Some("pw-b")), Offer::Update { username: "bob".into() });
        // No match by old password, one account: that one.
        assert_eq!(decide(&[("ann", "pw-a")], "", "pw-new", Some("zzz")), Offer::Update { username: "ann".into() });
        // Two accounts, no old match, a typed username: that one.
        assert_eq!(decide(&saved, "bob", "pw-new", Some("zzz")), Offer::Update { username: "bob".into() });
        // Nothing to match: a new save.
        assert_eq!(decide(&saved, "", "pw-new", Some("zzz")), Offer::Save);
    }

    #[test]
    fn a_two_step_username_is_kept_for_the_same_tab_and_site_once() {
        let t = Uuid::new_v4();
        remember_step(t, "https://a.test", SecretString::from("ann".to_owned()));
        assert!(take_step(t, "https://b.test").is_none(), "another site");
        remember_step(t, "https://a.test", SecretString::from("ann".to_owned()));
        assert_eq!(take_step(t, "https://a.test").unwrap().expose_secret(), "ann");
        assert!(take_step(t, "https://a.test").is_none(), "used once");
    }

    #[test]
    fn a_window_shows_one_save_sheet_at_a_time() {
        let set = RefCell::default();
        assert!(claim(&set, 1));
        assert!(!claim(&set, 1), "second candidate from the same window is dropped");
        assert!(claim(&set, 2));
        set.borrow_mut().remove(&1);
        assert!(claim(&set, 1));
    }

    #[test]
    fn titles_say_save_or_update() {
        assert_eq!(title_for(&Offer::Save, "a.test"), "Save password for a.test?");
        assert_eq!(title_for(&Offer::Update { username: "x".into() }, "a.test"), "Update password for a.test?");
    }
}
