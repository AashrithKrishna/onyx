//! A 30 pt square around one of the top row's controls (Nook's sidebar button size) that draws a
//! soft rounded highlight behind it while the pointer is over it: the sidebar rows' hover fill,
//! so it follows the space's theme. A disabled control gets none.

use std::cell::Cell;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBezierPath, NSControl, NSEvent, NSTrackingArea, NSTrackingAreaOptions, NSView,
};
use objc2_foundation::NSRect;

use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;

/// Nook's `SidebarChrome.button`: the side of a top-row button.
pub const BUTTON: f64 = 30.0;
/// Nook's `SidebarChrome.icon`: the symbol's point size.
pub const SYMBOL: f64 = 15.0;
/// Nook's button corner radius (`Radius.md`).
const RADIUS: f64 = 8.0;

#[derive(Default)]
pub struct HoverIvars {
    hovered: Cell<bool>,
    inner: std::cell::RefCell<Option<Retained<NSView>>>,
}

define_class!(
    /// Highlights behind its one subview while hovered.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxHoverBox"]
    #[ivars = HoverIvars]
    pub struct HoverBox;

    impl HoverBox {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            if self.highlighted() {
                color(Tone::Hover).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), RADIUS, RADIUS).fill();
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.setNeedsDisplay(true);
        }
    }
);

impl HoverBox {
    /// Wraps `item` (a button, say) centred in a [`BUTTON`] square (wider if it is).
    pub fn wrap(mtm: MainThreadMarker, item: &NSView) -> Retained<HoverBox> {
        let this = Self::new_box(mtm, item);
        // Nook's 15 pt symbol for any button put in a box.
        if let Some(button) = item.downcast_ref::<objc2_app_kit::NSButton>() {
            // SAFETY: an immutable extern static.
            let weight = unsafe { objc2_app_kit::NSFontWeightRegular };
            button.setSymbolConfiguration(Some(
                &objc2_app_kit::NSImageSymbolConfiguration::configurationWithPointSize_weight(
                    SYMBOL, weight,
                ),
            ));
        }
        item.centerXAnchor()
            .constraintEqualToAnchor(&this.centerXAnchor())
            .setActive(true);
        item.centerYAnchor()
            .constraintEqualToAnchor(&this.centerYAnchor())
            .setActive(true);
        this.heightAnchor()
            .constraintEqualToConstant(BUTTON)
            .setActive(true);
        // Below required: a full top row must not push the sidebar past its set width (it hides
        // items into "More" instead, which only works if the row can't widen the sidebar).
        for c in [
            this.widthAnchor()
                .constraintGreaterThanOrEqualToConstant(BUTTON),
            // A control wider than the square keeps a little room either side.
            this.widthAnchor()
                .constraintGreaterThanOrEqualToAnchor_constant(&item.widthAnchor(), 4.0),
        ] {
            c.setPriority(750.0);
            c.setActive(true);
        }
        this
    }

    /// Wraps `item` in a `side` square it fills (a button whose size and symbol stay as they
    /// were), for bars smaller than the top row.
    pub fn wrap_sized(mtm: MainThreadMarker, item: &NSView, side: f64) -> Retained<HoverBox> {
        let this = Self::new_box(mtm, item);
        for (a, b) in [
            (item.leadingAnchor(), this.leadingAnchor()),
            (item.trailingAnchor(), this.trailingAnchor()),
        ] {
            a.constraintEqualToAnchor(&b).setActive(true);
        }
        for (a, b) in [
            (item.topAnchor(), this.topAnchor()),
            (item.bottomAnchor(), this.bottomAnchor()),
        ] {
            a.constraintEqualToAnchor(&b).setActive(true);
        }
        for a in [this.widthAnchor(), this.heightAnchor()] {
            a.constraintEqualToConstant(side).setActive(true);
        }
        this
    }

    /// Wraps `item` in a box at `frame`, for a view placed by frame (a table cell's button):
    /// the item fills it and the box takes over the item's resizing mask.
    pub fn framed(mtm: MainThreadMarker, item: &NSView, frame: NSRect) -> Retained<HoverBox> {
        let this = Self::alloc(mtm).set_ivars(HoverIvars::default());
        // SAFETY: NSView's `init` on a freshly allocated instance of this subclass.
        let this: Retained<HoverBox> = unsafe { msg_send![super(this), init] };
        this.setFrame(frame);
        this.setAutoresizingMask(item.autoresizingMask());
        item.setFrame(this.bounds());
        item.setAutoresizingMask(
            objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
                | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        this.addSubview(item);
        this.track(item);
        this
    }

    fn new_box(mtm: MainThreadMarker, item: &NSView) -> Retained<HoverBox> {
        let this = Self::alloc(mtm).set_ivars(HoverIvars::default());
        // SAFETY: NSView's `init` on a freshly allocated instance of this subclass.
        let this: Retained<HoverBox> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        item.setTranslatesAutoresizingMaskIntoConstraints(false);
        this.addSubview(item);
        this.track(item);
        this
    }

    /// Watches the pointer over the box, and remembers `item` (whose enabled state decides).
    fn track(&self, item: &NSView) {
        // SAFETY: tracking areas hold their owner weakly; the box owns the area through its view.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveInKeyWindow
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(self as &objc2::runtime::AnyObject),
                None,
            )
        };
        self.addTrackingArea(&area);
        *self.ivars().inner.borrow_mut() = Some(item.retain());
    }

    /// Whether the highlight shows now: hovered, and the control inside is enabled.
    pub fn highlighted(&self) -> bool {
        self.ivars().hovered.get()
            && self
                .ivars()
                .inner
                .borrow()
                .as_ref()
                .and_then(|v| v.downcast_ref::<NSControl>().map(NSControl::isEnabled))
                .unwrap_or(true)
    }

    /// Whether the highlight would show were the pointer over it (its control is enabled).
    pub fn highlighted_if_hovered(&self) -> bool {
        let was = self.ivars().hovered.replace(true);
        let on = self.highlighted();
        self.ivars().hovered.set(was);
        on
    }

    /// The pointer entering or leaving, as the tracking area reports it (for the self-test).
    pub fn set_hovered(&self, on: bool) {
        self.ivars().hovered.set(on);
        self.setNeedsDisplay(true);
    }
}

use objc2::Message;
