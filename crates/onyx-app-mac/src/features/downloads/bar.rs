//! The downloads button in the sidebar's bottom bar: a small progress ring at its corner (all
//! running downloads together), a count when several run, a dot until finished downloads are
//! seen (red when one failed), and a bounce when one finishes. Each
//! window has its own; the sidebar builds the button, this adds the overlay and keeps it right.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::Message as _;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSBezierPath, NSButton, NSColor, NSLineCapStyle, NSProgressIndicator,
    NSProgressIndicatorStyle, NSTextAlignment, NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSNumber, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{CAAnimation, CAKeyframeAnimation, CAMediaTiming};
use onyx_downloads::list::Item;

use super::indicator::combined;
use crate::features::window::theme_look::Tone;

/// The ring's model for the items one window shows (newest first).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RingModel {
    /// Downloads running; the ring is hidden at 0.
    pub running: usize,
    /// All running downloads together; `None`: a size is unknown (a spinner).
    pub fraction: Option<f64>,
}

pub fn ring_model(items: &[Item]) -> RingModel {
    let (running, fraction) = combined(items);
    RingModel { running, fraction: fraction.map(|f| f.clamp(0.0, 1.0)) }
}

/// What the button tells VoiceOver (its label stays "Downloads").
pub fn value_text(m: &RingModel) -> String {
    super::indicator::value_text(m.running, 0, m.fraction)
}

define_class!(
    /// The ring: a faint track and an arc from twelve o'clock, clockwise, as far as the fraction.
    // SAFETY: NSView may be subclassed; the only ivar is the fraction.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDownloadRing"]
    #[ivars = Cell<f64>]
    pub struct RingView;

    impl RingView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            let centre = NSPoint::new(b.size.width / 2.0, b.size.height / 2.0);
            // A disc in the sidebar's own tone, so the ring reads over the glyph under it.
            crate::features::window::look::color(Tone::Glass2).setFill();
            NSBezierPath::bezierPathWithOvalInRect(b).fill();
            let r = b.size.width / 2.0 - 2.0;
            let track = NSBezierPath::bezierPath();
            track.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle(centre, r, 0.0, 360.0);
            track.setLineWidth(2.0);
            crate::features::window::look::color(Tone::Ink2).colorWithAlphaComponent(0.35).setStroke();
            track.stroke();
            let f = self.ivars().get().clamp(0.0, 1.0);
            if f > 0.0 {
                let arc = NSBezierPath::bezierPath();
                arc.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                    centre, r, 90.0, 90.0 - 360.0 * f, true,
                );
                arc.setLineWidth(2.0);
                arc.setLineCapStyle(NSLineCapStyle::Round);
                crate::features::window::look::accent().setStroke();
                arc.stroke();
            }
        }

        // Decoration only: a click goes to the button underneath.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _p: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

impl RingView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(0.0));
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

define_class!(
    /// The dot that says finished downloads wait unseen: accent, or red when one failed.
    // SAFETY: NSView may be subclassed; the only ivar is whether it is red.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDownloadDot"]
    #[ivars = Cell<bool>]
    pub struct DotView;

    impl DotView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            if self.ivars().get() {
                NSColor::systemRedColor().setFill();
            } else {
                crate::features::window::look::accent().setFill();
            }
            NSBezierPath::bezierPathWithOvalInRect(self.bounds()).fill();
        }

        // Decoration only: a click goes to the button underneath.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _p: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

impl DotView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(false));
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(8.0, 8.0))] }
    }
}

/// What the button shows: running, percent, unseen, failed, on the bar.
type ShownKey = (usize, i64, usize, bool, bool);

/// The overlay on one window's downloads button.
pub struct BarButton {
    /// Which bottom row it belongs to (the pointer identifies the window's sidebar).
    owner: usize,
    pub button: Retained<NSButton>,
    ring: Retained<RingView>,
    spinner: Retained<NSProgressIndicator>,
    badge: Retained<NSTextField>,
    dot: Retained<DotView>,
    unseen: Cell<usize>,
    /// What was last shown, so a tick that changes nothing does nothing.
    last: Cell<Option<ShownKey>>,
    /// Finished downloads that asked for a bounce (and whether it played, for the self-test).
    pub bounces: Cell<u32>,
    pub bounced: Cell<u32>,
}

thread_local! {
    static BUTTONS: RefCell<Vec<Rc<BarButton>>> = const { RefCell::new(Vec::new()) };
}

/// The identity of a window's bottom row, which keys its button.
fn owner_of(row: &NSView) -> usize {
    std::ptr::from_ref(row) as usize
}

