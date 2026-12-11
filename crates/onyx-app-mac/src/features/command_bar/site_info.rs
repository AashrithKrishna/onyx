//! The site info panel: a padlock beside the page's address that says how the page was reached
//! ("Connection is secure", "Not secure"), and opens a popover with the certificate's subject,
//! issuer and dates, and a way to Site settings. Everything here reads what WebKit already
//! decided; nothing is trusted or overridden.

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSControlStateValueOff, NSControlStateValueOn, NSImage, NSLayoutAttribute, NSPopover, NSPopoverBehavior, NSStackView,
    NSTextField, NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};
use objc2_foundation::{NSEdgeInsets, NSRect, NSRectEdge, NSSize, NSString};
use url::Url;

use crate::context::AppContext;
use crate::features::window::Browser;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// https, and nothing on the page came over plain http.
    Secure,
    /// https, but some of the page's content did not.
    Mixed,
    /// http to a site that is not on this Mac.
    NotSecure,
    /// A page served from this Mac.
    Local,
    /// Onyx's own pages, `about:`, files.
    Internal,
}

impl Status {
    pub fn title(self) -> &'static str {
        match self {
            Status::Secure => "Connection is secure",
            Status::Mixed => "Connection is partly secure",
            Status::NotSecure => "Connection is not secure",
            Status::Local => "This page is on your Mac",
            Status::Internal => "This is an Onyx or local page",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Status::Secure => "What you send to this site, and read from it, is encrypted.",
            Status::Mixed => "Some images, scripts or frames on this page were loaded without encryption.",
            Status::NotSecure => "Anything you send to this site, or read from it, can be seen by others on the network.",
            Status::Local => "It never left your computer.",
            Status::Internal => "There is no network connection to check.",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Status::Secure => "lock.fill",
            Status::Mixed => "exclamationmark.triangle",
            Status::NotSecure => "lock.open.fill",
            Status::Local | Status::Internal => "desktopcomputer",
        }
    }
}

fn is_local_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1") || host.ends_with(".localhost")
}

/// How the page at `url` was reached. `only_secure` is WebKit's `hasOnlySecureContent`.
pub fn status_of(url: &Url, only_secure: bool) -> Status {
    let local = url.host_str().is_some_and(is_local_host);
    match url.scheme() {
        "https" if only_secure => Status::Secure,
        "https" => Status::Mixed,
        "http" if local => Status::Local,
        "http" => Status::NotSecure,
        _ => Status::Internal,
    }
}

// MARK: - Reading a certificate

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cert {
    pub subject: String,
    pub issuer: String,
    /// "2026-12-06".
    pub not_before: String,
    pub not_after: String,
}

/// One DER element: (tag, content, what follows).
fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = b.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let n = usize::from(first & 0x7f);
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n].iter().fold(0usize, |a, &x| (a << 8) | usize::from(x));
        (len, &rest[n..])
    };
    (rest.len() >= len).then(|| (tag, &rest[..len], &rest[len..]))
}

/// The common name, else the organisation, of a DER `Name`.
fn name_text(name: &[u8]) -> String {
    let (mut cn, mut org) = (None, None);
    let mut sets = name;
    while let Some((_, set, rest)) = tlv(sets) {
        sets = rest;
        if let Some((_, atv, _)) = tlv(set)
            && let Some((0x06, oid, value)) = tlv(atv)
            && let Some((_, text, _)) = tlv(value)
        {
            let text = String::from_utf8_lossy(text).into_owned();
            match oid {
                [0x55, 0x04, 0x03] => cn = Some(text),
                [0x55, 0x04, 0x0a] => org = Some(text),
                _ => {}
            }
        }
    }
    cn.or(org).unwrap_or_default()
}

/// "261206110348Z" or "20261206110348Z" as "2026-12-06".
fn date_text(tag: u8, t: &[u8]) -> String {
    let s = String::from_utf8_lossy(t);
    let (year, rest) = match tag {
        0x17 if s.len() >= 6 => {
            let yy: u32 = s[..2].parse().unwrap_or(0);
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &s[2..])
        }
        0x18 if s.len() >= 8 => (s[..4].parse().unwrap_or(0), &s[4..]),
        _ => return String::new(),
    };
    if rest.len() < 4 {
        return String::new();
    }
    format!("{year:04}-{}-{}", &rest[..2], &rest[2..4])
}

