//! The Passwords window: a native AppKit list with search, show and copy, edit, delete with
//! undo, notes, 2FA codes, the security check, exclusions, and CSV import and export. Opening it
//! asks Touch ID (the gate's `Show`). Nothing here logs, toasts or prints a secret.
//!
//! The pure parts (rows, findings, edit validation, the change-password link) are unit tested;
//! `self_test/pw_page.rs` drives the window through the `test_*` functions at the bottom.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSBackingStoreType, NSButton, NSColor,
    NSControlTextEditingDelegate, NSImageView, NSMenu, NSMenuItem, NSLayoutAttribute, NSOpenPanel, NSPasteboard,
    NSSavePanel, NSScrollView, NSSearchField, NSSecureTextField, NSSegmentSwitchTracking,
    NSSegmentedControl, NSStackView, NSTableColumn, NSTableView, NSTableViewDataSource,
    NSTableViewDelegate, NSTextField, NSTextView, NSUserInterfaceLayoutOrientation, NSView,
    NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSEdgeInsets, NSInteger, NSNotification, NSPoint, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};
use onyx_core::fonts::{Text, Weight};
use onyx_passwords::csv_io::{self, ImportRow};
use onyx_passwords::origin::Origin;
use onyx_passwords::strength;
use onyx_passwords::totp;
use onyx_passwords::vault::Login;
use onyx_passwords::{breach, generator};
use secrecy::{ExposeSecret, SecretString};
use url::Url;
use uuid::Uuid;

use super::gate::Action;
use super::service::{self, ImportReport};
use super::{AutofillAuth, Prefs, lock};
use crate::context::{AppContext, Typography};
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::sheet;

const UNDO_SECS: u64 = 8;
const MAX_ROWS: usize = 400;
const CONCEALED: &str = "org.nspasteboard.ConcealedType";
const TRANSIENT: &str = "org.nspasteboard.TransientType";

// ---- pure parts -------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Logins,
    Security,
    NeverSaved,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::Logins, Mode::Security, Mode::NeverSaved];
    fn title(self) -> &'static str {
        match self {
            Mode::Logins => "Passwords",
            Mode::Security => "Security",
            Mode::NeverSaved => "Never saved",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Issue {
    Weak,
    Reused(usize),
    Breached(u64),
}

impl Issue {
    pub fn text(&self) -> String {
        match self {
            Issue::Weak => "Weak password".to_owned(),
            Issue::Reused(n) => format!("Used on {n} sites or accounts"),
            Issue::Breached(n) => format!("Found in {n} known data breaches"),
        }
    }
}

/// Weak (zxcvbn score 2 or less), reused and (if the check ran) breached logins.
pub fn findings(logins: &[Login], breached: &HashMap<Uuid, u64>) -> HashMap<Uuid, Vec<Issue>> {
    let mut out: HashMap<Uuid, Vec<Issue>> = HashMap::new();
    for l in logins {
        if strength::score(l.password.expose_secret()) <= 2 {
            out.entry(l.id).or_default().push(Issue::Weak);
        }
    }
    let pairs: Vec<(Uuid, &str)> = logins
        .iter()
        .map(|l| (l.id, l.password.expose_secret()))
        .collect();
    for group in strength::reused(&pairs) {
        for id in &group {
            out.entry(*id).or_default().push(Issue::Reused(group.len()));
        }
    }
    for (id, n) in breached {
        if *n > 0 && logins.iter().any(|l| l.id == *id) {
            out.entry(*id).or_default().push(Issue::Breached(*n));
        }
    }
    out
}

pub fn host_of(origin: &str) -> String {
    Origin::parse(origin).map_or_else(|_| origin.to_owned(), |o| o.host)
}

/// The site's change-password page (https://www.w3.org/TR/change-password-url/).
pub fn change_password_url(origin: &str) -> String {
    format!(
        "{}/.well-known/change-password",
        origin.trim_end_matches('/')
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: Option<Uuid>,
    pub origin: String,
    pub title: String,
    pub subtitle: String,
}

/// Logins by site then user name, filtered by `query` (site or user name, any case).
pub fn login_rows(
    logins: &[Login],
    query: &str,
    only: Option<&HashMap<Uuid, Vec<Issue>>>,
) -> Vec<Row> {
    let q = query.trim().to_lowercase();
    let mut v: Vec<&Login> = logins
        .iter()
        .filter(|l| only.is_none_or(|f| f.contains_key(&l.id)))
        .filter(|l| {
            q.is_empty()
                || l.origin.to_lowercase().contains(&q)
                || l.username.to_lowercase().contains(&q)
        })
        .collect();
    v.sort_by_key(|l| (host_of(&l.origin), l.username.to_lowercase()));
    v.into_iter()
        .map(|l| Row {
            id: Some(l.id),
            origin: l.origin.clone(),
            title: host_of(&l.origin),
            subtitle: match only.and_then(|f| f.get(&l.id)) {
                Some(issues) => issues
                    .iter()
                    .map(Issue::text)
                    .collect::<Vec<_>>()
                    .join(" · "),
                None if l.username.is_empty() => "No user name".to_owned(),
                None => l.username.clone(),
            },
        })
        .collect()
}

pub struct Edited {
    pub origin: String,
    pub username: String,
    pub password: String,
    pub totp: Option<String>,
    pub notes: String,
}

/// Checks the edit form. The error is a sentence for the user and never holds a secret.
pub fn parse_edit(
    origin: &str,
    username: &str,
    password: &str,
    totp_text: &str,
    notes: &str,
) -> Result<Edited, &'static str> {
    let o = origin.trim();
    let url = if o.contains("://") {
        o.to_owned()
    } else {
        format!("https://{o}")
    };
    let origin = Origin::parse(&url)
        .map_err(|_| "Enter the website's address, like example.com.")?
        .to_string();
    if password.is_empty() {
        return Err("Enter a password.");
    }
    let t = totp_text.trim();
    if !t.is_empty() && totp::parse(t).is_err() {
        return Err("That isn't a valid 2FA secret or otpauth:// link.");
    }
    Ok(Edited {
        origin,
        username: username.trim().to_owned(),
        password: password.to_owned(),
        totp: (!t.is_empty()).then(|| t.to_owned()),
        notes: notes.to_owned(),
    })
}

/// "123 456" for a six digit code.
pub fn grouped(code: &str) -> String {
    if code.len() == 6 || code.len() == 8 {
        let (a, b) = code.split_at(code.len() / 2);
        format!("{a} {b}")
    } else {
        code.to_owned()
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The code and the seconds left for a saved secret; None if the secret does not parse.
pub fn code_now(secret: &str) -> Option<(String, u64)> {
    let t = totp::parse(secret).ok()?;
    let now = unix_now();
    Some((totp::code(&t, now), totp::seconds_remaining(&t, now)))
}

// ---- sheets and the clipboard -----------------------------------------------------------

thread_local! {
    static TEST_CODES: RefCell<Vec<Option<String>>> = const { RefCell::new(Vec::new()) };
    static SHEETS: RefCell<Vec<Retained<NSView>>> = const { RefCell::new(Vec::new()) };
    static LAST_CODE: RefCell<String> = const { RefCell::new(String::new()) };
}

fn testing() -> bool {
    crate::features::self_test::instant()
}

/// A one-button notice as a sheet. Under the self-test it is only recorded.
pub fn notice(mtm: MainThreadMarker, title: &str, detail: &str) {
    if testing() {
        return;
    }
    sheet::notice(mtm, title, Some(detail));
}

fn after(delay: Duration, f: impl FnOnce() + Send + 'static) {
    if let Ok(when) = DispatchTime::try_from(delay) {
        let _ = DispatchQueue::main().after(when, f);
    }
}

/// Copies `text` marked concealed and transient (clipboard managers skip it), and clears it
/// after `secs` seconds if nothing else was copied since.
pub fn copy_secret(text: &str, secs: u64) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: the type names are plain strings; the pasteboard copies the values.
    unsafe {
        for t in [
            objc2_app_kit::NSPasteboardTypeString,
            &*NSString::from_str(CONCEALED),
            &*NSString::from_str(TRANSIENT),
        ] {
            let v = if std::ptr::eq(t, objc2_app_kit::NSPasteboardTypeString) {
                text
            } else {
                ""
            };
            pb.setString_forType(&NSString::from_str(v), t);
        }
    }
    let count = pb.changeCount();
    COPIED.with(|c| c.set(Some(count)));
    after(Duration::from_secs(secs), clear_copied);
}

thread_local! {
    /// The change count of the clipboard right after we copied a secret onto it.
    static COPIED: std::cell::Cell<Option<isize>> = const { std::cell::Cell::new(None) };
}

/// Clears the clipboard if it still holds the secret we copied (nothing copied since). Runs on
/// the timer, when the vault locks and when Onyx quits.
pub fn clear_copied() {
    if let Some(count) = COPIED.with(|c| c.take()) {
        let pb = NSPasteboard::generalPasteboard();
        if pb.changeCount() == count {
            pb.clearContents();
        }
    }
}

fn secs_setting(cx: &AppContext) -> u64 {
    Prefs::read(&cx.settings.borrow()).clear_clipboard_secs
}

thread_local! {
    static SHEET_TARGET: RefCell<Option<Retained<FnTarget>>> = const { RefCell::new(None) };
}

fn sheet_target(mtm: MainThreadMarker) -> Retained<FnTarget> {
    SHEET_TARGET.with(|t| {
        t.borrow_mut()
            .get_or_insert_with(|| FnTarget::new(mtm))
            .clone()
    })
}

fn plain_button(mtm: MainThreadMarker, title: &str, a11y: &str) -> Retained<NSButton> {
    // SAFETY: a button with no target or action yet; `FnTarget::bind` sets them.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm)
    };
    b.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    b.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    b
}

fn text_label(
    text: &str,
    role: Text,
    weight: Weight,
    secondary: bool,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(role, weight)));
    if secondary {
        l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    l
}

