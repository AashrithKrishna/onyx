//! The share sheet for the page's address, and the toolbar button that opens it.

use std::cell::Cell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSAccessibility, NSButton, NSImage, NSSharingServicePicker};
use objc2_foundation::{NSArray, NSRectEdge, NSString, NSURL};
use url::Url;

use crate::features::window::Browser;

/// Only web pages are shared: there is nothing useful in sharing `about:blank` or a file.
pub fn share_enabled(url: Option<&Url>) -> bool {
    url.is_some_and(|u| matches!(u.scheme(), "http" | "https"))
}

#[derive(Default)]
struct Ivars {
    window: Cell<u64>,
}

define_class!(
    /// Target of the toolbar Share button.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxShareTarget"]
    #[ivars = Ivars]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(share:))]
        fn share(&self, _s: Option<&AnyObject>) {
            if let Some(b) = crate::features::window::find(self.ivars().window.get()) {
                crate::features::dispatch_action(&b.cx, super::capture::SHARE);
            }
        }
    }
);

/// One window's Share button.
pub struct ShareUi {
    pub button: Retained<NSButton>,
    _target: Retained<Target>,
}

impl ShareUi {
    pub fn new(mtm: MainThreadMarker, window: u64) -> ShareUi {
        let target = Target::alloc(mtm).set_ivars(Ivars { window: Cell::new(window) });
        // SAFETY: NSObject's designated initialiser.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        let obj: &AnyObject = &target;
        let label = "Share this page";
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("square.and.arrow.up"),
            Some(&NSString::from_str(label)),
        );
        // SAFETY: `Target` implements `share:` and `ShareUi` keeps it alive.
        let button = unsafe {
            match &image {
                Some(i) => NSButton::buttonWithImage_target_action(i, Some(obj), Some(sel!(share:)), mtm),
                None => NSButton::buttonWithTitle_target_action(&NSString::from_str("Share"), Some(obj), Some(sel!(share:)), mtm),
            }
        };
        button.setBordered(false);
        button.setAccessibilityLabel(Some(&NSString::from_str(label)));
        button.setToolTip(Some(&NSString::from_str(label)));
        button.setEnabled(false);
        ShareUi { button, _target: target }
    }

    /// Enables the button for web pages only.
    pub fn refresh(&self, url: Option<&Url>) {
        self.button.setEnabled(share_enabled(url));
    }
}

/// Opens the system share sheet for the window's current page.
pub fn share(b: &Rc<Browser>) {
    let url = b.current.borrow().clone();
    share_url(b, url.as_ref());
}

/// Opens the system share sheet for `url` (a tab's menu shares its own tab).
pub fn share_url(b: &Rc<Browser>, url: Option<&Url>) {
    let Some(ns) = url.filter(|u| share_enabled(Some(u))).and_then(|u| NSURL::URLWithString(&NSString::from_str(u.as_str()))) else {
        b.toast("Open a website to share it.");
        return;
    };
    let item: Retained<AnyObject> = Retained::into_super(Retained::into_super(ns));
    let items = NSArray::from_retained_slice(&[item]);
    // SAFETY: the picker is made from an array of NSURL on the main thread.
    let picker = unsafe { NSSharingServicePicker::initWithItems(objc2::AnyThread::alloc(), &items) };
    let Some(anchor) = b.window.contentView() else { return };
    let rect = anchor.bounds();
    picker.showRelativeToRect_ofView_preferredEdge(rect, &anchor, NSRectEdge::MinY);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_disabled_for_non_http() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(share_enabled(Some(&u("https://example.com/"))));
        assert!(share_enabled(Some(&u("http://example.com/"))));
        for bad in ["about:blank", "file:///tmp/a.html", "data:text/html,hi", "onyx://welcome"] {
            assert!(!share_enabled(Some(&u(bad))), "{bad}");
        }
        assert!(!share_enabled(None));
    }
}