pub fn parse_cert(der: &[u8]) -> Option<Cert> {
    let (_, cert, _) = tlv(der)?;
    let (_, tbs, _) = tlv(cert)?;
    let mut rest = tbs;
    let (mut tag, mut item, mut after) = tlv(rest)?;
    if tag == 0xa0 {
        // The version.
        (tag, item, after) = tlv(after)?;
    }
    // `item` is the serial number; then the signature algorithm, issuer, validity, subject.
    let _ = (tag, item);
    rest = after;
    let (_, _, r) = tlv(rest)?;
    let (_, issuer, r) = tlv(r)?;
    let (_, validity, r) = tlv(r)?;
    let (_, subject, _) = tlv(r)?;
    let (t1, nb, v) = tlv(validity)?;
    let (t2, na, _) = tlv(v)?;
    Some(Cert {
        subject: name_text(subject),
        issuer: name_text(issuer),
        not_before: date_text(t1, nb),
        not_after: date_text(t2, na),
    })
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecTrustGetCertificateCount(trust: *const c_void) -> isize;
    fn SecTrustGetCertificateAtIndex(trust: *const c_void, index: isize) -> *const c_void;
    fn SecCertificateCopyData(cert: *const c_void) -> *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataGetLength(data: *const c_void) -> isize;
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFRelease(cf: *const c_void);
}

/// `SecTrustRef` as WebKit declares it, so a debug build's encoding check accepts `serverTrust`.
#[repr(C)]
struct OpaqueSecTrust {
    _private: [u8; 0],
}

// SAFETY: matches the encoding of a `SecTrustRef` (`^{__SecTrust=}`); the type is only pointed to.
unsafe impl objc2::RefEncode for OpaqueSecTrust {
    const ENCODING_REF: objc2::encode::Encoding = objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("__SecTrust", &[]));
}

/// The leaf certificate of the page's connection, as WebKit validated it.
fn leaf_certificate(page: &onyx_engine_webkit::WebKitPage) -> Option<Cert> {
    // SAFETY: -[WKWebView serverTrust] is public API: a SecTrustRef the web view owns, or nil.
    let trust = unsafe { msg_send![page.web_view(), serverTrust] };
    let trust: *const OpaqueSecTrust = trust;
    let trust = trust.cast::<c_void>();
    if trust.is_null() {
        return None;
    }
    // SAFETY: `trust` is a live SecTrust; the certificate is borrowed from it, and the data
    // copied from the certificate is released here after its bytes are copied.
    let der = unsafe {
        if SecTrustGetCertificateCount(trust) < 1 {
            return None;
        }
        let cert = SecTrustGetCertificateAtIndex(trust, 0);
        if cert.is_null() {
            return None;
        }
        let data = SecCertificateCopyData(cert);
        if data.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize).to_vec();
        CFRelease(data);
        bytes
    };
    parse_cert(&der)
}

fn only_secure(page: &onyx_engine_webkit::WebKitPage) -> bool {
    // SAFETY: -[WKWebView hasOnlySecureContent] is a public BOOL property.
    unsafe { msg_send![page.web_view(), hasOnlySecureContent] }
}

/// The popover's lines: (heading, text) pairs below the status.
pub fn details(url: &Url, status: Status, cert: Option<&Cert>) -> Vec<(String, String)> {
    let mut out = vec![("Site".to_owned(), url.host_str().unwrap_or(url.as_str()).to_owned())];
    if let Some(c) = cert {
        for (k, v) in [
            ("Issued to", &c.subject),
            ("Issued by", &c.issuer),
            ("Valid from", &c.not_before),
            ("Expires", &c.not_after),
        ] {
            if !v.is_empty() {
                out.push((k.to_owned(), v.clone()));
            }
        }
    } else if matches!(status, Status::Secure | Status::Mixed) {
        out.push(("Certificate".to_owned(), "WebKit did not share its details".to_owned()));
    }
    out
}

