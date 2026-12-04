//! The hover card for sidebar rows: snapshot, title, host and the tab's live memory.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker, Message};
use objc2_app_kit::{
    NSAccessibility, NSImage, NSImageScaling, NSImageView, NSLayoutAttribute, NSLineBreakMode,
    NSPopover, NSPopoverBehavior, NSStackView, NSStackViewGravity, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};
use objc2_foundation::{NSData, NSEdgeInsets, NSRect, NSRectEdge, NSSize, NSString, ns_string};
use uuid::Uuid;

use crate::window::Typography;

const WIDTH: f64 = 280.0;
const IMAGE_HEIGHT: f64 = 175.0;
const REFRESH: Duration = Duration::from_secs(2);

/// What the card says about memory.
pub enum Memory {
    Asleep,
    Measuring,
    Live { bytes: u64, shared_with: usize },
}

impl Memory {
    pub fn text(&self) -> String {
        match self {
            Memory::Asleep => "Asleep · 0 MB".to_string(),
            Memory::Measuring => "Current RAM: measuring".to_string(),
            Memory::Live { bytes, shared_with } => {
                let mb = bytes / 1_000_000;
                match shared_with {
                    0 => format!("Current RAM: {mb} MB"),
                    1 => format!("Current RAM: {mb} MB · shared with 1 tab"),
                    n => format!("Current RAM: {mb} MB · shared with {n} tabs"),
                }
            }
        }
    }
}

pub struct Preview {
    popover: Retained<NSPopover>,
    image: Retained<NSImageView>,
    title: Retained<NSTextField>,
    host: Retained<NSTextField>,
    memory: Retained<NSTextField>,
    content: Retained<NSView>,
    /// The row under the mouse, and a counter that cancels stale timers.
    hovered: Cell<Option<Uuid>>,
    generation: Cell<u64>,
    delay: Duration,
    anchor: RefCell<Option<(Retained<NSView>, NSRect)>>,
}

impl Preview {
    /// `delay_ms` of 0 turns the card off.
    pub fn new(mtm: MainThreadMarker, typography: &Typography, delay_ms: u64) -> Preview {
        let image = NSImageView::new(mtm);
        image.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        image
            .widthAnchor()
            .constraintEqualToConstant(WIDTH)
            .setActive(true);
        image
            .heightAnchor()
            .constraintEqualToConstant(IMAGE_HEIGHT)
            .setActive(true);
        let label = |size: f64, bold: bool| {
            let t = NSTextField::labelWithString(ns_string!(""), mtm);
            t.setFont(Some(&typography.font(size, bold)));
            t.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            t.setPreferredMaxLayoutWidth(WIDTH);
            t
        };
        let (title, host, memory) = (label(13.0, true), label(12.0, false), label(12.0, false));
        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(NSLayoutAttribute::Leading);
        stack.setSpacing(4.0);
        stack.setEdgeInsets(NSEdgeInsets {
            top: 10.0,
            left: 10.0,
            bottom: 10.0,
            right: 10.0,
        });
        for v in [&*image as &NSView, &title, &host, &memory] {
            stack.addView_inGravity(v, NSStackViewGravity::Top);
        }
        let controller = NSViewController::new(mtm);
        controller.setView(&stack);
        let popover = NSPopover::new(mtm);
        popover.setContentViewController(Some(&controller));
        popover.setBehavior(NSPopoverBehavior::ApplicationDefined);
        popover.setAnimates(false);
        popover.setContentSize(NSSize::new(WIDTH + 20.0, IMAGE_HEIGHT + 80.0));
        Preview {
            popover,
            image,
            title,
            host,
            memory,
            content: Retained::into_super(stack),
            hovered: Cell::new(None),
            generation: Cell::new(0),
            delay: Duration::from_millis(delay_ms),
            anchor: RefCell::new(None),
        }
    }

    /// The mouse is over row `id` (or no tab), at `rect` in `view`.
    pub fn hover(&self, id: Option<Uuid>, view: &NSView, rect: NSRect) {
        if self.delay.is_zero() || id == self.hovered.get() {
            return;
        }
        self.close();
        self.hovered.set(id);
        let Some(id) = id else { return };
        *self.anchor.borrow_mut() = Some((view.retain(), rect));
        let generation = self.bump();
        let when = DispatchTime::try_from(self.delay).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) = crate::window::browser() {
                b.open_preview(id, generation);
            }
        });
    }

    pub fn end(&self) {
        self.hovered.set(None);
        self.close();
    }

    fn close(&self) {
        self.bump();
        if self.popover.isShown() {
            self.popover.close();
        }
    }

    fn bump(&self) -> u64 {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        g
    }

    pub fn is_open(&self) -> bool {
        self.popover.isShown()
    }

    pub fn is_current(&self, id: Uuid, generation: u64) -> bool {
        self.hovered.get() == Some(id) && self.generation.get() == generation
    }

    /// Fills and shows the card, then keeps its memory line fresh every 2 s while it's open.
    pub fn show(&self, title: &str, host: &str, snapshot: Option<Vec<u8>>, memory: &Memory) {
        self.title.setStringValue(&NSString::from_str(title));
        self.host.setStringValue(&NSString::from_str(host));
        self.set_snapshot(snapshot);
        self.set_memory(memory);
        if let Some((view, rect)) = self.anchor.borrow().as_ref() {
            self.popover
                .showRelativeToRect_ofView_preferredEdge(*rect, view, NSRectEdge::MaxX);
        }
    }

    pub fn set_snapshot(&self, jpeg: Option<Vec<u8>>) {
        let image =
            jpeg.and_then(|j| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&j)));
        self.image.setImage(image.as_deref());
        self.image.setHidden(image.is_none());
    }

    pub fn set_memory(&self, memory: &Memory) {
        let text = memory.text();
        self.memory.setStringValue(&NSString::from_str(&text));
        let label = format!(
            "{}, {}, {}",
            self.title.stringValue(),
            self.host.stringValue(),
            text
        );
        self.content
            .setAccessibilityLabel(Some(&NSString::from_str(&label)));
    }

    /// Re-arms the 2 s memory refresh for the open card.
    pub fn schedule_refresh(&self, id: Uuid) {
        let generation = self.generation.get();
        let when = DispatchTime::try_from(REFRESH).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) = crate::window::browser() {
                b.refresh_preview(id, generation);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::Memory;

    #[test]
    fn memory_lines() {
        assert_eq!(Memory::Asleep.text(), "Asleep · 0 MB");
        let live = |bytes, shared_with| Memory::Live { bytes, shared_with }.text();
        assert_eq!(live(280_400_000, 0), "Current RAM: 280 MB");
        assert_eq!(
            live(280_000_000, 1),
            "Current RAM: 280 MB · shared with 1 tab"
        );
        assert_eq!(live(1_000_000, 2), "Current RAM: 1 MB · shared with 2 tabs");
    }
}