/// Puts the overlay on `button` (just built for the bottom row `row`), replacing the one the
/// last build of that row had.
pub fn attach(mtm: MainThreadMarker, row: &NSView, button: &NSButton) {
    let ring = RingView::new(mtm, NSRect::new(NSPoint::ZERO, NSSize::new(14.0, 14.0)));
    ring.setHidden(true);
    let spinner = NSProgressIndicator::new(mtm);
    spinner.setStyle(NSProgressIndicatorStyle::Spinning);
    spinner.setControlSize(objc2_app_kit::NSControlSize::Mini);
    spinner.setIndeterminate(true);
    spinner.setHidden(true);
    let badge = NSTextField::labelWithString(&NSString::new(), mtm);
    badge.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Micro, onyx_core::fonts::Weight::Regular)));
    badge.setAlignment(NSTextAlignment::Center);
    badge.setTextColor(Some(&NSColor::whiteColor()));
    badge.setDrawsBackground(true);
    badge.setBackgroundColor(Some(&crate::features::window::look::accent()));
    badge.setWantsLayer(true);
    if let Some(l) = badge.layer() {
        l.setCornerRadius(6.5);
        l.setMasksToBounds(true);
    }
    badge.setHidden(true);
    // The button carries the label and the value; these are decoration. They are pinned by
    // constraints so the corner is the corner whichever way the view is flipped.
    let pin = |v: &NSView, size: f64, top: bool| {
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
        for a in [v.widthAnchor(), v.heightAnchor()] {
            a.constraintEqualToConstant(size).setActive(true);
        }
        v.trailingAnchor().constraintEqualToAnchor_constant(&button.trailingAnchor(), 0.0).setActive(true);
        let (edge, outer) = if top {
            (v.topAnchor(), button.topAnchor())
        } else {
            (v.bottomAnchor(), button.bottomAnchor())
        };
        edge.constraintEqualToAnchor_constant(&outer, if top { -1.0 } else { -2.0 }).setActive(true);
    };
    let dot = DotView::new(mtm);
    dot.setHidden(true);
    for v in [&*ring as &NSView, &*spinner, &*badge, &*dot] {
        v.setAccessibilityElement(false);
        button.addSubview(v);
    }
    pin(&ring, 14.0, false);
    pin(&spinner, 12.0, false);
    pin(&badge, 13.0, true);
    pin(&dot, 8.0, true);
    let owner = owner_of(row);
    let this = Rc::new(BarButton {
        owner,
        button: button.retain(),
        ring,
        spinner,
        badge,
        dot,
        unseen: Cell::new(0),
        last: Cell::new(None),
        bounces: Cell::new(0),
        bounced: Cell::new(0),
    });
    BUTTONS.with(|b| {
        let mut b = b.borrow_mut();
        b.retain(|x| x.owner != owner);
        b.push(this);
    });
    apply_all();
}

/// The button of the window whose bottom row is `row`.
pub fn button_for(row: &NSView) -> Option<Rc<BarButton>> {
    let owner = owner_of(row);
    BUTTONS.with(|b| b.borrow().iter().find(|x| x.owner == owner).cloned())
}

/// Brings every window's button up to date with the list.
pub fn apply_all() {
    for b in crate::features::window::windows() {
        let Some(btn) = button_for(&b.sidebar.bottom_row()) else { continue };
        let private = b.controller.try_borrow().is_ok_and(|c| c.is_private());
        let items = super::store_io::items_for(private);
        let (unseen, failed) = super::store_io::with(|m| {
            let seen: Vec<&Item> = items.iter().filter(|i| m.unseen.contains(&i.id)).collect();
            (seen.len(), seen.iter().any(|i| matches!(i.state, onyx_downloads::list::State::Failed(_))))
        })
        .unwrap_or((0, false));
        let on_bar = super::position(&b.cx) == super::Position::BottomBar;
        btn.apply(ring_model(&items), unseen, failed, on_bar);
    }
}

