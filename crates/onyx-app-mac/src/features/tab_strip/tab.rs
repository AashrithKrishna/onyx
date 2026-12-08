//! The strip's views: one tab, the scroll view that holds them and the sheet they sit on.

use std::cell::Cell;
use std::rc::Weak;

use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSBezierPath, NSButton, NSEvent, NSImage, NSImageScaling, NSImageView,
    NSLineBreakMode, NSMenu, NSScrollView, NSTextField, NSTrackingArea, NSTrackingAreaOptions,
    NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_core::fonts::{Role, Text, Weight};
use uuid::Uuid;

use super::strip::Inner;
use crate::features::spaces::bar;
use crate::features::window::look::color;
use crate::features::window::theme_look::{Tone, look};

/// The icon and the close button inside a tab.
const ICON: f64 = 16.0;
const CLOSE: f64 = 20.0;

pub struct TabIvars {
    id: Uuid,
    selected: Cell<bool>,
    hovered: Cell<bool>,
    pinned: Cell<bool>,
    strip: Weak<Inner>,
    icon: Retained<NSImageView>,
    title: Retained<NSTextField>,
    close: Retained<NSButton>,
}

define_class!(
    /// One tab on the strip: a rounded fill (selected or hovered), the icon, the title and a
    /// close button. A press selects, a drag reorders, a middle click closes (the sidebar's
    /// own handler finds the tab by this class), a right click opens the tab's menu.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxStripTab"]
    #[ivars = TabIvars]
    pub struct StripTab;

    impl StripTab {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let tone = if self.ivars().selected.get() {
                Tone::Selected
            } else if self.ivars().hovered.get() {
                Tone::Hover
            } else {
                return;
            };
            color(tone).setFill();
            // Chrome's tab: round at the top, square at the foot (where it joins the toolbar).
            let (w, h) = (self.bounds().size.width, self.bounds().size.height);
            let r = look().radius.clamp(6.0, 10.0).min(h / 2.0);
            let p = NSBezierPath::bezierPath();
            p.moveToPoint(NSPoint::new(0.0, 0.0));
            p.lineToPoint(NSPoint::new(0.0, h - r));
            p.appendBezierPathWithArcFromPoint_toPoint_radius(NSPoint::new(0.0, h), NSPoint::new(r, h), r);
            p.lineToPoint(NSPoint::new(w - r, h));
            p.appendBezierPathWithArcFromPoint_toPoint_radius(NSPoint::new(w, h), NSPoint::new(w, h - r), r);
            p.lineToPoint(NSPoint::new(w, 0.0));
            p.closePath();
            p.fill();
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.hover(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.hover(false);
        }

        /// A press on a tab never drags the window (the window drags from its background).
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn can_move_window(&self) -> Bool {
            Bool::NO
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(strip) = self.ivars().strip.upgrade() {
                strip.press(self.ivars().id, event.modifierFlags());
            }
        }

        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, _event: &NSEvent) -> Option<Retained<NSMenu>> {
            let m = bar::row_menu(self.mtm(), self.ivars().id);
            m.addItem(&objc2_app_kit::NSMenuItem::separatorItem(self.mtm()));
            bar::layout_menu(self.mtm(), &m);
            Some(m)
        }

        /// VoiceOver's press on the tab selects it.
        #[unsafe(method(accessibilityPerformPress))]
        fn perform_press(&self) -> Bool {
            if let Some(strip) = self.ivars().strip.upgrade() {
                strip.press(self.ivars().id, objc2_app_kit::NSEventModifierFlags::empty());
            }
            Bool::YES
        }
    }
);

