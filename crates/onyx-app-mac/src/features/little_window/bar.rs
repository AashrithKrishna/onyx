//! The Little window's bar: back, forward, reload, the address field, "Promote to tab" and an
//! "Open in…" pop-up. It only draws; `panel` wires its actions.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSImage, NSPopUpButton, NSStackView, NSStackViewGravity,
    NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSEdgeInsets, NSString, ns_string};
use uuid::Uuid;

/// Height of the bar in points.
pub const HEIGHT: f64 = 40.0;

pub struct Bar {
    pub view: Retained<NSStackView>,
    pub back: Retained<NSButton>,
    pub forward: Retained<NSButton>,
    pub field: Retained<NSTextField>,
    pub promote: Retained<NSButton>,
    pub open_in: Retained<NSPopUpButton>,
}

impl Bar {
    /// `target` implements `goBack:`, `goForward:`, `reload:`, `addressEntered:`, `promote:`
    /// and `openIn:`.
    pub fn new(mtm: MainThreadMarker, target: &AnyObject) -> Bar {
        let button = |symbol: &NSString, label: &NSString, action| {
            let image =
                NSImage::imageWithSystemSymbolName_accessibilityDescription(symbol, Some(label))
                    .expect("SF Symbol exists");
            // SAFETY: the target implements the action selector and outlives the button.
            let b = unsafe {
                NSButton::buttonWithImage_target_action(&image, Some(target), Some(action), mtm)
            };
            b.setBordered(false);
            b.setAccessibilityLabel(Some(label));
            b.setToolTip(Some(label));
            b
        };
        let back = button(ns_string!("chevron.left"), ns_string!("Back"), sel!(goBack:));
        let forward = button(
            ns_string!("chevron.right"),
            ns_string!("Forward"),
            sel!(goForward:),
        );
        let reload = button(
            ns_string!("arrow.clockwise"),
            ns_string!("Reload"),
            sel!(reload:),
        );
        let promote = button(
            ns_string!("arrow.up.forward.app"),
            ns_string!("Promote to tab"),
            sel!(promote:),
        );
        back.setEnabled(false);
        forward.setEnabled(false);

        let field = NSTextField::textFieldWithString(ns_string!(""), mtm);
        field.setPlaceholderString(Some(ns_string!("Search or enter address")));
        field.setAccessibilityLabel(Some(ns_string!("Address")));
        // SAFETY: as for the buttons.
        unsafe {
            field.setTarget(Some(target));
            field.setAction(Some(sel!(addressEntered:)));
        }
        field.setUsesSingleLineMode(true);
        field.setContentHuggingPriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );

        let open_in = NSPopUpButton::initWithFrame_pullsDown(
            mtm.alloc::<NSPopUpButton>(),
            objc2_foundation::NSRect::ZERO,
            true,
        );
        open_in.addItemWithTitle(ns_string!("Open in…"));
        open_in.setAccessibilityLabel(Some(ns_string!("Open in…")));
        // SAFETY: as for the buttons.
        unsafe {
            open_in.setTarget(Some(target));
            open_in.setAction(Some(sel!(openIn:)));
        }

        let view = NSStackView::new(mtm);
        view.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        view.setSpacing(6.0);
        view.setEdgeInsets(NSEdgeInsets {
            top: 4.0,
            left: 10.0,
            bottom: 4.0,
            right: 10.0,
        });
        for v in [
            &*back as &NSView,
            &forward,
            &reload,
            &field,
            &promote,
            &open_in,
        ] {
            view.addView_inGravity(v, NSStackViewGravity::Leading);
        }
        Bar {
            view,
            back,
            forward,
            field,
            promote,
            open_in,
        }
    }

    pub fn set_nav(&self, back: bool, forward: bool) {
        self.back.setEnabled(back);
        self.forward.setEnabled(forward);
    }

    pub fn set_address(&self, text: &str) {
        // Leave the field alone while the user types in it.
        if self.field.currentEditor().is_none() {
            self.field.setStringValue(&NSString::from_str(text));
        }
    }

    pub fn focus_address(&self) {
        if let Some(window) = self.field.window() {
            window.makeFirstResponder(Some(&self.field));
        }
    }

    /// The "Open in…" menu: the first item is the pull-down's title, then the other spaces
    /// (their ids as tags into `spaces`), then "Open in new window".
    pub fn set_open_in(&self, spaces: &[(Uuid, String)]) {
        self.open_in.removeAllItems();
        self.open_in.addItemWithTitle(ns_string!("Open in…"));
        for (_, name) in spaces {
            self.open_in
                .addItemWithTitle(&NSString::from_str(&format!("Open in {name}")));
        }
        self.open_in
            .addItemWithTitle(ns_string!("Open in new window"));
    }
}