impl BarButton {
    /// Shows `m` (hidden when nothing runs or the setting puts the list in the toolbar) and
    /// bounces when another download has finished since last time.
    pub fn apply(&self, m: RingModel, unseen: usize, failed: bool, on_bar: bool) {
        let running = on_bar && m.running > 0;
        let key = (
            if running { m.running } else { 0 },
            if running { m.fraction.map_or(-1, |f| (f * 100.0).round() as i64) } else { -2 },
            unseen,
            failed,
            on_bar,
        );
        if self.last.replace(Some(key)) == Some(key) {
            return;
        }
        let known = running.then_some(m.fraction).flatten();
        self.ring.ivars().set(known.unwrap_or(0.0));
        self.ring.setHidden(known.is_none());
        self.ring.setNeedsDisplay(true);
        let spin = running && m.fraction.is_none();
        let was_spinning = !self.spinner.isHidden();
        self.spinner.setHidden(!spin);
        // SAFETY: starting and stopping a spinner on the main thread.
        unsafe {
            if spin && !was_spinning {
                self.spinner.startAnimation(None);
            } else if !spin && was_spinning {
                self.spinner.stopAnimation(None);
            }
        }
        let many = running && m.running > 1;
        self.badge.setHidden(!many);
        if many {
            let text = if m.running > 9 { "9+".to_string() } else { m.running.to_string() };
            self.badge.setStringValue(&NSString::from_str(&text));
        }
        // A dot waits for the person to look: red if one failed. A count badge takes its place.
        let dot = on_bar && unseen > 0 && !many;
        self.dot.setHidden(!dot);
        self.dot.ivars().set(failed);
        self.dot.setNeedsDisplay(true);
        let value = if running {
            value_text(&m)
        } else if on_bar && unseen > 0 {
            super::indicator::value_text(0, unseen, None)
        } else {
            String::new()
        };
        // SAFETY: a plain string as the accessibility value of a button.
        unsafe { self.button.setAccessibilityValue(Some(&NSString::from_str(&value))) };
        if unseen > self.unseen.replace(unseen) {
            self.bounce();
        }
    }

    /// The dot: `(visible, red)`.
    pub fn dot(&self) -> (bool, bool) {
        (!self.dot.isHidden(), self.dot.ivars().get())
    }

    /// What the ring shows now: `(visible, fraction, spinning, badge)`.
    pub fn state(&self) -> (bool, f64, bool, Option<String>) {
        (
            !self.ring.isHidden(),
            self.ring.ivars().get(),
            !self.spinner.isHidden(),
            (!self.badge.isHidden()).then(|| self.badge.stringValue().to_string()),
        )
    }

    /// A short hop of the button: a download finished. Reduce Motion skips it.
    fn bounce(&self) {
        self.bounces.set(self.bounces.get() + 1);
        if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() {
            return;
        }
        self.button.setWantsLayer(true);
        let Some(layer) = self.button.layer() else { return };
        let hops: Vec<Retained<AnyObject>> = [0.0, 6.0, 0.0, 3.0, 0.0]
            .iter()
            .map(|y| {
                Retained::into_super(Retained::into_super(Retained::into_super(NSNumber::new_f64(*y))))
            })
            .collect();
        let anim = CAKeyframeAnimation::animationWithKeyPath(Some(&NSString::from_str("transform.translation.y")));
        // SAFETY: NSNumber values for a translation animation.
        unsafe { anim.setValues(Some(&NSArray::from_retained_slice(&hops))) };
        anim.setDuration(0.5);
        let anim: Retained<CAAnimation> = Retained::into_super(Retained::into_super(anim));
        layer.addAnimation_forKey(&anim, Some(&NSString::from_str("onyx.download.bounce")));
        self.bounced.set(self.bounced.get() + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_downloads::list::DownloadList;
    use url::Url;

    fn items(progress: &[(u64, Option<u64>)]) -> Vec<Item> {
        let mut l = DownloadList::new(50);
        for (n, (got, total)) in progress.iter().enumerate() {
            let id = l.start(Url::parse("https://a.test/f").unwrap(), "f", false, n as f64);
            l.progress(id, *got, *total, 1.0);
        }
        l.items().into_iter().cloned().collect()
    }

    #[test]
    fn the_ring_shows_all_running_downloads_together() {
        assert_eq!(ring_model(&[]), RingModel { running: 0, fraction: None });
        let m = ring_model(&items(&[(10, Some(100)), (50, Some(100))]));
        assert_eq!((m.running, m.fraction), (2, Some(0.3)));
        let m = ring_model(&items(&[(0, Some(100)), (90, Some(100)), (100, Some(300))]));
        assert_eq!(m.running, 3);
        assert!((m.fraction.unwrap() - 190.0 / 500.0).abs() < 1e-9);
    }

    #[test]
    fn the_ring_spins_when_the_newest_size_is_unknown() {
        let m = ring_model(&items(&[(10, Some(100)), (5, None)]));
        assert_eq!((m.running, m.fraction), (2, None));
        assert_eq!(value_text(&m), "2 downloads");
    }

    #[test]
    fn a_finished_download_is_not_in_the_ring() {
        let mut l = DownloadList::new(50);
        let a = l.start(Url::parse("https://a.test/f").unwrap(), "a", false, 0.0);
        l.progress(a, 20, Some(100), 1.0);
        let b = l.start(Url::parse("https://a.test/g").unwrap(), "b", false, 1.0);
        l.finish(b, "/tmp/b".into(), 2.0);
        let all: Vec<Item> = l.items().into_iter().cloned().collect();
        let m = ring_model(&all);
        assert_eq!((m.running, m.fraction), (1, Some(0.2)));
    }
}