impl StripTab {
    pub(super) fn new(mtm: MainThreadMarker, id: Uuid, strip: Weak<Inner>) -> Retained<Self> {
        let icon = NSImageView::new(mtm);
        icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        icon.setAccessibilityElement(false);
        let title = NSTextField::labelWithString(ns_string!(""), mtm);
        title.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        title.setAccessibilityElement(false);
        let close = bar::command_button(
            mtm,
            &objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
                ns_string!("xmark"),
                None,
            )
            .expect("SF Symbol exists"),
            &format!("close:{id}"),
            "Close tab",
        );
        close.setToolTip(Some(ns_string!("Close tab")));
        let this = Self::alloc(mtm).set_ivars(TabIvars {
            id,
            selected: Cell::new(false),
            hovered: Cell::new(false),
            pinned: Cell::new(false),
            strip,
            icon,
            title,
            close,
        });
        // SAFETY: NSView's designated initialiser on a freshly allocated instance.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let i = this.ivars();
        for v in [&*i.icon as &NSView, &i.title, &i.close] {
            this.addSubview(v);
        }
        // SAFETY: tracking areas hold their owner weakly; the tab owns the area through its view.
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
        this.setAccessibilityElement(true);
        this.setAccessibilityRole(Some(ns_string!("AXButton")));
        this
    }

    pub fn id(&self) -> Uuid {
        self.ivars().id
    }

    /// Sets what the tab shows.
    pub(super) fn configure(
        &self,
        title: &str,
        icon: &NSImage,
        selected: bool,
        pinned: bool,
        asleep: bool,
        label: &str,
    ) {
        let i = self.ivars();
        i.selected.set(selected);
        i.pinned.set(pinned);
        i.icon.setImage(Some(icon));
        i.icon.setContentTintColor(Some(&color(Tone::Ink2)));
        i.title.setStringValue(&NSString::from_str(title));
        crate::context::Typography.set_role_font(&i.title, Role::TabTitle, Text::Body, Weight::Regular);
        i.title.setTextColor(Some(&color(Tone::Ink)));
        i.title.setHidden(pinned);
        // A sleeping tab is drawn faded, as in the sidebar.
        i.icon.setAlphaValue(if asleep { 0.45 } else { 1.0 });
        i.title.setAlphaValue(if asleep { 0.55 } else { 1.0 });
        i.close.setContentTintColor(Some(&color(Tone::Ink2)));
        self.setToolTip(Some(&NSString::from_str(title)));
        self.setAccessibilityLabel(Some(&NSString::from_str(label)));
        self.setAccessibilitySelected(selected);
        self.refresh_close();
        self.setNeedsDisplay(true);
    }

    /// Moves and sizes the tab and lays its parts out inside.
    pub(super) fn place(&self, frame: NSRect) {
        self.setFrame(frame);
        let (w, h) = (frame.size.width, frame.size.height);
        let i = self.ivars();
        let at = |x: f64, side: f64| NSRect::new(NSPoint::new(x, (h - side) / 2.0), NSSize::new(side, side));
        if i.pinned.get() {
            i.icon.setFrame(at((w - ICON) / 2.0, ICON));
        } else {
            i.icon.setFrame(at(10.0, ICON));
            i.close.setFrame(at(w - CLOSE - 4.0, CLOSE));
            let height = 16.0;
            let room = (w - CLOSE - 4.0 - 10.0 - ICON - 6.0).max(0.0);
            i.title.setFrame(NSRect::new(
                NSPoint::new(10.0 + ICON + 6.0, (h - height) / 2.0),
                NSSize::new(room, height),
            ));
            // Too narrow for even a few letters: the icon and the close button only.
            i.title.setHidden(room < 24.0);
        }
    }

    fn hover(&self, on: bool) {
        self.ivars().hovered.set(on);
        self.refresh_close();
        self.setNeedsDisplay(true);
    }

    /// The close button shows on the selected tab and the hovered one (never a pinned tab's).
    fn refresh_close(&self) {
        let i = self.ivars();
        i.close
            .setHidden(i.pinned.get() || !(i.selected.get() || i.hovered.get()));
    }

    /// The title as shown, empty when it is hidden (for the self-test).
    pub fn shown_title(&self) -> String {
        let t = &self.ivars().title;
        if t.isHidden() { String::new() } else { t.stringValue().to_string() }
    }

    /// The tab's close button (for the self-test).
    pub fn close_button(&self) -> Retained<NSButton> {
        self.ivars().close.clone()
    }
}

define_class!(
    /// The scroll view of the tabs. Not "compatible with responsive scrolling", so the pager's
    /// hook sees a swipe that begins over it (as over the tab list), and a vertical wheel
    /// scrolls it sideways.
    // SAFETY: NSScrollView has no subclassing requirements; only a class method and
    // `scrollWheel:` are overridden.
    #[unsafe(super(NSScrollView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxStripScroll"]
    pub struct StripScroll;

    impl StripScroll {
        #[unsafe(method(isCompatibleWithResponsiveScrolling))]
        fn responsive() -> Bool {
            Bool::NO
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let (dx, dy) = (event.scrollingDeltaX(), event.scrollingDeltaY());
            if dx.abs() >= dy.abs() {
                // SAFETY: forwards to NSScrollView's implementation.
                let () = unsafe { msg_send![super(self), scrollWheel: event] };
                return;
            }
            let Some(doc) = self.documentView() else { return };
            let clip = self.contentView();
            let step = if event.hasPreciseScrollingDeltas() { dy } else { dy * 8.0 };
            let max = (doc.frame().size.width - clip.bounds().size.width).max(0.0);
            let mut at = clip.bounds().origin;
            at.x = (at.x - step).clamp(0.0, max);
            clip.scrollToPoint(at);
            self.reflectScrolledClipView(&clip);
        }
    }
);

impl StripScroll {
    pub(super) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSScrollView's designated `init`, on a freshly allocated instance.
        unsafe { msg_send![mtm.alloc::<Self>(), init] }
    }
}

define_class!(
    /// What the tabs sit on: a right click between them is the sidebar's menu.
    // SAFETY: NSView may be subclassed; this class adds no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxStripSheet"]
    pub struct StripSheet;

    impl StripSheet {
        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, _event: &NSEvent) -> Option<Retained<NSMenu>> {
            Some(bar::blank_menu(self.mtm()))
        }
    }
);

impl StripSheet {
    pub(super) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSView's `init` on a freshly allocated instance.
        unsafe { msg_send![mtm.alloc::<Self>(), init] }
    }
}
