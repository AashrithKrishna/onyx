//! Favourite tiles you can drag: onto another tile to reorder the grid, onto a space button to
//! move the favourite there, or into the sidebar's rows. A tile carries its item id with the
//! sidebar's own drag type, so every existing drop target takes it.

use std::cell::{Cell, RefCell};

use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, Message, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSButton, NSDragOperation, NSDraggingContext, NSDraggingSource, NSEvent, NSImage,
    NSPasteboardItem, NSUserInterfaceItemIdentification,
};
use objc2_foundation::{NSArray, NSObjectProtocol, NSPoint, NSString};
use uuid::Uuid;

use crate::features::sidebar::DRAG_TYPE;

/// Where a favourite dragged onto another tile lands, as `move_item`'s `after`: in the target's
/// place, the target shifting toward where the dragged tile was. `None` when the move makes no
/// sense (either is missing from `order`, or it is the same tile).
pub(super) fn reorder_after(order: &[Uuid], dragged: Uuid, target: Uuid) -> Option<Option<Uuid>> {
    let d = order.iter().position(|&i| i == dragged)?;
    let t = order.iter().position(|&i| i == target)?;
    match d.cmp(&t) {
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Less => Some(Some(order[t])),
        std::cmp::Ordering::Greater => Some(t.checked_sub(1).map(|i| order[i])),
    }
}

/// Where a space moved one place `left` or right lands, as `move_space`'s `after` (`None` when
/// it cannot go that way).
pub(super) fn step_after(order: &[Uuid], space: Uuid, left: bool) -> Option<Option<Uuid>> {
    let i = order.iter().position(|&s| s == space)?;
    let target = if left { *order.get(i.checked_sub(1)?)? } else { *order.get(i + 1)? };
    reorder_after(order, space, target)
}

/// The pasteboard type of a space being dragged along the space bar.
pub(super) const SPACE_TYPE: &str = "io.github.aashrithkrishna.onyx.space";

/// Mouse travel before a press becomes a drag.
const DRAG_SLOP: f64 = 4.0;

#[derive(Default)]
pub struct TileIvars {
    down: RefCell<Option<Retained<NSEvent>>>,
    dragging: Cell<bool>,
    /// The close box shown while the pointer is over the tile (a favourite with an open page).
    close: RefCell<Option<Retained<objc2_app_kit::NSView>>>,
}

