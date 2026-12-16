//! The Chrome-style "Save password?" bubble: a small popover on the address bar's leading edge
//! with the site icon, the user name (editable), the password (masked, with a show toggle), and
//! Save / Never. It does not block the page, goes away after 20 seconds or when the tab leaves
//! the site, and says "Update password?" when a saved login changed. Also the decision of what to
//! offer (save, update, or nothing) and the 60-second memory of a two-step login's username.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility as _, NSButton, NSColor, NSImage, NSImageView, NSLayoutAttribute, NSPopover, NSPopoverBehavior,
    NSSecureTextField, NSStackView, NSTextField, NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSRectEdge, NSSize, NSString};
use onyx_core::fonts::{Text, Weight};
use onyx_passwords::origin::{MatchTier, Origin};
use onyx_passwords::vault::Login;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use super::fill_menu::browser_of;
use super::gate::Action;
use super::script::{Frame, SaveCandidate};
use super::service::{self, Status};
use super::{AutofillAuth, keychain};
use crate::context::Typography;
use crate::features::boosts::fn_target::FnTarget;

/// The bubble's width, and the room inside its padding.
const BUBBLE_W: f64 = 300.0;
const PAD: f64 = 16.0;
const INNER_W: f64 = BUBBLE_W - 2.0 * PAD;
const TOGGLE_W: f64 = 24.0;
/// Seconds before the bubble goes away on its own (it waits while the person is typing in it).
const TTL_SECS: u64 = 20;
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
    // The page never showed whose password it is: the one it already is, or the only saved login.
    if user.is_empty() && existing.iter().any(|(_, p)| *p == pass) {
        return Offer::Nothing;
    }
    let only = (user.is_empty() && existing.len() == 1).then(|| &existing[0]);
    existing.iter().find(|(u, _)| *u == user).or(only).map_or(Offer::Save, judge)
}

pub fn title_for(offer: &Offer) -> &'static str {
    match offer {
        Offer::Update { .. } => "Update password?",
        _ => "Save password?",
    }
}

/// A test's answer to the bubble.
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
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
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
    let Ok(origin) = Origin::from_parts(&frame.origin.scheme, &frame.origin.host, frame.origin.port) else { return };
    // A sign-in was submitted here, whether or not a save is offered: don't record reading it.
    crate::features::command_bar::note_signed_in(&origin);
    if !prefs.enabled || !prefs.offer_to_save {
        return;
    }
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
    // Locked or not: an unchanged password asks nothing, a changed one asks to update.
    {
        let offer = service::peek(|v| {
            if v.is_excluded(&req.origin).unwrap_or(false) {
                return Offer::Nothing;
            }
            let found = v.find_by_origin(&req.origin).unwrap_or_default();
            let pairs: Vec<(&str, &str)> =
                found.iter().filter(|(_, t)| *t == MatchTier::Exact).map(|(l, _)| (l.username.as_str(), l.password.expose_secret())).collect();
            decide(&pairs, &req.user, req.pass.expose_secret(), req.old.as_ref().map(|o| o.expose_secret()))
        });
        match offer {
            Some(Offer::Nothing) => return,
            Some(o) => return present(req, o),
            None => {}
        }
    }
    // No vault yet, or its key is missing: Save sets it up or asks for the recovery code.
    let path = service::vault_path(&cx.data_dir);
    if let Status::Ready(_) = service::status_with(&path, keychain::store()) {
        present(req, Offer::Save);
    }
}

/// The bubble now on screen (one per window; the popover is gone when this is None).
struct Open {
    popover: Retained<NSPopover>,
    tab: Uuid,
    window: u64,
    host: String,
    at: Instant,
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Closes the bubble (and frees its window's slot).
fn dismiss() {
    if let Some(o) = OPEN.with(|o| o.borrow_mut().take()) {
        o.popover.close();
        SHOWING.with(|s| s.borrow_mut().remove(&o.window));
    }
}

/// The tab went to another site or closed: its bubble no longer applies. The sign-in's own
/// redirects in the first seconds don't count.
pub fn tab_left(tab: Uuid, now_host: Option<&str>) {
    let gone = |o: &Open| o.tab == tab && now_host.is_none_or(|h| h != o.host && o.at.elapsed() > Duration::from_secs(3));
    if OPEN.with(|o| o.borrow().as_ref().is_some_and(gone)) {
        dismiss();
    }
}

fn arm_timeout(gen_: u64) {
    use dispatch2::{DispatchQueue, DispatchTime};
    if let Ok(when) = DispatchTime::try_from(Duration::from_secs(TTL_SECS)) {
        let _ = DispatchQueue::main().after(when, move || {
            if GENERATION.load(std::sync::atomic::Ordering::SeqCst) != gen_ {
                return;
            }
            // Typing in the bubble: wait another round.
            let busy = OPEN.with(|o| o.borrow().as_ref().and_then(|o| o.popover.contentViewController()).and_then(|c| c.view().window()).is_some_and(|w| w.isKeyWindow()));
            if busy { arm_timeout(gen_) } else { dismiss() }
        });
    }
}

fn symbol(name: &str, a11y: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(a11y)))
}

