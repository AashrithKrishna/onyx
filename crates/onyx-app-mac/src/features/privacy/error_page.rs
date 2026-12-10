//! Load-error page: a native overlay in Onyx's own words. It shows the failing host from the
//! committed URL and nothing the page supplied, so a page cannot fake it.

use std::cell::{Cell, OnceCell, RefCell};
use onyx_core::fonts::{Text, Weight};
use std::collections::HashMap;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSBox, NSBoxType, NSButton, NSColor, NSImage,
    NSImageView, NSLayoutAttribute, NSStackView, NSTextAlignment, NSTextField, NSTitlePosition,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_privacy::errors::{ErrorCopy, Kind, LoadError, classify, copy};
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;

pub const RETRY: &str = "privacy.error_retry";

/// What a notice page says: an icon, three lines and up to two buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeModel {
    pub symbol: &'static str,
    pub title: String,
    pub detail: String,
    pub hint: String,
    pub primary: String,
    pub primary_action: &'static str,
    pub secondary: Option<(String, &'static str)>,
}

fn symbol(kind: Kind) -> &'static str {
    match kind {
        Kind::Offline => "wifi.slash",
        Kind::HostNotFound => "questionmark.circle",
        Kind::NoAnswer => "clock",
        Kind::Certificate => "lock.slash",
        Kind::Other => "exclamationmark.triangle",
    }
}

pub fn error_model(e: &LoadError) -> NoticeModel {
    let ErrorCopy { title, detail, retry_label, hint } = copy(e);
    NoticeModel { symbol: symbol(e.kind), title, detail, hint, primary: retry_label, primary_action: RETRY, secondary: None }
}

/// The failed loads per tab. Cancelled and interrupted loads are never recorded.
#[derive(Default)]
pub struct ErrorStore {
    map: HashMap<Uuid, LoadError>,
}

impl ErrorStore {
    /// Records the failure of `tab`; false (nothing to show) for a cancelled load.
    pub fn record(&mut self, tab: Uuid, domain: &str, code: i64, failing: Option<Url>, attempted: Url, message: &str) -> bool {
        match classify(domain, code, failing, attempted, message) {
            Some(e) => {
                self.map.insert(tab, e);
                true
            }
            None => false,
        }
    }

    pub fn get(&self, tab: Uuid) -> Option<&LoadError> {
        self.map.get(&tab)
    }

    /// Forgets `tab`'s failure (it started a load or committed one); true when there was one.
    pub fn clear(&mut self, tab: Uuid) -> bool {
        self.map.remove(&tab).is_some()
    }
}

#[derive(Default)]
struct Ivars {
    window: Cell<u64>,
    primary: Cell<&'static str>,
    secondary: Cell<&'static str>,
}

define_class!(
    /// Target of a notice page's two buttons.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxNoticeTarget"]
    #[ivars = Ivars]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(primary:))]
        fn primary(&self, _s: Option<&AnyObject>) {
            self.fire(self.ivars().primary.get());
        }
        #[unsafe(method(secondary:))]
        fn secondary(&self, _s: Option<&AnyObject>) {
            self.fire(self.ivars().secondary.get());
        }
    }
);

impl Target {
    fn fire(&self, action: &'static str) {
        if action.is_empty() {
            return;
        }
        if let Some(b) = crate::features::window::find(self.ivars().window.get()) {
            crate::features::dispatch_action(&b.cx, action);
        }
    }
}

/// An opaque native page over the page area: icon, title, detail, hint, up to two buttons.
/// Only the empty cover is built with the window; the labels and buttons are built the first
/// time a page is shown (most sessions never see one).
pub struct Notice {
    pub view: Retained<NSView>,
    cover: Retained<NSBox>,
    window: u64,
    parts: OnceCell<Parts>,
}

struct Parts {
    icon: Retained<NSImageView>,
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    hint: Retained<NSTextField>,
    primary: Retained<NSButton>,
    secondary: Retained<NSButton>,
    target: Retained<Target>,
}