define_class!(
    /// A favourite tile: a click selects it (the button's action), a drag carries it.
    // SAFETY: NSButton may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxFavoriteTile"]
    #[ivars = TileIvars]
    pub struct TileButton;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for TileButton {}

    // SAFETY: the method signature matches NSDraggingSource's required method.
    unsafe impl NSDraggingSource for TileButton {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(&self, _session: &AnyObject, _context: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Move
        }
    }

    impl TileButton {
        // The button's own tracking loop would swallow the drag, so the tile tracks the press.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            *self.ivars().down.borrow_mut() = Some(event.retain());
            self.ivars().dragging.set(false);
            self.highlight(true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if self.ivars().dragging.get() {
                return;
            }
            let Some(down) = self.ivars().down.borrow().clone() else { return };
            let (a, b) = (down.locationInWindow(), event.locationInWindow());
            if (a.x - b.x).hypot(a.y - b.y) < DRAG_SLOP {
                return;
            }
            self.ivars().dragging.set(true);
            self.highlight(false);
            self.begin_drag(&down);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            if let Some(c) = self.ivars().close.borrow().as_ref() {
                c.setHidden(false);
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            if let Some(c) = self.ivars().close.borrow().as_ref() {
                c.setHidden(true);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.highlight(false);
            let clicked = self.ivars().down.borrow_mut().take().is_some() && !self.ivars().dragging.get();
            if clicked {
                // SAFETY: sends the button's action to its target, as a click would.
                unsafe { self.performClick(None) };
            }
        }
    }
);

impl TileButton {
    /// A tile for item `id` that runs `cmd` (through `target`'s `run:`) when clicked.
    pub(super) fn new(
        mtm: MainThreadMarker,
        image: &NSImage,
        target: &AnyObject,
        cmd: &str,
        label: &str,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TileIvars::default());
        // SAFETY: NSButton's `init`.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setImage(Some(image));
        this.setTitle(&NSString::new());
        this.setBordered(false);
        // SAFETY: the target implements `run:` and lives for the whole app.
        unsafe {
            this.setTarget(Some(target));
            this.setAction(Some(objc2::sel!(run:)));
        }
        this.setIdentifier(Some(&NSString::from_str(cmd)));
        objc2_app_kit::NSAccessibility::setAccessibilityLabel(&**this, Some(&NSString::from_str(label)));
        this
    }

    /// Puts `close` (a hover box) in the tile's top-right corner, shown only while hovered.
    pub(super) fn set_close(&self, close: &objc2_app_kit::NSView) {
        close.setHidden(true);
        self.addSubview(close);
        close.topAnchor().constraintEqualToAnchor_constant(&self.topAnchor(), 3.0).setActive(true);
        close.trailingAnchor().constraintEqualToAnchor_constant(&self.trailingAnchor(), -3.0).setActive(true);
        // SAFETY: tracking areas hold their owner weakly; the tile owns the area through its view.
        let area = unsafe {
            objc2_app_kit::NSTrackingArea::initWithRect_options_owner_userInfo(
                objc2_app_kit::NSTrackingArea::alloc(),
                objc2_foundation::NSRect::ZERO,
                objc2_app_kit::NSTrackingAreaOptions::MouseEnteredAndExited
                    | objc2_app_kit::NSTrackingAreaOptions::ActiveInKeyWindow
                    | objc2_app_kit::NSTrackingAreaOptions::InVisibleRect,
                Some(self as &AnyObject),
                None,
            )
        };
        self.addTrackingArea(&area);
        *self.ivars().close.borrow_mut() = Some(close.retain());
    }

    fn item_id(&self) -> Option<Uuid> {
        let id = self.identifier()?.to_string();
        Uuid::parse_str(id.strip_prefix("select:").or_else(|| id.strip_prefix("space:"))?).ok()
    }

    /// Whether this tile is a space button (it drags a space, not a tab).
    fn is_space(&self) -> bool {
        self.identifier().is_some_and(|i| i.to_string().starts_with("space:"))
    }

    fn begin_drag(&self, down: &NSEvent) {
        let Some(id) = self.item_id() else { return };
        let pb = NSPasteboardItem::new();
        let ty = if self.is_space() { SPACE_TYPE } else { DRAG_TYPE };
        pb.setString_forType(&NSString::from_str(&id.to_string()), &NSString::from_str(ty));
        let class = objc2::class!(NSDraggingItem);
        // SAFETY: NSDraggingItem's designated initialiser with a pasteboard writer; then its
        // frame (in this view's coordinates) and contents (an NSImage); then AppKit's drag
        // session, whose source (this tile) implements NSDraggingSource.
        unsafe {
            let item: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
            let item: Retained<AnyObject> =
                msg_send![item, initWithPasteboardWriter: ProtocolObject::<dyn objc2_app_kit::NSPasteboardWriting>::from_ref(&*pb)];
            let image: Option<Retained<NSImage>> = self.image();
            let contents: Option<&AnyObject> = image.as_deref().map(|i| i as &AnyObject);
            let _: () = msg_send![&*item, setDraggingFrame: self.bounds(), contents: contents];
            let items = NSArray::from_retained_slice(&[item]);
            let _: Option<Retained<AnyObject>> = msg_send![
                self,
                beginDraggingSessionWithItems: &*items,
                event: down,
                source: ProtocolObject::<dyn NSDraggingSource>::from_ref(self)
            ];
        }
    }
}

/// The favourite under `point` (window coordinates) inside `grid`, if any.
pub(super) fn tile_at(grid: &objc2_app_kit::NSView, point: NSPoint) -> Option<Uuid> {
    // SAFETY: reading the grid's superview on the main thread.
    let parent = unsafe { grid.superview() };
    let p = parent.map_or(point, |s| s.convertPoint_fromView(point, None));
    let mut view = grid.hitTest(p);
    while let Some(v) = view {
        if let Ok(tile) = v.clone().downcast::<TileButton>() {
            return tile.item_id();
        }
        if std::ptr::eq(&*v, grid) {
            return None;
        }
        // SAFETY: walking up a live view hierarchy on the main thread.
        view = unsafe { v.superview() };
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_space_steps_one_place_or_stays() {
        let o: Vec<uuid::Uuid> = (0..3).map(|_| uuid::Uuid::new_v4()).collect();
        assert_eq!(super::step_after(&o, o[1], true), Some(None));
        assert_eq!(super::step_after(&o, o[1], false), Some(Some(o[2])));
        assert_eq!(super::step_after(&o, o[0], true), None);
        assert_eq!(super::step_after(&o, o[2], false), None);
    }

    use super::reorder_after;
    use uuid::Uuid;

    #[test]
    fn dropping_on_a_tile_takes_its_place() {
        let ids: Vec<Uuid> = (0..4).map(|_| Uuid::new_v4()).collect();
        let [a, b, c, d] = [ids[0], ids[1], ids[2], ids[3]];
        // a onto c: b, c, a, d.
        assert_eq!(reorder_after(&ids, a, c), Some(Some(c)));
        // d onto b: a, d, b, c.
        assert_eq!(reorder_after(&ids, d, b), Some(Some(a)));
        // d onto a: first.
        assert_eq!(reorder_after(&ids, d, a), Some(None));
        assert_eq!(reorder_after(&ids, b, b), None);
        assert_eq!(reorder_after(&ids, Uuid::new_v4(), b), None);
    }
}
