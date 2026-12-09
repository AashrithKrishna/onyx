//! Sharing a doc: the system share picker with the doc exported as a PDF, plus Onyx's own rows
//! ("Email as Word", "Email as PDF", "Save to iCloud Drive and collaborate"). Exports go in a
//! temporary folder that is deleted when sharing finishes or is cancelled. Nothing is ever sent
//! without the user choosing a service and pressing its own Send.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, Message, define_class};
use objc2_app_kit::*;
use objc2_foundation::*;

use super::export::{Page, to_docx, to_pdf};
use crate::context::AppContext;

type DocProvider = Box<
    dyn Fn(
        &AppContext,
    ) -> Option<(
        Retained<NSAttributedString>,
        String,
        Option<Retained<NSView>>,
    )>,
>;

/// The doc being shared (for the "collaborate" row): its text, title and the button to anchor to.
type Shared = (Retained<NSAttributedString>, String, Option<Retained<NSView>>);

thread_local! {
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
    static PROVIDER: RefCell<Option<DocProvider>> = const { RefCell::new(None) };
    /// The running share: its temp folder, and the delegate the services call back (services
    /// only hold their delegate weakly).
    static ACTIVE: RefCell<Option<(PathBuf, Retained<ShareDelegate>)>> = const { RefCell::new(None) };
}

/// The editor says how to get the open doc: its text, its title and the share button to anchor
/// the picker to (the window when none).
pub fn set_doc_provider(
    f: impl Fn(
        &AppContext,
    ) -> Option<(
        Retained<NSAttributedString>,
        String,
        Option<Retained<NSView>>,
    )> + 'static,
) {
    PROVIDER.with(|p| *p.borrow_mut() = Some(Box::new(f)));
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxShareDelegate"]
    struct ShareDelegate;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for ShareDelegate {}

    // SAFETY: the signatures match NSSharingServicePickerDelegate.
    unsafe impl NSSharingServicePickerDelegate for ShareDelegate {
        #[unsafe(method_id(sharingServicePicker:sharingServicesForItems:proposedSharingServices:))]
        fn services_for(
            &self,
            _picker: &NSSharingServicePicker,
            _items: &NSArray,
            proposed: &NSArray<NSSharingService>,
        ) -> Retained<NSArray<NSSharingService>> {
            let mut all: Vec<Retained<NSSharingService>> = ACTIVE.with(|a| {
                a.borrow()
                    .as_ref()
                    .map(|(dir, _)| custom_services(self.mtm(), dir))
                    .unwrap_or_default()
            });
            all.extend(proposed.iter());
            NSArray::from_retained_slice(&all)
        }

        #[unsafe(method_id(sharingServicePicker:delegateForSharingService:))]
        fn delegate_for(
            &self,
            _picker: &NSSharingServicePicker,
            _service: &NSSharingService,
        ) -> Option<Retained<ProtocolObject<dyn NSSharingServiceDelegate>>> {
            Some(ProtocolObject::from_retained(self.retain()))
        }

        #[unsafe(method(sharingServicePicker:didChooseSharingService:))]
        fn did_choose(&self, _picker: &NSSharingServicePicker, service: Option<&NSSharingService>) {
            // Dismissed without a choice: nothing will be sent, so the exports go now.
            if service.is_none() {
                finish();
            }
        }
    }

    // SAFETY: the signatures match NSSharingServiceDelegate.
    unsafe impl NSSharingServiceDelegate for ShareDelegate {
        #[unsafe(method(sharingService:didShareItems:))]
        fn did_share(&self, _service: &NSSharingService, _items: &NSArray) {
            finish();
        }

        #[unsafe(method(sharingService:didFailToShareItems:error:))]
        fn did_fail(&self, _service: &NSSharingService, _items: &NSArray, _error: &NSError) {
            finish();
        }
    }
);

/// Deletes the temp exports and lets the delegate go.
fn finish() {
    if let Some((dir, _)) = ACTIVE.with(|a| a.borrow_mut().take()) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Folders left by a crash or a force quit during an earlier share.
fn sweep_stale() {
    let Ok(rd) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() > 3600));
        if name.starts_with("onyx-share-") && old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn file_url(p: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()))
}

/// The one-file item list the sharing APIs take.
fn items_for(p: &Path) -> Retained<NSArray> {
    // SAFETY: an array of one NSURL, typed loosely as the sharing APIs declare.
    unsafe { Retained::cast_unchecked(NSArray::from_retained_slice(&[file_url(p)])) }
}

fn symbol(name: &str, label: &str) -> Retained<NSImage> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(label)),
    )
    .unwrap_or_default()
}

