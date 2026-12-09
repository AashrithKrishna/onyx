//! Bring passwords over from another browser: a sheet with one row per installed browser (its
//! icon, three short steps, "Open export"), a drop zone and "Choose file…". A chosen or dropped
//! CSV runs the same preview and confirmations as the Passwords page's Import, then offers to
//! move the plain-text file to the Trash. Also the one-time "Bring your passwords into Onyx"
//! card after updating. Under `--self-test` sheets are only recorded (`test_*` at the bottom).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSBox, NSBoxType, NSButton, NSColor,
    NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSImageView, NSLayoutAttribute,
    NSModalResponseStop, NSOpenPanel, NSPasteboardTypeFileURL, NSStackView, NSTextField,
    NSTitlePosition, NSUserInterfaceLayoutOrientation, NSView, NSWorkspace,
    NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{NSArray, NSFileManager, NSPoint, NSRect, NSSize, NSString, NSURL};
use onyx_core::fonts::{Text, Weight};
use onyx_passwords::csv_io::{self, ImportRow};

use super::gate::Action;
use super::direct_import;
use super::service::{self, ImportReport};
use super::{Prefs, keys, lock, page};
use crate::context::{AppContext, Typography};
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::sheet;

const WIDTH: f64 = 480.0;
const TEXT_WIDTH: f64 = 300.0;

/// One browser the guide knows: how to find it and what to tell the person.
pub struct Spec {
    pub name: &'static str,
    pub bundle: &'static str,
    /// Opened in the app itself. None: only the app is opened and the steps give the menu path.
    pub url: Option<&'static str>,
    pub steps: &'static str,
}

/// Chromium browsers take their settings page as a URL. Arc has no page we can name from
/// outside, so it opens the app and the steps give the menu path.
pub const SPECS: [Spec; 15] = [
    Spec {
        name: "Chrome",
        bundle: "com.google.Chrome",
        url: Some("chrome://password-manager/settings"),
        steps: "1. Onyx opens Chrome's password settings.\n2. Click Export passwords, then Download file.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Arc",
        bundle: "company.thebrowser.Browser",
        url: None,
        steps: "1. Onyx opens Arc. Choose Arc > Settings > Passwords.\n2. Click the more button, then Export passwords.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Brave",
        bundle: "com.brave.Browser",
        url: Some("brave://password-manager/settings"),
        steps: "1. Onyx opens Brave's password settings.\n2. Click Export passwords, then Download file.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Edge",
        bundle: "com.microsoft.edgemac",
        url: Some("edge://settings/passwords"),
        steps: "1. Onyx opens Edge's password settings.\n2. Click the more button, then Export passwords.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Firefox",
        bundle: "org.mozilla.firefox",
        url: Some("about:logins"),
        steps: "1. Onyx opens your Firefox logins.\n2. Click the more button, then Export logins.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Zen",
        bundle: "app.zen-browser.zen",
        url: Some("about:logins"),
        steps: "1. Onyx opens your Zen logins.\n2. Click the more button, then Export logins.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Floorp",
        bundle: "one.ablaze.floorp",
        url: Some("about:logins"),
        steps: "1. Onyx opens your Floorp logins.\n2. Click the more button, then Export logins.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "LibreWolf",
        bundle: "io.gitlab.librewolf-community.librewolf",
        url: Some("about:logins"),
        steps: "1. Onyx opens your LibreWolf logins.\n2. Click the more button, then Export logins.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Waterfox",
        bundle: "net.waterfox.waterfox",
        url: Some("about:logins"),
        steps: "1. Onyx opens your Waterfox logins.\n2. Click the more button, then Export logins.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Apple Passwords",
        bundle: "com.apple.Passwords",
        url: None,
        steps: "1. Onyx opens Passwords.\n2. Choose File > Export All Passwords.\n3. Save the file, then add it below.",
    },
    // Before macOS 15 there is no Passwords app: Safari holds them.
    Spec {
        name: "Safari",
        bundle: "com.apple.Safari",
        url: None,
        steps: "1. Onyx opens Safari. Choose Safari > Settings > Passwords.\n2. Click the more button, then Export All Passwords.\n3. Save the file, then add it below.",
    },
    Spec {
        name: "Vivaldi",
        bundle: "com.vivaldi.Vivaldi",
        url: None,
        steps: "1. Click Import to read the passwords saved in Vivaldi.\n2. Onyx shows what is new before it adds anything.\n3. Or open Vivaldi, export a CSV file and add it below.",
    },
    Spec {
        name: "Opera",
        bundle: "com.operasoftware.Opera",
        url: None,
        steps: "1. Click Import to read the passwords saved in Opera.\n2. Onyx shows what is new before it adds anything.\n3. Or open Opera, export a CSV file and add it below.",
    },
    Spec {
        name: "Dia",
        bundle: "company.thebrowser.dia",
        url: None,
        steps: "1. Click Import to read the passwords saved in Dia.\n2. Onyx shows what is new before it adds anything.\n3. Or open Dia, export a CSV file and add it below.",
    },
    Spec {
        name: "Chromium",
        bundle: "org.chromium.Chromium",
        url: None,
        steps: "1. Click Import to read the passwords saved in Chromium.\n2. Onyx shows what is new before it adds anything.\n3. Or open Chromium, export a CSV file and add it below.",
    },
];

