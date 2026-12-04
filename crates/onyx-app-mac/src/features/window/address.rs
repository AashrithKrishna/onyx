//! The address field: full URL while editing, the safe display form otherwise.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSFontAttributeName, NSTextField};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSMutableAttributedString, NSNotification, NSString,
    ns_string,
};
use onyx_core::url_input::{Navigation, RefusalReason, display, interpret};
use onyx_engine::PageView;

use super::{Browser, SEARCH_TEMPLATE, browser};

pub(crate) const FIELD_SIZE: f64 = 13.0;

impl Browser {
    /// Cmd-T: the next address entered opens in a new tab.
    pub fn begin_new_tab(&self) {
        self.new_tab.set(true);
        self.field.setStringValue(ns_string!(""));
        self.focus_address();
    }

    pub(super) fn submit(&self) {
        self.notice.setHidden(true);
        let new_tab = self.new_tab.replace(false) || self.shown().is_none();
        match interpret(&self.field.stringValue().to_string(), SEARCH_TEMPLATE) {
            Navigation::Go(u) | Navigation::Search(u) if new_tab => {
                self.open_tab(u);
                if let Some(page) = self.shown_page() {
                    self.window.makeFirstResponder(Some(&page.ns_view()));
                }
            }
            Navigation::Go(u) | Navigation::Search(u) => {
                if let Some(page) = self.shown_page() {
                    page.load(&u);
                    self.window.makeFirstResponder(Some(&page.ns_view()));
                }
            }
            Navigation::Refused(RefusalReason::JavascriptScheme) => self.notice.setHidden(false),
            Navigation::Refused(RefusalReason::Empty) => {}
        }
    }

    /// The full URL, for editing.
    fn show_full(&self) {
        let full = self
            .current
            .borrow()
            .as_ref()
            .map(|u| u.to_string())
            .unwrap_or_default();
        self.field.setStringValue(&NSString::from_str(&full));
    }

    /// Host with the registrable domain in bold, then the rest of the URL.
    pub(crate) fn show_display(&self) {
        let text = NSMutableAttributedString::new();
        if let Some(url) = self.current.borrow().as_ref() {
            let d = display(url);
            let rest = if d.rest == "/" { "" } else { &d.rest };
            let parts: Vec<(&str, bool)> = if d.host.is_empty() {
                vec![(url.as_str(), false)]
            } else {
                let sub = d.host.strip_suffix(&d.registrable).unwrap_or(&d.host);
                let reg = if sub.len() == d.host.len() {
                    ""
                } else {
                    &d.registrable
                };
                vec![(sub, false), (reg, true), (rest, false)]
            };
            for (s, bold) in parts.into_iter().filter(|(s, _)| !s.is_empty()) {
                text.appendAttributedString(&self.styled(s, bold));
            }
        }
        self.field.setAttributedStringValue(&text);
    }

    fn styled(&self, s: &str, bold: bool) -> Retained<NSAttributedString> {
        let font = self.cx.typography.font(FIELD_SIZE, bold);
        let font: &AnyObject = &font;
        // SAFETY: NSFontAttributeName is an immutable extern static.
        let key = unsafe { NSFontAttributeName };
        let attrs = NSDictionary::from_slices(&[key], &[font]);
        // SAFETY: the attributes dictionary maps an attribute name to an NSFont, as required.
        unsafe { NSAttributedString::new_with_attributes(&NSString::from_str(s), &attrs) }
    }
}

define_class!(
    /// Shows the full URL while editing and the safe display form otherwise.
    // SAFETY: NSTextField may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSTextField))]
    #[name = "OnyxAddressField"]
    pub struct AddressField;

    impl AddressField {
        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            // A pending new tab starts from an empty field.
            if let Some(b) = browser().filter(|b| !b.new_tab.get()) {
                b.show_full();
            }
            // SAFETY: forwards to NSTextField's implementation.
            unsafe { msg_send![super(self), becomeFirstResponder] }
        }

        #[unsafe(method(textDidEndEditing:))]
        fn text_did_end_editing(&self, notification: &NSNotification) {
            // SAFETY: forwards to NSTextField's implementation, which sends the action on Return.
            let () = unsafe { msg_send![super(self), textDidEndEditing: notification] };
            if let Some(b) = browser() {
                b.new_tab.set(false);
                b.show_display();
            }
        }
    }
);

impl AddressField {
    pub(super) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSTextField's `init` gives an editable, bordered field.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}
