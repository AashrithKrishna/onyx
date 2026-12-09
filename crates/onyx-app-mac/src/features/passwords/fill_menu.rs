//! The inline fill menu (an AppKit popover anchored to the field's rect) and the fill action:
//! fills only on a real user action, only into a frame whose security origin matches. Also the
//! page hook (`Hub`) that receives everything the page script reports and shares it with the
//! save bar.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility as _, NSAlert, NSAlertFirstButtonReturn, NSButton, NSColor, NSLayoutAttribute, NSPopover,
    NSPopoverBehavior, NSStackView, NSTextAlignment, NSTextField, NSUserInterfaceLayoutOrientation, NSView,
    NSViewController,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSRectEdge, NSSize, NSString};
use onyx_core::fonts::{Text, Weight};
use onyx_engine_webkit::{JsArg, TweakScripts, WebKitPage};
use onyx_passwords::origin::{MatchTier, Origin};
use onyx_passwords::vault::{KeyState, Login};
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;
use zeroize::Zeroize;

use super::gate::Action;
use super::script::{self, Callbacks, FieldKind, FillOutcome, Frame, FormInfo, FormKind, Rect, SaveCandidate};
use super::service::{self, Status};
use super::{AutofillAuth, keychain, lock};
use crate::context::{AppContext, Typography};
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::{self, Browser, sheet};

const FILL_NEW_JS: &str = include_str!("../../../resources/passwords/fill_new.js");
const MENU_WIDTH: f64 = 300.0;

/// What the page script's callbacks do in one tab.
pub struct Hub {
    /// A private window fills but never saves.
    pub private: bool,
}

impl Callbacks for Hub {
    fn form_present(&self, tab: Uuid, frame: &Frame, forms: &[FormInfo]) {
        record(tab, frame, forms);
    }
    fn fill_menu_wanted(&self, tab: Uuid, frame: &Frame, field: FieldKind, rect: Rect) {
        TABS.with(|t| t.borrow_mut().entry(tab).or_default().last = Some((frame.clone(), field)));
        open(tab, frame.clone(), field, Some(rect));
    }
    fn save_candidate(&self, tab: Uuid, frame: &Frame, c: SaveCandidate) {
        super::save_bar::on_candidate(tab, frame, self.private, c);
    }
    fn username_step(&self, tab: Uuid, frame: &Frame, username: SecretString) {
        super::save_bar::remember_step(tab, &frame.origin_string(), username);
    }
}

#[derive(Default)]
struct TabState {
    /// The nonce of the main frame these entries belong to (a new one is a new document).
    main: Option<String>,
    frames: Vec<(Frame, Vec<FormInfo>)>,
    last: Option<(Frame, FieldKind)>,
}

/// One row of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Header(String),
    Login(Uuid, String),
    Generate,
    Unlock,
}

struct Open {
    popover: Retained<NSPopover>,
    view: Retained<NSView>,
    _target: Retained<FnTarget>,
    actions: Vec<(String, Rc<dyn Fn()>)>,
}

