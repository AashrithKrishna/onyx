//! Toasts and banners over the page area: the javascript: notice, the save-failed banner and
//! the short-lived toast.

use onyx_core::fonts::{Text, Weight};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSBox, NSBoxType, NSButton, NSColor, NSTextField,
    NSTitlePosition, NSUserInterfaceItemIdentification, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};

use uuid::Uuid;

use crate::context::Typography;
use crate::features::window::Browser;

/// Identifier of the pill behind the toast text.
const PILL: &str = "toast-pill";
/// Identifier of the toast's action button.
const BUTTON: &str = "toast-action";

pub struct Banners {
    pub notice: Retained<NSTextField>,
    pub banner: Retained<NSTextField>,
    pub toast: Retained<NSTextField>,
}

/// Adds the (hidden) notice, save banner and toast to `content`, in that order.
pub fn add_banners(mtm: MainThreadMarker, typography: &Typography, content: &NSView) -> Banners {
    let notice = NSTextField::labelWithString(
        ns_string!("Can't open javascript: links from the address bar."),
        mtm,
    );
    notice.setFont(Some(&typography.font(Text::Body, Weight::Regular)));
    notice.setDrawsBackground(true);
    notice.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    notice.setFrame(NSRect::new(
        NSPoint::new(12.0, 800.0 - 28.0),
        NSSize::new(1256.0, 20.0),
    ));
    notice.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
    );
    notice.setHidden(true);
    content.addSubview(&notice);

    let banner = NSTextField::labelWithString(
        ns_string!("Couldn't save your tabs. Changes are kept in memory until saving works again."),
        mtm,
    );
    banner.setFont(Some(&typography.font(Text::Body, Weight::Regular)));
    banner.setDrawsBackground(true);
    banner.setBackgroundColor(Some(&NSColor::systemYellowColor()));
    banner.setTextColor(Some(&NSColor::blackColor()));
    banner.setFrame(NSRect::new(
        NSPoint::new(0.0, 800.0 - 20.0),
        NSSize::new(1280.0, 20.0),
    ));
    banner.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
    );
    banner.setHidden(true);
    content.addSubview(&banner);

    let toast = NSTextField::labelWithString(ns_string!(""), mtm);
    toast.setFont(Some(&typography.font(Text::Body, Weight::Regular)));
    toast.setDrawsBackground(true);
    toast.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    toast.setFrame(NSRect::new(
        NSPoint::new(12.0, 12.0),
        NSSize::new(480.0, 20.0),
    ));
    toast.setHidden(true);
    content.addSubview(&toast);

    Banners {
        notice,
        banner,
        toast,
    }
}

impl Browser {
    /// Shows "Brought over N spaces and M tabs from Nook" for a few seconds.
    pub fn toast(&self, text: &str) {
        SWITCH_TO.set(None);
        self.toast_with(text, None);
    }

    /// "<text> · Undo": the toast with a button that reopens the tabs just closed.
    pub fn toast_with_undo(&self, text: &str) {
        SWITCH_TO.set(None);
        self.toast_with(text, Some("Undo"));
    }

    /// "<text> · Switch": the toast with a button that selects `tab`.
    pub fn toast_with_switch(&self, text: &str, tab: Uuid) {
        SWITCH_TO.set(Some(tab));
        self.toast_with(text, Some("Switch"));
    }

