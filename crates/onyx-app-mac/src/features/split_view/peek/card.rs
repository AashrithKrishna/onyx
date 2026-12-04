//! Peek's overlay: the dimmed page area, the card holding the page, the host above it and the
//! buttons in the margin left of the card's top (Nook's `PeekOverlayView`).

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityGroupRole, NSAnimatablePropertyContainer, NSAnimationContext,
    NSAutoresizingMaskOptions, NSButton, NSColor, NSEvent, NSImage, NSLineBreakMode, NSResponder,
    NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::split::Rect;

/// Nook's card: 80% of the page area's width, 90% of the window's height, centred.
pub(crate) fn card_frame(area_w: f64, area_h: f64, window_h: f64) -> Rect {
    let w = area_w * 0.8;
    let h = (window_h * 0.9).min(area_h);
    Rect::new((area_w - w) / 2.0, (area_h - h) / 2.0, w, h)
}

const BUTTON: f64 = 28.0;
const RADIUS: f64 = 12.0;

struct Parts {
    card: Retained<NSView>,
    host: Retained<NSTextField>,
    /// Close, Split, Open as tab.
    buttons: Vec<Retained<NSButton>>,
}

pub(crate) struct OverlayIvars {
    window: u64,
    parts: std::cell::OnceCell<Parts>,
}

define_class!(
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPeekOverlay"]
    #[ivars = OverlayIvars]
    pub(crate) struct Overlay;

    impl Overlay {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// A click on the dimmed background closes Peek.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            super::close_window(self.ivars().window);
        }

        #[unsafe(method(peekClose:))]
        fn peek_close(&self, _sender: Option<&AnyObject>) {
            super::close_window(self.ivars().window);
        }

        #[unsafe(method(peekSplit:))]
        fn peek_split(&self, _sender: Option<&AnyObject>) {
            super::to_split_window(self.ivars().window);
        }

        #[unsafe(method(peekExpand:))]
        fn peek_expand(&self, _sender: Option<&AnyObject>) {
            super::expand_window(self.ivars().window);
        }
    }
);

impl Overlay {
    pub(crate) fn new(mtm: MainThreadMarker, window: u64, frame: NSRect) -> Retained<Overlay> {
        let this = Self::alloc(mtm).set_ivars(OverlayIvars {
            window,
            parts: std::cell::OnceCell::new(),
        });
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            let dim = NSColor::colorWithWhite_alpha(0.0, 0.3).CGColor();
            // SAFETY: -[CALayer setBackgroundColor:] takes a CGColor, which the layer retains.
            let () = unsafe { msg_send![&*layer, setBackgroundColor: &*dim] };
        }
        this.setHidden(true);

        let card = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        card.setWantsLayer(true);
        if let Some(layer) = card.layer() {
            layer.setCornerRadius(RADIUS);
            layer.setMasksToBounds(true);
        }
        card.setAccessibilityElement(true);
        // SAFETY: an immutable extern static.
        card.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
        this.addSubview(&card);

        let host = NSTextField::labelWithString(&NSString::new(), mtm);
        host.setLineBreakMode(NSLineBreakMode::ByTruncatingHead);
        host.setTextColor(Some(&NSColor::whiteColor()));
        this.addSubview(&host);

        let target: &AnyObject = &this;
        let mut buttons = Vec::new();
        for (i, (symbol, label, action)) in [
            ("xmark", "Close Peek", sel!(peekClose:)),
            ("square.split.2x1", "Open in split view", sel!(peekSplit:)),
            ("plus.square.on.square", "Open as tab", sel!(peekExpand:)),
        ]
        .into_iter()
        .enumerate()
        {
            let name = NSString::from_str(label);
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(symbol),
                Some(&name),
            )
            .expect("SF Symbol exists");
            // SAFETY: the overlay implements the action and owns the button.
            let b = unsafe {
                NSButton::buttonWithImage_target_action(&image, Some(target), Some(action), mtm)
            };
            b.setBordered(false);
            b.setContentTintColor(Some(&NSColor::whiteColor()));
            b.setAccessibilityLabel(Some(&name));
            b.setToolTip(Some(&name));
            b.setFrame(NSRect::new(
                NSPoint::new(0.0, i as f64 * (BUTTON + 8.0)),
                NSSize::new(BUTTON, BUTTON),
            ));
            this.addSubview(&b);
            buttons.push(b);
        }
        let _ = this.ivars().parts.set(Parts {
            card,
            host,
            buttons,
        });
        this
    }

    /// Lays the card out for the current size and puts `page` in it.
    pub(crate) fn show(&self, page: &NSView, host: &str, split_enabled: bool, from: NSPoint) {
        let b = self.bounds();
        let window_h = self.window().map_or(b.size.height, |w| w.frame().size.height);
        let r = card_frame(b.size.width, b.size.height, window_h);
        let frame = NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h));
        let Some(parts) = self.ivars().parts.get() else {
            return;
        };
        let card = parts.card.clone();
        for v in card.subviews().iter() {
            v.removeFromSuperview();
        }
        page.removeFromSuperview();
        page.setFrame(NSRect::new(NSPoint::ZERO, frame.size));
        page.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        page.setHidden(false);
        card.addSubview(page);
        card.setAccessibilityLabel(Some(&NSString::from_str(&format!("Peek, {host}"))));
        parts.host.setStringValue(&NSString::from_str(host));
        parts.host.setFrame(NSRect::new(
            NSPoint::new(r.x, r.y - 22.0),
            NSSize::new(r.w, 18.0),
        ));
        for (i, button) in parts.buttons.iter().enumerate() {
            button.setFrameOrigin(NSPoint::new(
                r.x - BUTTON - 8.0,
                r.y + i as f64 * (BUTTON + 8.0),
            ));
        }
        parts.buttons[1].setEnabled(split_enabled);
        self.setHidden(false);
        let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let ms = super::animation_ms(self.ivars().window);
        // Grows from a 40×40 pt rect at the pointer; Reduce Motion fades in 150 ms instead.
        let start = NSRect::new(NSPoint::new(from.x - 20.0, from.y - 20.0), NSSize::new(40.0, 40.0));
        card.setFrame(if reduce { frame } else { start });
        self.setAlphaValue(0.0);
        let me = self.retain();
        NSAnimationContext::runAnimationGroup(&block2::RcBlock::new(
            move |ctx: std::ptr::NonNull<NSAnimationContext>| {
                // SAFETY: AppKit passes a live context for the group.
                let ctx = unsafe { ctx.as_ref() };
                ctx.setDuration(if reduce { 0.15 } else { ms / 1000.0 });
                me.animator().setAlphaValue(1.0);
                if !reduce {
                    card.animator().setFrame(frame);
                }
            },
        ));
    }

    pub(crate) fn hide(&self) {
        self.setHidden(true);
        if let Some(parts) = self.ivars().parts.get() {
            for v in parts.card.subviews().iter() {
                v.removeFromSuperview();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_frame_is_80_by_90_in_page_area() {
        // The page area is the same whichever side the sidebar is on: only its size counts.
        let r = card_frame(1000.0, 780.0, 800.0);
        assert_eq!((r.w, r.h), (800.0, 720.0));
        assert_eq!((r.x, r.y), (100.0, 30.0));
        // A short page area caps the height.
        let r = card_frame(1000.0, 600.0, 800.0);
        assert_eq!((r.h, r.y), (600.0, 0.0));
    }
}
