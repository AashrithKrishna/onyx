//! The media card's seek bar: a slim track with a small knob that grows under the pointer. A
//! click or drag sets the position; the page is asked once, when the mouse is let go.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSBezierPath, NSEvent, NSTrackingArea, NSTrackingAreaOptions, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;

type OnSeek = Box<dyn Fn(f64)>;

#[derive(Default)]
pub struct SeekIvars {
    value: Cell<f64>,
    hovered: Cell<bool>,
    dragging: Cell<bool>,
    on_seek: RefCell<Option<OnSeek>>,
}

define_class!(
    /// A slim seek bar.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSeekBar"]
    #[ivars = SeekIvars]
    pub struct SeekBar;

    impl SeekBar {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            let (x0, x1) = (KNOB_MAX, b.size.width - KNOB_MAX);
            let y = b.size.height / 2.0;
            let x = x0 + (x1 - x0) * self.ivars().value.get().clamp(0.0, 1.0);
            let slim = |from: f64, to: f64| {
                NSRect::new(NSPoint::new(from, y - TRACK / 2.0), NSSize::new((to - from).max(0.0), TRACK))
            };
            color(Tone::Glass2).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(slim(x0, x1), TRACK / 2.0, TRACK / 2.0).fill();
            color(Tone::Ink2).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(slim(x0, x), TRACK / 2.0, TRACK / 2.0).fill();
            let r = if self.ivars().hovered.get() || self.ivars().dragging.get() { KNOB_MAX } else { KNOB };
            color(Tone::Ink).setFill();
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(x - r, y - r),
                NSSize::new(r * 2.0, r * 2.0),
            ))
            .fill();
        }

        // VoiceOver and keyboard users move it in 5% steps.
        #[unsafe(method(accessibilityPerformIncrement))]
        fn ax_increment(&self) -> bool {
            self.drag_to((self.value() + 0.05).min(1.0));
            true
        }

        #[unsafe(method(accessibilityPerformDecrement))]
        fn ax_decrement(&self) -> bool {
            self.drag_to((self.value() - 0.05).max(0.0));
            true
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _e: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &NSEvent) {
            self.ivars().hovered.set(false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            self.ivars().dragging.set(true);
            self.move_to(e);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) {
            self.move_to(e);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, e: &NSEvent) {
            self.move_to(e);
            self.ivars().dragging.set(false);
            self.setNeedsDisplay(true);
            self.seek_now();
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }
    }
);

const TRACK: f64 = 3.0;
const KNOB: f64 = 3.0;
const KNOB_MAX: f64 = 5.5;

impl SeekBar {
    pub fn new(mtm: MainThreadMarker, on_seek: impl Fn(f64) + 'static) -> Retained<SeekBar> {
        let this = Self::alloc(mtm).set_ivars(SeekIvars::default());
        // SAFETY: NSView's `init` on a freshly allocated instance of this subclass.
        let this: Retained<SeekBar> = unsafe { msg_send![super(this), init] };
        *this.ivars().on_seek.borrow_mut() = Some(Box::new(on_seek));
        let view: &NSView = &this;
        objc2_app_kit::NSAccessibility::setAccessibilityLabel(view, Some(&objc2_foundation::NSString::from_str("Seek")));
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        this.heightAnchor().constraintEqualToConstant(14.0).setActive(true);
        // SAFETY: tracking areas hold their owner weakly; the bar owns the area through its view.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveInKeyWindow
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(&*this as &objc2::runtime::AnyObject),
                None,
            )
        };
        this.addTrackingArea(&area);
        this
    }

    fn move_to(&self, e: &NSEvent) {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        let w = (self.bounds().size.width - 2.0 * KNOB_MAX).max(1.0);
        self.ivars().value.set(((p.x - KNOB_MAX) / w).clamp(0.0, 1.0));
        self.setNeedsDisplay(true);
    }

    fn seek_now(&self) {
        if let Some(f) = self.ivars().on_seek.borrow().as_ref() {
            f(self.ivars().value.get());
        }
    }

    pub fn value(&self) -> f64 {
        self.ivars().value.get()
    }

    /// Moves the knob (not while it is held: the user is choosing the position).
    pub fn set_value(&self, v: f64) {
        if !self.ivars().dragging.get() {
            self.ivars().value.set(v.clamp(0.0, 1.0));
            self.setNeedsDisplay(true);
        }
    }

    /// For the self-test: a release at `frac`.
    pub fn drag_to(&self, frac: f64) {
        self.ivars().value.set(frac.clamp(0.0, 1.0));
        self.seek_now();
    }
}