impl Notice {
    pub fn new(cx: &AppContext, window: u64, label: &str) -> Notice {
        let bx = NSBox::new(cx.mtm);
        bx.setBoxType(NSBoxType::Custom);
        bx.setTitlePosition(NSTitlePosition::NoTitle);
        bx.setBorderWidth(0.0);
        bx.setFillColor(&NSColor::windowBackgroundColor());
        bx.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        bx.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(800.0, 600.0)));
        bx.setHidden(true);
        bx.setAccessibilityLabel(Some(&NSString::from_str(label)));
        Notice { view: Retained::into_super(bx.clone()), cover: bx, window, parts: OnceCell::new() }
    }

    /// The labels and buttons, built on first use and put into the cover.
    fn parts(&self) -> &Parts {
        self.parts.get_or_init(|| {
            let mtm = MainThreadMarker::new().expect("notice pages are built on the main thread");
            let typography = crate::context::Typography;
            let target = Target::alloc(mtm).set_ivars(Ivars { window: Cell::new(self.window), ..Ivars::default() });
            // SAFETY: NSObject's designated initialiser.
            let target: Retained<Target> = unsafe { msg_send![super(target), init] };
            let obj: &AnyObject = &target;

            let text = |size: Text, weight: Weight| {
                let t = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
                t.setFont(Some(&typography.font(size, weight)));
                t.setAlignment(NSTextAlignment::Center);
                t.setPreferredMaxLayoutWidth(420.0);
                t
            };
            let title = text(Text::Heading, Weight::Bold);
            let detail = text(Text::Body, Weight::Regular);
            let hint = text(Text::Body, Weight::Regular);
            hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
            let icon = NSImageView::new(mtm);
            icon.setAccessibilityElement(false);
            // SAFETY: `Target` implements the actions and the notice keeps it alive.
            let (primary, secondary) = unsafe {
                (
                    NSButton::buttonWithTitle_target_action(&NSString::from_str(""), Some(obj), Some(sel!(primary:)), mtm),
                    NSButton::buttonWithTitle_target_action(&NSString::from_str(""), Some(obj), Some(sel!(secondary:)), mtm),
                )
            };
            primary.setKeyEquivalent(&NSString::from_str("\r"));

            let buttons = NSStackView::new(mtm);
            buttons.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
            buttons.setSpacing(10.0);
            buttons.addArrangedSubview(&secondary);
            buttons.addArrangedSubview(&primary);
            let stack = NSStackView::new(mtm);
            stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
            stack.setAlignment(NSLayoutAttribute::CenterX);
            stack.setSpacing(12.0);
            stack.setTranslatesAutoresizingMaskIntoConstraints(false);
            for v in [&*icon as &NSView, &title, &detail, &hint, &buttons] {
                stack.addArrangedSubview(v);
            }
            let holder = NSView::new(mtm);
            holder.addSubview(&stack);
            stack.centerXAnchor().constraintEqualToAnchor(&holder.centerXAnchor()).setActive(true);
            stack.centerYAnchor().constraintEqualToAnchor(&holder.centerYAnchor()).setActive(true);
            stack.widthAnchor().constraintLessThanOrEqualToConstant(460.0).setActive(true);
            self.cover.setContentView(Some(&holder));
            Parts { icon, title, detail, hint, primary, secondary, target }
        })
    }

    pub fn show(&self, m: &NoticeModel) {
        let p = self.parts();
        let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(m.symbol), None);
        p.icon.setImage(img.as_deref());
        for (field, text) in [(&p.title, &m.title), (&p.detail, &m.detail), (&p.hint, &m.hint)] {
            field.setStringValue(&NSString::from_str(text));
            field.setHidden(text.is_empty());
        }
        p.primary.setTitle(&NSString::from_str(&m.primary));
        p.primary.setAccessibilityLabel(Some(&NSString::from_str(&m.primary)));
        p.target.ivars().primary.set(m.primary_action);
        match &m.secondary {
            Some((label, action)) => {
                p.secondary.setTitle(&NSString::from_str(label));
                p.secondary.setAccessibilityLabel(Some(&NSString::from_str(label)));
                p.target.ivars().secondary.set(action);
                p.secondary.setHidden(false);
            }
            None => p.secondary.setHidden(true),
        }
        self.view.setHidden(false);
    }

    pub fn hide(&self) {
        self.view.setHidden(true);
    }
}

/// One window's error page and the failures of its tabs.
pub struct ErrorUi {
    pub store: RefCell<ErrorStore>,
    pub notice: Notice,
}

impl ErrorUi {
    pub fn new(cx: &AppContext, window: u64) -> ErrorUi {
        ErrorUi { store: RefCell::default(), notice: Notice::new(cx, window, "This page didn't load") }
    }

    /// Shows the selected tab's failure, or hides the page.
    pub fn refresh(&self, selected: Option<Uuid>) {
        match selected.and_then(|t| self.store.borrow().get(t).map(error_model)) {
            Some(m) => self.notice.show(&m),
            None => self.notice.hide(),
        }
    }

    pub fn failed_url(&self, tab: Option<Uuid>) -> Option<Url> {
        tab.and_then(|t| self.store.borrow().get(t).map(|e| e.url.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn offline_failure_shows_try_again_and_no_page_text() {
        let mut s = ErrorStore::default();
        let tab = Uuid::new_v4();
        assert!(s.record(tab, "NSURLErrorDomain", -1009, None, u("https://a.test/"), "PAGE SAID THIS"));
        let m = error_model(s.get(tab).unwrap());
        assert_eq!(m.primary, "Try again");
        assert_eq!(m.primary_action, RETRY);
        let all = format!("{} {} {} {}", m.title, m.detail, m.hint, m.primary);
        assert!(!all.contains("PAGE SAID") && all.contains("offline"));
        assert!(m.secondary.is_none());
    }

    #[test]
    fn error_page_uses_committed_url_host() {
        let mut s = ErrorStore::default();
        let tab = Uuid::new_v4();
        s.record(tab, "NSURLErrorDomain", -1003, Some(u("https://real.test/x")), u("https://other.test/"), "m");
        assert!(error_model(s.get(tab).unwrap()).detail.contains("real.test"));
    }

    #[test]
    fn cancelled_load_shows_nothing() {
        let mut s = ErrorStore::default();
        let tab = Uuid::new_v4();
        assert!(!s.record(tab, "NSURLErrorDomain", -999, None, u("https://a.test/"), "m"));
        assert!(!s.record(tab, "WebKitErrorDomain", 102, None, u("https://a.test/"), "m"));
        assert!(s.get(tab).is_none());
    }

    #[test]
    fn error_page_cleared_on_commit() {
        let mut s = ErrorStore::default();
        let tab = Uuid::new_v4();
        s.record(tab, "NSURLErrorDomain", -1001, None, u("https://a.test/"), "m");
        assert!(s.clear(tab));
        assert!(s.get(tab).is_none() && !s.clear(tab));
    }

    #[test]
    fn certificate_error_offers_no_proceed_button() {
        let mut s = ErrorStore::default();
        let tab = Uuid::new_v4();
        s.record(tab, "NSURLErrorDomain", -1202, None, u("https://a.test/"), "m");
        let m = error_model(s.get(tab).unwrap());
        assert!(m.secondary.is_none());
        assert!(!m.primary.to_lowercase().contains("proceed"));
    }
}