thread_local! {
    static TABS: RefCell<HashMap<Uuid, TabState>> = RefCell::default();
    static TABLES: RefCell<HashMap<Uuid, TweakScripts>> = RefCell::default();
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static CONFIRMS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    static ASKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn testing() -> bool {
    crate::features::self_test::instant()
}

pub fn keep_table(tab: Uuid, table: TweakScripts) {
    TABLES.with(|t| t.borrow_mut().insert(tab, table));
}

pub fn forget_tab(tab: Uuid) {
    TABLES.with(|t| t.borrow_mut().remove(&tab));
    TABS.with(|t| t.borrow_mut().remove(&tab));
}

fn record(tab: Uuid, frame: &Frame, forms: &[FormInfo]) {
    TABS.with(|t| {
        let mut t = t.borrow_mut();
        let s = t.entry(tab).or_default();
        if frame.origin.is_main_frame && s.main.as_deref() != Some(&frame.nonce) {
            *s = TabState { main: Some(frame.nonce.clone()), ..TabState::default() };
        }
        s.frames.retain(|(f, _)| f.nonce != frame.nonce);
        if !forms.is_empty() {
            s.frames.push((frame.clone(), forms.to_vec()));
        }
        if s.frames.len() > 8 {
            s.frames.remove(0);
        }
    });
}

/// The window and page that hold `tab`.
pub(super) fn browser_of(tab: Uuid) -> Option<(Rc<Browser>, Rc<WebKitPage>)> {
    window::windows().into_iter().find_map(|b| {
        let p = b.pages.borrow().get(tab)?;
        Some((b, p))
    })
}

/// The rows for a page's logins: this site's first, then "Other logins for <domain>", then the
/// strong-password row on a new-password field. Empty means no menu.
pub fn build_items(found: &[(Login, MatchTier)], origin: &str, domain: Option<&str>, field: FieldKind, can_generate: bool) -> Vec<Item> {
    let label = |l: &Login| {
        let u = if l.username.is_empty() { "No username" } else { l.username.as_str() };
        format!("{u} · {origin}")
    };
    let mut out: Vec<Item> = found.iter().filter(|(_, t)| *t == MatchTier::Exact).map(|(l, _)| Item::Login(l.id, label(l))).collect();
    let others: Vec<Item> = found.iter().filter(|(_, t)| *t == MatchTier::SameSite).map(|(l, _)| Item::Login(l.id, label(l))).collect();
    if !others.is_empty() {
        out.push(Item::Header(format!("Other logins for {}", domain.unwrap_or("this site"))));
        out.extend(others);
    }
    if field == FieldKind::NewPassword && can_generate {
        out.push(Item::Generate);
    }
    out
}

fn can_generate(forms: &[FormInfo]) -> bool {
    forms.iter().any(|f| matches!(f.kind, FormKind::NewPassword | FormKind::Change))
}

fn mode_of(cx: &AppContext) -> AutofillAuth {
    AutofillAuth::from_setting(&cx.settings.borrow().get(&super::keys().autofill_auth))
}

/// Opens the menu for `field` of `frame`. `rect` is the field in the frame's viewport; None (or
/// a sub-frame) anchors to the address bar.
pub fn open(tab: Uuid, frame: Frame, field: FieldKind, rect: Option<Rect>) {
    let Some(cx) = crate::context::context() else { return };
    let Ok(origin) = Origin::from_parts(&frame.origin.scheme, &frame.origin.host, frame.origin.port) else { return };
    let forms = TABS.with(|t| {
        t.borrow().get(&tab).map(|s| s.frames.iter().filter(|(f, _)| f.nonce == frame.nonce).flat_map(|(_, v)| v.clone()).collect::<Vec<_>>()).unwrap_or_default()
    });
    let items = if lock::is_unlocked() {
        let found = service::with_vault(|v| v.find_by_origin(&origin).unwrap_or_default()).unwrap_or_default();
        build_items(&found, &frame.origin_string(), origin.registrable_domain().as_deref(), field, can_generate(&forms))
    } else {
        let path = service::vault_path(&cx.data_dir);
        match service::status_with(&path, keychain::store()) {
            Status::Ready(KeyState::Unlock | KeyState::NeedsRecovery) => vec![Item::Unlock],
            _ => Vec::new(),
        }
    };
    if !items.is_empty() {
        show(tab, frame, field, rect, items);
    }
}

fn show(tab: Uuid, frame: Frame, field: FieldKind, rect: Option<Rect>, items: Vec<Item>) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some((b, page)) = browser_of(tab) else { return };
    close();
    let target = FnTarget::new(mtm);
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(2.0);
    stack.setEdgeInsets(NSEdgeInsets { top: 8.0, left: 8.0, bottom: 8.0, right: 8.0 });
    let mut actions: Vec<(String, Rc<dyn Fn()>)> = Vec::new();
    let generated: Rc<RefCell<Option<SecretString>>> = Rc::default();
    for item in items {
        match item {
            Item::Header(text) => {
                let l = NSTextField::labelWithString(&NSString::from_str(&text), mtm);
                l.setFont(Some(&Typography.font(Text::Caption, Weight::Medium)));
                l.setTextColor(Some(&NSColor::secondaryLabelColor()));
                stack.addArrangedSubview(&l);
            }
            Item::Login(id, title) => {
                let f = frame.clone();
                let act: Rc<dyn Fn()> = Rc::new(move || pick(tab, f.clone(), Pick::Saved(id)));
                stack.addArrangedSubview(&row_button(mtm, &target, &title, &title, &act));
                actions.push((title, act));
            }
            Item::Generate => {
                let pw = generated
                    .borrow_mut()
                    .get_or_insert_with(|| SecretString::from(onyx_passwords::generator::generate(onyx_passwords::generator::Options::default())))
                    .expose_secret()
                    .to_owned();
                let f = frame.clone();
                let secret = SecretString::from(pw);
                let act: Rc<dyn Fn()> = Rc::new(move || pick(tab, f.clone(), Pick::Generated(secret.expose_secret().to_owned())));
                let title = "Use a strong password";
                stack.addArrangedSubview(&row_button(mtm, &target, title, "Use a strong password. Onyx fills it in and offers to save it", &act));
                actions.push((title.to_owned(), act));
            }
            Item::Unlock => {
                let (f, fld) = (frame.clone(), field);
                let act: Rc<dyn Fn()> = Rc::new(move || {
                    let Some(cx) = crate::context::context() else { return };
                    let (f, mode) = (f.clone(), mode_of(&cx));
                    service::ensure_unlocked(Action::Fill, mode, move |ok| {
                        if ok {
                            open(tab, f, fld, None);
                        }
                    });
                });
                let title = "Unlock passwords…";
                stack.addArrangedSubview(&row_button(mtm, &target, title, "Unlock your saved passwords", &act));
                actions.push((title.to_owned(), act));
            }
        }
    }
    let size = stack.fittingSize();
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(MENU_WIDTH, size.height)));
    let controller = NSViewController::new(mtm);
    controller.setView(&stack);
    let popover = NSPopover::new(mtm);
    popover.setBehavior(NSPopoverBehavior::Transient);
    popover.setContentViewController(Some(&controller));
    let view: Retained<NSView> = Retained::into_super(stack);
    if !testing() {
        let page_view: &NSView = page.web_view();
        match rect {
            Some(r) if frame.origin.is_main_frame => {
                // The web view is flipped: CSS pixels from its top left are view coordinates.
                let z = onyx_engine::caps::PageZoom::zoom(&*page);
                let at = NSRect::new(NSPoint::new(r.x * z, r.y * z), NSSize::new(r.w * z, r.h * z));
                popover.showRelativeToRect_ofView_preferredEdge(at, page_view, NSRectEdge::MaxY);
            }
            _ => popover.showRelativeToRect_ofView_preferredEdge(b.field.bounds(), &b.field, NSRectEdge::MaxY),
        }
    }
    OPEN.with(|o| *o.borrow_mut() = Some(Open { popover, view, _target: target, actions }));
}