const PASSWORDS_APP: &str = "com.apple.Passwords";
const SAFARI: &str = "com.apple.Safari";

fn testing() -> bool {
    crate::features::self_test::instant()
}

fn app_path(bundle: &str) -> Option<String> {
    let url = NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle))?;
    Some(url.path()?.to_string())
}

thread_local! {
    static FAKE: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    static SHEETS: RefCell<Vec<(Retained<NSView>, Vec<String>)>> = const { RefCell::new(Vec::new()) };
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static PENDING_TRASH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static OFFERS: Cell<u32> = const { Cell::new(0) };
    static TARGET: RefCell<Option<Retained<FnTarget>>> = const { RefCell::new(None) };
    static DROPPED: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

fn installed(bundle: &str) -> bool {
    FAKE.with(|f| match &*f.borrow() {
        Some(list) => list.iter().any(|b| b == bundle),
        None => app_path(bundle).is_some(),
    })
}

/// The guide's rows: every known browser that is installed (Safari only without Passwords).
pub fn installed_browsers() -> Vec<&'static Spec> {
    let passwords = installed(PASSWORDS_APP);
    SPECS.iter().filter(|s| installed(s.bundle) && !(s.bundle == SAFARI && passwords)).collect()
}

fn target(mtm: MainThreadMarker) -> Retained<FnTarget> {
    TARGET.with(|t| t.borrow_mut().get_or_insert_with(|| FnTarget::new(mtm)).clone())
}

fn button(mtm: MainThreadMarker, title: &str, a11y: &str) -> Retained<NSButton> {
    // SAFETY: a button with no target or action yet; `FnTarget::bind` sets them.
    let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) };
    b.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    b.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    b
}

fn label(text: &str, role: Text, weight: Weight, secondary: bool, width: f64, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(role, weight)));
    l.setPreferredMaxLayoutWidth(width);
    if secondary {
        l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    l
}

fn stack(mtm: MainThreadMarker, vertical: bool, spacing: f64) -> Retained<NSStackView> {
    let s = NSStackView::new(mtm);
    s.setOrientation(if vertical { NSUserInterfaceLayoutOrientation::Vertical } else { NSUserInterfaceLayoutOrientation::Horizontal });
    s.setAlignment(if vertical { NSLayoutAttribute::Leading } else { NSLayoutAttribute::Top });
    s.setSpacing(spacing);
    s
}

