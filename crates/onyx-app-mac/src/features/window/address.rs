//! The address field: full URL while editing, the safe display form otherwise.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSTextField,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSMutableAttributedString, NSNotification, NSString,
    ns_string,
};
use onyx_core::fonts::{Text, Weight};
use onyx_core::url_input::{Navigation, RefusalReason, display};
use onyx_engine::PageView;

use super::look;
use super::theme_look::Tone;
use super::{Browser, browser, interpret_typed};

impl Browser {
    /// Cmd-T: the next address entered opens in a new tab.
    pub fn begin_new_tab(&self) {
        if crate::features::new_tab_intent(&self.cx) {
            return;
        }
        self.new_tab.set(true);
        self.field.setStringValue(ns_string!(""));
        self.focus_address();
    }

    pub(super) fn submit(&self) {
        self.notice.setHidden(true);
        let new_tab = self.new_tab.replace(false) || self.shown().is_none();
        match interpret_typed(&self.field.stringValue().to_string()) {
            Navigation::Go(u) if crate::features::privacy::page_files::view_source_of(self, &u) => {
            }
            Navigation::Go(u) | Navigation::Search(u) if new_tab => {
                self.open_tab(u);
                if let Some(page) = self.shown_page() {
                    self.window.makeFirstResponder(Some(&page.ns_view()));
                }
            }
            Navigation::Go(u) | Navigation::Search(u) => {
                if crate::features::pdf::navigate_away(self, &u) {
                    return;
                }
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
        if let Some(text) = self.docs_label() {
            return self.field.setStringValue(&NSString::from_str(&text));
        }
        let full = self
            .current
            .borrow()
            .as_ref()
            .map(|u| u.to_string())
            .unwrap_or_default();
        self.field.setStringValue(&NSString::from_str(&full));
    }

    /// "Onyx Docs › title" when the shown tab is a doc or the Docs home.
    fn docs_label(&self) -> Option<String> {
        let url = self.current.borrow().clone()?;
        let (name, title) = crate::features::docs::address_parts(self, &url)?;
        Some(match title {
            Some(t) => format!("{name} \u{203a} {t}"),
            None => name.to_owned(),
        })
    }

    /// Host with the registrable domain in bold, then the rest of the URL.
    pub(crate) fn show_display(&self) {
        let text = NSMutableAttributedString::new();
        let docs = self
            .current
            .borrow()
            .as_ref()
            .and_then(|u| crate::features::docs::address_parts(self, u));
        if let Some((name, title)) = docs {
            // Onyx Docs, never the `onyx-doc:` address.
            text.appendAttributedString(&self.styled(name, true));
            if let Some(t) = title {
                text.appendAttributedString(&self.styled(&format!(" \u{203a} {t}"), false));
            }
        } else if let Some(url) = self.current.borrow().as_ref() {
            let d = display(url);
            let full = self
                .cx
                .settings
                .borrow()
                .value_json("bar.show_full_url")
                .and_then(|v| v.as_bool())
                == Some(true);
            let (scheme, rest_full);
            let rest = if full {
                // `bar.show_full_url`: the scheme and the whole path, query and fragment.
                scheme = format!("{}://", url.scheme());
                rest_full = full_rest(url);
                text.appendAttributedString(&self.styled(&scheme, false));
                &rest_full
            } else if d.rest == "/" {
                ""
            } else {
                &d.rest
            };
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

    /// The registrable domain bold in full ink; the rest in the secondary ink.
    fn styled(&self, s: &str, bold: bool) -> Retained<NSAttributedString> {
        let font = (self.cx.typography).font_for(
            onyx_core::fonts::Role::UrlBar,
            Text::Body,
            if bold { Weight::Bold } else { Weight::Regular },
        );
        let ink = look::color(if bold { Tone::Ink } else { Tone::Ink2 });
        colored(s, &font, &ink)
    }

    /// Brighter pill while the field is editing.
    fn set_editing(&self, editing: bool) {
        let tone = if editing { Tone::Glass2 } else { Tone::Glass };
        self.pill.setFillColor(&look::color(tone));
    }
}

/// The port, path, query and fragment of `url`, untruncated (`/` alone is empty).
fn full_rest(url: &url::Url) -> String {
    let mut rest = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    if url.path() != "/" {
        rest.push_str(url.path());
    }
    if let Some(q) = url.query() {
        rest.push('?');
        rest.push_str(q);
    }
    if let Some(f) = url.fragment() {
        rest.push('#');
        rest.push_str(f);
    }
    rest
}

/// `s` in `font` and `color`.
pub(crate) fn colored(s: &str, font: &NSFont, color: &NSColor) -> Retained<NSAttributedString> {
    let (font, color): (&AnyObject, &AnyObject) = (font, color);
    // SAFETY: the attribute names are immutable extern statics.
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let attrs = NSDictionary::from_slices(&keys, &[font, color]);
    // SAFETY: the dictionary maps each attribute name to the type it requires (NSFont, NSColor).
    unsafe { NSAttributedString::new_with_attributes(&NSString::from_str(s), &attrs) }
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
            if let Some(b) = browser() {
                b.set_editing(true);
                if !b.new_tab.get() {
                    b.show_full();
                }
            }
            // SAFETY: forwards to NSTextField's implementation.
            unsafe { msg_send![super(self), becomeFirstResponder] }
        }

        /// The field editor asks its delegate (this field) for the right-click menu.
        #[unsafe(method(textView:menu:forEvent:atIndex:))]
        fn text_view_menu(
            &self,
            _text_view: &AnyObject,
            menu: &objc2_app_kit::NSMenu,
            _event: &objc2_app_kit::NSEvent,
            _index: usize,
        ) -> *mut objc2_app_kit::NSMenu {
            crate::features::command_bar::add_paste_and_go(menu);
            // The same menu the editor passed in, still owned by it.
            menu as *const objc2_app_kit::NSMenu as *mut objc2_app_kit::NSMenu
        }

        #[unsafe(method(textDidEndEditing:))]
        fn text_did_end_editing(&self, notification: &NSNotification) {
            // SAFETY: forwards to NSTextField's implementation, which sends the action on Return.
            let () = unsafe { msg_send![super(self), textDidEndEditing: notification] };
            if let Some(b) = browser() {
                b.new_tab.set(false);
                b.set_editing(false);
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

#[cfg(test)]
mod full_url_tests {
    #[test]
    fn full_rest_keeps_everything() {
        let u = url::Url::parse("https://a.example.com:8080/x/y?q=1#top").unwrap();
        assert_eq!(super::full_rest(&u), ":8080/x/y?q=1#top");
        assert_eq!(
            super::full_rest(&url::Url::parse("https://a.com/").unwrap()),
            ""
        );
    }
}