fn label(mtm: MainThreadMarker, text: &str, role: Text, weight: Weight, secondary: bool) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(role, weight)));
    if secondary {
        l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    l
}

/// The bubble's contents: (view, user field, password-in-use getter parts, buttons).
struct Built {
    view: Retained<NSStackView>,
    user: Retained<NSTextField>,
    secure: Retained<NSSecureTextField>,
    plain: Retained<NSTextField>,
    toggle: Retained<NSButton>,
    never: Retained<NSButton>,
    save: Retained<NSButton>,
    close: Retained<NSButton>,
}

fn build(mtm: MainThreadMarker, icon: Option<Retained<NSImage>>, host: &str, update: bool, username: &str, pass: &str) -> Built {
    let vstack = |spacing: f64| {
        let s = NSStackView::new(mtm);
        s.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        s.setAlignment(NSLayoutAttribute::Leading);
        s.setSpacing(spacing);
        s
    };
    let hstack = |spacing: f64| {
        let s = NSStackView::new(mtm);
        s.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        s.setAlignment(NSLayoutAttribute::CenterY);
        s.setSpacing(spacing);
        s
    };
    let spacer = || {
        let v = NSView::new(mtm);
        v.setContentHuggingPriority_forOrientation(1.0, objc2_app_kit::NSLayoutConstraintOrientation::Horizontal);
        v
    };
    let row_w = |v: &NSView| v.widthAnchor().constraintEqualToConstant(INNER_W).setActive(true);

    // Header: site icon, title with the site under it, close.
    let image = NSImageView::new(mtm);
    image.setImage(icon.as_deref().or(symbol("key.fill", "Password").as_deref()));
    image.setAccessibilityElement(false);
    image.widthAnchor().constraintEqualToConstant(24.0).setActive(true);
    image.heightAnchor().constraintEqualToConstant(24.0).setActive(true);
    let titles = vstack(0.0);
    let title = label(mtm, title_for(&if update { Offer::Update { username: String::new() } } else { Offer::Save }), Text::Heading, Weight::Semibold, false);
    titles.addArrangedSubview(&title);
    titles.addArrangedSubview(&label(mtm, host, Text::Caption, Weight::Regular, true));
    // SAFETY: no target or action yet; `FnTarget::bind` sets them.
    let close = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(""), None, None, mtm) };
    close.setImage(symbol("xmark", "Close").as_deref());
    close.setBordered(false);
    close.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    close.setAccessibilityLabel(Some(&NSString::from_str("Close without saving")));
    let header = hstack(10.0);
    for v in [&*image as &NSView, &titles, &spacer(), &close] {
        header.addArrangedSubview(v);
    }

    let user = NSTextField::textFieldWithString(&NSString::from_str(username), mtm);
    user.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    user.setPlaceholderString(Some(&NSString::from_str("Username")));
    user.setAccessibilityLabel(Some(&NSString::from_str("Username")));
    user.setEditable(!update);
    let field_w = INNER_W - TOGGLE_W - 6.0;
    let secure = NSSecureTextField::new(mtm);
    secure.setStringValue(&NSString::from_str(pass));
    secure.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    secure.setPlaceholderString(Some(&NSString::from_str("Password")));
    secure.setAccessibilityLabel(Some(&NSString::from_str("Password")));
    let plain = NSTextField::textFieldWithString(&NSString::from_str(pass), mtm);
    plain.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    plain.setAccessibilityLabel(Some(&NSString::from_str("Password, shown")));
    plain.setHidden(true);
    for f in [&*secure as &NSView, &plain] {
        f.widthAnchor().constraintEqualToConstant(field_w).setActive(true);
    }
    // SAFETY: as above.
    let toggle = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(""), None, None, mtm) };
    toggle.setImage(symbol("eye", "Show password").as_deref());
    toggle.setBordered(false);
    toggle.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    toggle.setAccessibilityLabel(Some(&NSString::from_str("Show or hide the password")));
    toggle.widthAnchor().constraintEqualToConstant(TOGGLE_W).setActive(true);
    let pass_row = hstack(6.0);
    for v in [&*secure as &NSView, &plain, &toggle] {
        pass_row.addArrangedSubview(v);
    }

    // SAFETY: as above.
    let never = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Never"), None, None, mtm) };
    never.setAccessibilityLabel(Some(&NSString::from_str("Never save passwords for this site")));
    // SAFETY: as above.
    let save = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(if update { "Update" } else { "Save" }), None, None, mtm) };
    save.setKeyEquivalent(&NSString::from_str("\r"));
    save.setBezelColor(Some(&NSColor::controlAccentColor()));
    let footer = hstack(8.0);
    for v in [&*spacer() as &NSView, &never, &save] {
        footer.addArrangedSubview(v);
    }

    let view = vstack(12.0);
    view.setEdgeInsets(NSEdgeInsets { top: PAD, left: PAD, bottom: PAD, right: PAD });
    for v in [&*header as &NSView, &user, &pass_row, &footer] {
        view.addArrangedSubview(v);
        row_w(v);
    }
    view.setFrameSize(NSSize::new(BUBBLE_W, view.fittingSize().height));
    Built { view, user, secure, plain, toggle, never, save, close }
}

