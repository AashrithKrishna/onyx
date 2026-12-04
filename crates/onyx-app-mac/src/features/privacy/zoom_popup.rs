//! Per-site page zoom: stepping and saving (pure, tested with a fake page), the toolbar button
//! that shows when a page is not at the default level, and its popover.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSImage, NSPopover, NSPopoverBehavior, NSStackView, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSRectEdge, NSSize, NSString};
use onyx_engine::caps::PageZoom;
use onyx_privacy::zoom::{ZoomStore, label, step_in, step_out};

pub const ZOOM_IN: &str = "privacy.zoom_in";
pub const ZOOM_OUT: &str = "privacy.zoom_out";
pub const ZOOM_RESET: &str = "privacy.zoom_reset";
pub const ZOOM_POPOVER: &str = "privacy.zoom_popover";

/// (action, menu title, key); all use Command.
pub const SHORTCUTS: [(&str, &str, &str); 3] = [
    (ZOOM_IN, "Zoom in", "+"),
    (ZOOM_OUT, "Zoom out", "-"),
    (ZOOM_RESET, "Actual size", "0"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    In,
    Out,
    Reset,
}

/// Zoom steps through the presets; reset goes to the default.
pub fn change_zoom(store: &mut ZoomStore, page: &dyn PageZoom, host: &str, change: Change, private: bool) -> f64 {
    let now = store.level_in(host, private);
    let next = match change {
        Change::In => step_in(now),
        Change::Out => step_out(now),
        Change::Reset => store.default_level(),
    };
    page.set_zoom(next);
    // A private window's level lives for the session only.
    store.set(host, next, !private);
    if !private && let Err(e) = store.flush() {
        eprintln!("onyx: couldn't save zoom levels: {e}");
    }
    next
}

/// Puts the saved level on a page (after it navigates or wakes; WebKit does not keep it).
pub fn apply_saved(store: &ZoomStore, page: &dyn PageZoom, host: &str, private: bool) -> f64 {
    let level = store.level_in(host, private);
    if (page.zoom() - level).abs() > 1e-6 {
        page.set_zoom(level);
    }
    level
}

/// The toolbar button shows only when the page is off the default level.
pub fn button_visible(level: f64, default: f64) -> bool {
    (level - default).abs() > 1e-6
}

#[derive(Default)]
struct Ivars {
    window: Cell<u64>,
}

define_class!(
    /// Target of the zoom button and the popover's controls.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxZoomTarget"]
    #[ivars = Ivars]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _s: Option<&AnyObject>) {
            self.fire(ZOOM_IN);
        }
        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _s: Option<&AnyObject>) {
            self.fire(ZOOM_OUT);
        }
        #[unsafe(method(zoomReset:))]
        fn zoom_reset(&self, _s: Option<&AnyObject>) {
            self.fire(ZOOM_RESET);
        }
        #[unsafe(method(zoomPopover:))]
        fn zoom_popover(&self, _s: Option<&AnyObject>) {
            self.fire(ZOOM_POPOVER);
        }
    }
);

impl Target {
    fn fire(&self, action: &str) {
        if let Some(b) = crate::features::window::find(self.ivars().window.get()) {
            crate::features::dispatch_action(&b.cx, action);
        }
    }
}

/// One window's zoom button and popover.
pub struct ZoomUi {
    pub button: Retained<NSButton>,
    popover: Retained<NSPopover>,
    level: Retained<NSTextField>,
    _target: Retained<Target>,
}