/// Opens the browser's export page. Under the self-test it only records the click.
fn open_export(spec: &'static Spec) {
    if testing() {
        OPENED.with(|o| o.borrow_mut().push(spec.name.to_owned()));
        return;
    }
    let ws = NSWorkspace::sharedWorkspace();
    let Some(app) = ws.URLForApplicationWithBundleIdentifier(&NSString::from_str(spec.bundle)) else {
        return;
    };
    let config = NSWorkspaceOpenConfiguration::configuration();
    match spec.url.and_then(|u| NSURL::URLWithString(&NSString::from_str(u))) {
        Some(url) => ws.openURLs_withApplicationAtURL_configuration_completionHandler(&NSArray::from_retained_slice(&[url]), &app, &config, None),
        None => ws.openApplicationAtURL_configuration_completionHandler(&app, &config, None),
    }
}

// ---- the drop zone ----------------------------------------------------------------------

type OnFile = Rc<dyn Fn(PathBuf)>;

define_class!(
    /// A box that takes a dropped CSV file.
    // SAFETY: NSBox has no subclassing requirements beyond MainThreadOnly; no Drop.
    #[unsafe(super(NSBox))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxImportDropZone"]
    #[ivars = RefCell<Option<OnFile>>]
    struct DropZone;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for DropZone {}

    // SAFETY: the signatures match NSDraggingDestination.
    unsafe impl NSDraggingDestination for DropZone {
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if dropped_csv(sender).is_some() { NSDragOperation::Copy } else { NSDragOperation::None }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            let Some(path) = dropped_csv(sender) else { return Bool::NO };
            let f = self.ivars().borrow().clone();
            Bool::new(f.is_some_and(|f| {
                f(path);
                true
            }))
        }
    }
);

fn dropped_csv(info: &ProtocolObject<dyn NSDraggingInfo>) -> Option<PathBuf> {
    // SAFETY: a plain string constant.
    let text = info.draggingPasteboard().stringForType(unsafe { NSPasteboardTypeFileURL })?;
    let path = PathBuf::from(NSURL::URLWithString(&text)?.path()?.to_string());
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")).then_some(path)
}

fn drop_zone(mtm: MainThreadMarker, on_file: OnFile, chooser: &NSButton) -> Retained<NSView> {
    let zone = DropZone::alloc(mtm).set_ivars(RefCell::new(Some(on_file)));
    // SAFETY: NSBox's designated initialiser.
    let zone: Retained<DropZone> = unsafe { msg_send![super(zone), init] };
    zone.setBoxType(NSBoxType::Custom);
    zone.setTitlePosition(NSTitlePosition::NoTitle);
    zone.setBorderWidth(1.0);
    zone.setCornerRadius(8.0);
    zone.setBorderColor(&NSColor::separatorColor());
    zone.setFillColor(&NSColor::controlBackgroundColor());
    zone.setAccessibilityLabel(Some(&NSString::from_str("Drop a CSV file here")));
    // SAFETY: registers for file URLs dragged onto the box.
    unsafe { zone.registerForDraggedTypes(&NSArray::from_slice(&[NSPasteboardTypeFileURL])) };
    let inner = stack(mtm, true, 8.0);
    inner.setAlignment(NSLayoutAttribute::CenterX);
    inner.addArrangedSubview(&label("Drop the exported CSV file here", Text::Body, Weight::Regular, false, TEXT_WIDTH, mtm));
    inner.addArrangedSubview(chooser);
    zone.setContentViewMargins(NSSize::new(8.0, 16.0));
    zone.setContentView(Some(&inner));
    zone.heightAnchor().constraintEqualToConstant(84.0).setActive(true);
    Retained::into_super(Retained::into_super(zone))
}

// ---- the sheet ---------------------------------------------------------------------------