    fn toast_with(&self, text: &str, action: Option<&str>) {
        style_toast(&self.toast);
        self.toast.setStringValue(&NSString::from_str(text));
        self.toast.sizeToFit();
        // A pill: a rounded box behind the label, which sits centred in it (a label alone
        // draws its text at the top of a taller frame).
        let s = self.toast.frame().size;
        let (pad_x, pad_y) = (14.0, 6.0);
        let gap = 10.0;
        let button = action.map(|title| self.toast_button(title));
        let button_w = button.as_ref().map_or(0.0, |b| b.frame().size.width + gap);
        let pill_frame = NSRect::new(
            NSPoint::new(14.0, 14.0),
            NSSize::new(s.width + button_w + 2.0 * pad_x, s.height + 2.0 * pad_y),
        );
        self.toast.setDrawsBackground(false);
        self.toast.setFrame(NSRect::new(
            NSPoint::new(pill_frame.origin.x + pad_x, pill_frame.origin.y + pad_y),
            s,
        ));
        if let Some(parent) = unsafe { self.toast.superview() } {
            let pill = parent
                .subviews()
                .iter()
                .find(|v| v.identifier().is_some_and(|i| i.to_string() == PILL))
                .and_then(|v| v.downcast::<NSBox>().ok());
            let pill = pill.unwrap_or_else(|| {
                let b = NSBox::new(self.cx.mtm);
                b.setBoxType(NSBoxType::Custom);
                b.setTitlePosition(NSTitlePosition::NoTitle);
                b.setIdentifier(Some(&NSString::from_str(PILL)));
                // Only a backdrop for the toast's text: not an element of its own.
                b.setAccessibilityElement(false);
                parent.addSubview_positioned_relativeTo(
                    &b,
                    objc2_app_kit::NSWindowOrderingMode::Below,
                    Some(&self.toast),
                );
                b
            });
            pill.setFrame(pill_frame);
            let look = crate::features::window::theme_look::look();
            pill.setCornerRadius(if look.custom_radius {
                look.radius.max(10.0)
            } else {
                10.0
            });
            pill.setBorderWidth(0.5);
            pill.setBorderColor(&NSColor::colorWithSRGBRed_green_blue_alpha(
                0.5, 0.5, 0.5, 0.45,
            ));
            pill.setFillColor(
                &self
                    .toast
                    .backgroundColor()
                    .unwrap_or_else(NSColor::windowBackgroundColor),
            );
            pill.setHidden(false);
            for v in parent.subviews().iter() {
                if v.identifier().is_some_and(|i| i.to_string() == BUTTON) {
                    v.setHidden(button.is_none());
                }
            }
            if let Some(b) = &button {
                let bs = b.frame().size;
                b.setFrame(NSRect::new(
                    NSPoint::new(
                        pill_frame.origin.x + pad_x + s.width + gap,
                        pill_frame.origin.y + (pill_frame.size.height - bs.height) / 2.0,
                    ),
                    bs,
                ));
            }
        }
        self.toast.setHidden(false);
        let when = DispatchTime::try_from(Duration::from_secs(6)).unwrap_or(DispatchTime::NOW);
        let me = self.id;
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) = crate::features::window::find(me) {
                b.hide_toast();
            }
        });
    }

    pub(crate) fn hide_toast(&self) {
        self.toast.setHidden(true);
        if let Some(parent) = unsafe { self.toast.superview() } {
            for v in parent.subviews().iter() {
                if v.identifier()
                    .is_some_and(|i| [PILL, BUTTON].contains(&i.to_string().as_str()))
                {
                    v.setHidden(true);
                }
            }
        }
    }
}

impl Browser {
    /// The toast's action button, made once and reused: it sits above the toast and sends
    /// `reopenClosed:` to this window's actions.
    fn toast_button(&self, title: &str) -> Retained<NSButton> {
        let parent = unsafe { self.toast.superview() };
        let existing = parent.as_ref().and_then(|p| {
            p.subviews()
                .iter()
                .find(|v| v.identifier().is_some_and(|i| i.to_string() == BUTTON))
                .and_then(|v| v.downcast::<NSButton>().ok())
        });
        let button = existing.unwrap_or_else(|| {
            let b = NSButton::new(self.cx.mtm);
            b.setBordered(false);
            b.setIdentifier(Some(&NSString::from_str(BUTTON)));
            b.setFont(Some(&self.cx.typography.font(Text::Body, Weight::Semibold)));
            // SAFETY: targets are weak; the window's actions outlive the toast.
            unsafe { b.setTarget(Some(self.actions() as &objc2::runtime::AnyObject)) };
            if let Some(p) = &parent {
                p.addSubview_positioned_relativeTo(
                    &b,
                    objc2_app_kit::NSWindowOrderingMode::Above,
                    Some(&self.toast),
                );
            }
            b
        });
        // SAFETY: both actions are methods of the window's actions.
        unsafe {
            button.setAction(Some(if title == "Switch" {
                objc2::sel!(switchToDuplicate:)
            } else {
                objc2::sel!(undoClosed:)
            }));
        }
        button.setTitle(&NSString::from_str(title));
        button.setContentTintColor(Some(&NSColor::controlAccentColor()));
        let label = if title == "Switch" {
            "Switch to the open tab"
        } else {
            "Undo close tab"
        };
        button.setAccessibilityLabel(Some(&NSString::from_str(label)));
        button.sizeToFit();
        button
    }
}

thread_local! {
    /// The tab the toast's "Switch" button selects.
    static SWITCH_TO: std::cell::Cell<Option<Uuid>> = const { std::cell::Cell::new(None) };
}

/// The tab the visible toast offers to switch to (once).
pub(crate) fn take_switch() -> Option<Uuid> {
    SWITCH_TO.take()
}

/// The toast in the theme's look: its sidebar tint, its text colour and its corner radius,
/// each only when the theme sets one.
pub(crate) fn style_toast(toast: &NSTextField) {
    let l = crate::features::window::theme_look::look();
    let srgb = |c: [f64; 3]| NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], 1.0);
    toast.setBackgroundColor(Some(
        &l.tint.map_or_else(NSColor::windowBackgroundColor, srgb),
    ));
    toast.setTextColor(Some(&l.ink.map_or_else(NSColor::labelColor, srgb)));
}

/// Checks the store's last write about once a second and re-arms itself.
pub fn schedule_save_check() {
    let when = DispatchTime::try_from(Duration::from_secs(1)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, || {
        if let Some(b) = crate::features::window::normal() {
            // A menu or sheet running its own loop may hold the controller: check on the next tick.
            if let Ok(mut c) = b.controller.try_borrow_mut() {
                c.check_save();
                b.banner.setHidden(c.save_error().is_none());
            }
            schedule_save_check();
        }
    });
}
