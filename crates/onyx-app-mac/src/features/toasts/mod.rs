//! Toasts and banners over the page area: the javascript: notice, the save-failed banner and
//! the short-lived toast.

use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSAutoresizingMaskOptions, NSColor, NSTextField, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};

use crate::context::Typography;
use crate::features::window::Browser;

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
    notice.setFont(Some(&typography.font(13.0, false)));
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
    banner.setFont(Some(&typography.font(13.0, false)));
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
    toast.setFont(Some(&typography.font(13.0, false)));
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
        style_toast(&self.toast);
        self.toast.setStringValue(&NSString::from_str(text));
        self.toast.sizeToFit();
        // A pill: room around the text, which a label centres in its frame.
        let s = self.toast.frame().size;
        self.toast
            .setAlignment(objc2_app_kit::NSTextAlignment::Center);
        // A label draws its text at the top of a taller frame, so the frame is the text plus
        // 6 pt each side and the content is moved down by 6 pt.
        self.toast.setFrame(NSRect::new(
            NSPoint::new(14.0, 14.0),
            NSSize::new(s.width + 28.0, s.height + 12.0),
        ));
        self.toast.setBoundsOrigin(NSPoint::new(0.0, 6.0));
        self.toast.setHidden(false);
        let when = DispatchTime::try_from(Duration::from_secs(6)).unwrap_or(DispatchTime::NOW);
        let me = self.id;
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) = crate::features::window::find(me) {
                b.toast.setHidden(true);
            }
        });
    }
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
    toast.setWantsLayer(true);
    if let Some(layer) = toast.layer() {
        layer.setCornerRadius(if l.custom_radius {
            l.radius.max(10.0)
        } else {
            10.0
        });
        layer.setMasksToBounds(true);
        // A hairline keeps the pill visible on a page of its own colour.
        layer.setBorderWidth(0.5);
        let edge = NSColor::colorWithSRGBRed_green_blue_alpha(0.5, 0.5, 0.5, 0.45).CGColor();
        // SAFETY: -[CALayer setBorderColor:] takes a CGColor, which the layer retains.
        let () = unsafe { objc2::msg_send![&*layer, setBorderColor: &*edge] };
    }
}

/// Checks the store's last write about once a second and re-arms itself.
pub fn schedule_save_check() {
    let when = DispatchTime::try_from(Duration::from_secs(1)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, || {
        if let Some(b) = crate::features::window::normal() {
            let mut c = b.controller.borrow_mut();
            c.check_save();
            b.banner.setHidden(c.save_error().is_none());
            drop(c);
            schedule_save_check();
        }
    });
}