fn browser_row(mtm: MainThreadMarker, spec: &'static Spec) -> Retained<NSStackView> {
    let row = stack(mtm, false, 12.0);
    let ws = NSWorkspace::sharedWorkspace();
    let icon = NSImageView::imageViewWithImage(&ws.iconForFile(&NSString::from_str(&app_path(spec.bundle).unwrap_or_else(|| "/Applications".into()))), mtm);
    icon.setAccessibilityElement(false);
    icon.widthAnchor().constraintEqualToConstant(36.0).setActive(true);
    icon.heightAnchor().constraintEqualToConstant(36.0).setActive(true);
    let text = stack(mtm, true, 3.0);
    text.addArrangedSubview(&label(spec.name, Text::Body, Weight::Semibold, false, TEXT_WIDTH, mtm));
    text.addArrangedSubview(&label(spec.steps, Text::Caption, Weight::Regular, true, TEXT_WIDTH, mtm));
    text.widthAnchor().constraintEqualToConstant(TEXT_WIDTH).setActive(true);
    let open = button(mtm, "Open export", &format!("Open the password export in {}", spec.name));
    target(mtm).bind(&open, move |_| open_export(spec));
    let buttons = stack(mtm, true, 6.0);
    buttons.setAlignment(NSLayoutAttribute::Leading);
    if direct_import::for_bundle(spec.bundle).is_some() {
        let import = button(mtm, "Import", &format!("Import the saved passwords from {}", spec.name));
        target(mtm).bind(&import, move |_| {
            DIRECT_PICK.with(|d| d.set(Some(spec.bundle)));
            end_sheet();
        });
        buttons.addArrangedSubview(&import);
    }
    buttons.addArrangedSubview(&open);
    row.addArrangedSubview(&icon);
    row.addArrangedSubview(&text);
    row.addArrangedSubview(&buttons);
    row
}

/// The sheet's content: a heading line, a row per browser in `browsers`, the drop zone.
fn guide_view(mtm: MainThreadMarker, browsers: &[&'static Spec], on_file: OnFile, on_choose: Rc<dyn Fn()>) -> Retained<NSView> {
    let all = stack(mtm, true, 14.0);
    all.addArrangedSubview(&label(
        "Click Import to bring over a browser's saved passwords, or export them and add the file here. Onyx reads another browser's passwords only when you click Import.",
        Text::Caption,
        Weight::Regular,
        true,
        WIDTH,
        mtm,
    ));
    for spec in browsers {
        all.addArrangedSubview(&browser_row(mtm, spec));
    }
    if browsers.is_empty() {
        all.addArrangedSubview(&label(
            "Onyx didn't find a browser it can import from. Export a CSV file from your password manager, then add it below.",
            Text::Body,
            Weight::Regular,
            false,
            WIDTH,
            mtm,
        ));
    }
    let choose = button(mtm, "Choose file…", "Choose a CSV file to import");
    target(mtm).bind(&choose, move |_| on_choose());
    let zone = drop_zone(mtm, on_file, &choose);
    all.addArrangedSubview(&zone);
    zone.widthAnchor().constraintEqualToConstant(WIDTH).setActive(true);
    all.widthAnchor().constraintEqualToConstant(WIDTH).setActive(true);
    all.layoutSubtreeIfNeeded();
    all.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, all.fittingSize().height)));
    Retained::into_super(all)
}

/// [`show`] for a button that has no context at hand.
pub fn show_front() {
    if let Some(cx) = crate::context::context() {
        show(&cx);
    }
}

/// The guide as a sheet on the front window ("Import from another browser…").
pub fn show(cx: &AppContext) {
    let mtm = cx.mtm;
    let browsers = installed_browsers();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Import passwords from another browser"));
    alert.addButtonWithTitle(&NSString::from_str("Done"));
    let weak = RefCell::new(None::<Retained<NSAlert>>);
    let on_file: OnFile = Rc::new(|path| {
        // A drop closes the sheet, then imports (the sheet's own completion runs the import).
        DROPPED.with(|d| *d.borrow_mut() = Some(path));
        end_sheet();
    });
    let on_choose: Rc<dyn Fn()> = Rc::new(end_sheet);
    let view = guide_view(mtm, &browsers, on_file, on_choose);
    alert.setAccessoryView(Some(&view));
    if testing() {
        let names = browsers.iter().map(|b| b.name.to_owned()).collect();
        SHEETS.with(|s| s.borrow_mut().push((view, names)));
        return;
    }
    *weak.borrow_mut() = Some(alert.clone());
    GUIDE.with(|g| *g.borrow_mut() = Some(alert.clone()));
    sheet::alert(&alert, mtm, move |_| {
        GUIDE.with(|g| *g.borrow_mut() = None);
        let dropped = DROPPED.with(|d| d.borrow_mut().take());
        match dropped {
            Some(path) => import_file(path),
            None if DIRECT_PICK.with(|d| d.get()).is_some() => {
                if let Some(bundle) = DIRECT_PICK.with(|d| d.take()) {
                    direct_import::run(bundle);
                }
            }
            None if CHOOSE.with(|c| c.replace(false)) => choose_file(mtm),
            None => {}
        }
    });
}

