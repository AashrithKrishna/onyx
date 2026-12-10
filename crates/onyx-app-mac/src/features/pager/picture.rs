//! A view that shows a picture by handing it to its layer as the layer's contents.
//!
//! An `NSImageView` draws its image into a backing store on the CPU, and a window-sized one
//! in a wide-colour window is half-float: each new picture on the swipe's strip cost tens of
//! milliseconds in the next commit. A layer given a `CGImage` as contents is only uploaded and
//! scaled by the GPU.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{NSImage, NSView};
use objc2_core_graphics::CGImage;
use objc2_quartz_core::kCAGravityResize;

pub(crate) struct PictureIvars {
    image: RefCell<Option<Retained<NSImage>>>,
    /// The picture's `CGImage`, taken once: asked for again it may be a new object, which the
    /// render server would take for new contents and upload again.
    cg: RefCell<Option<Retained<CGImage>>>,
    /// The `CGImage` the layer holds now (its address, 0 for none).
    applied: Cell<usize>,
    /// Set while the picture stands in for a waking page: clicks and keys stop here instead of
    /// reaching a page that isn't ready.
    blocking: Cell<bool>,
    /// Set after a second of waiting: the pointer shows the system busy cursor over the picture.
    waiting: Cell<bool>,
}

define_class!(
    /// Shows one `NSImage`, stretched over its bounds.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPictureView"]
    #[ivars = PictureIvars]
    pub(crate) struct PictureView;

    impl PictureView {
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.ivars().blocking.get() && !self.isHidden()
        }

        // Typing and clicking on the stand-in are dropped, never buffered into the page.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, _event: &objc2_app_kit::NSEvent) {}

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &objc2_app_kit::NSEvent) {}

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            if self.ivars().waiting.get() {
                self.addCursorRect_cursor(self.bounds(), &busy_cursor());
            }
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let Some(layer) = self.layer() else { return };
            let cg = self.ivars().cg.borrow().clone();
            let at = cg.as_ref().map_or(0, |c| Retained::as_ptr(c) as usize);
            if self.ivars().applied.replace(at) == at {
                return;
            }
            // SAFETY: a CGImage is a valid layer contents object (toll-free bridged); `None`
            // clears it.
            unsafe {
                match &cg {
                    Some(cg) => layer.setContents(Some(&*(Retained::as_ptr(cg) as *const AnyObject))),
                    None => layer.setContents(None),
                }
            }
        }
    }
);

impl PictureView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PictureIvars {
            image: RefCell::new(None),
            cg: RefCell::new(None),
            applied: Cell::new(0),
            blocking: Cell::new(false),
            waiting: Cell::new(false),
        });
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            // SAFETY: an immutable extern static.
            layer.setContentsGravity(unsafe { kCAGravityResize });
        }
        // A decorative picture of a page or space: VoiceOver reads the real views instead.
        let view: &NSView = &this;
        objc2_app_kit::NSAccessibility::setAccessibilityElement(view, false);
        this
    }

    /// Shows `image` (nothing for `None`).
    pub(crate) fn set_picture(&self, image: Option<&NSImage>) {
        *self.ivars().image.borrow_mut() = image.map(Message::retain);
        let cg = image.and_then(|i| {
            // SAFETY: a null rect, context and hints are all valid for this call.
            unsafe { i.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }
        });
        *self.ivars().cg.borrow_mut() = cg;
        self.setNeedsDisplay(true);
    }

    /// [`PictureView::set_picture`] unless that very picture is already shown.
    pub(crate) fn set_picture_if_changed(&self, image: Option<&NSImage>) {
        let same = match (self.picture(), image) {
            (Some(old), Some(new)) => std::ptr::eq(&*old, new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.set_picture(image);
        }
    }

    /// The picture shown now.
    pub(crate) fn picture(&self) -> Option<Retained<NSImage>> {
        self.ivars().image.borrow().clone()
    }
}

/// The system busy cursor (the arrow with a spinner), else the arrow where macOS lacks it.
fn busy_cursor() -> Retained<objc2_app_kit::NSCursor> {
    use objc2::{ClassType, sel};
    use objc2_app_kit::NSCursor;
    // SAFETY: guarded by respondsToSelector; the class method takes no arguments and returns
    // an NSCursor.
    let busy: Option<Retained<NSCursor>> = unsafe {
        NSCursor::class()
            .metaclass()
            .responds_to(sel!(busyButClickableCursor))
            .then(|| msg_send![NSCursor::class(), busyButClickableCursor])
    };
    busy.unwrap_or_else(NSCursor::arrowCursor)
}

impl PictureView {
    /// Makes the picture swallow clicks and keys (a waking tab's cover), or stop doing so.
    /// `waiting` shows the busy cursor over it.
    pub(crate) fn set_blocking(&self, blocking: bool, waiting: bool) {
        self.ivars().blocking.set(blocking);
        self.ivars().waiting.set(blocking && waiting);
        if let Some(w) = self.window() {
            w.invalidateCursorRectsForView(self);
        }
    }

    pub(crate) fn is_blocking(&self) -> bool {
        self.ivars().blocking.get()
    }
}