fn vstack(mtm: MainThreadMarker, spacing: f64) -> Retained<NSStackView> {
    let s = NSStackView::new(mtm);
    s.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    s.setAlignment(NSLayoutAttribute::Leading);
    s.setSpacing(spacing);
    s
}

fn hstack(mtm: MainThreadMarker, spacing: f64) -> Retained<NSStackView> {
    let s = NSStackView::new(mtm);
    s.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    s.setAlignment(NLA_CENTER);
    s.setSpacing(spacing);
    s
}
const NLA_CENTER: NSLayoutAttribute = NSLayoutAttribute::CenterY;

/// Shows the stored recovery code (after Touch ID) with Copy and Save to file. Setup is silent,
/// so this is where the code is read, and the "Save your recovery code" card goes away once it
/// was shown.
fn show_recovery_code(mtm: MainThreadMarker) {
    super::gate::authorize(Action::Show, AutofillAuth::EveryTime, move |ok| {
        if !ok {
            return;
        }
        match service::recovery_code() {
            Some(code) => {
                present_recovery(mtm, code);
                service::dismiss_reminder();
                if let Some(p) = page() {
                    p.show_reminder();
                }
            }
            None => notice(
                mtm,
                "No recovery code is stored",
                "This vault was made before Onyx kept its recovery code. The code you saved when you set it up still works.",
            ),
        }
    });
}

fn present_recovery(mtm: MainThreadMarker, code: String) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Your recovery code"));
    alert.setInformativeText(&NSString::from_str(
        "If your Mac's Keychain is ever reset or you move to a new Mac, this code is the only way to get your passwords back. Keep it somewhere safe, like a printout or a password manager.",
    ));
    alert.addButtonWithTitle(&NSString::from_str("Done"));

    let stack = vstack(mtm, 10.0);
    let code_label = text_label(&code, Text::Title, Weight::Medium, false, mtm);
    code_label.setFont(Some(&Typography.code(Text::Title)));
    code_label.setSelectable(true);
    code_label.setAccessibilityLabel(Some(&NSString::from_str("Recovery code")));
    stack.addArrangedSubview(&code_label);

    let row = hstack(mtm, 8.0);
    let copy = plain_button(mtm, "Copy", "Copy the recovery code");
    let save = plain_button(mtm, "Save to file…", "Save the recovery code to a file");
    let t = sheet_target(mtm);
    let c = code.clone();
    t.bind(&copy, move |_| copy_secret(&c, 120));
    let c = code.clone();
    t.bind(&save, move |_| save_code_file(mtm, &c));
    row.addArrangedSubview(&copy);
    row.addArrangedSubview(&save);
    stack.addArrangedSubview(&row);
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(380.0, 60.0)));
    alert.setAccessoryView(Some(&stack));
    if testing() {
        SHEETS.with(|s| s.borrow_mut().push(Retained::into_super(stack.clone())));
        LAST_CODE.with(|c| *c.borrow_mut() = code);
        return;
    }
    sheet::alert(&alert, mtm, |_| {});
}

fn save_code_file(mtm: MainThreadMarker, code: &str) {
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str("Onyx recovery code.txt"));
    // The sheet that holds this button is on the window already, so this panel is its own.
    crate::features::window::assert_modal_ok("the save panel");
    if panel.runModal() == objc2_app_kit::NSModalResponseOK
        && let Some(path) = panel.URL().and_then(|u| u.path())
    {
        write_private(
            &path.to_string(),
            format!("Onyx recovery code\n\n{code}\n\nKeep this file somewhere safe.\n").as_bytes(),
        );
    }
}

fn write_private(path: &str, data: &[u8]) -> bool {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut f| f.write_all(data))
        .is_ok()
}

/// Asks for the recovery code. `done(None)` is Cancel.
pub fn recovery_prompt(
    mtm: MainThreadMarker,
    error: Option<&str>,
    done: impl FnOnce(Option<String>) + 'static,
) {
    if testing() {
        let c = TEST_CODES.with(|t| {
            if t.borrow().is_empty() {
                None
            } else {
                Some(t.borrow_mut().remove(0))
            }
        });
        return done(c.flatten());
    }
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Enter your recovery code"));
    alert.setInformativeText(&NSString::from_str(
        "Onyx can't find the key for your saved passwords in this Mac's Keychain. Enter the recovery code you saved when you set up passwords. Onyx won't make a new key.",
    ));
    alert.addButtonWithTitle(&NSString::from_str("Recover"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let stack = vstack(mtm, 8.0);
    let field = NSTextField::textFieldWithString(&NSString::from_str(""), mtm);
    field.setPlaceholderString(Some(&NSString::from_str(
        "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX",
    )));
    field.setAccessibilityLabel(Some(&NSString::from_str("Recovery code")));
    field.setFont(Some(&Typography.code(Text::Body)));
    stack.addArrangedSubview(&field);
    let mut height = 28.0;
    if let Some(e) = error {
        let l = text_label(e, Text::Caption, Weight::Regular, false, mtm);
        l.setTextColor(Some(&NSColor::systemRedColor()));
        stack.addArrangedSubview(&l);
        height = 52.0;
    }
    field
        .widthAnchor()
        .constraintEqualToConstant(380.0)
        .setActive(true);
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(380.0, height)));
    alert.setAccessoryView(Some(&stack));
    alert.window().setInitialFirstResponder(Some(&field));
    sheet::alert(&alert, mtm, move |r| {
        done((r == NSAlertFirstButtonReturn).then(|| field.stringValue().to_string()));
    });
}

// ---- the window -------------------------------------------------------------------------

#[derive(Default)]
struct State {
    mode: Option<Mode>,
    logins: Vec<Login>,
    rows: Vec<Row>,
    selected: Option<Uuid>,
    selected_exclusion: Option<String>,
    revealed: bool,
    editing: Option<Option<Uuid>>,
    edit_error: Option<&'static str>,
    query: String,
    issues: HashMap<Uuid, Vec<Issue>>,
    breached: HashMap<Uuid, u64>,
    breach_running: bool,
    locked: bool,
    deleted: Option<Login>,
    undo_token: u64,
    exclusions: Vec<String>,
}

struct EditFields {
    origin: Retained<NSTextField>,
    user: Retained<NSTextField>,
    pass: Retained<NSSecureTextField>,
    totp: Retained<NSSecureTextField>,
    notes: Retained<NSTextView>,
}

struct TotpUi {
    code: Retained<NSTextField>,
    left: Retained<NSTextField>,
    secret: SecretString,
}

pub struct Page {
    mtm: MainThreadMarker,
    window: Retained<NSWindow>,
    table: Retained<NSTableView>,
    search: Retained<NSSearchField>,
    seg: Retained<NSSegmentedControl>,
    status: Retained<NSTextField>,
    detail: Retained<NSView>,
    undo_bar: Retained<NSStackView>,
    reminder: Retained<NSStackView>,
    reminder_rule: Retained<objc2_app_kit::NSBox>,
    more_menu: Retained<NSMenu>,
    more: Retained<NSButton>,
    undo_label: Retained<NSTextField>,
    #[allow(
        dead_code,
        reason = "keeps the toolbar's targets alive; controls hold them weakly"
    )]
    target: Retained<FnTarget>,
    dtarget: Retained<FnTarget>,
    st: RefCell<State>,
    fields: RefCell<Option<EditFields>>,
    totp_ui: RefCell<Option<TotpUi>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    me: RefCell<Weak<Page>>,
    source: RefCell<Option<Retained<Source>>>,
    delegate: RefCell<Option<Retained<Closer>>>,
}

thread_local! {
    static PAGE: RefCell<Option<Rc<Page>>> = const { RefCell::new(None) };
}

/// Reloads the list if the window is open (after an import from the guide).
pub fn refresh() {
    if let Some(p) = page() {
        p.reload();
    }
}

fn page() -> Option<Rc<Page>> {
    PAGE.with(|p| p.borrow().clone())
}