fn row_button(mtm: MainThreadMarker, target: &FnTarget, title: &str, a11y: &str, act: &Rc<dyn Fn()>) -> Retained<NSButton> {
    // SAFETY: a button with no target or action yet; `FnTarget::bind` sets them.
    let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) };
    b.setBordered(false);
    b.setAlignment(NSTextAlignment::Left);
    b.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    b.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    b.widthAnchor().constraintEqualToConstant(MENU_WIDTH - 16.0).setActive(true);
    let act = act.clone();
    target.bind(&b, move |_| {
        close();
        act();
    });
    b
}

fn close() {
    if let Some(o) = OPEN.with(|o| o.borrow_mut().take()) {
        o.popover.close();
    }
}

enum Pick {
    Saved(Uuid),
    Generated(String),
}

fn pick(tab: Uuid, frame: Frame, pick: Pick) {
    let Some(cx) = crate::context::context() else { return };
    service::ensure_unlocked(Action::Fill, mode_of(&cx), move |ok| {
        if !ok {
            return;
        }
        let (user, pass, generated) = match pick {
            Pick::Generated(p) => (SecretString::from(String::new()), SecretString::from(p), true),
            Pick::Saved(id) => {
                let found = service::with_vault(|v| v.logins().ok().and_then(|l| l.into_iter().find(|x| x.id == id))).flatten();
                let Some(l) = found else { return };
                (SecretString::from(l.username.clone()), l.password.clone(), false)
            }
        };
        do_fill(tab, frame, Rc::new((user, pass)), false, generated);
    });
}