// MARK: - The button and its popover

#[derive(Default)]
struct Ivars {
    window: std::cell::Cell<u64>,
}

define_class!(
    /// Target of the padlock button.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSiteInfoTarget"]
    #[ivars = Ivars]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(showInfo:))]
        fn show_info(&self, sender: Option<&AnyObject>) {
            let (Some(b), Some(button)) = (
                crate::features::window::find(self.ivars().window.get()),
                sender.and_then(|s| s.downcast_ref::<NSButton>()),
            ) else {
                return;
            };
            show_popover(&b, button);
        }

        #[unsafe(method(toggleAdBlocker:))]
        fn toggle_ad_blocker(&self, sender: Option<&AnyObject>) {
            self.flip(sender, true);
        }

        #[unsafe(method(toggleLighter:))]
        fn toggle_lighter(&self, sender: Option<&AnyObject>) {
            self.flip(sender, false);
        }

        #[unsafe(method(siteSettings:))]
        fn site_settings(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = crate::features::window::find(self.ivars().window.get()) {
                POPOVER.with(|p| {
                    if let Some(p) = p.borrow_mut().take() {
                        p.close();
                    }
                });
                crate::features::dispatch_action(&b.cx, "security.site_settings");
            }
        }
    }
);

impl Target {
    /// A padlock switch was clicked: saves it for the page's site and reloads the page.
    fn flip(&self, sender: Option<&AnyObject>, ad_blocker: bool) {
        let (Some(b), Some(on)) = (
            crate::features::window::find(self.ivars().window.get()),
            sender
                .and_then(|s| s.downcast_ref::<NSButton>())
                .map(|s| s.state() == NSControlStateValueOn),
        ) else {
            return;
        };
        if let Some((host, ..)) = crate::features::security::site_switches(&b.cx) {
            crate::features::security::set_site_switch(&b.cx, &host, ad_blocker, on);
        }
    }
}

pub struct SiteInfoUi {
    pub button: Retained<NSButton>,
    target: Retained<Target>,
}

thread_local! {
    static UIS: RefCell<Vec<(u64, Rc<SiteInfoUi>)>> = const { RefCell::new(Vec::new()) };
    static POPOVER: RefCell<Option<Retained<NSPopover>>> = const { RefCell::new(None) };
}

impl SiteInfoUi {
    fn new(mtm: MainThreadMarker, window: u64) -> SiteInfoUi {
        let target = Target::alloc(mtm).set_ivars(Ivars { window: std::cell::Cell::new(window) });
        // SAFETY: NSObject's designated initialiser.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        let obj: &AnyObject = &target;
        // SAFETY: `Target` implements `showInfo:` and the UI keeps it alive.
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(&NSString::from_str(""), Some(obj), Some(sel!(showInfo:)), mtm)
        };
        button.setBordered(false);
        button.setEnabled(false);
        let ui = SiteInfoUi { button, target };
        ui.set_status(Status::Internal);
        ui
    }

    fn set_status(&self, status: Status) {
        let label = format!("Site information: {}", status.title());
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(status.symbol()),
            Some(&NSString::from_str(&label)),
        );
        self.button.setImage(image.as_deref());
        self.button.setAccessibilityLabel(Some(&NSString::from_str(&label)));
        self.button.setToolTip(Some(&NSString::from_str(status.title())));
    }
}

fn label(mtm: MainThreadMarker, text: &str, size: onyx_core::fonts::Text, bold: bool, quiet: bool) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&crate::context::Typography.font(
        size,
        if bold { onyx_core::fonts::Weight::Semibold } else { onyx_core::fonts::Weight::Regular },
    )));
    if quiet {
        l.setTextColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
    }
    l.setPreferredMaxLayoutWidth(280.0);
    l
}