define_class!(
    /// The table's data source and delegate.
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPasswordsSource"]
    #[ivars = RefCell<Weak<Page>>]
    struct Source;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Source {}

    // SAFETY: no methods are implemented.
    unsafe impl NSControlTextEditingDelegate for Source {}

    // SAFETY: the signatures match NSTableViewDataSource.
    unsafe impl NSTableViewDataSource for Source {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn rows(&self, _t: &NSTableView) -> NSInteger {
            self.ivars().borrow().upgrade().map_or(0, |p| p.st.borrow().rows.len() as NSInteger)
        }
    }

    // SAFETY: the signatures match NSTableViewDelegate.
    unsafe impl NSTableViewDelegate for Source {
        #[unsafe(method_id(tableView:viewForTableColumn:row:))]
        fn cell(&self, _t: &NSTableView, _c: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<NSView>> {
            self.cell_for(row)
        }

        #[unsafe(method(tableViewSelectionDidChange:))]
        fn selection_changed(&self, _n: &NSNotification) {
            if let Some(p) = self.ivars().borrow().upgrade() {
                p.table_selected();
            }
        }
    }
);

define_class!(
    /// Tells the page its window closed.
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPasswordsCloser"]
    struct Closer;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Closer {}

    // SAFETY: the signature matches NSWindowDelegate.
    unsafe impl NSWindowDelegate for Closer {
        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _n: &NSNotification) {
            close();
        }
    }
);

impl Source {
    fn cell_for(&self, row: NSInteger) -> Option<Retained<NSView>> {
        let p = self.ivars().borrow().upgrade()?;
        let r = p.st.borrow().rows.get(usize::try_from(row).ok()?)?.clone();
        Some(row_cell(p.mtm, &r))
    }
}

fn row_cell(mtm: MainThreadMarker, r: &Row) -> Retained<NSView> {
    let h = hstack(mtm, 10.0);
    h.setEdgeInsets(NSEdgeInsets {
        top: 4.0,
        left: 8.0,
        bottom: 4.0,
        right: 8.0,
    });
    let icon = Url::parse(&r.origin).ok().and_then(|u| {
        crate::features::window::browser().map(|b| b.favicons().image_or_monogram(&u, 24.0))
    });
    if let Some(img) = icon {
        let v = NSImageView::imageViewWithImage(&img, mtm);
        v.setAccessibilityElement(false);
        v.widthAnchor()
            .constraintEqualToConstant(24.0)
            .setActive(true);
        v.heightAnchor()
            .constraintEqualToConstant(24.0)
            .setActive(true);
        h.addArrangedSubview(&v);
    }
    let col = vstack(mtm, 1.0);
    let title = text_label(&r.title, Text::Body, Weight::Medium, false, mtm);
    title.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    let sub = text_label(&r.subtitle, Text::Caption, Weight::Regular, true, mtm);
    sub.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    col.addArrangedSubview(&title);
    col.addArrangedSubview(&sub);
    h.addArrangedSubview(&col);
    h.setAccessibilityLabel(Some(&NSString::from_str(&format!(
        "{}, {}",
        r.title, r.subtitle
    ))));
    Retained::into_super(h)
}

fn pin(inner: &NSView, outer: &NSView, inset: f64) {
    inner.setTranslatesAutoresizingMaskIntoConstraints(false);
    for c in [
        inner
            .leadingAnchor()
            .constraintEqualToAnchor_constant(&outer.leadingAnchor(), inset),
        inner
            .trailingAnchor()
            .constraintEqualToAnchor_constant(&outer.trailingAnchor(), -inset),
        inner
            .topAnchor()
            .constraintEqualToAnchor_constant(&outer.topAnchor(), inset),
        inner
            .bottomAnchor()
            .constraintEqualToAnchor_constant(&outer.bottomAnchor(), -inset),
    ] {
        c.setActive(true);
    }
}

fn prefs(cx: &AppContext) -> Prefs {
    Prefs::read(&cx.settings.borrow())
}

/// Opens the Passwords window after Touch ID (and setup, unlock or recovery if needed).
pub fn show(cx: &AppContext) -> bool {
    let mode = prefs(cx).autofill_auth;
    service::ensure_unlocked(Action::Show, mode, |ok| {
        if !ok {
            return;
        }
        let Some(cx) = crate::context::context() else {
            return;
        };
        match page() {
            Some(p) => {
                p.reload();
                p.window.makeKeyAndOrderFront(None);
            }
            None => open_window(&cx),
        }
    });
    true
}

fn open_window(cx: &AppContext) {
    let mtm = cx.mtm;
    let rect = NSRect::new(NSPoint::ZERO, NSSize::new(980.0, 620.0));
    // SAFETY: a plain titled window with a deferred backing store.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    crate::features::window::skip_snapshot(&window);
    window.setTitle(&NSString::from_str("Passwords"));
    window.setAccessibilityLabel(Some(&NSString::from_str("Passwords")));
    window.setMinSize(NSSize::new(960.0, 480.0));
    // SAFETY: the page keeps the window; closing does not release it.
    unsafe { window.setReleasedWhenClosed(false) };

    let target = FnTarget::new(mtm);
    // SAFETY: no target or action yet; `FnTarget::bind` sets them.
    let seg = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&Mode::ALL.map(|m| NSString::from_str(m.title()))),
            NSSegmentSwitchTracking::SelectOne,
            None,
            None,
            mtm,
        )
    };
    seg.setSelectedSegment(0);
    seg.setAccessibilityLabel(Some(&NSString::from_str("Passwords sections")));
    let search = NSSearchField::new(mtm);
    search.setPlaceholderString(Some(&NSString::from_str("Search")));
    search.setAccessibilityLabel(Some(&NSString::from_str("Search saved passwords")));
    search.setSendsSearchStringImmediately(true);
    search
        .widthAnchor()
        .constraintGreaterThanOrEqualToConstant(160.0)
        .setActive(true);
    let add = plain_button(mtm, "+", "Add a password");
    let more = plain_button(mtm, "…", "More: import, export and recovery code");
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);

    let bar = hstack(mtm, 10.0);
    bar.setEdgeInsets(NSEdgeInsets {
        top: 10.0,
        left: 14.0,
        bottom: 10.0,
        right: 14.0,
    });
    for v in [&*seg as &NSView, &search, &add, &more] {
        bar.addArrangedSubview(v);
    }

    // The one-time "Save your recovery code" card (silent setup leaves it for later).
    let reminder_label = text_label(
        "Save your recovery code. It's the only way to get your passwords back if your Mac's Keychain is reset.",
        Text::Body,
        Weight::Regular,
        false,
        mtm,
    );
    let reminder_show = plain_button(mtm, "Show recovery code…", "Show the recovery code");
    let reminder_close = plain_button(mtm, "Dismiss", "Dismiss this reminder");
    let reminder = hstack(mtm, 10.0);
    reminder.setEdgeInsets(NSEdgeInsets { top: 8.0, left: 14.0, bottom: 8.0, right: 14.0 });
    for v in [&*reminder_label as &NSView, &reminder_show, &reminder_close] {
        reminder.addArrangedSubview(v);
    }
    reminder.setHidden(true);
    let reminder_rule = objc2_app_kit::NSBox::new(mtm);
    reminder_rule.setBoxType(objc2_app_kit::NSBoxType::Separator);
    reminder_rule.setAccessibilityElement(false);
    reminder_rule.setHidden(true);

    let table = NSTableView::new(mtm);
    let col =
        NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &NSString::from_str("login"));
    col.setWidth(300.0);
    table.addTableColumn(&col);
    table.setHeaderView(None);
    table.setRowHeight(46.0);
    table.setAccessibilityLabel(Some(&NSString::from_str("Saved passwords")));
    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setDocumentView(Some(&table));
    let status = text_label("", Text::Caption, Weight::Regular, true, mtm);
    status.setEditable(false);
    let left = vstack(mtm, 0.0);
    left.setAlignment(NSLayoutAttribute::Leading);
    status.setContentCompressionResistancePriority_forOrientation(
        250.0,
        objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
    );
    let status_wrap = NSView::new(mtm);
    status_wrap.addSubview(&status);
    pin(&status, &status_wrap, 10.0);
    left.addArrangedSubview(&status_wrap);
    left.addArrangedSubview(&scroll);
    for v in [&*status_wrap, &*scroll as &NSView] {
        v.widthAnchor()
            .constraintEqualToAnchor(&left.widthAnchor())
            .setActive(true);
    }
    left.widthAnchor()
        .constraintEqualToConstant(320.0)
        .setActive(true);

    let detail = NSView::new(mtm);
    let split = hstack(mtm, 0.0);
    split.setAlignment(NSLayoutAttribute::Top);
    let rule = objc2_app_kit::NSBox::new(mtm);
    rule.setBoxType(objc2_app_kit::NSBoxType::Separator);
    rule.setAccessibilityElement(false);
    rule.widthAnchor()
        .constraintEqualToConstant(1.0)
        .setActive(true);
    split.addArrangedSubview(&left);
    split.addArrangedSubview(&rule);
    split.addArrangedSubview(&detail);
    left.heightAnchor()
        .constraintEqualToAnchor(&split.heightAnchor())
        .setActive(true);
    rule.heightAnchor()
        .constraintEqualToAnchor(&split.heightAnchor())
        .setActive(true);
    detail
        .heightAnchor()
        .constraintEqualToAnchor(&split.heightAnchor())
        .setActive(true);

    let undo_label = text_label("", Text::Body, Weight::Regular, false, mtm);
    let undo_btn = plain_button(mtm, "Undo", "Undo the delete");
    let undo_bar = hstack(mtm, 10.0);
    undo_bar.setEdgeInsets(NSEdgeInsets {
        top: 8.0,
        left: 14.0,
        bottom: 8.0,
        right: 14.0,
    });
    undo_bar.addArrangedSubview(&undo_label);
    undo_bar.addArrangedSubview(&undo_btn);
    undo_bar.setHidden(true);

    let root = vstack(mtm, 0.0);
    root.setAlignment(NSLayoutAttribute::Leading);
    let sep = objc2_app_kit::NSBox::new(mtm);
    sep.setBoxType(objc2_app_kit::NSBoxType::Separator);
    sep.setAccessibilityElement(false);
    for v in [&*bar as &NSView, &sep, &*reminder, &reminder_rule, &split, &undo_bar] {
        root.addArrangedSubview(v);
    }
    for v in [&*bar as &NSView, &sep, &*reminder, &reminder_rule, &split, &undo_bar] {
        v.widthAnchor()
            .constraintEqualToAnchor(&root.widthAnchor())
            .setActive(true);
    }
    // A box with the window's own background, so the page also draws the same off screen.
    let content = objc2_app_kit::NSBox::new(mtm);
    content.setBoxType(objc2_app_kit::NSBoxType::Custom);
    content.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    content.setBorderWidth(0.0);
    content.setContentViewMargins(NSSize::ZERO);
    content.setFillColor(&NSColor::windowBackgroundColor());
    content.setAccessibilityElement(false);
    content.setContentView(Some(&root));
    window.setContentView(Some(&content));

    let p = Rc::new(Page {
        mtm,
        window: window.clone(),
        table: table.clone(),
        search: search.clone(),
        seg: seg.clone(),
        status,
        detail,
        undo_bar,
        reminder: reminder.clone(),
        reminder_rule: reminder_rule.clone(),
        more_menu: menu.clone(),
        more: more.clone(),
        undo_label,
        target: target.clone(),
        dtarget: FnTarget::new(mtm),
        st: RefCell::new(State {
            mode: Some(Mode::Logins),
            ..State::default()
        }),
        fields: RefCell::new(None),
        totp_ui: RefCell::new(None),
        timer: RefCell::new(None),
        me: RefCell::new(Weak::new()),
        source: RefCell::new(None),
        delegate: RefCell::new(None),
    });
    *p.me.borrow_mut() = Rc::downgrade(&p);

    let source = Source::alloc(mtm).set_ivars(RefCell::new(Rc::downgrade(&p)));
    // SAFETY: NSObject's designated initialiser.
    let source: Retained<Source> = unsafe { msg_send![super(source), init] };
    // SAFETY: `Source` implements both protocols and the page keeps it alive.
    unsafe {
        table.setDataSource(Some(ProtocolObject::from_ref(&*source)));
        table.setDelegate(Some(ProtocolObject::from_ref(&*source)));
    }
    *p.source.borrow_mut() = Some(source);
    let closer: Retained<Closer> = {
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![Closer::alloc(mtm), init] }
    };
    window.setDelegate(Some(ProtocolObject::from_ref(&*closer)));
    *p.delegate.borrow_mut() = Some(closer);

    let w = Rc::downgrade(&p);
    target.bind(&seg, {
        let w = w.clone();
        move |c| {
            if let Some(p) = w.upgrade() {
                let i = c
                    .downcast_ref::<NSSegmentedControl>()
                    .map_or(0, |s| s.selectedSegment());
                p.set_mode(Mode::ALL[usize::try_from(i).unwrap_or(0).min(2)]);
            }
        }
    });
    target.bind(&search, {
        let w = w.clone();
        move |c| {
            if let Some(p) = w.upgrade() {
                let q = c
                    .downcast_ref::<NSTextField>()
                    .map(|f| f.stringValue().to_string())
                    .unwrap_or_default();
                p.set_query(q);
            }
        }
    });
    bind(&target, &add, &w, |p| p.begin_add());
    for (title, act) in MENU {
        let item = NSMenuItem::new(mtm);
        item.setTitle(&NSString::from_str(title));
        let w = w.clone();
        target.bind_item(&item, move || {
            if let Some(p) = w.upgrade() {
                act(&p);
            }
        });
        menu.addItem(&item);
    }
    bind(&target, &more, &w, |p| {
        crate::features::window::pop_up_at(&p.more_menu, NSPoint::new(0.0, p.more.bounds().size.height + 2.0), &p.more);
    });
    bind(&target, &reminder_show, &w, |p| show_recovery_code(p.mtm));
    bind(&target, &reminder_close, &w, |p| {
        service::dismiss_reminder();
        p.show_reminder();
    });
    bind(&target, &undo_btn, &w, |p| p.undo_delete());

    PAGE.with(|s| *s.borrow_mut() = Some(p.clone()));
    p.start_timer();
    p.reload();
    window.center();
    window.makeKeyAndOrderFront(None);
}