thread_local! {
    static GUIDE: RefCell<Option<Retained<NSAlert>>> = const { RefCell::new(None) };
    static CHOOSE: Cell<bool> = const { Cell::new(false) };
    /// The browser whose "Import" button closed the sheet; its completion runs the import.
    static DIRECT_PICK: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Closes the guide sheet; its completion then imports the dropped file or opens the chooser.
fn end_sheet() {
    // Clone out first: ending the sheet runs its completion at once, which clears GUIDE.
    let alert = GUIDE.with(|g| g.borrow().clone());
    if let Some(alert) = alert {
        let window = alert.window();
        if let Some(parent) = window.sheetParent() {
            parent.endSheet_returnCode(&window, NSModalResponseStop);
        }
    }
}

fn choose_file(mtm: MainThreadMarker) {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str("Choose the CSV file you exported from your browser")));
    // SAFETY: legacy extension filter; the panel copies the array.
    #[allow(deprecated, reason = "no UTType feature enabled; the extension list is the same")]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[NSString::from_str("csv")])));
    let p2 = panel.clone();
    sheet::panel(&panel, mtm, move |ok| {
        if let (true, Some(path)) = (ok, p2.URL().and_then(|u| u.path())) {
            import_file(PathBuf::from(path.to_string()));
        }
    });
}

// ---- importing ---------------------------------------------------------------------------

/// A chosen or dropped file: read it, check it, unlock, preview, confirm, import, offer the Trash.
pub fn import_file(path: PathBuf) {
    let Some(cx) = crate::context::context() else { return };
    let mtm = cx.mtm;
    let Ok(data) = std::fs::read(&path) else {
        return page::notice(mtm, "Couldn't read that file", "Onyx couldn't open the file you chose.");
    };
    let (rows, skipped) = match csv_io::import_counted(&data) {
        Ok(x) => x,
        Err(_) => {
            return page::notice(
                mtm,
                "That isn't a password file",
                "Onyx couldn't find website and password columns. Export your passwords from the browser as a CSV file and try again.",
            );
        }
    };
    if rows.is_empty() {
        return page::notice(mtm, "Nothing to import", &format!("The file has no usable passwords. {skipped} rows had no password or website."));
    }
    let mode = Prefs::read(&cx.settings.borrow()).autofill_auth;
    let rows = Rc::new(rows);
    service::ensure_unlocked(Action::Show, mode, move |ok| {
        if ok {
            preview(mtm, path, rows, skipped);
        }
    });
}

/// Rows read straight from a browser (no file): unlock, then the same preview and confirmations.
pub fn import_direct(rows: Vec<ImportRow>, skipped: usize) {
    let Some(cx) = crate::context::context() else { return };
    let mtm = cx.mtm;
    let mode = Prefs::read(&cx.settings.borrow()).autofill_auth;
    let rows = Rc::new(rows);
    service::ensure_unlocked(Action::Show, mode, move |ok| {
        if ok {
            preview(mtm, PathBuf::new(), rows, skipped);
        }
    });
}

