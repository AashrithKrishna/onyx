//! The split container (shown by the page area in place of one web view) and its panes.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityGroupRole, NSAutoresizingMaskOptions, NSButton, NSColor,
    NSControl, NSImage, NSImageScaling, NSImageView, NSResponder, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_core::split::Rect;
use uuid::Uuid;

/// `Rect` (the tree's) to `NSRect` in a flipped (y-down) view.
pub(crate) fn ns_rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

pub(crate) struct ContainerIvars {
    /// The window (`Browser::id`) this container belongs to.
    pub(crate) window: u64,
}

define_class!(
    /// Holds the panes and handles; y-down like the layout tree, so frames need no flipping.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSplitContainer"]
    #[ivars = ContainerIvars]
    pub(crate) struct Container;

    impl Container {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: forwards to NSView's own implementation with the same argument.
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            super::relayout(self.ivars().window);
        }
    }
);

impl Container {
    pub(crate) fn new(mtm: MainThreadMarker, window: u64) -> Retained<Container> {
        let this = Self::alloc(mtm).set_ivars(ContainerIvars { window });
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setAccessibilityElement(true);
        // SAFETY: an immutable extern static.
        this.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
        this.setAccessibilityLabel(Some(ns_string!("Split view")));
        this
    }
}

pub(crate) struct CoverIvars {
    window: u64,
    tab: Uuid,
}

define_class!(
    /// What a pane shows while its tab has no painted page: the tab's snapshot or a themed
    /// stand-in. A click wakes the tab (it becomes the focused pane, which gets a live page).
    // SAFETY: NSImageView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSImageView, NSControl, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSplitCover"]
    #[ivars = CoverIvars]
    pub(crate) struct Cover;

    impl Cover {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &objc2_app_kit::NSEvent) {
            super::focus_tab(self.ivars().window, self.ivars().tab);
        }

        // The same wake as a click, for VoiceOver and the self-test.
        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool {
            super::focus_tab(self.ivars().window, self.ivars().tab);
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&objc2_app_kit::NSEvent>) -> bool {
            true
        }
    }
);

impl Cover {
    fn new(mtm: MainThreadMarker, window: u64, tab: Uuid, image: &NSImage) -> Retained<Cover> {
        let this = Self::alloc(mtm).set_ivars(CoverIvars { window, tab });
        // SAFETY: NSImageView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setImage(Some(image));
        this.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        this.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        this.setAccessibilityLabel(Some(ns_string!("Sleeping page, click to wake")));
        this.setAccessibilityElement(true);
        // SAFETY: an immutable extern static.
        this.setAccessibilityRole(Some(unsafe { objc2_app_kit::NSAccessibilityButtonRole }));
        this
    }
}

pub(crate) struct PaneIvars {
    window: u64,
    tab: Cell<Uuid>,
}

define_class!(
    /// One pane: a rounded, layer-backed holder for a tab's web view, with a "Remove from
    /// split" button in its top corner and a border while it has the focus.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSplitPane"]
    #[ivars = PaneIvars]
    pub(crate) struct Pane;

    impl Pane {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(removeFromSplit:))]
        fn remove_from_split(&self, _sender: Option<&AnyObject>) {
            super::remove_tab(self.ivars().window, self.ivars().tab.get());
        }
    }
);

/// The remove button's side and margin.
const BUTTON: f64 = 22.0;

impl Pane {
    pub(crate) fn new(mtm: MainThreadMarker, window: u64, tab: Uuid) -> Retained<Pane> {
        let this = Self::alloc(mtm).set_ivars(PaneIvars {
            window,
            tab: Cell::new(tab),
        });
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            layer.setCornerRadius(crate::features::window::look::page_radius());
            layer.setMasksToBounds(true);
        }
        this.setAccessibilityElement(true);
        // SAFETY: an immutable extern static.
        this.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
        let label = ns_string!("Remove from split");
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("xmark"),
            Some(label),
        )
        .expect("SF Symbol exists");
        let target: &AnyObject = &this;
        // SAFETY: `removeFromSplit:` is implemented above; the pane owns the button.
        let button = unsafe {
            NSButton::buttonWithImage_target_action(
                &image,
                Some(target),
                Some(sel!(removeFromSplit:)),
                mtm,
            )
        };
        button.setBordered(false);
        button.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        button.setAccessibilityLabel(Some(label));
        button.setToolTip(Some(label));
        button.setFrame(NSRect::new(
            NSPoint::new(0.0, 4.0),
            NSSize::new(BUTTON, BUTTON),
        ));
        button.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        this.addSubview(&button);
        this
    }

    pub(crate) fn tab(&self) -> Uuid {
        self.ivars().tab.get()
    }

    /// Covers the pane with `image` (a sleeping tab's stand-in) until `hide_cover`.
    pub(crate) fn show_cover(&self, mtm: MainThreadMarker, image: &NSImage) {
        self.hide_cover();
        let cover = Cover::new(mtm, self.ivars().window, self.ivars().tab.get(), image);
        cover.setFrame(self.bounds());
        let button = self.subviews().iter().find_map(|v| v.downcast::<NSButton>().ok());
        // Above the web view, below the "Remove from split" button.
        self.addSubview_positioned_relativeTo(
            &cover,
            objc2_app_kit::NSWindowOrderingMode::Below,
            button.as_deref().map(|b| &**b as &NSView),
        );
    }

    pub(crate) fn hide_cover(&self) {
        for v in self.subviews().iter() {
            if v.clone().downcast::<Cover>().is_ok() {
                v.removeFromSuperview();
            }
        }
    }

    /// Presses the cover as VoiceOver would (the same wake as a click). False with no cover.
    pub(crate) fn press_cover(&self) -> bool {
        for v in self.subviews().iter() {
            if let Ok(c) = v.clone().downcast::<Cover>() {
                // SAFETY: Cover implements `accessibilityPerformPress` above.
                return unsafe { msg_send![&*c, accessibilityPerformPress] };
            }
        }
        false
    }

    pub(crate) fn has_cover(&self) -> bool {
        self.subviews().iter().any(|v| v.downcast::<Cover>().is_ok())
    }

    /// Puts `view` (the tab's web view) in the pane, under the button.
    pub(crate) fn hold(&self, view: &NSView) {
        // SAFETY: a getter on the main thread.
        let here = unsafe { view.superview() }.is_some_and(|s| std::ptr::eq(&*s, &**self));
        if !here {
            view.removeFromSuperview();
            self.addSubview_positioned_relativeTo(
                view,
                objc2_app_kit::NSWindowOrderingMode::Below,
                None,
            );
        }
        view.setHidden(false);
        view.setFrame(self.bounds());
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
    }

    /// Frame, focus border and VoiceOver label ("Page 2 of 3, <title>").
    pub(crate) fn place(&self, frame: NSRect, focused: bool, label: &str) {
        self.setFrame(frame);
        if let Some(button) = self.subviews().iter().find_map(|v| v.downcast::<NSButton>().ok()) {
            button.setFrameOrigin(NSPoint::new(frame.size.width - BUTTON - 4.0, 4.0));
        }
        if let Some(layer) = self.layer() {
            layer.setBorderWidth(if focused { 2.0 } else { 0.0 });
            let accent = crate::features::window::look::accent().CGColor();
            // SAFETY: -[CALayer setBorderColor:] takes a CGColor, which the layer retains.
            let () = unsafe { msg_send![&*layer, setBorderColor: &*accent] };
        }
        self.setAccessibilityLabel(Some(&NSString::from_str(label)));
    }
}