fn do_fill(tab: Uuid, frame: Frame, creds: Rc<(SecretString, SecretString)>, allow: bool, generated: bool) {
    let Some((_, page)) = browser_of(tab) else { return };
    let origin = frame.origin_string();
    let done = {
        let (frame, creds) = (frame.clone(), creds.clone());
        move |out: FillOutcome| {
            if !out.ok && !allow && out.reason.as_deref() == Some("action_host") {
                let host = out.action_host.unwrap_or_default();
                let (frame, creds) = (frame.clone(), creds.clone());
                confirm(&host, move |yes| {
                    if yes {
                        do_fill(tab, frame, creds, true, generated);
                    }
                });
            }
        }
    };
    if generated {
        let mut args = [
            ("expected", JsArg::Str(origin)),
            ("nonce", JsArg::Str(frame.nonce.clone())),
            ("password", JsArg::Str(creds.1.expose_secret().to_owned())),
            ("allowCross", JsArg::Bool(allow)),
        ];
        page.call_async_js_in_frame(
            &frame.info,
            script::WORLD,
            FILL_NEW_JS,
            &args,
            Box::new(move |r| done(r.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| FillOutcome { reason: Some("script_error".into()), ..Default::default() }))),
        );
        for (_, a) in &mut args {
            if let JsArg::Str(s) = a {
                s.zeroize();
            }
        }
    } else {
        script::fill(&page, &frame.info, &origin, &frame.nonce, &creds.0, &creds.1, allow, Box::new(done));
    }
}

/// "This form sends to <host>. Fill anyway?"
fn confirm(host: &str, done: impl FnOnce(bool) + 'static) {
    let text = format!("This form sends to {host}. Fill anyway?");
    if testing() {
        ASKED.with(|a| a.borrow_mut().push(text));
        let yes = CONFIRMS.with(|c| {
            let mut c = c.borrow_mut();
            (!c.is_empty()).then(|| c.remove(0))
        }).unwrap_or(false);
        return done(yes);
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&text));
    alert.setInformativeText(&NSString::from_str("The sign-in form is not going to the site you are on. Only fill it if you expect that."));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    alert.addButtonWithTitle(&NSString::from_str("Fill anyway"));
    sheet::alert(&alert, mtm, move |r| done(r != NSAlertFirstButtonReturn));
}

/// The `FillPassword` action: the menu for the field last clicked on the shown page, else for its
/// first login form, anchored to the address bar.
pub fn fill(cx: &AppContext) -> bool {
    let Some(b) = window::for_context(cx) else { return false };
    let Some(tab) = b.shown() else { return false };
    let picked = TABS.with(|t| {
        let t = t.borrow();
        let s = t.get(&tab)?;
        if let Some((f, k)) = &s.last {
            return Some((f.clone(), *k));
        }
        let forms = s.frames.iter().filter(|(f, _)| f.origin.is_main_frame).chain(s.frames.iter());
        forms.flat_map(|(f, v)| v.iter().map(move |x| (f, x))).map(|(f, x)| {
            let k = match x.kind {
                FormKind::Login | FormKind::Change => FieldKind::Password,
                FormKind::UsernameOnly => FieldKind::Username,
                FormKind::NewPassword => FieldKind::NewPassword,
            };
            (f.clone(), k)
        }).next()
    });
    let Some((frame, field)) = picked else { return false };
    open(tab, frame, field, None);
    true
}