fn preview(mtm: MainThreadMarker, path: PathBuf, rows: Rc<Vec<ImportRow>>, skipped: usize) {
    let existing = service::saved_logins().unwrap_or_default();
    let (added, replace, same) = service::classify(&existing, &rows);
    if testing() {
        return finish(mtm, path, &rows, skipped, false);
    }
    let mut detail = format!("{added} new, {replace} would replace a saved password, {same} unchanged.");
    if skipped > 0 {
        detail.push_str(&format!(" {skipped} rows have no password or a website Onyx can't use, so they are skipped."));
    }
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&format!("Import {} passwords?", rows.len())));
    alert.setInformativeText(&NSString::from_str(&detail));
    alert.addButtonWithTitle(&NSString::from_str("Import"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    sheet::alert(&alert, mtm, move |r| {
        if r != NSAlertFirstButtonReturn {
            return;
        }
        if replace == 0 {
            return finish(mtm, path, &rows, skipped, false);
        }
        // Replacing saved passwords needs its own yes; the default keeps what is saved.
        let again = NSAlert::new(mtm);
        again.setMessageText(&NSString::from_str(&format!("Replace {replace} saved passwords?")));
        again.setInformativeText(&NSString::from_str(
            "The file has a different password for sites and user names you already saved. The old passwords can't be brought back.",
        ));
        again.addButtonWithTitle(&NSString::from_str("Keep my saved passwords"));
        again.addButtonWithTitle(&NSString::from_str("Replace"));
        sheet::alert(&again, mtm, move |r| finish(mtm, path, &rows, skipped, r != NSAlertFirstButtonReturn));
    });
}

fn finish(mtm: MainThreadMarker, path: PathBuf, rows: &[ImportRow], skipped: usize, replace: bool) {
    match service::import_rows(rows, replace) {
        Some(Ok(ImportReport { added, updated, unchanged })) => {
            page::refresh();
            let summary = format!("Added {added}, updated {updated}, already saved {unchanged}. {skipped} rows skipped.");
            ask_trash(mtm, path, &summary);
        }
        _ => page::notice(mtm, "Couldn't import", "Unlock passwords and try again."),
    }
}

fn ask_trash(mtm: MainThreadMarker, path: PathBuf, summary: &str) {
    if path.as_os_str().is_empty() {
        // Imported straight from a browser: there is no exported file to move.
        return page::notice(mtm, "Passwords imported", summary);
    }
    if testing() {
        return PENDING_TRASH.with(|p| *p.borrow_mut() = Some(path));
    }
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Move the exported file to the Trash?"));
    alert.setInformativeText(&NSString::from_str(&format!("{summary} It contains your passwords in plain text.")));
    alert.addButtonWithTitle(&NSString::from_str("Move to Trash"));
    alert.addButtonWithTitle(&NSString::from_str("Keep it"));
    sheet::alert(&alert, mtm, move |r| answer_trash(mtm, &path, r == NSAlertFirstButtonReturn));
}

fn answer_trash(mtm: MainThreadMarker, path: &Path, trash: bool) {
    if !trash {
        return;
    }
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    // SAFETY: a file URL of a file we just read; no result URL wanted.
    if NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).is_err() {
        page::notice(mtm, "Couldn't move the file", "Move the exported file to the Trash yourself; it contains your passwords in plain text.");
    }
}

// ---- the one-time card ---------------------------------------------------------------------

/// Whether the card shows: the manager is on, the card wasn't shown before, this is a normal
/// window, and the vault has no logins (no vault file yet, or an unlocked one that is empty; a
/// locked vault file means the person already uses passwords).
pub fn should_offer(enabled: bool, not_shown_yet: bool, private: bool, vault_exists: bool, unlocked_count: Option<usize>) -> bool {
    enabled && not_shown_yet && !private && (!vault_exists || unlocked_count == Some(0))
}

