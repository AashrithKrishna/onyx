//! Closure targets for AppKit controls and text views, so a panel's controls can be wired
//! without one Objective-C class each. The owner keeps the target alive (controls hold their
//! target weakly), and closures must not hold the owner strongly.

use std::cell::RefCell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSControl, NSMenuItem, NSText, NSTextDelegate, NSTextView};
use objc2_foundation::NSNotification;

type Action = Rc<dyn Fn(&NSObject)>;

define_class!(
    /// Runs the closure bound to a control or menu item (found by its tag).
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxFnTarget"]
    #[ivars = RefCell<Vec<Action>>]
    pub struct FnTarget;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for FnTarget {}

    impl FnTarget {
        #[unsafe(method(fire:))]
        fn fire(&self, sender: &NSObject) {
            // SAFETY: both NSControl and NSMenuItem answer `tag`.
            let tag: isize = unsafe { msg_send![sender, tag] };
            let f = usize::try_from(tag)
                .ok()
                .and_then(|i| self.ivars().borrow().get(i).cloned());
            if let Some(f) = f {
                f(sender);
            }
        }
    }
);

impl FnTarget {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RefCell::default());
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    /// Forgets every binding. For a target that serves rows which are rebuilt: call it before
    /// the rebuild, once the old controls are gone.
    pub fn reset(&self) {
        self.ivars().borrow_mut().clear();
    }

    fn add(&self, f: Action) -> isize {
        let mut v = self.ivars().borrow_mut();
        v.push(f);
        (v.len() - 1) as isize
    }

    /// Makes `control` run `f` when used.
    pub fn bind(&self, control: &NSControl, f: impl Fn(&NSControl) + 'static) {
        let tag = self.add(Rc::new(move |s: &NSObject| {
            if let Some(c) = s.downcast_ref::<NSControl>() {
                f(c);
            }
        }));
        control.setTag(tag);
        // SAFETY: `fire:` takes the sender; the caller keeps this target alive.
        unsafe {
            control.setTarget(Some(self));
            control.setAction(Some(sel!(fire:)));
        }
    }

    #[allow(dead_code, reason = "the media and downloads menus bind items")]
    /// Makes menu item `item` run `f` when chosen.
    pub fn bind_item(&self, item: &NSMenuItem, f: impl Fn() + 'static) {
        let tag = self.add(Rc::new(move |_: &NSObject| f()));
        item.setTag(tag);
        // SAFETY: as in `bind`.
        unsafe {
            item.setTarget(Some(self));
            item.setAction(Some(sel!(fire:)));
        }
    }
}

define_class!(
    /// Calls its closure whenever the text view it is the delegate of changes.
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxTextTarget"]
    #[ivars = RefCell<Option<Rc<dyn Fn(&NSTextView)>>>]
    pub struct TextTarget;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for TextTarget {}

    // SAFETY: the method signature matches NSTextDelegate.
    unsafe impl NSTextDelegate for TextTarget {
        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, n: &NSNotification) {
            let f = self.ivars().borrow().clone();
            // SAFETY: the notification's object is the text view that changed.
            let view = n.object().and_then(|o| o.downcast::<NSTextView>().ok());
            if let (Some(f), Some(v)) = (f, view) {
                f(&v);
            }
        }
    }
);

impl TextTarget {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RefCell::default());
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    /// Calls `f` when `view`'s text changes.
    pub fn watch(&self, view: &NSTextView, f: impl Fn(&NSTextView) + 'static) {
        *self.ivars().borrow_mut() = Some(Rc::new(f));
        let text: &NSText = view;
        // SAFETY: the delegate is held by the owner of this target.
        unsafe { text.setDelegate(Some(ProtocolObject::from_ref(self))) };
    }
}
