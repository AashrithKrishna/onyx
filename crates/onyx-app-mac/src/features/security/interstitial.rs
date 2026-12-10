//! The certificate interstitial: laid over the page area of the tab whose certificate was
//! refused. "Go back" is the default; proceed exists only when the host allows a bypass.

use std::cell::{OnceCell, RefCell};
use onyx_core::fonts::{Text, Weight};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility,
    NSAutoresizingMaskOptions, NSBox, NSBoxType, NSButton, NSColor, NSLayoutAttribute,
    NSLayoutConstraintOrientation, NSStackView, NSStackViewGravity, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSString, ns_string};
use onyx_security::certs::InterstitialCopy;

use crate::context::Typography;

type Action = Rc<dyn Fn()>;

fn fill() -> NSAutoresizingMaskOptions {
    NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable
}

define_class!(
    /// Sends each button's click to the closure at its tag.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxInterstitialTarget"]
    #[ivars = RefCell<Vec<Action>>]
    pub struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(fire:))]
        fn fire(&self, sender: &NSButton) {
            // Clone out first: the action may replace the list.
            let action = usize::try_from(sender.tag())
                .ok()
                .and_then(|i| self.ivars().borrow().get(i).cloned());
            if let Some(a) = action {
                a();
            }
        }
    }
);

/// The cover is built with the window; the labels and buttons only when the first certificate
/// error shows (most sessions never see one).
pub struct Interstitial {
    root: Retained<NSBox>,
    inner: OnceCell<Inner>,
}

struct Inner {
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    technical: Retained<NSTextField>,
    reason: Retained<NSTextField>,
    back: Retained<NSButton>,
    proceed: Retained<NSButton>,
    target: Retained<Target>,
}

const BACK: isize = 0;
const PROCEED: isize = 1;
const DETAILS: isize = 2;

impl Interstitial {
    pub fn new(mtm: MainThreadMarker) -> Interstitial {
        let root = NSBox::new(mtm);
        root.setBoxType(NSBoxType::Custom);
        root.setBorderWidth(0.0);
        root.setFillColor(&NSColor::windowBackgroundColor());
        root.setContentViewMargins(objc2_foundation::NSSize::new(0.0, 0.0));
        root.setAutoresizingMask(fill());
        root.setHidden(true);
        Interstitial { root, inner: OnceCell::new() }
    }

    /// The labels and buttons, built on first use and put into the cover.
    fn inner(&self) -> &Inner {
        self.inner.get_or_init(|| {
            let mtm = MainThreadMarker::new().expect("the interstitial is built on the main thread");
            let typography = Typography;
            let target: Retained<Target> = {
                let this = Target::alloc(mtm).set_ivars(RefCell::default());
                // SAFETY: NSObject's designated initialiser.
                unsafe { msg_send![super(this), init] }
            };
            let label = |size: Text, weight: Weight| {
                let l = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
                l.setFont(Some(&typography.font(size, weight)));
                l.setPreferredMaxLayoutWidth(480.0);
                l
            };
            let (title, detail, technical, reason) = (
                label(Text::Heading, Weight::Bold),
                label(Text::Body, Weight::Regular),
                label(Text::Caption, Weight::Regular),
                label(Text::Body, Weight::Regular),
            );
            technical.setTextColor(Some(&NSColor::secondaryLabelColor()));
            let button = |title: &str, tag: isize| {
                // SAFETY: the target outlives its buttons (both live in `Inner`).
                let b = unsafe {
                    NSButton::buttonWithTitle_target_action(
                        &NSString::from_str(title),
                        Some(&target),
                        Some(sel!(fire:)),
                        mtm,
                    )
                };
                b.setTag(tag);
                b.setAccessibilityLabel(Some(&NSString::from_str(title)));
                b
            };
            let back = button("Go back", BACK);
            back.setKeyEquivalent(ns_string!("\r"));
            let proceed = button("Proceed", PROCEED);
            let details = button("Show details", DETAILS);

            let stack = NSStackView::new(mtm);
            stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
            stack.setAlignment(NSLayoutAttribute::CenterX);
            stack.setSpacing(12.0);
            for v in [&*title as &NSView, &detail, &reason, &back, &details, &technical, &proceed] {
                stack.addView_inGravity(v, NSStackViewGravity::Center);
            }
            stack.setHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
            stack.setAutoresizingMask(fill());
            self.root.setContentView(Some(&stack));
            Inner { title, detail, technical, reason, back, proceed, target }
        })
    }

    pub fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.root.clone())
    }

    /// Shows `copy`. `technical` sits behind "Show details".
    pub fn show(
        &self,
        copy: InterstitialCopy,
        technical: &str,
        on_back: Box<dyn Fn()>,
        on_proceed: Box<dyn Fn()>,
    ) {
        let i = self.inner();
        i.title.setStringValue(&NSString::from_str(&copy.title));
        i.detail.setStringValue(&NSString::from_str(&copy.detail));
        i.back.setTitle(&NSString::from_str(&copy.back_button));
        i.technical.setStringValue(&NSString::from_str(technical));
        i.technical.setHidden(true);
        if let Some(p) = &copy.proceed_button {
            i.proceed.setTitle(&NSString::from_str(p));
            i.proceed.setAccessibilityLabel(Some(&NSString::from_str(p)));
        }
        // The proceed link only appears with the details, as in other browsers.
        i.proceed.setHidden(true);
        let reason = copy.no_proceed_reason.clone().unwrap_or_default();
        i.reason.setStringValue(&NSString::from_str(&reason));
        i.reason.setHidden(reason.is_empty());
        let (technical, proceed) = (i.technical.clone(), i.proceed.clone());
        let bypassable = copy.proceed_button.is_some();
        let toggle: Action = Rc::new(move || {
            let show = technical.isHidden();
            technical.setHidden(!show);
            proceed.setHidden(!(show && bypassable));
        });
        *i.target.ivars().borrow_mut() = vec![Rc::from(on_back), Rc::from(on_proceed), toggle];
        self.root.setHidden(false);
        if let Some(w) = self.root.window() {
            w.makeFirstResponder(Some(&i.back));
        }
    }

    pub fn hide(&self) {
        self.root.setHidden(true);
        if let Some(i) = self.inner.get() {
            i.target.ivars().borrow_mut().clear();
        }
    }
}