/// True when an installed extension is 1Password or Bitwarden (by id or by name).
pub fn is_other_manager(id: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    id == onyx_extensions_mac::biometric::CHROME_ID
        || id == "aeblfdkhhhdcdjpifhhbdiojplfjncoa"
        || name.contains("bitwarden")
        || name.contains("1password")
}

// ---- self-test hooks ---------------------------------------------------------------------

pub fn test_main_frame(tab: Uuid) -> Option<Frame> {
    TABS.with(|t| t.borrow().get(&tab).and_then(|s| s.frames.iter().rev().find(|(f, _)| f.origin.is_main_frame).map(|(f, _)| f.clone())))
}

pub fn test_forms(tab: Uuid) -> Vec<FormInfo> {
    TABS.with(|t| t.borrow().get(&tab).map(|s| s.frames.iter().flat_map(|(_, v)| v.clone()).collect()).unwrap_or_default())
}

/// The menu's rows (titles), top to bottom.
pub fn test_rows() -> Vec<String> {
    OPEN.with(|o| o.borrow().as_ref().map(|o| o.actions.iter().map(|a| a.0.clone()).collect()).unwrap_or_default())
}

pub fn test_view() -> Option<Retained<NSView>> {
    OPEN.with(|o| o.borrow().as_ref().map(|o| o.view.clone()))
}

/// Chooses row `i` the way a click does.
pub fn test_pick(i: usize) {
    let act = OPEN.with(|o| o.borrow().as_ref().and_then(|o| o.actions.get(i).map(|a| a.1.clone())));
    if let Some(a) = act {
        close();
        a();
    }
}

pub fn test_confirms(answers: Vec<bool>) {
    CONFIRMS.with(|c| *c.borrow_mut() = answers);
    ASKED.with(|a| a.borrow_mut().clear());
}

pub fn test_asked() -> Vec<String> {
    ASKED.with(|a| a.borrow().clone())
}


#[cfg(test)]
mod tests {
    use super::*;

    fn login(user: &str, origin: &str) -> Login {
        Login::new(origin, user, "pw-test-1")
    }

    #[test]
    fn exact_logins_come_first_then_other_logins_for_the_domain() {
        let found = vec![
            (login("ann", "https://www.example.com"), MatchTier::Exact),
            (login("bob", "https://shop.example.com"), MatchTier::SameSite),
        ];
        let items = build_items(&found, "https://www.example.com", Some("example.com"), FieldKind::Password, false);
        assert!(matches!(&items[0], Item::Login(_, t) if t == "ann · https://www.example.com"));
        assert_eq!(items[1], Item::Header("Other logins for example.com".into()));
        assert!(matches!(&items[2], Item::Login(_, t) if t == "bob · https://www.example.com"));
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn a_new_password_field_offers_a_strong_password_only_on_a_new_password_form() {
        assert_eq!(build_items(&[], "https://a.test", None, FieldKind::NewPassword, true), vec![Item::Generate]);
        assert!(build_items(&[], "https://a.test", None, FieldKind::NewPassword, false).is_empty());
        assert!(build_items(&[], "https://a.test", None, FieldKind::Password, true).is_empty());
    }

    #[test]
    fn other_managers_are_found_by_id_or_name() {
        assert!(is_other_manager("nngceckbapebfimnlniiiahkandclblb", "x"));
        assert!(is_other_manager("zzz", "1Password – Password Manager"));
        assert!(is_other_manager("zzz", "Bitwarden"));
        assert!(!is_other_manager("zzz", "uBlock Origin"));
    }
}