fn present(req: Req, offer: Offer) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let browser = browser_of(req.tab).map(|(b, _)| b);
    let window = browser.as_ref().map_or(0, |b| b.id);
    if !testing() && !SHOWING.with(|s| claim(s, window)) {
        return;
    }
    let host = req.origin.host.clone();
    let title = title_for(&offer).to_owned();
    let update = matches!(offer, Offer::Update { .. });
    let username = match &offer {
        Offer::Update { username } => username.clone(),
        _ => req.user.clone(),
    };
    let icon = browser
        .as_ref()
        .zip(url::Url::parse(&req.origin.to_string()).ok())
        .and_then(|(b, u)| b.favicons().image(&u));
    let ui = build(mtm, icon, &host, update, &username, req.pass.expose_secret());
    {
        let (secure, plain) = (ui.secure.clone(), ui.plain.clone());
        TARGET.with(|t| {
            let t = t.borrow_mut().get_or_insert_with(|| FnTarget::new(mtm)).clone();
            t.reset();
            t.bind(&ui.toggle, move |b| {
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
                    b.setImage(symbol(if show { "eye" } else { "eye.slash" }, "Show password").as_deref());
                }
            });
            let origin = req.origin.clone();
            let tab = req.tab;
            let finish = {
                let (user, secure, plain) = (ui.user.clone(), ui.secure.clone(), ui.plain.clone());
                move |button: usize| {
                    let pass = if secure.isHidden() { plain.stringValue() } else { secure.stringValue() };
                    let user = user.stringValue().to_string();
                    dismiss();
                    match button {
                        0 => save(tab, &origin, &user, &pass.to_string(), update),
                        1 => never(&origin),
                        _ => {}
                    }
                }
            };
            let (f0, f1, f2) = (finish.clone(), finish.clone(), finish);
            t.bind(&ui.save, move |_| f0(0));
            t.bind(&ui.never, move |_| f1(1));
            t.bind(&ui.close, move |_| f2(2));
        });
    }

    if testing() {
        let (pass, user) = (req.pass.expose_secret().to_owned(), username);
        SHEETS.with(|s| s.borrow_mut().push((title, Retained::into_super(ui.view.clone()))));
        let a = ANSWERS.with(|a| {
            let mut a = a.borrow_mut();
            (!a.is_empty()).then(|| a.remove(0))
        });
        if let Some(a) = a {
            let (user, pass) = (a.username.unwrap_or(user), a.password.unwrap_or(pass));
            match a.button {
                0 => save(req.tab, &req.origin, &user, &pass, update),
                1 => never(&req.origin),
                _ => {}
            }
        }
        return;
    }
    let Some(b) = browser else { return };
    let controller = NSViewController::new(mtm);
    controller.setView(&ui.view);
    let popover = NSPopover::new(mtm);
    // The page stays usable: only Save, Never, the close button, the timer or leaving the site closes it.
    popover.setBehavior(NSPopoverBehavior::ApplicationDefined);
    popover.setContentViewController(Some(&controller));
    let field = b.field.bounds();
    let at = NSRect::new(NSPoint::new(field.origin.x, field.origin.y), NSSize::new(24.0, field.size.height));
    popover.showRelativeToRect_ofView_preferredEdge(at, &b.field, NSRectEdge::MaxY);
    if let Some(w) = ui.view.window() {
        w.makeFirstResponder(Some(&ui.save));
    }
    OPEN.with(|o| *o.borrow_mut() = Some(Open { popover, tab: req.tab, window, host, at: Instant::now() }));
    arm_timeout(GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1);
}

fn save(tab: Uuid, origin: &Origin, user: &str, pass: &str, update: bool) {
    if pass.is_empty() {
        return;
    }
    let login = Login::new(&origin.to_string(), user, pass);
    let excluded = origin.clone();
    let done = move || {
        if service::peek(|v| v.is_excluded(&excluded).unwrap_or(false)) == Some(true) {
            return;
        }
        let res = service::save_login(&login);
        if let (Some(Ok(was_update)), Some((b, _))) = (res, browser_of(tab)) {
            b.toast(if was_update || update { "Password updated" } else { "Password saved" });
        }
    };
    // Keeping a password shows nobody anything: no Touch ID.
    if service::peek(|_| ()).is_some() {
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
        // No username on the page: the only saved login is meant, unless nothing changed.
        assert_eq!(decide(&[("ann", "pw-a")], "", "pw-new", None), Offer::Update { username: "ann".into() });
        assert_eq!(decide(&saved, "", "pw-a", None), Offer::Nothing);
        assert_eq!(decide(&saved, "", "pw-new", None), Offer::Save);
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
        assert_eq!(title_for(&Offer::Save), "Save password?");
        assert_eq!(title_for(&Offer::Update { username: "x".into() }), "Update password?");
    }
}
