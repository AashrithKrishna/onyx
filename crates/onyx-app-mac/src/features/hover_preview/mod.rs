//! The hover card for sidebar rows: snapshot, title, host and the tab's live memory.

use onyx_core::fonts::{Text, Weight};
use std::cell::{Cell, RefCell};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{
    NSAccessibility, NSImageScaling, NSImageView, NSLayoutAttribute, NSLineBreakMode, NSPopover,
    NSPopoverBehavior, NSStackView, NSStackViewGravity, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};
use objc2_foundation::{NSEdgeInsets, NSRect, NSRectEdge, NSString, ns_string};
use uuid::Uuid;

use crate::context::Typography;
use crate::features::page_area::SNAPSHOT_PIXELS;
use crate::features::window::{Browser, browser};

const WIDTH: f64 = 280.0;
const IMAGE_HEIGHT: f64 = 175.0;
/// How long the pointer rests on a sleeping tab before its page loads.
const WAKE_MS: u64 = 150;
/// How long a status note stays readable on the card before a frozen or sleeping tab wakes.
const READ_MS: u64 = 700;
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
    /// The top line for a frozen or sleeping tab ("Asleep: using no memory. Waking it…").
    note: Retained<NSTextField>,
    title: Retained<NSTextField>,
    host: Retained<NSTextField>,
    memory: Retained<NSTextField>,
    content: Retained<NSView>,
    /// The row under the mouse, and a counter that cancels stale timers.
    hovered: Cell<Option<Uuid>>,
    generation: Cell<u64>,
    /// The row the pointer rests on for hover-to-wake, and its stale-timer counter.
    resting: Cell<Option<Uuid>>,
    rest_gen: Cell<u64>,
    delay: Duration,
    anchor: RefCell<Option<(Retained<NSView>, NSRect)>>,
    /// How many times the card has been put up (the self-test reads it).
    shown_count: Cell<u64>,
}

impl Preview {
    /// Whether the card can show at all (a delay of 0 turns it off).
    pub fn has_delay(&self) -> bool {
        !self.delay.is_zero()
    }

    /// `delay_ms` of 0 turns the card off.
    pub fn new(mtm: MainThreadMarker, typography: &Typography, delay_ms: u64) -> Preview {
        let image = NSImageView::new(mtm);
        image.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        image
            .widthAnchor()
            .constraintEqualToConstant(WIDTH)
            .setActive(true);
        // Hidden image views leave the stack, so the height only counts when there is a preview.
        image
            .heightAnchor()
            .constraintEqualToConstant(IMAGE_HEIGHT)
            .setActive(true);
        image.setHidden(true);
        let label = |size: Text, weight: Weight| {
            let t = NSTextField::labelWithString(ns_string!(""), mtm);
            t.setFont(Some(&typography.font(size, weight)));
            t.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            t.setPreferredMaxLayoutWidth(WIDTH);
            t
        };
        let (note, title, host, memory) = (
            label(Text::Label, Weight::Regular),
            label(Text::Body, Weight::Bold),
            label(Text::Label, Weight::Regular),
            label(Text::Label, Weight::Regular),
        );
        note.setHidden(true);
        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(NSLayoutAttribute::Leading);
        stack.setSpacing(4.0);
        stack.setDetachesHiddenViews(true);
        stack.setEdgeInsets(NSEdgeInsets {
            top: 10.0,
            left: 10.0,
            bottom: 10.0,
            right: 10.0,
        });
        for v in [&*image as &NSView, &note, &title, &host, &memory] {
            stack.addView_inGravity(v, NSStackViewGravity::Top);
        }
        stack
            .widthAnchor()
            .constraintEqualToConstant(WIDTH + 20.0)
            .setActive(true);
        let controller = NSViewController::new(mtm);
        controller.setView(&stack);
        let popover = NSPopover::new(mtm);
        popover.setContentViewController(Some(&controller));
        popover.setBehavior(NSPopoverBehavior::ApplicationDefined);
        popover.setAnimates(false);
        Preview {
            popover,
            image,
            note,
            title,
            host,
            memory,
            content: Retained::into_super(stack),
            hovered: Cell::new(None),
            generation: Cell::new(0),
            resting: Cell::new(None),
            rest_gen: Cell::new(0),
            delay: Duration::from_millis(delay_ms),
            anchor: RefCell::new(None),
            shown_count: Cell::new(0),
        }
    }

    /// The pointer is at rest on row `id` (or off the tabs): the tab whose page may load, and a
    /// counter that cancels a stale timer. `None` when it did not change.
    pub fn rest_on(&self, id: Option<Uuid>) -> Option<u64> {
        if self.resting.get() == id {
            return None;
        }
        self.resting.set(id);
        let g = self.rest_gen.get() + 1;
        self.rest_gen.set(g);
        id.map(|_| g)
    }