/// The "…" menu: title and what it does.
type MenuAction = fn(&Rc<Page>);
const MENU: [(&str, MenuAction); 4] = [
    ("Import CSV…", |p| p.import_flow()),
    ("Import from another browser…", |_| super::import_guide::show_front()),
    ("Export…", |p| p.export_flow()),
    ("Show recovery code…", |p| show_recovery_code(p.mtm)),
];

fn bind(t: &FnTarget, b: &NSButton, w: &Weak<Page>, f: impl Fn(&Rc<Page>) + 'static) {
    let w = w.clone();
    t.bind(b, move |_| {
        if let Some(p) = w.upgrade() {
            f(&p);
        }
    });
}

/// The window closed: stop the timer and let go of every decrypted value.
fn close() {
    if let Some(p) = PAGE.with(|s| s.borrow_mut().take()) {
        if let Some(t) = p.timer.borrow_mut().take() {
            t.invalidate();
        }
        *p.st.borrow_mut() = State::default();
        *p.fields.borrow_mut() = None;
        *p.totp_ui.borrow_mut() = None;
        // SAFETY: clearing the references the table held.
        unsafe {
            p.table.setDataSource(None);
            p.table.setDelegate(None);
        }
    }
}

impl Page {
    fn start_timer(&self) {
        let w = self.me.borrow().clone();
        // SAFETY: the block takes the timer pointer AppKit passes.
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(
                1.0,
                true,
                &RcBlock::new(move |t: NonNull<NSTimer>| match w.upgrade() {
                    Some(p) => p.tick(),
                    None => t.as_ref().invalidate(),
                }),
            );
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            *self.timer.borrow_mut() = Some(timer);
        }
    }

    /// Once a second: the 2FA code, and the lock (idle, sleep and screen lock drop the key).
    fn tick(&self) {
        if !lock::is_unlocked() {
            if !self.st.borrow().locked {
                self.show_locked();
            }
            return;
        }
        if let Some(t) = &*self.totp_ui.borrow() {
            self.paint_totp(t);
        }
    }

    fn paint_totp(&self, t: &TotpUi) {
        match code_now(t.secret.expose_secret()) {
            Some((code, left)) => {
                t.code.setStringValue(&NSString::from_str(&grouped(&code)));
                t.left
                    .setStringValue(&NSString::from_str(&format!("Changes in {left} s")));
            }
            None => t
                .code
                .setStringValue(&NSString::from_str("Not a valid code")),
        }
    }

    fn show_locked(&self) {
        {
            let mut st = self.st.borrow_mut();
            *st = State {
                mode: st.mode,
                locked: true,
                query: st.query.clone(),
                ..State::default()
            };
        }
        *self.fields.borrow_mut() = None;
        self.table.reloadData();
        self.status.setStringValue(&NSString::from_str(""));
        self.render();
    }

    fn mode(&self) -> Mode {
        self.st.borrow().mode.unwrap_or(Mode::Logins)
    }

    fn set_mode(&self, m: Mode) {
        {
            let mut st = self.st.borrow_mut();
            st.mode = Some(m);
            st.selected = None;
            st.selected_exclusion = None;
            st.revealed = false;
            st.editing = None;
        }
        self.seg
            .setSelectedSegment(Mode::ALL.iter().position(|x| *x == m).unwrap_or(0) as isize);
        self.reload();
    }

    fn set_query(&self, q: String) {
        self.st.borrow_mut().query = q;
        self.rebuild_rows();
    }

    /// Shows or hides the recovery-code card to match the marker silent setup left.
    fn show_reminder(&self) {
        let on = service::reminder_pending();
        self.reminder.setHidden(!on);
        self.reminder_rule.setHidden(!on);
    }

    /// Reads the vault again and redraws everything.
    fn reload(&self) {
        self.show_reminder();
        let Some((logins, excl)) = service::with_vault(|v| {
            (
                v.logins().unwrap_or_default(),
                v.exclusions().unwrap_or_default(),
            )
        }) else {
            return self.show_locked();
        };
        let cx = crate::context::context();
        let mut excl = excl;
        if let Some(cx) = &cx {
            for s in prefs(cx).never_save_sites {
                if !excl.contains(&s) {
                    excl.push(s);
                }
            }
        }
        excl.sort();
        {
            let mut st = self.st.borrow_mut();
            st.locked = false;
            st.logins = logins;
            st.exclusions = excl;
            let b = st.breached.clone();
            st.issues = findings(&st.logins, &b);
        }
        self.rebuild_rows();
        if self.mode() == Mode::Security {
            self.start_breach_check();
        }
    }

    fn rebuild_rows(&self) {
        let (rows, status) = {
            let st = self.st.borrow_mut();
            let q = st.query.trim().to_lowercase();
            let rows = match st.mode.unwrap_or(Mode::Logins) {
                Mode::Logins => login_rows(&st.logins, &q, None),
                Mode::Security => login_rows(&st.logins, &q, Some(&st.issues)),
                Mode::NeverSaved => st
                    .exclusions
                    .iter()
                    .filter(|o| q.is_empty() || o.to_lowercase().contains(&q))
                    .map(|o| Row {
                        id: None,
                        origin: o.clone(),
                        title: host_of(o),
                        subtitle: o.clone(),
                    })
                    .collect(),
            };
            let status = match st.mode.unwrap_or(Mode::Logins) {
                Mode::Logins => match st.logins.len() {
                    0 => String::new(),
                    1 => "1 saved password".to_owned(),
                    n => format!("{n} saved passwords"),
                },
                Mode::Security => {
                    let n = st.issues.len();
                    let checking =
                        crate::context::context().is_some_and(|cx| prefs(&cx).breach_check);
                    let mut s = match n {
                        0 => "No problems found".to_owned(),
                        1 => "1 password needs attention".to_owned(),
                        n => format!("{n} passwords need attention"),
                    };
                    if !checking {
                        s.push_str(
                            ". Turn on the breach check in Settings to look for leaked passwords.",
                        );
                    }
                    s
                }
                Mode::NeverSaved => format!("{} sites", st.exclusions.len()),
            };
            (rows, status)
        };
        let capped = rows.len() > MAX_ROWS;
        let mut rows = rows;
        rows.truncate(MAX_ROWS);
        let status = if capped {
            format!("{status}. Showing the first {MAX_ROWS}: search to narrow.")
        } else {
            status
        };
        self.status.setStringValue(&NSString::from_str(&status));
        let selected = self.st.borrow().selected;
        let keep = selected.and_then(|id| rows.iter().position(|r| r.id == Some(id)));
        self.st.borrow_mut().rows = rows;
        self.table.reloadData();
        if let Some(i) = keep {
            self.select_index(i);
        } else {
            // SAFETY: no sender.
            unsafe { self.table.deselectAll(None) };
            let mut st = self.st.borrow_mut();
            if st.editing.is_none_or(|e| e.is_some()) {
                st.selected = None;
                st.selected_exclusion = None;
                st.editing = None;
            }
        }
        self.render();
    }

    fn select_index(&self, i: usize) {
        let set = objc2_foundation::NSIndexSet::indexSetWithIndex(i);
        self.table
            .selectRowIndexes_byExtendingSelection(&set, false);
    }

    fn table_selected(&self) {
        let row = self.table.selectedRow();
        let Ok(i) = usize::try_from(row) else { return };
        {
            let mut st = self.st.borrow_mut();
            let Some(r) = st.rows.get(i).cloned() else {
                return;
            };
            if st.selected != r.id || r.id.is_none() {
                st.revealed = false;
                st.editing = None;
            }
            st.selected = r.id;
            st.selected_exclusion = r.id.is_none().then_some(r.origin);
        }
        self.render();
    }

    fn selected_login(&self) -> Option<Login> {
        let st = self.st.borrow();
        let id = st.selected?;
        st.logins.iter().find(|l| l.id == id).cloned()
    }

    // ---- the detail pane ----

    fn render(&self) {
        for v in self.detail.subviews().iter() {
            v.removeFromSuperview();
        }
        self.dtarget.reset();
        *self.totp_ui.borrow_mut() = None;
        let mtm = self.mtm;
        let stack = vstack(mtm, 12.0);
        stack.setEdgeInsets(NSEdgeInsets {
            top: 22.0,
            left: 24.0,
            bottom: 22.0,
            right: 24.0,
        });
        let (locked, mode, editing, empty_vault, filtered_out) = {
            let st = self.st.borrow();
            (
                st.locked,
                st.mode.unwrap_or(Mode::Logins),
                st.editing,
                st.logins.is_empty(),
                st.rows.is_empty() && !st.query.trim().is_empty(),
            )
        };
        if locked {
            self.render_locked(&stack);
        } else if let Some(which) = editing {
            self.render_edit(&stack, which);
        } else if mode == Mode::NeverSaved {
            self.render_exclusion(&stack);
        } else if let Some(l) = self.selected_login() {
            self.render_login(&stack, &l);
        } else if empty_vault && mode == Mode::Logins {
            self.render_empty(&stack);
        } else {
            let msg = match (mode, filtered_out) {
                (_, true) => "Nothing matches your search.",
                (Mode::Security, _) => "Choose a password to see what needs fixing.",
                _ => "Choose a password to see its details.",
            };
            stack.addArrangedSubview(&text_label(msg, Text::Body, Weight::Regular, true, mtm));
        }
        self.detail.addSubview(&stack);
        stack.setTranslatesAutoresizingMaskIntoConstraints(false);
        for c in [
            stack
                .leadingAnchor()
                .constraintEqualToAnchor(&self.detail.leadingAnchor()),
            stack
                .trailingAnchor()
                .constraintEqualToAnchor(&self.detail.trailingAnchor()),
            stack
                .topAnchor()
                .constraintEqualToAnchor(&self.detail.topAnchor()),
        ] {
            c.setActive(true);
        }
    }

    fn render_locked(&self, stack: &NSStackView) {
        let mtm = self.mtm;
        stack.addArrangedSubview(&text_label(
            "Passwords are locked",
            Text::Heading,
            Weight::Semibold,
            false,
            mtm,
        ));
        stack.addArrangedSubview(&text_label(
            "Onyx locks your passwords when you're away, the screen locks or the Mac sleeps.",
            Text::Body,
            Weight::Regular,
            true,
            mtm,
        ));
        let b = plain_button(mtm, "Unlock", "Unlock passwords");
        bind(&self.dtarget, &b, &self.me.borrow(), |p| {
            let mode = crate::context::context()
                .map_or(AutofillAuth::FiveMin, |cx| prefs(&cx).autofill_auth);
            service::ensure_unlocked(Action::Show, mode, |ok| {
                if ok && let Some(p) = page() {
                    p.reload();
                }
            });
            let _ = p;
        });
        stack.addArrangedSubview(&b);
    }

    fn render_empty(&self, stack: &NSStackView) {
        let mtm = self.mtm;
        stack.addArrangedSubview(&text_label(
            "No saved passwords yet",
            Text::Heading,
            Weight::Semibold,
            false,
            mtm,
        ));
        let about = text_label(
            "When you sign in to a site, Onyx offers to save the password here. You can also add one yourself or bring them over from another browser.",
            Text::Body,
            Weight::Regular,
            true,
            mtm,
        );
        // Wraps inside the pane instead of running past its right edge.
        about.setPreferredMaxLayoutWidth(520.0);
        about.widthAnchor().constraintLessThanOrEqualToConstant(520.0).setActive(true);
        stack.addArrangedSubview(&about);
        let row = hstack(mtm, 8.0);
        let add = plain_button(mtm, "Add a password", "Add a password");
        bind(&self.dtarget, &add, &self.me.borrow(), |p| p.begin_add());
        let from_browser = plain_button(mtm, "Import from another browser…", "Import passwords from another browser");
        bind(&self.dtarget, &from_browser, &self.me.borrow(), |_| super::import_guide::show_front());
        row.addArrangedSubview(&add);
        row.addArrangedSubview(&from_browser);
        stack.addArrangedSubview(&row);
    }

    fn field_row(
        &self,
        title: &str,
        value: &NSView,
        buttons: &[&NSButton],
    ) -> Retained<NSStackView> {
        let mtm = self.mtm;
        let row = hstack(mtm, 10.0);
        let cap = text_label(title, Text::Label, Weight::Regular, true, mtm);
        cap.widthAnchor()
            .constraintEqualToConstant(96.0)
            .setActive(true);
        row.addArrangedSubview(&cap);
        row.addArrangedSubview(value);
        for b in buttons {
            row.addArrangedSubview(b);
        }
        row
    }

    fn render_login(&self, stack: &NSStackView, l: &Login) {
        let mtm = self.mtm;
        let cx = crate::context::context();
        let secs = cx.as_ref().map_or(60, |cx| secs_setting(cx));
        let revealed = self.st.borrow().revealed;
        let issues = self
            .st
            .borrow()
            .issues
            .get(&l.id)
            .cloned()
            .unwrap_or_default();

        stack.addArrangedSubview(&text_label(
            &host_of(&l.origin),
            Text::Heading,
            Weight::Semibold,
            false,
            mtm,
        ));
        stack.addArrangedSubview(&text_label(
            &l.origin,
            Text::Caption,
            Weight::Regular,
            true,
            mtm,
        ));

        let user = text_label(
            if l.username.is_empty() {
                "No user name"
            } else {
                &l.username
            },
            Text::Body,
            Weight::Regular,
            false,
            mtm,
        );
        user.setSelectable(true);
        user.setAccessibilityLabel(Some(&NSString::from_str("User name")));
        let copy_user = plain_button(mtm, "Copy", "Copy the user name");
        let u = l.username.clone();
        self.dtarget.bind(&copy_user, move |_| copy_plain(&u, secs));
        stack.addArrangedSubview(&self.field_row("User name", &user, &[&copy_user]));

        let shown = if revealed {
            l.password.expose_secret().to_owned()
        } else {
            "••••••••••".to_owned()
        };
        let pass = text_label(&shown, Text::Body, Weight::Regular, false, mtm);
        if revealed {
            pass.setFont(Some(&Typography.code(Text::Body)));
            pass.setSelectable(true);
        }
        pass.setAccessibilityLabel(Some(&NSString::from_str(if revealed {
            "Password, shown"
        } else {
            "Password, hidden"
        })));
        let reveal = plain_button(
            mtm,
            if revealed { "Hide" } else { "Show" },
            if revealed {
                "Hide the password"
            } else {
                "Show the password"
            },
        );
        let copy_pass = plain_button(mtm, "Copy", "Copy the password");
        let w = self.me.borrow().clone();
        self.dtarget.bind(&reveal, move |_| {
            let Some(p) = w.upgrade() else { return };
            if p.st.borrow().revealed {
                p.st.borrow_mut().revealed = false;
                return p.render();
            }
            // Every reveal asks again.
            super::gate::authorize(Action::Show, AutofillAuth::EveryTime, move |ok| {
                if ok && let Some(p) = page() {
                    p.st.borrow_mut().revealed = true;
                    p.render();
                }
            });
        });
        let pw = l.password.clone();
        self.dtarget
            .bind(&copy_pass, move |_| copy_secret(pw.expose_secret(), secs));
        stack.addArrangedSubview(&self.field_row("Password", &pass, &[&reveal, &copy_pass]));

        if let Some(secret) = &l.totp {
            let code = text_label("", Text::Title, Weight::Medium, false, mtm);
            code.setFont(Some(&Typography.digits(Text::Title, Weight::Medium)));
            code.setAccessibilityLabel(Some(&NSString::from_str("2FA code")));
            let left = text_label("", Text::Caption, Weight::Regular, true, mtm);
            let col = hstack(mtm, 10.0);
            col.addArrangedSubview(&code);
            col.addArrangedSubview(&left);
            let copy = plain_button(mtm, "Copy", "Copy the 2FA code");
            let s = secret.clone();
            self.dtarget.bind(&copy, move |_| {
                if let Some((c, _)) = code_now(s.expose_secret()) {
                    copy_secret(&c, secs);
                }
            });
            stack.addArrangedSubview(&self.field_row("2FA code", &col, &[&copy]));
            let t = TotpUi {
                code,
                left,
                secret: secret.clone(),
            };
            self.paint_totp(&t);
            *self.totp_ui.borrow_mut() = Some(t);
        }
        if !l.notes.is_empty() {
            let n = text_label(&l.notes, Text::Body, Weight::Regular, false, mtm);
            n.setSelectable(true);
            n.setAccessibilityLabel(Some(&NSString::from_str("Notes")));
            n.widthAnchor()
                .constraintLessThanOrEqualToConstant(420.0)
                .setActive(true);
            stack.addArrangedSubview(&self.field_row("Notes", &n, &[]));
        }
        if !issues.is_empty() {
            let text = issues
                .iter()
                .map(Issue::text)
                .collect::<Vec<_>>()
                .join("\n");
            let warn = text_label(&text, Text::Body, Weight::Regular, false, mtm);
            warn.setTextColor(Some(&NSColor::systemOrangeColor()));
            warn.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                "Problems: {}",
                text.replace('\n', ", ")
            ))));
            stack.addArrangedSubview(&self.field_row("Security", &warn, &[]));
        }
        let row = hstack(mtm, 8.0);
        let id = l.id;
        let edit = plain_button(mtm, "Edit", "Edit this password");
        bind(&self.dtarget, &edit, &self.me.borrow(), move |p| {
            p.st.borrow_mut().editing = Some(Some(id));
            p.st.borrow_mut().edit_error = None;
            p.render();
        });
        let delete = plain_button(mtm, "Delete", "Delete this password");
        bind(&self.dtarget, &delete, &self.me.borrow(), move |p| {
            p.delete(id)
        });
        let change = plain_button(
            mtm,
            "Change password",
            "Open the site's page for changing its password",
        );
        let origin = l.origin.clone();
        self.dtarget
            .bind(&change, move |_| open_change_password(&origin));
        row.addArrangedSubview(&edit);
        row.addArrangedSubview(&delete);
        row.addArrangedSubview(&change);
        stack.addArrangedSubview(&row);
    }

    fn render_exclusion(&self, stack: &NSStackView) {
        let mtm = self.mtm;
        let Some(origin) = self.st.borrow().selected_exclusion.clone() else {
            let msg = if self.st.borrow().exclusions.is_empty() {
                "No sites on this list. When you choose Never save on a save prompt, the site shows up here."
            } else {
                "Choose a site to remove it from the list."
            };
            stack.addArrangedSubview(&text_label(msg, Text::Body, Weight::Regular, true, mtm));
            return;
        };
        stack.addArrangedSubview(&text_label(
            &host_of(&origin),
            Text::Heading,
            Weight::Semibold,
            false,
            mtm,
        ));
        stack.addArrangedSubview(&text_label(
            "Onyx doesn't offer to save passwords for this site.",
            Text::Body,
            Weight::Regular,
            true,
            mtm,
        ));
        let remove = plain_button(
            mtm,
            "Remove from list",
            "Allow Onyx to offer to save passwords for this site again",
        );
        let o = origin.clone();
        bind(&self.dtarget, &remove, &self.me.borrow(), move |p| {
            p.remove_exclusion(&o)
        });
        stack.addArrangedSubview(&remove);
    }

    fn remove_exclusion(&self, origin: &str) {
        if let Ok(o) = Origin::parse(origin) {
            service::with_vault(|v| v.remove_exclusion(&o));
        }
        if let Some(cx) = crate::context::context() {
            let mut left = prefs(&cx).never_save_sites;
            let before = left.len();
            left.retain(|s| s != origin);
            if left.len() != before {
                let _ = cx
                    .settings
                    .borrow_mut()
                    .set_json("passwords.never_save_sites", serde_json::json!(left));
                crate::features::settings_ui::window::changed(&cx, "passwords.never_save_sites");
            }
        }
        self.st.borrow_mut().selected_exclusion = None;
        self.reload();
    }

    // ---- add, edit, delete ----

    fn begin_add(&self) {
        {
            let mut st = self.st.borrow_mut();
            st.mode = Some(Mode::Logins);
            st.editing = Some(None);
            st.selected = None;
            st.edit_error = None;
        }
        self.seg.setSelectedSegment(0);
        // SAFETY: no sender.
        unsafe { self.table.deselectAll(None) };
        self.render();
    }

    fn render_edit(&self, stack: &NSStackView, which: Option<Uuid>) {
        let mtm = self.mtm;
        let existing =
            which.and_then(|id| self.st.borrow().logins.iter().find(|l| l.id == id).cloned());
        let title = if existing.is_some() {
            "Edit password"
        } else {
            "Add a password"
        };
        stack.addArrangedSubview(&text_label(
            title,
            Text::Heading,
            Weight::Semibold,
            false,
            mtm,
        ));
        let field = |text: &str, a11y: &str| {
            let f = NSTextField::textFieldWithString(&NSString::from_str(text), mtm);
            f.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
            f.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
            f.widthAnchor()
                .constraintEqualToConstant(320.0)
                .setActive(true);
            f
        };
        let secure = |text: &str, a11y: &str| {
            let f = NSSecureTextField::new(mtm);
            f.setStringValue(&NSString::from_str(text));
            f.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
            f.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
            f.widthAnchor()
                .constraintEqualToConstant(320.0)
                .setActive(true);
            f
        };
        let origin = field(existing.as_ref().map_or("", |l| &l.origin), "Website");
        origin.setPlaceholderString(Some(&NSString::from_str("example.com")));
        let user = field(existing.as_ref().map_or("", |l| &l.username), "User name");
        let pass = secure(
            existing.as_ref().map_or("", |l| l.password.expose_secret()),
            "Password",
        );
        let totp = secure(
            existing
                .as_ref()
                .and_then(|l| l.totp.as_ref())
                .map_or("", |t| t.expose_secret()),
            "2FA secret or otpauth link",
        );
        totp.setPlaceholderString(Some(&NSString::from_str(
            "Optional: a secret or otpauth:// link",
        )));
        let notes_scroll = NSTextView::scrollableTextView(mtm);
        let notes: Retained<NSTextView> = notes_scroll
            .documentView()
            .and_then(|v| v.downcast::<NSTextView>().ok())
            .expect("a scrollable text view holds a text view");
        notes.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
        notes.setString(&NSString::from_str(
            existing.as_ref().map_or("", |l| &l.notes),
        ));
        notes.setAccessibilityLabel(Some(&NSString::from_str("Notes")));
        notes_scroll
            .widthAnchor()
            .constraintEqualToConstant(320.0)
            .setActive(true);
        notes_scroll
            .heightAnchor()
            .constraintEqualToConstant(70.0)
            .setActive(true);
        notes_scroll.setBorderType(objc2_app_kit::NSBorderType::BezelBorder);

        let generate = plain_button(mtm, "Generate", "Fill in a strong password");
        let p2 = pass.clone();
        self.dtarget.bind(&generate, move |_| {
            p2.setStringValue(&NSString::from_str(&generator::generate(
                generator::Options::default(),
            )))
        });
        stack.addArrangedSubview(&self.field_row("Website", &origin, &[]));
        stack.addArrangedSubview(&self.field_row("User name", &user, &[]));
        stack.addArrangedSubview(&self.field_row("Password", &pass, &[&generate]));
        stack.addArrangedSubview(&self.field_row("2FA", &totp, &[]));
        stack.addArrangedSubview(&self.field_row("Notes", &notes_scroll, &[]));
        if let Some(e) = self.st.borrow().edit_error {
            let l = text_label(e, Text::Caption, Weight::Regular, false, mtm);
            l.setTextColor(Some(&NSColor::systemRedColor()));
            stack.addArrangedSubview(&l);
        }
        let row = hstack(mtm, 8.0);
        let save = plain_button(mtm, "Save", "Save this password");
        save.setKeyEquivalent(&NSString::from_str("\r"));
        let cancel = plain_button(mtm, "Cancel", "Discard changes");
        bind(&self.dtarget, &save, &self.me.borrow(), move |p| {
            p.save_edit(which)
        });
        bind(&self.dtarget, &cancel, &self.me.borrow(), |p| {
            p.st.borrow_mut().editing = None;
            *p.fields.borrow_mut() = None;
            p.render();
        });
        row.addArrangedSubview(&save);
        row.addArrangedSubview(&cancel);
        stack.addArrangedSubview(&row);
        *self.fields.borrow_mut() = Some(EditFields {
            origin,
            user,
            pass,
            totp,
            notes,
        });
    }

    fn save_edit(&self, which: Option<Uuid>) {
        let parsed = {
            let f = self.fields.borrow();
            let Some(f) = &*f else { return };
            parse_edit(
                &f.origin.stringValue().to_string(),
                &f.user.stringValue().to_string(),
                &f.pass.stringValue().to_string(),
                &f.totp.stringValue().to_string(),
                &f.notes.string().to_string(),
            )
        };
        let e = match parsed {
            Ok(e) => e,
            Err(msg) => {
                self.st.borrow_mut().edit_error = Some(msg);
                return self.render();
            }
        };
        let saved = self.apply_edit(which, e);
        if saved.is_none() {
            self.st.borrow_mut().edit_error =
                Some("Couldn't save. Unlock passwords and try again.");
            return self.render();
        }
        let id = saved;
        {
            let mut st = self.st.borrow_mut();
            st.editing = None;
            st.edit_error = None;
            st.selected = id;
        }
        *self.fields.borrow_mut() = None;
        self.reload();
    }

    /// Adds or updates through the vault; returns the login's id.
    fn apply_edit(&self, which: Option<Uuid>, e: Edited) -> Option<Uuid> {
        service::with_vault(|v| {
            let mut l = match which.and_then(|id| v.logins().ok()?.into_iter().find(|l| l.id == id))
            {
                Some(old) => old,
                None => Login::new(&e.origin, &e.username, &e.password),
            };
            let adding = which.is_none();
            l.origin = e.origin;
            l.username = e.username;
            l.password = SecretString::from(e.password);
            l.notes = e.notes;
            l.totp = e.totp.map(SecretString::from);
            if !adding {
                l.updated = Login::new("", "", "").updated;
            }
            let r = if adding {
                v.add_login(&l)
            } else {
                v.update_login(&l)
            };
            r.ok().map(|()| l.id)
        })
        .flatten()
    }

    fn delete(&self, id: Uuid) {
        let Some(l) = self.selected_login().filter(|l| l.id == id) else {
            return;
        };
        if service::with_vault(|v| v.delete_login(id)).is_none_or(|r| r.is_err()) {
            return;
        }
        let token = {
            let mut st = self.st.borrow_mut();
            st.deleted = Some(l.clone());
            st.undo_token += 1;
            st.selected = None;
            st.undo_token
        };
        self.undo_label.setStringValue(&NSString::from_str(&format!(
            "Deleted the password for {}.",
            host_of(&l.origin)
        )));
        self.undo_bar.setHidden(false);
        after(Duration::from_secs(UNDO_SECS), move || {
            if let Some(p) = page()
                && p.st.borrow().undo_token == token
            {
                p.forget_deleted();
            }
        });
        self.reload();
    }

    fn forget_deleted(&self) {
        self.st.borrow_mut().deleted = None;
        self.undo_bar.setHidden(true);
    }

    fn undo_delete(&self) {
        let Some(l) = self.st.borrow_mut().deleted.take() else {
            return;
        };
        self.undo_bar.setHidden(true);
        let id = l.id;
        if service::with_vault(|v| v.add_login(&l)).is_some_and(|r| r.is_ok()) {
            self.st.borrow_mut().selected = Some(id);
            self.reload();
        }
    }

    // ---- breach check ----

    /// Asks the range API (5-character hash prefix only) off the main thread.
    fn start_breach_check(&self) {
        let Some(cx) = crate::context::context() else {
            return;
        };
        if !prefs(&cx).breach_check || self.st.borrow().breach_running {
            return;
        }
        let jobs: Vec<(Uuid, String, String)> = self
            .st
            .borrow()
            .logins
            .iter()
            .map(|l| {
                let (prefix, suffix) = breach::split_hash(l.password.expose_secret());
                (l.id, prefix, suffix)
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.st.borrow_mut().breach_running = true;
        std::thread::spawn(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(10)))
                .build()
                .into();
            let mut ranges: HashMap<String, Option<String>> = HashMap::new();
            let mut found: Vec<(Uuid, u64)> = Vec::new();
            for (id, prefix, suffix) in jobs {
                let body = ranges.entry(prefix.clone()).or_insert_with(|| {
                    agent
                        .get(&format!("https://api.pwnedpasswords.com/range/{prefix}"))
                        .header("Add-Padding", "true")
                        .call()
                        .ok()
                        .and_then(|mut r| r.body_mut().read_to_string().ok())
                });
                if let Some(b) = body {
                    let n = breach::count_in_response(b, &suffix);
                    if n > 0 {
                        found.push((id, n));
                    }
                }
            }
            DispatchQueue::main().exec_async(move || {
                if let Some(p) = page() {
                    {
                        let mut st = p.st.borrow_mut();
                        st.breach_running = false;
                        st.breached = found.into_iter().collect();
                        let b = st.breached.clone();
                        st.issues = findings(&st.logins, &b);
                    }
                    p.rebuild_rows();
                }
            });
        });
    }

    // ---- import and export ----

    fn import_flow(&self) {
        let mtm = self.mtm;
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setMessage(Some(&NSString::from_str(
            "Choose a CSV file exported from another browser or password manager",
        )));
        let p2 = panel.clone();
        sheet::panel(&panel, mtm, move |ok| {
            if !ok {
                return;
            }
            let Some(path) = p2.URL().and_then(|u| u.path()) else {
                return;
            };
            let data = std::fs::read(path.to_string());
            let Some(p) = page() else { return };
            match data {
                Ok(d) => p.import_preview(d),
                Err(_) => notice(
                    mtm,
                    "Couldn't read that file",
                    "Onyx couldn't open the file you chose.",
                ),
            }
        });
    }

    fn import_preview(&self, data: Vec<u8>) {
        let mtm = self.mtm;
        let (rows, skipped) = match csv_io::import_counted(&data) {
            Ok(x) => x,
            Err(_) => {
                return notice(
                    mtm,
                    "That isn't a password file",
                    "Onyx couldn't find website and password columns. Export your passwords from the other browser as a CSV file and try again.",
                );
            }
        };
        if rows.is_empty() {
            return notice(
                mtm,
                "Nothing to import",
                &format!(
                    "The file has no usable passwords. {skipped} rows had no password or website."
                ),
            );
        }
        let (added, replace, same) = service::classify(&self.st.borrow().logins, &rows);
        let mut detail = format!("{added} new, {replace} would replace a saved password, {same} unchanged.");
        if skipped > 0 {
            detail.push_str(&format!(
                " {skipped} rows have no password or a website Onyx can't use, so they are skipped."
            ));
        }
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(&format!(
            "Import {} passwords?",
            rows.len()
        )));
        alert.setInformativeText(&NSString::from_str(&detail));
        alert.addButtonWithTitle(&NSString::from_str("Import"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        let rows = Rc::new(RefCell::new(Some(rows)));
        sheet::alert(&alert, mtm, move |r| {
            if r != NSAlertFirstButtonReturn {
                return;
            }
            let Some(rows) = rows.borrow_mut().take() else {
                return;
            };
            if replace == 0 {
                if let Some(p) = page() {
                    p.finish_import(&rows, skipped, false);
                }
                return;
            }
            // Replacing saved passwords needs its own yes; the default keeps what is saved.
            let again = NSAlert::new(mtm);
            again.setMessageText(&NSString::from_str(&format!("Replace {replace} saved passwords?")));
            again.setInformativeText(&NSString::from_str(
                "The file has a different password for sites and user names you already saved. The old passwords can't be brought back.",
            ));
            again.addButtonWithTitle(&NSString::from_str("Keep my saved passwords"));
            again.addButtonWithTitle(&NSString::from_str("Replace"));
            sheet::alert(&again, mtm, move |r| {
                if let Some(p) = page() {
                    p.finish_import(&rows, skipped, r != NSAlertFirstButtonReturn);
                }
            });
        });
    }

    fn finish_import(&self, rows: &[ImportRow], skipped: usize, replace: bool) {
        let report = service::import_rows(rows, replace);
        let text = match report {
            Some(Ok(ImportReport {
                added,
                updated,
                unchanged,
            })) => {
                format!(
                    "Added {added}, updated {updated}, already saved {unchanged}. {skipped} rows skipped."
                )
            }
            _ => "Couldn't import. Unlock passwords and try again.".to_owned(),
        };
        self.reload();
        notice(self.mtm, "Import finished", &text);
    }

    fn export_flow(&self) {
        let mtm = self.mtm;
        super::gate::authorize(Action::Export, AutofillAuth::EveryTime, move |ok| {
            if !ok {
                return;
            }
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str("Export your passwords?"));
            let has_totp = service::saved_logins().is_some_and(|l| l.iter().any(|l| l.totp.is_some()));
            alert.setInformativeText(&NSString::from_str(&export_warning(has_totp)));
            alert.addButtonWithTitle(&NSString::from_str("Export…"));
            alert.addButtonWithTitle(&NSString::from_str("Cancel"));
            sheet::alert(&alert, mtm, move |r| {
                if r != NSAlertFirstButtonReturn {
                    return;
                }
                let panel = NSSavePanel::savePanel(mtm);
                panel.setNameFieldStringValue(&NSString::from_str("Onyx passwords.csv"));
                let p2 = panel.clone();
                sheet::panel(&panel, mtm, move |ok| {
                    if !ok {
                        return;
                    }
                    let Some(path) = p2.URL().and_then(|u| u.path()) else {
                        return;
                    };
                    if export_to(&path.to_string()) {
                        notice(
                            mtm,
                            "Passwords exported",
                            "The file is not encrypted and holds every password in plain text. Delete it as soon as you've used it, and empty the Trash.",
                        );
                    } else {
                        notice(
                            mtm,
                            "Couldn't export",
                            "Onyx couldn't write the file. Nothing was exported.",
                        );
                    }
                });
            });
        });
    }
}