fn show_popover(b: &Rc<Browser>, button: &NSButton) {
    let mtm = b.cx.mtm;
    let Some(url) = b.current.borrow().clone() else { return };
    let page = b.shown_page();
    let secure = page.as_ref().is_none_or(|p| only_secure(p));
    let status = status_of(&url, secure);
    let cert = page.as_ref().and_then(|p| leaf_certificate(p));
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(6.0);
    stack.setEdgeInsets(NSEdgeInsets { top: 14.0, left: 16.0, bottom: 14.0, right: 16.0 });
    stack.addArrangedSubview(&label(mtm, status.title(), onyx_core::fonts::Text::Body, true, false));
    stack.addArrangedSubview(&label(mtm, status.detail(), onyx_core::fonts::Text::Label, false, true));
    for (k, v) in details(&url, status, cert.as_ref()) {
        stack.addArrangedSubview(&label(mtm, &k, onyx_core::fonts::Text::Caption, true, true));
        stack.addArrangedSubview(&label(mtm, &v, onyx_core::fonts::Text::Label, false, false));
    }
    let Some(ui) = UIS.with(|u| u.borrow().iter().find(|(w, _)| *w == b.id).map(|(_, ui)| ui.clone())) else {
        return;
    };
    let target: &AnyObject = &ui.target;
    if let Some((_, ad_blocker, lighter)) = crate::features::security::site_switches(&b.cx) {
        for (title, tip, on, action) in [
            ("Ad blocker on this site", "Blocks ads and trackers here. Turning it off reloads the page.", ad_blocker, sel!(toggleAdBlocker:)),
            ("Lighter mode", "Uses much less memory; the page's scripts run slower. Reloads the page.", lighter, sel!(toggleLighter:)),
        ] {
            // SAFETY: `Target` implements both actions; the popover's button keeps no strong reference.
            let check = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(title), Some(target), Some(action), mtm) };
            check.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
            check.setAccessibilityLabel(Some(&NSString::from_str(title)));
            check.setToolTip(Some(&NSString::from_str(tip)));
            stack.addArrangedSubview(&check);
        }
    }
    // SAFETY: `Target` implements `siteSettings:`; the leaked reference lives for the run.
    let settings = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str("Site settings\u{2026}"), Some(target), Some(sel!(siteSettings:)), mtm)
    };
    settings.setAccessibilityLabel(Some(&NSString::from_str("Site settings")));
    stack.addArrangedSubview(&settings);
    let size = stack.fittingSize();
    stack.setFrameSize(NSSize::new(size.width.max(320.0), size.height));
    let vc = NSViewController::new(mtm);
    let view: Retained<NSView> = Retained::into_super(stack);
    vc.setView(&view);
    let popover = NSPopover::new(mtm);
    popover.setBehavior(NSPopoverBehavior::Transient);
    popover.setContentViewController(Some(&vc));
    popover.showRelativeToRect_ofView_preferredEdge(NSRect::ZERO, button, NSRectEdge::MinY);
    POPOVER.with(|p| *p.borrow_mut() = Some(popover));
}

/// Opens window `window`'s padlock popover (the self-test reads it).
pub(crate) fn open_popover(window: u64) -> bool {
    let (Some(b), Some(ui)) = (
        crate::features::window::find(window),
        UIS.with(|u| u.borrow().iter().find(|(w, _)| *w == window).map(|(_, ui)| ui.clone())),
    ) else {
        return false;
    };
    show_popover(&b, &ui.button);
    true
}

/// The open padlock popover's content view.
pub(crate) fn popover_view() -> Option<Retained<NSView>> {
    POPOVER.with(|p| Some(p.borrow().as_ref()?.contentViewController()?.view()))
}

/// Closes the padlock popover.
pub(crate) fn close_popover() {
    POPOVER.with(|p| {
        if let Some(p) = p.borrow_mut().take() {
            p.close();
        }
    });
}

/// The padlock for window `cx`, for the toolbar.
pub fn toolbar_item(cx: &AppContext) -> Option<Retained<NSView>> {
    let b = crate::features::window::for_context(cx)?;
    let ui = Rc::new(SiteInfoUi::new(cx.mtm, b.id));
    let view: Retained<NSView> = Retained::into_super(Retained::into_super(ui.button.clone()));
    UIS.with(|u| u.borrow_mut().push((b.id, ui)));
    Some(view)
}