fn title_of(dir: &Path) -> String {
    std::fs::read_dir(dir)
        .ok()
        .and_then(|mut r| r.find_map(|e| e.ok()))
        .and_then(|e| {
            e.path()
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

pub(super) fn compose_email(file: &Path, subject: &str) -> bool {
    let Some(svc) =
        NSSharingService::sharingServiceNamed(unsafe { NSSharingServiceNameComposeEmail })
    else {
        return false;
    };
    svc.setSubject(Some(&NSString::from_str(subject)));
    let items = items_for(file);
    // SAFETY: the items are file URLs, which the mail service accepts.
    unsafe {
        if !svc.canPerformWithItems(Some(&items)) {
            return false;
        }
        let me = ACTIVE.with(|a| a.borrow().as_ref().map(|(_, d)| d.clone()));
        if let Some(d) = me {
            svc.setDelegate(Some(ProtocolObject::from_ref(&*d)));
            // The service holds its delegate weakly, and the mail window outlives this call: keep it.
            std::mem::forget(svc.clone());
        }
        svc.performWithItems(&items);
    }
    true
}

fn custom_services(_mtm: MainThreadMarker, dir: &Path) -> Vec<Retained<NSSharingService>> {
    let title = title_of(dir);
    let mut out = vec![];
    for (label, ext, icon) in [
        ("Email as Word (.docx)", "docx", "envelope"),
        ("Email as PDF", "pdf", "envelope.badge"),
    ] {
        let file = dir.join(format!("{title}.{ext}"));
        let subject = title.clone();
        let handler = RcBlock::new(move || {
            compose_email(&file, &subject);
        });
        out.push(
            NSSharingService::initWithTitle_image_alternateImage_handler(
                NSSharingService::alloc(),
                &NSString::from_str(label),
                &symbol(icon, label),
                None,
                &handler,
            ),
        );
    }
    let label = "Save to iCloud Drive and collaborate";
    let handler = RcBlock::new(move || {
        let shared = SHARED.with(|c| c.borrow().clone());
        if let (Some((attr, title, anchor)), Some(cx)) = (shared, crate::context::context()) {
            collaborate(&cx, &attr, &title, anchor.as_deref());
        }
    });
    out.push(NSSharingService::initWithTitle_image_alternateImage_handler(
        NSSharingService::alloc(),
        &NSString::from_str(label),
        &symbol("icloud.and.arrow.up", label),
        None,
        &handler,
    ));
    out
}

/// A doc's title as a safe file name.
pub fn file_stem(title: &str) -> String {
    let s: String = title
        .chars()
        .map(|c| {
            if matches!(c, '/' | ':' | '\\') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let s = s.trim().trim_start_matches('.');
    if s.is_empty() {
        "Untitled".into()
    } else {
        s.chars().take(80).collect()
    }
}

/// Exports `title` as .docx and .pdf into a fresh temp folder; the pair of paths.
pub fn export_pair(
    attr: &NSAttributedString,
    title: &str,
) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let dir = std::env::temp_dir().join(format!("onyx-share-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = file_stem(title);
    let (docx, pdf) = (
        dir.join(format!("{stem}.docx")),
        dir.join(format!("{stem}.pdf")),
    );
    let r = to_docx(attr)
        .and_then(|b| std::fs::write(&docx, b).map_err(|e| e.to_string()))
        .and_then(|()| to_pdf(attr, Page::for_locale()))
        .and_then(|b| std::fs::write(&pdf, b).map_err(|e| e.to_string()));
    match r {
        Ok(()) => Ok((dir, docx, pdf)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

/// What the share button would share now (for the self-test): the text, title and anchor.
pub fn provided(cx: &AppContext) -> Option<(Retained<NSAttributedString>, String, Option<Retained<NSView>>)> {
    PROVIDER.with(|p| p.borrow().as_ref().and_then(|f| f(cx)))
}

/// The share button: shows the picker for the open doc (the editor registers it with
/// `set_doc_provider`).
pub fn show(cx: &AppContext) {
    let doc = PROVIDER.with(|p| p.borrow().as_ref().and_then(|f| f(cx)));
    match doc {
        Some((attr, title, anchor)) => show_for(cx, &attr, &title, anchor.as_deref()),
        None => toast(cx, "Open a doc to share it."),
    }
}

fn toast(cx: &AppContext, m: &str) {
    if let Some(b) = crate::features::window::normal() {
        b.toast(m);
    } else {
        crate::features::window::sheet::notice(cx.mtm, m, None);
    }
}

pub fn show_for(cx: &AppContext, attr: &NSAttributedString, title: &str, anchor: Option<&NSView>) {
    sweep_stale();
    finish();
    SHARED.with(|c| *c.borrow_mut() = Some((NSAttributedString::initWithAttributedString(NSAttributedString::alloc(), attr), title.to_owned(), anchor.map(|a| a.retain()))));
    let (dir, _docx, pdf) = match export_pair(attr, title) {
        Ok(t) => t,
        Err(e) => return toast(cx, &format!("Onyx could not prepare the doc to share: {e}")),
    };
    let delegate: Retained<ShareDelegate> = {
        // SAFETY: NSObject's designated initialiser.
        let this = ShareDelegate::alloc(cx.mtm).set_ivars(());
        unsafe { objc2::msg_send![super(this), init] }
    };
    ACTIVE.with(|a| *a.borrow_mut() = Some((dir, delegate.clone())));
    let items = items_for(&pdf);
    // SAFETY: the items are a file URL.
    let picker =
        unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
    picker.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let view = anchor
        .map(|v| v.retain())
        .or_else(|| cx.window.contentView());
    let Some(view) = view else { return finish() };
    let rect = if anchor.is_some() {
        view.bounds()
    } else {
        NSRect::new(
            NSPoint::new(
                view.bounds().size.width - 60.0,
                view.bounds().size.height - 40.0,
            ),
            NSSize::new(1.0, 1.0),
        )
    };
    picker.showRelativeToRect_ofView_preferredEdge(rect, &view, NSRectEdge::MinY);
}

/// Copies the doc as .docx into `dest` (a folder in iCloud Drive; created if missing) and returns
/// the file. The caller then offers the system share sheet for that file.
pub fn save_to_folder(
    attr: &NSAttributedString,
    title: &str,
    dest: &Path,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let file = dest.join(format!("{}.docx", file_stem(title)));
    super::export::write_atomic(&file, &to_docx(attr)?).map_err(|e| e.to_string())?;
    Ok(file)
}

/// `~/Library/Mobile Documents/com~apple~CloudDocs/Onyx Docs`, when iCloud Drive is on.
pub fn icloud_folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let drive = PathBuf::from(home).join("Library/Mobile Documents/com~apple~CloudDocs");
    drive.is_dir().then(|| drive.join("Onyx Docs"))
}

/// "Save to iCloud Drive and collaborate...": saves a .docx in iCloud Drive and opens the system
/// share sheet for it (where macOS offers Collaborate for files in iCloud Drive).
pub fn collaborate(
    cx: &AppContext,
    attr: &NSAttributedString,
    title: &str,
    anchor: Option<&NSView>,
) {
    let Some(dest) = icloud_folder() else {
        return toast(
            cx,
            "iCloud Drive is turned off on this Mac. Turn it on in System Settings to collaborate.",
        );
    };
    match save_to_folder(attr, title, &dest) {
        Ok(file) => {
            let items = items_for(&file);
            // SAFETY: the items are a file URL.
            let picker = unsafe {
                NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items)
            };
            if let Some(view) = anchor
                .map(|v| v.retain())
                .or_else(|| cx.window.contentView())
            {
                let b = view.bounds();
                picker.showRelativeToRect_ofView_preferredEdge(
                    NSRect::new(
                        NSPoint::new(b.size.width - 60.0, b.size.height - 40.0),
                        NSSize::new(1.0, 1.0),
                    ),
                    &view,
                    NSRectEdge::MinY,
                );
            }
        }
        Err(e) => toast(cx, &format!("Onyx could not save to iCloud Drive: {e}")),
    }
}

/// What the system offers for a file (used by the self-test): (listed service titles, email
/// service exists and can take the file, AirDrop likewise).
pub struct Probe {
    pub listed: Vec<String>,
    pub email: (bool, bool),
    pub airdrop: (bool, bool),
    pub messages: (bool, bool),
    pub notes: (bool, bool),
}

#[allow(deprecated)] // the picker's menu item has no list of services to read
pub fn probe(file: &Path) -> Probe {
    let items = items_for(file);
    let named = |n: &NSString| {
        let s = NSSharingService::sharingServiceNamed(n);
        // SAFETY: the items are a file URL.
        (
            s.is_some(),
            s.is_some_and(|s| unsafe { s.canPerformWithItems(Some(&items)) }),
        )
    };
    // SAFETY: the service name constants are NSStrings; the items are file URLs.
    unsafe {
        let listed = NSSharingService::sharingServicesForItems(&items)
            .iter()
            .map(|s| s.title().to_string())
            .collect();
        Probe {
            listed,
            email: named(NSSharingServiceNameComposeEmail),
            airdrop: named(NSSharingServiceNameSendViaAirDrop),
            messages: named(&NSString::from_str("com.apple.share.Messages.window")),
            notes: named(&NSString::from_str("com.apple.Notes.SharingExtension")),
        }
    }
}

/// Self-test: one whole share without the picker: the exports exist, the custom rows are the
/// ones the picker adds, and the "did share" callback deletes the temp folder.
/// Returns (custom row titles, folder existed, folder gone afterwards).
pub fn selftest_cycle(
    mtm: MainThreadMarker,
    attr: &NSAttributedString,
    title: &str,
) -> Result<(Vec<String>, bool, bool), String> {
    finish();
    let (dir, docx, pdf) = export_pair(attr, title)?;
    let existed = docx.is_file() && pdf.is_file();
    // SAFETY: NSObject's designated initialiser.
    let delegate: Retained<ShareDelegate> =
        unsafe { objc2::msg_send![super(ShareDelegate::alloc(mtm).set_ivars(())), init] };
    let rows = custom_services(mtm, &dir)
        .iter()
        .map(|s| s.title().to_string())
        .collect();
    ACTIVE.with(|a| *a.borrow_mut() = Some((dir.clone(), delegate.clone())));
    let svc = NSSharingService::sharingServiceNamed(unsafe { NSSharingServiceNameComposeEmail })
        .ok_or("no mail service")?;
    let items = items_for(&pdf);
    // SAFETY: the callback the system sends when a share completes.
    unsafe { objc2::msg_send![&*delegate, sharingService: &*svc, didShareItems: &*items] }
    Ok((rows, existed, !dir.exists()))
}