/// The warning before an export. The file never holds 2FA secrets, so say so when some exist.
fn export_warning(has_totp: bool) -> String {
    let mut s = "The file will hold every password in plain text. Anyone who can open it can read them. Keep it private and delete it when you're done. Don't save it to iCloud Drive or a shared folder.".to_owned();
    if has_totp {
        s.push_str(" Your 2FA secrets are not included in the file, so keep them somewhere else before you remove anything.");
    }
    s
}

/// Writes every login as CSV (owner-only permissions). False if locked or the write failed.
pub fn export_to(path: &str) -> bool {
    let Some(rows) = service::with_vault(|v| {
        v.logins().map(|ls| {
            ls.into_iter()
                .map(|l| ImportRow {
                    origin: l.origin,
                    username: l.username,
                    password: l.password,
                    notes: l.notes,
                    totp: l.totp,
                })
                .collect::<Vec<_>>()
        })
    })
    .and_then(Result::ok) else {
        return false;
    };
    let Ok(bytes) = csv_io::export(&rows) else {
        return false;
    };
    // The save panel already asked about replacing; `write_export` itself refuses to overwrite.
    let p = std::path::Path::new(path);
    if p.is_file() && std::fs::remove_file(p).is_err() {
        return false;
    }
    csv_io::write_export(p, &bytes).is_ok()
}