/// First launch with the password manager: "Bring your passwords into Onyx". Shown once.
pub fn offer(cx: &AppContext) {
    let (enabled, not_shown) = {
        let s = cx.settings.borrow();
        (s.get(&keys().enabled), s.get(&keys().offer_import))
    };
    let path = service::vault_path(&cx.data_dir);
    let count = if lock::is_unlocked() { service::saved_logins().map(|l| l.len()) } else { None };
    let private = cx.controller.borrow().is_private();
    // The memory bench runs a hidden copy: never a card there.
    if !should_offer(enabled, not_shown, private, path.exists(), count) || std::env::var_os("ONYX_HEADLESS").is_some() {
        return;
    }
    if testing() {
        cx.settings.borrow_mut().set(&keys().offer_import, false);
        OFFERS.with(|o| o.set(o.get() + 1));
        return;
    }
    let Ok(when) = DispatchTime::try_from(Duration::from_millis(1500)) else { return };
    let _ = DispatchQueue::main().after(when, || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // Only as a sheet on a visible browser window, never a free-floating box over other
        // apps; without one it waits for the next launch.
        let Some(b) = crate::features::window::browser().filter(|b| b.window.isVisible()) else { return };
        b.cx.settings.borrow_mut().set(&keys().offer_import, false);
        OFFERS.with(|o| o.set(o.get() + 1));
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("Bring your passwords into Onyx"));
        alert.setInformativeText(&NSString::from_str("Import the passwords saved in Chrome, Safari, Firefox or another browser. They stay on your Mac, locked with Touch ID."));
        alert.addButtonWithTitle(&NSString::from_str("Import…"));
        alert.addButtonWithTitle(&NSString::from_str("Not now"));
        sheet::alert_on(&alert, &b.window, move |r| {
            if r == NSAlertFirstButtonReturn
                && let Some(cx) = crate::context::context()
            {
                show(&cx);
            }
        });
    });
}

// ---- self-test hooks -----------------------------------------------------------------------

/// Pretend only these bundle ids are installed (None: ask the system).
pub fn test_fake_installed(list: Option<Vec<String>>) {
    FAKE.with(|f| *f.borrow_mut() = list);
}

/// Builds the guide without presenting it; returns its view and the browser names on it.
pub fn test_guide(cx: &AppContext) -> Option<(Retained<NSView>, Vec<String>)> {
    show(cx);
    SHEETS.with(|s| s.borrow().last().cloned())
}

/// Clicks "Open export" for a browser (recorded, nothing launches).
pub fn test_open(name: &str) -> Vec<String> {
    if let Some(spec) = SPECS.iter().find(|s| s.name == name) {
        open_export(spec);
    }
    OPENED.with(|o| o.borrow().clone())
}

/// Clicks "Import" for a browser (fakes from `direct_import::test_fake`).
pub fn test_import_direct(bundle: &str) {
    direct_import::run(match direct_import::for_bundle(bundle) {
        Some(d) => d.bundle,
        None => return,
    });
}

/// A file arriving from the drop zone or the chooser.
pub fn test_import(path: PathBuf) {
    import_file(path);
}

/// The file the Trash question is about, while it is open.
pub fn test_pending_trash() -> Option<PathBuf> {
    PENDING_TRASH.with(|p| p.borrow().clone())
}

/// Answers the Trash question: true is "Move to Trash", false is "Keep it".
pub fn test_answer_trash(trash: bool) {
    let (Some(path), Some(cx)) = (PENDING_TRASH.with(|p| p.borrow_mut().take()), crate::context::context()) else {
        return;
    };
    answer_trash(cx.mtm, &path, trash);
}

/// How many times the one-time card has been offered.
pub fn test_offers() -> u32 {
    OFFERS.with(|o| o.get())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_shows_only_for_an_empty_vault_once_in_a_normal_window() {
        assert!(should_offer(true, true, false, false, None), "no vault yet");
        assert!(should_offer(true, true, false, true, Some(0)), "unlocked and empty");
        assert!(!should_offer(true, true, false, true, None), "locked vault: already in use");
        assert!(!should_offer(true, true, false, true, Some(3)));
        assert!(!should_offer(false, true, false, false, None), "manager off");
        assert!(!should_offer(true, false, false, false, None), "shown before");
        assert!(!should_offer(true, true, true, false, None), "private window");
    }

    #[test]
    fn every_spec_has_three_steps_and_chromium_urls_use_their_own_scheme() {
        for s in &SPECS {
            assert_eq!(s.steps.lines().count(), 3, "{}", s.name);
        }
        assert!(SPECS[0].url.unwrap().starts_with("chrome://"));
        assert!(SPECS[2].url.unwrap().starts_with("brave://"));
        assert!(SPECS[3].url.unwrap().starts_with("edge://"));
    }
}
