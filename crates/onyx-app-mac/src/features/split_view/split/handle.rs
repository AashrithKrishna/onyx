//! A draggable split handle: the gap between two panes. AX splitter, adjustable with the arrow
//! keys and VoiceOver's increment/decrement (5 percentage points a step); double-click
//! equalises the two sides; a haptic tick when a drag passes 50%.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilitySplitterRole, NSCursor, NSEvent, NSHapticFeedbackManager,
    NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime, NSHapticFeedbackPerformer,
    NSResponder, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSString};
use onyx_core::split::Handle;
use uuid::Uuid;

/// Percentage points per arrow key or VoiceOver step.
pub(crate) const STEP: f64 = 5.0;

/// A pointer movement of `delta` points along a node whose children share `span` points, in
/// that node's percent.
pub(crate) fn delta_percent(delta: f64, span: f64) -> f64 {
    if span > 0.0 { delta / span * 100.0 } else { 0.0 }
}

/// What a handle tells split view: (group, node path, handle index, delta percent).
pub(crate) type OnResize = Box<dyn Fn(Uuid, &[usize], usize, f64)>;

pub(crate) struct HandleIvars {
    group: Cell<Uuid>,
    handle: RefCell<Handle>,
    last: Cell<Option<NSPoint>>,
    on_resize: OnResize,
}

define_class!(
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSplitHandle"]
    #[ivars = HandleIvars]
    pub(crate) struct HandleView;

    impl HandleView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(resetCursorRects))]
        #[allow(deprecated, reason = "the replacements need macOS 15")]
        fn reset_cursor_rects(&self) {
            let cursor = if self.ivars().handle.borrow().vertical {
                NSCursor::resizeLeftRightCursor()
            } else {
                NSCursor::resizeUpDownCursor()
            };
            self.addCursorRect_cursor(self.bounds(), &cursor);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event.clickCount() == 2 {
                return self.equalise();
            }
            self.ivars().last.set(Some(event.locationInWindow()));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let Some(last) = self.ivars().last.get() else {
                return;
            };
            let now = event.locationInWindow();
            let (vertical, span, before) = {
                let h = self.ivars().handle.borrow();
                (h.vertical, h.span, h.percent)
            };
            // Window coordinates are y-up; the tree is y-down.
            let delta = if vertical { now.x - last.x } else { last.y - now.y };
            self.ivars().last.set(Some(now));
            let d = delta_percent(delta, span);
            if (before - 50.0) * (before + d - 50.0) < 0.0 {
                NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
                    NSHapticFeedbackPattern::Alignment,
                    NSHapticFeedbackPerformanceTime::Now,
                );
            }
            self.resize(d);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.ivars().last.set(None);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let vertical = self.ivars().handle.borrow().vertical;
            let key = event.charactersIgnoringModifiers().map(|s| s.to_string());
            // AppKit's arrow key characters.
            let step = match key.as_deref().and_then(|k| k.chars().next()) {
                Some('\u{F702}') if vertical => -STEP,
                Some('\u{F703}') if vertical => STEP,
                Some('\u{F700}') if !vertical => -STEP,
                Some('\u{F701}') if !vertical => STEP,
                _ => {
                    // SAFETY: forwards an unhandled key to NSView's own handling.
                    let _: () = unsafe { msg_send![super(self), keyDown: event] };
                    return;
                }
            };
            self.resize(step);
        }

        #[unsafe(method(accessibilityPerformIncrement))]
        fn ax_increment(&self) -> bool {
            self.resize(STEP);
            true
        }

        #[unsafe(method(accessibilityPerformDecrement))]
        fn ax_decrement(&self) -> bool {
            self.resize(-STEP);
            true
        }

        #[unsafe(method_id(accessibilityValue))]
        fn ax_value(&self) -> Option<Retained<NSString>> {
            let p = self.ivars().handle.borrow().percent.round();
            Some(NSString::from_str(&format!("{p} percent")))
        }
    }
);

impl HandleView {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        group: Uuid,
        handle: Handle,
        on_resize: OnResize,
    ) -> Retained<HandleView> {
        let this = Self::alloc(mtm).set_ivars(HandleIvars {
            group: Cell::new(group),
            handle: RefCell::new(handle),
            last: Cell::new(None),
            on_resize,
        });
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setAccessibilityElement(true);
        // SAFETY: an immutable extern static.
        this.setAccessibilityRole(Some(unsafe { NSAccessibilitySplitterRole }));
        this.setAccessibilityLabel(Some(&NSString::from_str("Split view divider")));
        this
    }

    /// Points the view at a (possibly different) handle after a layout, keeping a drag alive.
    pub(crate) fn update(&self, group: Uuid, handle: Handle, frame: NSRect) {
        self.ivars().group.set(group);
        *self.ivars().handle.borrow_mut() = handle;
        self.setFrame(frame);
        if let Some(w) = self.window() {
            w.invalidateCursorRectsForView(self);
        }
    }

    fn resize(&self, delta: f64) {
        let (path, index) = {
            let h = self.ivars().handle.borrow();
            (h.path.clone(), h.index)
        };
        (self.ivars().on_resize)(self.ivars().group.get(), &path, index, delta);
    }

    /// Double-click: the two sides of this handle take equal shares of what they hold.
    fn equalise(&self) {
        let (before, after) = {
            let h = self.ivars().handle.borrow();
            (h.percent, h.after)
        };
        self.resize((before + after) / 2.0 - before);
    }
}