fn copy_plain(text: &str, _secs: u64) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: a constant pasteboard type and a copied string.
    unsafe {
        pb.setString_forType(
            &NSString::from_str(text),
            objc2_app_kit::NSPasteboardTypeString,
        )
    };
}

fn open_change_password(origin: &str) {
    if let Ok(url) = Url::parse(&change_password_url(origin))
        && let Some(b) = crate::features::window::browser()
    {
        b.open_tab(url);
    }
}

// ---- self-test access -------------------------------------------------------------------

/// Answers for the next sheets: the recovery codes typed into the prompt (None is Cancel).
/// `_typed` is ignored (setup no longer asks to type the last group); it keeps old callers building.
pub fn test_queue(_typed: Vec<String>, codes: Vec<Option<String>>) {
    TEST_CODES.with(|t| *t.borrow_mut() = codes);
}

/// Every recovery sheet shown so far (the first has no error line, a retry has one).
pub fn test_sheets() -> Vec<Retained<NSView>> {
    SHEETS.with(|s| s.borrow().clone())
}

/// The recovery code of the newest sheet. Test data only.
pub fn test_last_code() -> String {
    LAST_CODE.with(|c| c.borrow().clone())
}

/// (row titles, row subtitles) now in the list.
pub fn test_rows() -> Option<Vec<(String, String)>> {
    page().map(|p| {
        p.st.borrow()
            .rows
            .iter()
            .map(|r| (r.title.clone(), r.subtitle.clone()))
            .collect()
    })
}

