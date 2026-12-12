//! Deleting what Remember what you read kept: the question asked when the setting is turned
//! off, and the button beside it in Settings › Privacy. Only the read passages go; history and
//! the page text behind "Save page text" are separate.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSView};
use objc2_foundation::NSString;

use crate::context::AppContext;

thread_local! {
    static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) };
    static CONTRIBUTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Adds the card to the Privacy page, once.
pub(crate) fn contribute_once() {
    if !CONTRIBUTED.with(|c| c.replace(true)) {
        crate::features::settings_ui::contribute(onyx_settings::Tab::Privacy, Box::new(body));
    }
}

/// Forgets every read passage. Returns how many.
pub(crate) fn delete_all() -> usize {
    super::history()
        .and_then(|h| h.db().borrow_mut().clear_passages().ok())
        .unwrap_or(0)
}

/// Remember what you read was just turned off: offers to forget what was already kept.
pub(crate) fn offer_to_delete(cx: &AppContext) {
    use objc2_foundation::ns_string;
    // The self-test flips settings in bulk; a question nobody answers would block every sheet after it.
    if crate::features::self_test::instant() {
        return;
    }
    let alert = NSAlert::new(cx.mtm);
    alert.setMessageText(ns_string!("Delete what Onyx remembered from pages you read?"));
    alert.setInformativeText(ns_string!(
        "Onyx no longer keeps the paragraphs you read. The ones it kept earlier can still be found from the search bar and the assistant. Your history list is not touched."
    ));
    alert.addButtonWithTitle(ns_string!("Delete"));
    alert.addButtonWithTitle(ns_string!("Keep"));
    crate::features::window::sheet::alert(&alert, cx.mtm, |response| {
        if response == NSAlertFirstButtonReturn {
            delete_all();
        }
    });
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxForgetReadingTarget"]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(deleteRead:))]
        fn delete_read_action(&self, _s: Option<&AnyObject>) {
            delete_all();
            if let Some(b) = crate::features::window::browser() {
                b.toast("What you read was deleted.");
            }
        }
    }
);

/// The Privacy page's card with the "Delete what was read" button.
pub(crate) fn body(cx: &AppContext) -> Retained<NSView> {
    use crate::features::settings_ui::window as sw;
    let mtm: MainThreadMarker = cx.mtm;
    // SAFETY: NSObject's designated initialiser.
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
    // SAFETY: `Target` implements `deleteRead:` and is kept in TARGET for the session.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str("Delete what was read"),
            Some(&*target as &AnyObject),
            Some(sel!(deleteRead:)),
            mtm,
        )
    };
    button.setAccessibilityLabel(Some(&NSString::from_str("Delete what Onyx remembered from pages you read")));
    TARGET.with(|t| *t.borrow_mut() = Some(target));
    let row = sw::simple_row(
        mtm,
        "Delete what was read",
        "Forgets the paragraphs kept by Remember what you read. Your history list stays.",
        &[&button],
    );
    sw::titled_card(mtm, "Saved reading", &[row])
}
