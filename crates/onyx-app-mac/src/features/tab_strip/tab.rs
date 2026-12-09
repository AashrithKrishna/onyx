//! The strip's views: one tab, the scroll view that holds them and the sheet they sit on.

use std::cell::{Cell, RefCell};
use std::rc::Weak;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSBezierPath, NSButton, NSDragOperation, NSDraggingContext, NSDraggingInfo,
    NSDraggingSource, NSEvent, NSImage, NSImageScaling, NSImageView, NSLineBreakMode, NSMenu,
    NSScrollView, NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSView,
};
use objc2_foundation::{
    NSArray, NSData, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, ns_string,
};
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
    /// The press that may become a drag, and whether the drag has begun.
    down: RefCell<Option<Retained<NSEvent>>>,
    dragging: Cell<bool>,
    icon: Retained<NSImageView>,
    /// The dot of a tab opened in the background and not selected yet.
    unread: Retained<NSImageView>,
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

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for StripTab {}

    // SAFETY: the method signature matches NSDraggingSource's required method.
    unsafe impl NSDraggingSource for StripTab {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(&self, _session: &AnyObject, context: NSDraggingContext) -> NSDragOperation {
            // Inside Onyx a tab moves; out in other apps it is a link.
            if context == NSDraggingContext::WithinApplication {
                NSDragOperation::Move
            } else {
                NSDragOperation::Copy | NSDragOperation::Link
            }
        }
    }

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
            *self.ivars().down.borrow_mut() = Some(event.retain());
            self.ivars().dragging.set(false);
            if let Some(strip) = self.ivars().strip.upgrade() {
                strip.press(self.ivars().id, event.modifierFlags());
            }
        }

        /// A drag from the strip carries the tab: it reorders here, and is a link elsewhere.
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if self.ivars().dragging.get() {
                return;
            }
            let Some(down) = self.ivars().down.borrow().clone() else { return };
            let (a, b) = (down.locationInWindow(), event.locationInWindow());
            if (a.x - b.x).hypot(a.y - b.y) < 4.0 {
                return;
            }
            self.ivars().dragging.set(true);
            self.begin_drag(&down);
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
            down: RefCell::default(),
            dragging: Cell::new(false),
            icon,
            unread: crate::features::sidebar::unread_dot(mtm, 0.0, 0.0),
            title,
            close,
        });
        // SAFETY: NSView's designated initialiser on a freshly allocated instance.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let i = this.ivars();
        for v in [&*i.icon as &NSView, &i.title, &i.close, &i.unread] {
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
        (asleep, unread): (bool, bool),
        label: &str,
    ) {
        let i = self.ivars();
        i.selected.set(selected);
        i.unread.setHidden(!unread);
        i.unread.setContentTintColor(Some(&crate::features::window::look::accent()));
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
        // The dot sits on the icon's top-right corner.
        let dot = |icon_x: f64| NSRect::new(NSPoint::new(icon_x + ICON - 5.0, (h + ICON) / 2.0 - 5.0), NSSize::new(8.0, 8.0));
        if i.pinned.get() {
            i.icon.setFrame(at((w - ICON) / 2.0, ICON));
            i.unread.setFrame(dot((w - ICON) / 2.0));
        } else {
            i.icon.setFrame(at(10.0, ICON));
            i.unread.setFrame(dot(10.0));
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

    /// Starts dragging this tab: our own item for reordering, plus its link for other apps.
    fn begin_drag(&self, down: &NSEvent) {
        let Some(item) = self.ivars().strip.upgrade().and_then(|s| s.pasteboard_item(self.ivars().id)) else {
            return;
        };
        let class = objc2::class!(NSDraggingItem);
        // SAFETY: NSDraggingItem's designated initialiser with a pasteboard writer; then its
        // frame (in this view's coordinates) and contents (an image of the tab); then AppKit's
        // drag session, whose source (this tab) implements NSDraggingSource.
        unsafe {
            let drag: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
            let drag: Retained<AnyObject> = msg_send![
                drag,
                initWithPasteboardWriter: ProtocolObject::<dyn objc2_app_kit::NSPasteboardWriting>::from_ref(&*item)
            ];
            let pdf: Retained<NSData> = self.dataWithPDFInsideRect(self.bounds());
            let image = NSImage::initWithData(NSImage::alloc(), &pdf);
            let contents: Option<&AnyObject> = image.as_deref().map(|i| i as &AnyObject);
            let _: () = msg_send![&*drag, setDraggingFrame: self.bounds(), contents: contents];
            let items = NSArray::from_retained_slice(&[drag]);
            let _: Option<Retained<AnyObject>> = msg_send![
                self,
                beginDraggingSessionWithItems: &*items,
                event: down,
                source: ProtocolObject::<dyn NSDraggingSource>::from_ref(self)
            ];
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

pub struct SheetIvars {
    strip: RefCell<Weak<Inner>>,
    /// The empty stretch beside "+" (drops land after the last tab).
    gap: Cell<bool>,
}

define_class!(
    /// What the tabs sit on, and the empty stretch beside them: a right click between tabs is
    /// the sidebar's menu, a double click opens a new tab, and a tab or link dropped here lands
    /// where it is let go.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxStripSheet"]
    #[ivars = SheetIvars]
    pub struct StripSheet;

    impl StripSheet {
        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, _event: &NSEvent) -> Option<Retained<NSMenu>> {
            Some(bar::blank_menu(self.mtm()))
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event.clickCount() == 2 {
                crate::features::sidebar::open_new_tab_bar();
                return;
            }
            // SAFETY: forwards to NSView's implementation.
            let () = unsafe { msg_send![super(self), mouseDown: event] };
        }

        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.offer(info)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.offer(info)
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _info: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            if let Some(strip) = self.ivars().strip.borrow().upgrade() {
                strip.show_marker(None);
            }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            let Some(strip) = self.ivars().strip.borrow().upgrade() else { return Bool::NO };
            strip.show_marker(None);
            let x = if self.ivars().gap.get() {
                f64::MAX
            } else {
                self.convertPoint_fromView(info.draggingLocation(), None).x
            };
            Bool::new(strip.accept_drop(info, x))
        }
    }
);

impl StripSheet {
    pub(super) fn new(mtm: MainThreadMarker, strip: Weak<Inner>, gap: bool) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SheetIvars { strip: RefCell::new(strip), gap: Cell::new(gap) });
        // SAFETY: NSView's `init` on a freshly allocated instance.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.registerForDraggedTypes(&NSArray::from_retained_slice(&[
            NSString::from_str(crate::features::sidebar::DRAG_TYPE),
            NSString::from_str("public.url"),
            NSString::from_str("public.utf8-plain-text"),
        ]));
        this
    }

    /// What a drag over here would do: move one of our tabs, or open a link.
    fn offer(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
        let op = if !crate::features::spaces::bar::dragged_ids(info).is_empty() {
            NSDragOperation::Move
        } else if crate::features::sidebar::dropped_url(&info.draggingPasteboard()).is_some() {
            NSDragOperation::Copy
        } else {
            NSDragOperation::None
        };
        if let Some(strip) = self.ivars().strip.borrow().upgrade() {
            let x = if self.ivars().gap.get() {
                f64::MAX
            } else {
                self.convertPoint_fromView(info.draggingLocation(), None).x
            };
            strip.show_marker((op != NSDragOperation::None).then_some(x));
        }
        op
    }

    /// Points the sheet at its strip (the strip is built after its views).
    pub(super) fn set_strip(&self, strip: Weak<Inner>) {
        *self.ivars().strip.borrow_mut() = strip;
    }
}