/// The "…" menu's item titles.
pub fn test_menu() -> Vec<String> {
    page().map_or_else(Vec::new, |p| {
        (0..p.more_menu.numberOfItems()).filter_map(|i| p.more_menu.itemAtIndex(i)).map(|m| m.title().to_string()).collect()
    })
}

/// Runs the "…" menu item at `i` as if chosen.
pub fn test_menu_pick(i: usize) {
    if let (Some(p), Some((_, act))) = (page(), MENU.get(i)) {
        act(&p);
    }
}

/// Whether the recovery-code card shows.
pub fn test_reminder_visible() -> bool {
    page().is_some_and(|p| !p.reminder.isHidden())
}

pub fn test_view() -> Option<Retained<NSView>> {
    page().and_then(|p| p.window.contentView())
}

pub fn test_is_open() -> bool {
    page().is_some()
}

pub fn test_set_mode(m: usize) {
    if let Some(p) = page() {
        p.set_mode(Mode::ALL[m.min(2)]);
    }
}

pub fn test_search(q: &str) {
    if let Some(p) = page() {
        p.search.setStringValue(&NSString::from_str(q));
        p.set_query(q.to_owned());
    }
}

pub fn test_select(i: usize) {
    if let Some(p) = page() {
        p.select_index(i);
    }
}

