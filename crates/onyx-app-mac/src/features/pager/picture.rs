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

/// What a forwarded event is: a click or key down, the rest of a click or key, or scrolling.
#[derive(Clone, Copy, PartialEq)]
enum Ev {
    Down,
    Drag,
    Up,
    KeyUp,
    Wheel,
}

/// The armed page's view (weak), what to run when input starts, and whether clicks and keys
/// may reach the page (not before it matches the picture: only scrolling does).
type Forward = (objc2::rc::Weak<NSView>, std::rc::Rc<dyn Fn()>, bool);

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
    /// Set while the picture fades out.
    leaving: Cell<bool>,
    /// While a waking page has painted: the page's view, and what to run on the first click,
    /// key or scroll (take the picture off). Events that reach the picture go on to the page.
    forward: RefCell<Option<Forward>>,
    /// Scrolling asked of the picture while the page under it had not painted (points, as the
    /// wheel reports them); the page is scrolled by it at its first paint.
    wheel: Cell<f64>,
    /// The page view a forwarded mouse-down went to, so the rest of that click reaches it even
    /// after the picture is gone.
    grab: RefCell<Option<objc2::rc::Weak<NSView>>>,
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
        // A cover on its way out is seen through: clicks and scrolling belong to the page.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: objc2_foundation::NSPoint) -> *mut NSView {
            if self.ivars().leaving.get() {
                return std::ptr::null_mut();
            }
            // SAFETY: NSView's own hit test, with the point it was asked about.
            unsafe { msg_send![super(self), hitTest: point] }
        }

        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.ivars().blocking.get() && !self.isHidden()
        }

        // Typing and clicking on the stand-in are dropped until the page under it has painted;
        // from then on they go to the page and take the picture off (see `arm_forward`).
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &objc2_app_kit::NSEvent) {
            self.forward(event, Ev::Down, |t, e| t.keyDown(e));
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, event: &objc2_app_kit::NSEvent) {
            self.forward(event, Ev::KeyUp, |t, e| t.keyUp(e));
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &objc2_app_kit::NSEvent) {
            self.forward(event, Ev::Down, |t, e| t.mouseDown(e));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &objc2_app_kit::NSEvent) {
            self.forward(event, Ev::Up, |t, e| t.mouseUp(e));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &objc2_app_kit::NSEvent) {
            self.forward(event, Ev::Drag, |t, e| t.mouseDragged(e));
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &objc2_app_kit::NSEvent) {
            self.forward(event, Ev::Down, |t, e| t.rightMouseDown(e));
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &objc2_app_kit::NSEvent) {
            self.forward(event, Ev::Up, |t, e| t.rightMouseUp(e));
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &objc2_app_kit::NSEvent) {
            if self.ivars().blocking.get() && self.ivars().forward.borrow().is_none() {
                // Points: a mouse wheel reports lines.
                let d = event.scrollingDeltaY();
                let d = if event.hasPreciseScrollingDeltas() { d } else { d * 40.0 };
                self.ivars().wheel.set(self.ivars().wheel.get() + d);
            } else if !self.forward(event, Ev::Wheel, |t, e| t.scrollWheel(e)) {
                // SAFETY: the superclass's own handler, passing the event on as before.
                unsafe { let _: () = msg_send![super(self), scrollWheel: event]; }
            }
        }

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
            leaving: Cell::new(false),
            forward: RefCell::new(None),
            wheel: Cell::new(0.0),
            grab: RefCell::new(None),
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

    /// The picture starts to fade out: from now on it takes no clicks. A new picture ends that.
    pub(crate) fn leave(&self) {
        self.ivars().leaving.set(true);
    }

    /// Shows `image` (nothing for `None`).
    pub(crate) fn set_picture(&self, image: Option<&NSImage>) {
        self.ivars().leaving.set(false);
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
        // A waking page's cover is announced as such; any other picture is decorative.
        let me: &NSView = self;
        objc2_app_kit::NSAccessibility::setAccessibilityElement(me, blocking);
        if blocking {
            objc2_app_kit::NSAccessibility::setAccessibilityLabel(me, Some(objc2_foundation::ns_string!("Loading page")));
        }
        if let Some(w) = self.window() {
            w.invalidateCursorRectsForView(self);
        }
    }

    /// From now on events that reach the picture go to `page` (its view), after `first` has run
    /// for one that starts something (it takes the picture off). Scrolling goes to the page
    /// at once; clicks and keys only when `clicks` (the page is where the picture shows), else
    /// they only run `first` and are dropped: the owner then sees the real page and acts on it.
    /// `None` stops forwarding.
    pub(crate) fn arm_forward(&self, to: Option<&NSView>, first: std::rc::Rc<dyn Fn()>, clicks: bool) {
        if to.is_none() {
            self.ivars().wheel.set(0.0);
        }
        let before = self.ivars().forward.borrow().as_ref().is_some_and(|f| f.2);
        *self.ivars().forward.borrow_mut() =
            to.map(|view| (objc2::rc::Weak::new(view), first, clicks || before));
    }

    /// Lets clicks and keys through too (the page now shows what the picture shows).
    pub(crate) fn allow_clicks(&self) {
        if let Some(f) = self.ivars().forward.borrow_mut().as_mut() {
            f.2 = true;
        }
    }

    /// Hands `event` to the armed page; false when nothing is armed (the event is dropped or
    /// handled as before).
    fn forward(&self, event: &objc2_app_kit::NSEvent, ev: Ev, send: impl Fn(&NSView, &objc2_app_kit::NSEvent)) -> bool {
        if matches!(ev, Ev::Up | Ev::Drag) {
            // The rest of a click that began on the page.
            let held = self.ivars().grab.borrow().as_ref().and_then(|g| g.load());
            if ev == Ev::Up {
                *self.ivars().grab.borrow_mut() = None;
            }
            return held.is_some_and(|v| {
                send(&v, event);
                true
            });
        }
        let armed = self.ivars().forward.borrow().as_ref().map(|(v, f, c)| (v.load(), f.clone(), *c));
        let Some((Some(view), first, clicks)) = armed else {
            return false;
        };
        if ev == Ev::KeyUp {
            if clicks {
                send(&view, event);
            }
            return true;
        }
        if ev != Ev::Wheel && !clicks {
            // Not the page the picture shows yet: take the picture off and drop the click or key.
            first();
            return true;
        }
        first();
        send(&view, event);
        if ev == Ev::Down {
            *self.ivars().grab.borrow_mut() = Some(objc2::rc::Weak::new(&view));
        }
        true
    }

    /// The scrolling the picture was asked for since it went up (taken: it starts again at 0).
    pub(crate) fn take_wheel(&self) -> f64 {
        self.ivars().wheel.replace(0.0)
    }

    pub(crate) fn is_blocking(&self) -> bool {
        self.ivars().blocking.get()
    }
}