/// Redraws window `cx`'s padlock for the page it shows, once the window has taken the event.
pub fn refresh_soon(cx: &AppContext) {
    if let Some(b) = crate::features::window::for_context(cx) {
        let id = b.id;
        dispatch2::DispatchQueue::main().exec_async(move || refresh(id));
    }
}

fn refresh(window: u64) {
    let Some(b) = crate::features::window::find(window) else { return };
    let ui = UIS.with(|u| u.borrow().iter().find(|(w, _)| *w == window).map(|(_, ui)| ui.clone()));
    let Some(ui) = ui else { return };
    let url = b.current.borrow().clone();
    let status = match &url {
        Some(u) => status_of(u, b.shown_page().is_none_or(|p| only_secure(&p))),
        None => Status::Internal,
    };
    ui.set_status(status);
    ui.button.setEnabled(url.is_some());
}

#[cfg(test)]
mod tests {
    use super::*;

    const CERT: &str = "308201b230820158a003020102021418debb9a092f28c1e14fe427f476ab3fb8246ac0300a06082a8648ce3d040302303f310b300906035504061302555331143012060355040a0c0b4578616d706c65204f7267311a301806035504030c11736974652e6578616d706c652e74657374301e170d3236313230363131303334385a170d3336313230333131303334385a303f310b300906035504061302555331143012060355040a0c0b4578616d706c65204f7267311a301806035504030c11736974652e6578616d706c652e746573743059301306072a8648ce3d020106082a8648ce3d030107034200049d9a774f90705a04bda4c9e690f50027b6e4d5700b0ade468f7d6896ba8d6e587edfdcf7a6d2b7a4130ee201ff2ed8e6af6d67d6b1f5fddb347554e390603c89a3323030301d0603551d0e0416041499792b38d186d46fb19b8e8b440d95520074f7ad300f0603551d130101ff040530030101ff300a06082a8648ce3d0403020348003045022100c4aa95aca1366ff649eb8e3a8c17c39754416cfd4601e52a0697562a591984150220054442faa096717fadda2d8627df3806b7f65a7f93d82a01c193c2f535b4d246";

    fn der() -> Vec<u8> {
        (0..CERT.len() / 2)
            .map(|i| u8::from_str_radix(&CERT[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn a_real_certificate_gives_subject_issuer_and_dates() {
        let c = parse_cert(&der()).expect("parses");
        assert_eq!(c.subject, "site.example.test");
        assert_eq!(c.issuer, "site.example.test");
        assert_eq!(c.not_before, "2026-12-06");
        assert_eq!(c.not_after, "2036-12-03");
    }

    #[test]
    fn garbage_is_not_a_certificate() {
        assert_eq!(parse_cert(b""), None);
        assert_eq!(parse_cert(&[0x30, 0x05, 0x01]), None);
        let mut d = der();
        d.truncate(40);
        assert_eq!(parse_cert(&d), None);
    }

    #[test]
    fn status_follows_scheme_host_and_mixed_content() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert_eq!(status_of(&u("https://a.test/"), true), Status::Secure);
        assert_eq!(status_of(&u("https://a.test/"), false), Status::Mixed);
        assert_eq!(status_of(&u("http://a.test/"), true), Status::NotSecure);
        assert_eq!(status_of(&u("http://127.0.0.1:8080/"), true), Status::Local);
        assert_eq!(status_of(&u("http://localhost/"), true), Status::Local);
        assert_eq!(status_of(&u("onyx://welcome"), true), Status::Internal);
        assert_eq!(status_of(&u("about:blank"), true), Status::Internal);
    }

    #[test]
    fn details_list_the_certificate_lines_that_exist() {
        let u = Url::parse("https://a.test/").unwrap();
        let c = Cert { subject: "a.test".into(), issuer: "CA".into(), not_before: String::new(), not_after: "2030-01-01".into() };
        let d = details(&u, Status::Secure, Some(&c));
        let keys: Vec<_> = d.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["Site", "Issued to", "Issued by", "Expires"]);
        assert_eq!(details(&u, Status::Secure, None).last().unwrap().0, "Certificate");
        assert_eq!(details(&Url::parse("http://a.test/").unwrap(), Status::NotSecure, None).len(), 1);
    }
}