    pub fn is_resting(&self, id: Uuid, generation: u64) -> bool {
        self.resting.get() == Some(id) && self.rest_gen.get() == generation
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

    /// The card's top line (none for an awake tab).
    pub fn set_note(&self, note: Option<&str>) {
        self.note
            .setStringValue(&NSString::from_str(note.unwrap_or("")));
        self.note.setHidden(note.is_none());
    }

    /// The card's top line as shown (the self-test reads it).
    pub fn note_text(&self) -> Option<String> {
        (!self.note.isHidden()).then(|| self.note.stringValue().to_string())
    }

    pub fn delay_ms(&self) -> u64 {
        self.delay.as_millis() as u64
    }

    pub fn end(&self) {
        self.hovered.set(None);
        self.close();
    }

    fn close(&self) {
        self.bump();
        if self.popover.isShown() {
            self.popover.close();
            // The decoded preview is only needed while the card is up.
            self.image.setImage(None);
        }
    }

    fn bump(&self) -> u64 {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        g
    }

    /// Closes the card if its row is gone (`exists` says whether a row is still a tab).
    pub fn validate(&self, exists: impl Fn(Uuid) -> bool) {
        if self.hovered.get().is_some_and(|id| !exists(id)) {
            self.end();
        }
    }

    pub fn shown_count(&self) -> u64 {
        self.shown_count.get()
    }

    /// The card's height: it fits its content.
    pub fn content_height(&self) -> f64 {
        self.popover.contentSize().height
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
        self.host.setHidden(host.is_empty());
        self.set_snapshot(snapshot);
        self.set_memory(memory);
        self.content.layoutSubtreeIfNeeded();
        self.popover.setContentSize(self.content.fittingSize());
        if let Some((view, rect)) = self.anchor.borrow().as_ref() {
            self.shown_count.set(self.shown_count.get() + 1);
            self.popover
                .showRelativeToRect_ofView_preferredEdge(*rect, view, NSRectEdge::MaxX);
        }
    }

    pub fn set_snapshot(&self, jpeg: Option<Vec<u8>>) {
        // Small preview: decode down to its own size (the file is a full-size page picture).
        // The screen the card shows on decides how many pixels make a point.
        let scale = self
            .anchor
            .borrow()
            .as_ref()
            .and_then(|(v, _)| v.window())
            .map_or(2.0, |w| w.backingScaleFactor());
        let image = jpeg
            .and_then(|j| crate::features::spaces::icons::thumbnail(&j, SNAPSHOT_PIXELS, scale));
        self.image.setImage(image.as_deref());
        self.image.setHidden(image.is_none());
        if self.popover.isShown() {
            self.content.layoutSubtreeIfNeeded();
            self.popover.setContentSize(self.content.fittingSize());
        }
    }

    pub fn set_memory(&self, memory: &Memory) {
        let text = memory.text();
        self.memory.setStringValue(&NSString::from_str(&text));
        let label = format!(
            "{}{}, {}, {}",
            if self.note.isHidden() {
                String::new()
            } else {
                format!("{}, ", self.note.stringValue())
            },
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
        if let Some(generation) = self.preview.rest_on(id).zip(id) {
            let (generation, id) = generation;
            let me = self.id;
            // A frozen or sleeping tab waits for the card (or tooltip) to say so, then wakes.
            let wait = match crate::features::sleeper::status(id, self.is_awake(id)) {
                Some(_) if self.card_on() => self.preview.delay_ms() + READ_MS,
                Some(_) => READ_MS + 300,
                None => WAKE_MS,
            };
            crate::later(wait, move || {
                if let Some(b) = crate::features::window::find(me) {
                    b.wake_resting(id, generation);
                }
            });
        }
        if crate::features::library::is_open() || !self.preview_flag("tabs.preview.enabled") {
            self.preview.end();
            return;
        }
        self.preview.hover(id, view, rect);
    }

    /// The pointer rested on `id` for `WAKE_MS`: load a sleeping tab's page in the background so
    /// it is ready on click (not for a tab the user just put to sleep by hand).
    fn wake_resting(&self, id: Uuid, generation: u64) {
        if !self.preview.is_resting(id, generation) || crate::features::library::is_open() {
            return;
        }
        let page_tab = self
            .controller
            .borrow()
            .tree()
            .item(id)
            .is_some_and(|i| !i.is_folder());
        let ago = self.pages.borrow().hand_slept_ago(id);
        let awake = self.pages.borrow().get(id).is_some();
        let hosted = crate::features::FEATURES
            .iter()
            .any(|f| f.page_content(&self.cx, id).is_some());
        if page_tab && !hosted && onyx_browser::sleeper::wakes_on_hover(awake, ago) {
            self.page_for(id);
            self.run_sleeper();
            crate::features::sleeper::rung_changed(id);
        } else if page_tab && awake {
            crate::features::sleeper::unfreeze(id);
        }
    }

    /// Whether hovering a tab shows the hover card (then no tooltip is needed).
    pub fn card_on(&self) -> bool {
        self.preview.has_delay() && self.preview_flag("tabs.preview.enabled")
    }

    /// A `tabs.preview.*` switch (on unless saved off).
    fn preview_flag(&self, key: &str) -> bool {
        self.cx
            .settings
            .borrow()
            .value_json(key)
            .and_then(|v| v.as_bool())
            != Some(false)
    }

    /// Closes the card if its tab is no longer in the tree.
    pub fn validate_hover(&self) {
        let c = self.controller.borrow();
        self.preview
            .validate(|id| c.tree().item(id).is_some_and(|i| !i.is_folder()));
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
            .filter(|_| self.preview_flag("tabs.preview.address"))
            .unwrap_or_default();
        let picture = self.preview_flag("tabs.preview.picture");
        let shown_page = self
            .shown_page()
            .filter(|_| self.shown() == Some(id) && picture);
        let snapshot = match shown_page {
            Some(_) => None,
            None if !picture => None,
            None => self.pages.borrow().cache().snapshot(id),
        };
        let selected = self.controller.borrow().selected() == Some(id);
        let note = crate::features::sleeper::status(id, self.is_awake(id))
            .filter(|_| !selected)
            .map(|st| {
                let waking = self.is_awake(id)
                    || onyx_browser::sleeper::wakes_on_hover(
                        false,
                        self.pages.borrow().hand_slept_ago(id),
                    );
                st.note(waking)
            });
        self.preview.set_note(note.as_deref());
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