impl ZoomUi {
    pub fn new(mtm: MainThreadMarker, window: u64) -> ZoomUi {
        let target = Target::alloc(mtm).set_ivars(Ivars { window: Cell::new(window) });
        // SAFETY: NSObject's designated initialiser.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        let obj: &AnyObject = &target;

        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("textformat.size"),
            Some(&NSString::from_str("Page zoom")),
        );
        // SAFETY: `Target` implements the actions and `ZoomUi` keeps it alive.
        let (button, minus, plus, reset) = unsafe {
            let button = match &image {
                Some(i) => NSButton::buttonWithImage_target_action(i, Some(obj), Some(sel!(zoomPopover:)), mtm),
                None => NSButton::buttonWithTitle_target_action(&NSString::from_str("Zoom"), Some(obj), Some(sel!(zoomPopover:)), mtm),
            };
            let b = |title: &str, action| NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(obj), Some(action), mtm);
            (button, b("−", sel!(zoomOut:)), b("+", sel!(zoomIn:)), b("Reset", sel!(zoomReset:)))
        };
        button.setBordered(false);
        button.setHidden(true);
        button.setAccessibilityLabel(Some(&NSString::from_str("Page zoom")));
        minus.setAccessibilityLabel(Some(&NSString::from_str("Zoom out")));
        plus.setAccessibilityLabel(Some(&NSString::from_str("Zoom in")));
        reset.setAccessibilityLabel(Some(&NSString::from_str("Reset zoom")));
        let level = NSTextField::labelWithString(&NSString::from_str("100%"), mtm);
        level.setAccessibilityLabel(Some(&NSString::from_str("Zoom level")));

        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        stack.setSpacing(8.0);
        stack.setEdgeInsets(NSEdgeInsets { top: 10.0, left: 12.0, bottom: 10.0, right: 12.0 });
        for v in [&*minus as &NSView, &level, &plus, &reset] {
            stack.addArrangedSubview(v);
        }
        stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(220.0, 44.0)));
        let controller = NSViewController::new(mtm);
        controller.setView(&stack);
        let popover = NSPopover::new(mtm);
        popover.setBehavior(NSPopoverBehavior::Transient);
        popover.setContentViewController(Some(&controller));
        ZoomUi { button, popover, level, _target: target }
    }

    /// Updates the label, and shows the button only off the default level.
    pub fn refresh(&self, level: f64, default: f64) {
        let text = label(level);
        self.level.setStringValue(&NSString::from_str(&text));
        self.button.setTitle(&NSString::from_str(&text));
        // SAFETY: setter on the main thread with a string value.
        unsafe { self.button.setAccessibilityValue(Some(&NSString::from_str(&text))) };
        let visible = button_visible(level, default);
        self.button.setHidden(!visible);
        if !visible {
            self.popover.close();
        }
    }

    pub fn toggle_popover(&self) {
        if self.popover.isShown() {
            self.popover.close();
        } else if !self.button.isHidden() {
            self.popover.showRelativeToRect_ofView_preferredEdge(self.button.bounds(), &self.button, NSRectEdge::MaxY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake(RefCell<f64>);
    impl PageZoom for Fake {
        fn zoom(&self) -> f64 {
            *self.0.borrow()
        }
        fn set_zoom(&self, l: f64) {
            *self.0.borrow_mut() = l;
        }
    }

    fn store() -> (tempfile::TempDir, ZoomStore) {
        let d = tempfile::tempdir().unwrap();
        let s = ZoomStore::open(&d.path().join("zoom.json"));
        (d, s)
    }

    #[test]
    fn zoom_applies_saved_level_on_commit() {
        let (_d, mut s) = store();
        s.set("a.test", 1.5, true);
        let page = Fake(RefCell::new(1.0));
        assert_eq!(apply_saved(&s, &page, "a.test", false), 1.5);
        assert_eq!(page.zoom(), 1.5);
        // A second site is unaffected.
        assert_eq!(apply_saved(&s, &page, "b.test", false), 1.0);
        assert_eq!(page.zoom(), 1.0);
    }

    #[test]
    fn zoom_survives_wake() {
        // A woken page starts at 1.0; the same call on its next URL event restores the level.
        let (_d, mut s) = store();
        s.set("a.test", 1.25, true);
        let woken = Fake(RefCell::new(1.0));
        apply_saved(&s, &woken, "www.a.test", false);
        assert_eq!(woken.zoom(), 1.25);
    }

    #[test]
    fn zoom_button_visible_only_off_default() {
        assert!(!button_visible(1.0, 1.0));
        assert!(button_visible(1.1, 1.0));
        assert!(!button_visible(1.25, 1.25));
    }

    #[test]
    fn zoom_popover_label() {
        assert_eq!(label(1.1), "110%");
    }

    #[test]
    fn private_tab_zoom_not_saved() {
        let (d, mut s) = store();
        let page = Fake(RefCell::new(1.0));
        assert_eq!(change_zoom(&mut s, &page, "a.test", Change::In, true), 1.1);
        assert_eq!(page.zoom(), 1.1);
        assert_eq!(s.level_in("a.test", true), 1.1);
        let reopened = ZoomStore::open(&d.path().join("zoom.json"));
        assert_eq!(reopened.level("a.test"), 1.0);
        // The same step in a normal window is saved.
        change_zoom(&mut s, &page, "b.test", Change::In, false);
        assert_eq!(ZoomStore::open(&d.path().join("zoom.json")).level("b.test"), 1.1);
    }

    #[test]
    fn steps_and_reset_use_presets_and_default() {
        let (_d, mut s) = store();
        s.set_default(1.25);
        let page = Fake(RefCell::new(1.25));
        assert_eq!(change_zoom(&mut s, &page, "a.test", Change::Out, false), 1.1);
        assert_eq!(change_zoom(&mut s, &page, "a.test", Change::Reset, false), 1.25);
        assert_eq!(s.level("a.test"), 1.25);
    }

    #[test]
    fn shortcut_actions_map() {
        assert_eq!(SHORTCUTS.map(|s| s.0), ["privacy.zoom_in", "privacy.zoom_out", "privacy.zoom_reset"]);
        assert_eq!(SHORTCUTS.map(|s| s.2), ["+", "-", "0"]);
    }
}