pub fn test_close() {
    if let Some(p) = page() {
        p.window.close();
    }
    close();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(origin: &str, user: &str, pw: &str) -> Login {
        Login::new(origin, user, pw)
    }

    #[test]
    fn export_warning_mentions_icloud_and_missing_2fa_only_when_needed() {
        assert!(export_warning(false).contains("iCloud Drive or a shared folder"));
        assert!(!export_warning(false).contains("2FA"));
        assert!(export_warning(true).contains("2FA secrets are not included"));
    }

    #[test]
    fn weak_reused_and_breached_are_found() {
        let a = login("https://a.test", "x", "password1");
        let b = login("https://b.test", "y", "password1");
        let c = login("https://c.test", "z", "k9#Vq!2mZr8$Lw4Tx");
        let breached = HashMap::from([(c.id, 12u64)]);
        let f = findings(&[a.clone(), b.clone(), c.clone()], &breached);
        assert!(f[&a.id].contains(&Issue::Weak) && f[&a.id].contains(&Issue::Reused(2)));
        assert!(f[&b.id].contains(&Issue::Reused(2)));
        assert_eq!(f[&c.id], vec![Issue::Breached(12)]);
        assert!(findings(&[c], &HashMap::new()).is_empty());
    }

    #[test]
    fn rows_sort_filter_and_show_issues() {
        let a = login("https://zeta.test", "bob", "p");
        let b = login("https://alpha.test", "ann", "p");
        let rows = login_rows(&[a.clone(), b.clone()], "", None);
        assert_eq!(
            rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            ["alpha.test", "zeta.test"]
        );
        assert_eq!(login_rows(&[a.clone(), b.clone()], "BOB", None).len(), 1);
        let only = HashMap::from([(a.id, vec![Issue::Weak])]);
        let r = login_rows(&[a, b], "", Some(&only));
        assert_eq!((r.len(), r[0].subtitle.as_str()), (1, "Weak password"));
    }

    #[test]
    fn edit_form_is_checked() {
        let ok = parse_edit(" Example.com ", " me ", "pw", "", "n").unwrap();
        assert_eq!(
            (ok.origin.as_str(), ok.username.as_str()),
            ("https://example.com", "me")
        );
        assert!(parse_edit("", "u", "pw", "", "").is_err());
        assert!(parse_edit("a.test", "u", "", "", "").is_err());
        assert!(parse_edit("a.test", "u", "pw", "not base32!", "").is_err());
        assert!(
            parse_edit("a.test", "u", "pw", "JBSWY3DPEHPK3PXP", "")
                .unwrap()
                .totp
                .is_some()
        );
    }

    #[test]
    fn change_password_link_and_code_groups() {
        assert_eq!(
            change_password_url("https://a.test"),
            "https://a.test/.well-known/change-password"
        );
        assert_eq!(grouped("123456"), "123 456");
        let (c, left) = code_now("JBSWY3DPEHPK3PXP").unwrap();
        assert!(c.len() == 6 && (1..=30).contains(&left));
    }
}
