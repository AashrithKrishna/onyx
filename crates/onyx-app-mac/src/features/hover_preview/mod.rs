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

use crate::context::Typography;
use crate::features::page_area::SNAPSHOT_PIXELS;
use crate::features::window::{Browser, browser};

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
            if let Some(b) = browser() {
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
            if let Some(b) = browser() {
                b.refresh_preview(id, generation);
            }
        });
    }
}

impl Browser {
    /// The mouse moved onto sidebar row `id` (or off the tabs), at `rect` in `view`.
    pub fn hover_row(&self, id: Option<Uuid>, view: &NSView, rect: NSRect) {
        self.preview.hover(id, view, rect);
    }

    pub fn hover_end(&self) {
        self.preview.end();
    }

    /// The hover delay ran out: fill and show the card for `id`.
    pub fn open_preview(&self, id: Uuid, generation: u64) {
        if !self.preview.is_current(id, generation) {
            return;
        }
        let (title, url) = {
            let c = self.controller.borrow();
            let Some(item) = c.tree().item(id).filter(|i| !i.is_folder()) else {
                return;
            };
            (item.display_title().to_string(), item.url().cloned())
        };
        let live = self.pages.borrow().page_info(id);
        let url = live.as_ref().and_then(|(u, _)| u.clone()).or(url);
        let title = match live.map(|(_, t)| t).filter(|t| !t.is_empty()) {
            Some(t) => t,
            None if title.is_empty() => url.as_ref().map_or("Untitled".into(), |u| u.to_string()),
            None => title,
        };
        let host = url
            .as_ref()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let shown_page = self.shown_page().filter(|_| self.shown() == Some(id));
        let snapshot = match shown_page {
            Some(_) => None,
            None => self.pages.borrow().cache().snapshot(id),
        };
        self.preview
            .show(&title, &host, snapshot, &self.memory_of(id));
        if !self.preview.is_open() {
            // The row's view isn't visible (sidebar collapsed): no card, no sampling.
            return;
        }
        // The shown tab's stored snapshot is stale: take a fresh one for the card.
        if let Some(page) = shown_page {
            page.snapshot_jpeg(
                SNAPSHOT_PIXELS / 2.0,
                Box::new(move |jpeg| {
                    if let Some(b) = browser().filter(|b| b.preview.is_current(id, generation)) {
                        b.preview.set_snapshot(jpeg);
                    }
                }),
            );
        }
        self.preview.schedule_refresh(id);
    }

    pub fn refresh_preview(&self, id: Uuid, generation: u64) {
        if self.preview.is_current(id, generation) && self.preview.is_open() {
            self.preview.set_memory(&self.memory_of(id));
            self.preview.schedule_refresh(id);
        }
    }

    /// The tab's WebContent footprint, and how many other awake tabs share that process.
    fn memory_of(&self, id: Uuid) -> Memory {
        let pages = self.pages.borrow();
        if pages.get(id).is_none() {
            return Memory::Asleep;
        }
        let pids = pages.pids();
        let Some(pid) = pids.iter().find(|(t, _)| *t == id).map(|(_, p)| *p) else {
            return Memory::Measuring;
        };
        match onyx_engine_webkit::memory::footprint(pid) {
            Some(bytes) => Memory::Live {
                bytes,
                shared_with: pids.iter().filter(|(t, p)| *t != id && *p == pid).count(),
            },
            None => Memory::Measuring,
        }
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
