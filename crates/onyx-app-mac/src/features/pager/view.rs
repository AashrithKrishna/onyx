//! The pager's views: pictures of each space's sidebar on a strip that only ever moves by its
//! layer's `sublayerTransform`, so nothing lays out while the fingers are down.
//!
//! The live sidebar (one `Sidebar`, owned by the window) is hidden under the strip while it
//! moves. Its picture is taken when nothing moves (after a settle, after the sidebar redraws),
//! one per space, kept for the current space and its two neighbours.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSImage,
    NSStackView, NSView, NSWorkspace,
};
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{CAMediaTiming, CASpringAnimation, CATransaction, CATransform3D};
use onyx_core::pager::{Command, PagerGesture, Spring};
use uuid::Uuid;

use super::picture::PictureView;
use crate::context::AppContext;
use crate::features::window::Browser;

const KEY_PATH: &str = "sublayerTransform.translation.x";
const SETTLE: &str = "settle";

/// Which space each of the three slots (previous, current, next) shows.
pub(super) fn ring(center: usize, count: usize) -> [Option<usize>; 3] {
    [
        center.checked_sub(1),
        (center < count).then_some(center),
        Some(center + 1).filter(|&n| n < count),
    ]
}

/// The strip's translation that shows raw offset `shown` with page `center` in the middle slot.
pub(super) fn translation_for(shown: f64, center: usize, width: f64) -> f64 {
    -(shown - center as f64 * width)
}

/// A view clipping an image view that spans the whole sidebar: it shows one band of a picture.
fn clip(mtm: MainThreadMarker, parent: &NSView) -> (Retained<NSView>, Retained<PictureView>) {
    let clip = NSView::new(mtm);
    clip.setWantsLayer(true);
    if let Some(layer) = clip.layer() {
        layer.setMasksToBounds(true);
    }
    let image = PictureView::new(mtm);
    clip.addSubview(&image);
    parent.addSubview(&clip);
    (clip, image)
}

pub struct SpacePager {
    pub(super) mtm: MainThreadMarker,
    sidebar: Retained<NSStackView>,
    header: Retained<NSView>,
    container: Retained<NSView>,
    band: Retained<NSView>,
    pages: [Retained<PictureView>; 3],
    top: (Retained<NSView>, Retained<PictureView>),
    bottom: (Retained<NSView>, Retained<PictureView>),
    pub(super) gesture: RefCell<PagerGesture>,
    /// The space in the middle slot, by index in `order`.
    center: Cell<usize>,
    order: RefCell<Vec<Uuid>>,
    /// Each space's sidebar picture.
    images: RefCell<HashMap<Uuid, Retained<NSImage>>>,
    /// Stand-ins for the sidebars of spaces with no picture yet (see `placeholder`).
    placeholders: RefCell<HashMap<Uuid, (String, Retained<NSImage>)>>,
    /// Bumped by every new motion, so only the newest settle's completion acts.
    motion: Cell<u64>,
    settling: Cell<bool>,
    moving: Cell<bool>,
    /// A space switch this pager made itself (its event must not animate again).
    own_switch: RefCell<Vec<Uuid>>,
    last_shown: Cell<f64>,
    idle: Cell<u64>,
    /// A switch made at lift that the strip has not landed on yet; a swipe that grabs the
    /// strip in that time still sees its page attach.
    committing: Cell<u32>,
    /// A pull past the last space asked for a new one, which opens when the strip lands.
    add_space: Cell<bool>,
    /// A gesture's events kept back while its axis is open (see `Command::Hold`).
    held: RefCell<Vec<Retained<objc2_app_kit::NSEvent>>>,
}

impl SpacePager {
    pub fn new(cx: &AppContext, b: &Browser) -> Rc<SpacePager> {
        let mtm = cx.mtm;
        let sidebar = b
            .sidebar
            .view()
            .downcast::<NSStackView>()
            .expect("the sidebar is a stack view");
        let container = NSView::new(mtm);
        container.setWantsLayer(true);
        container.setHidden(true);
        container.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        sidebar.addSubview(&container);
        let band = NSView::new(mtm);
        band.setWantsLayer(true);
        if let Some(layer) = band.layer() {
            layer.setMasksToBounds(true);
        }
        container.addSubview(&band);
        let page = || {
            let v = PictureView::new(mtm);
            band.addSubview(&v);
            v
        };
        let pages = [page(), page(), page()];
        let top = clip(mtm, &container);
        let bottom = clip(mtm, &container);
        let order = order(cx);
        let selected = selected_index(cx, &order);
        Rc::new(SpacePager {
            mtm,
            sidebar,
            header: b.sidebar.header_view(),
            container,
            band,
            pages,
            top,
            bottom,
            gesture: RefCell::new(PagerGesture::new(order.len(), selected, 0.0, false)),
            center: Cell::new(selected),
            order: RefCell::new(order),
            images: RefCell::default(),
            placeholders: RefCell::default(),
            motion: Cell::new(0),
            settling: Cell::new(false),
            moving: Cell::new(false),
            own_switch: RefCell::default(),
            last_shown: Cell::new(0.0),
            idle: Cell::new(0),
            committing: Cell::new(0),
            add_space: Cell::new(false),
            held: RefCell::new(Vec::new()),
        })
    }

    /// Whether a switch made at lift is still waiting for its strip to land.
    pub(super) fn is_committing(&self) -> bool {
        self.committing.get() > 0
    }

    /// The window finished building the switch `commit` made (its page may attach until a
    /// moment later, which is when the frame test stops excusing it).
    pub(super) fn commit_built(&self) {
        crate::later(60, || {
            if let Some(p) = super::pager() {
                p.committing.set(p.committing.get().saturating_sub(1));
            }
        });
    }

    pub(super) fn is_settling(&self) -> bool {
        self.settling.get()
    }

    /// Whether any part of the live sidebar is waiting to lay out (for the frame test).
    pub(super) fn live_needs_layout(&self) -> bool {
        self.sidebar
            .arrangedSubviews()
            .iter()
            .any(|v| v.needsLayout())
    }

    pub(super) fn center(&self) -> usize {
        self.center.get()
    }

    /// The space at `index` in sidebar order.
    pub(super) fn space_at(&self, index: usize) -> Option<Uuid> {
        self.order.borrow().get(index).copied()
    }

    pub fn is_moving(&self) -> bool {
        self.moving.get()
    }

    fn width(&self) -> f64 {
        // A hidden sidebar (horizontal tabs) still sets the swipe's pace.
        let w = self.sidebar.bounds().size.width;
        if w < 1.0 { onyx_core::layout::SIDEBAR_DEFAULT } else { w }
    }

    /// Whether `point` (in window coordinates) is over the visible sidebar.
    pub fn contains(&self, point: NSPoint) -> bool {
        // With the tab strip along the top, a swipe over it or the toolbar belongs here too.
        if crate::features::window::normal().is_some_and(|b| b.swipe_in_top_bars(point)) {
            return true;
        }
        if self.sidebar.isHiddenOrHasHiddenAncestor() {
            return false;
        }
        let p = self.sidebar.convertPoint_fromView(point, None);
        let b = self.sidebar.bounds();
        p.x >= 0.0 && p.y >= 0.0 && p.x < b.size.width && p.y < b.size.height
    }

    /// Before a gesture: the current spaces, width and selection.
    pub(super) fn refresh_pages(&self, cx: &AppContext) {
        let order = order(cx);
        let selected = selected_index(cx, &order);
        let mut g = self.gesture.borrow_mut();
        g.set_width(self.width());
        g.set_pages(order.len(), selected);
        *self.order.borrow_mut() = order;
    }

    /// The strip's shown raw offset while a settle runs, read from what is on screen.
    pub(super) fn presented(&self) -> Option<f64> {
        if !self.settling.get() {
            return None;
        }
        let layer = self.band.layer()?;
        // SAFETY: reading the presentation layer of a layer this view owns, on the main thread.
        let presented = unsafe { layer.presentationLayer() }.unwrap_or(layer);
        let tx = presented.sublayerTransform().m41;
        Some(self.center.get() as f64 * self.width() - tx)
    }

    /// Stops a running settle where it is on screen.
    fn adopt(&self) {
        if let Some(shown) = self.presented() {
            super::frame_test::on_regrab(shown);
            self.motion.set(self.motion.get() + 1);
            self.settling.set(false);
            if let Some(layer) = self.band.layer() {
                layer.removeAnimationForKey(&NSString::from_str(SETTLE));
            }
            self.place(shown);
        }
    }

    /// Lays the pictures out around `center` and hides the live sidebar under them.
    fn show(&self, center: usize) {
        self.center.set(center);
        let bounds = self.sidebar.bounds();
        let (w, h) = (bounds.size.width, bounds.size.height);
        let header = self.container.convertRect_fromView(self.header.bounds(), Some(&self.header));
        let arranged = self.sidebar.arrangedSubviews();
        let spaces_bar = arranged.lastObject();
        let bar_top = spaces_bar.map_or(0.0, |v| {
            let r = self.container.convertRect_fromView(v.bounds(), Some(&v));
            r.origin.y.max(r.origin.y + r.size.height)
        });
        let band_top = (header.origin.y + header.size.height).max(header.origin.y);
        let (lo, hi) = (bar_top.min(band_top), band_top.max(bar_top));
        let region = |clip: &NSView, image: &PictureView, y0: f64, y1: f64| {
            clip.setFrame(NSRect::new(NSPoint::new(0.0, y0), NSSize::new(w, y1 - y0)));
            image.setFrame(NSRect::new(NSPoint::new(0.0, -y0), NSSize::new(w, h)));
        };
        self.container.setFrame(bounds);
        // The container is not flipped; whichever way the stack is, the band is between the
        // header's top and the space bar's top.
        let flipped = self.container.isFlipped();
        let (top0, top1, bot0, bot1) = if flipped { (0.0, lo, hi, h) } else { (hi, h, 0.0, lo) };
        region(&self.top.0, &self.top.1, top0, top1);
        region(&self.bottom.0, &self.bottom.1, bot0, bot1);
        self.band
            .setFrame(NSRect::new(NSPoint::new(0.0, lo), NSSize::new(w, hi - lo)));
        let order = self.order.borrow();
        let images = self.images.borrow();
        let stand_ins = self.placeholders.borrow();
        let current = order.get(center).and_then(|id| images.get(id)).cloned();
        set_image(&self.top.1, current.as_deref());
        set_image(&self.bottom.1, current.as_deref());
        for (slot, (view, space)) in self.pages.iter().zip(ring(center, order.len())).enumerate() {
            view.setFrame(NSRect::new(
                NSPoint::new((slot as f64 - 1.0) * w, -lo),
                NSSize::new(w, h),
            ));
            let image = space.and_then(|i| {
                images
                    .get(&order[i])
                    .or_else(|| stand_ins.get(&order[i]).map(|(_, image)| image))
            });
            if image.is_none() && space.is_some() {
                super::frame_test::on_blank();
            }
            set_image(view, image.map(|i| &**i));
        }
        if !self.moving.replace(true) {
            self.container.setHidden(false);
            for v in arranged.iter() {
                v.setAlphaValue(0.0);
            }
        }
        self.place(center as f64 * w);
    }

    /// Puts the strip at raw offset `shown`, with no implicit animation.
    fn place(&self, shown: f64) {
        self.last_shown.set(shown);
        let tx = translation_for(shown, self.center.get(), self.width());
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        if let Some(layer) = self.band.layer() {
            layer.setSublayerTransform(CATransform3D::new_translation(tx, 0.0, 0.0));
        }
        CATransaction::commit();
    }

    /// The strip landed: the live sidebar (already showing the new space, which switched at
    /// lift) comes back.
    pub(super) fn finish(&self) {
        if self.moving.get()
            && let Some(cx) = crate::context::context()
        {
            super::frame_test::on_landing(&cx);
        }
        self.settling.set(false);
        if self.add_space.take() {
            crate::later(30, || {
                if let Some(cx) = crate::context::context() {
                    crate::features::dispatch_action(&cx, "spaces.new");
                }
            });
        }
        self.center.set(self.gesture.borrow().selected());
        // Spares used by the switch are made again once things are still (300 ms).
        if let Some(b) = crate::features::window::normal() {
            b.schedule_spares(0);
        }
        // The ring has new neighbours: their stand-ins now, not after the idle wait. The
        // page just left writes its snapshot a moment later: pictures are refreshed after it.
        self.ensure_stand_ins();
        refresh_pictures_when_quiet(1400, 20);
        if self.moving.replace(false) {
            self.reveal();
        }
        self.schedule_idle();
    }

    /// The outcome is known at lift, so the space switches then: its sidebar, page and theme
    /// are built while the spring runs (it animates on the render server, so a busy main
    /// thread cannot stall it) and are ready the moment the strip lands. Its picture is
    /// retaken from the live sidebar once the window has reloaded it.
    fn commit(&self, id: Uuid) {
        let Some(cx) = crate::context::context() else {
            return;
        };
        self.own_switch.borrow_mut().push(id);
        if let Err(e) = cx.controller.borrow_mut().switch_space(id) {
            eprintln!("onyx: couldn't switch space: {e}");
            self.own_switch.borrow_mut().retain(|&s| s != id);
            return;
        }
        let motion = self.motion.get();
        self.committing.set(self.committing.get() + 1);
        // Queued after the window's own handlers for the switch, so they have run.
        crate::later(40, move || {
            let Some(p) = super::pager() else { return };
            // Fingers are down again already: the picture is retaken when still instead.
            if p.gesture.borrow().is_dragging() {
                return;
            }
            p.capture(id);
            if p.motion.get() == motion && p.settling.get() {
                let (slot, image) = (p.slot_of(id), p.images.borrow().get(&id).cloned());
                if let Some(view) = slot.and_then(|s| p.pages.get(s)) {
                    view.set_picture(image.as_deref());
                }
            }
        });
    }

    /// The ring slot (0 previous, 1 current, 2 next) showing `space`.
    fn slot_of(&self, space: Uuid) -> Option<usize> {
        let order = self.order.borrow();
        let center = self.center.get();
        ring(center, order.len())
            .iter()
            .position(|i| i.is_some_and(|i| order[i] == space))
    }

    fn reveal(&self) {
        if self.moving.get() {
            return;
        }
        self.container.setHidden(true);
        for v in self.sidebar.arrangedSubviews().iter() {
            v.setAlphaValue(1.0);
        }
        if let Some(cx) = crate::context::context() {
            super::fades::after_settle(&cx);
        }
    }

    /// Does what the gesture asked. Returns false for `Pass`.
    pub(super) fn apply(&self, cx: &AppContext, command: Command) -> bool {
        match command {
            Command::Pass | Command::Replay => return false,
            Command::Swallow | Command::Hold => {}
            Command::Begin { .. } => {
                self.add_space.set(false);
                self.adopt();
                super::super::intent::swipe_begin();
                let center = self.gesture.borrow().selected();
                self.ensure_current_image(cx);
                self.show(center);
                super::fades::on_begin(cx, center);
                self.place(self.gesture.borrow().shown_offset());
            }
            Command::Track {
                shown,
                progress,
                neighbour,
            } => {
                self.place(shown);
                let (center, width) = (self.center.get(), self.width());
                super::super::intent::swipe_track(shown - center as f64 * width, |dir| {
                    let i = center as i64 + i64::from(dir);
                    self.space_at(usize::try_from(i).ok()?)
                });
                super::frame_test::on_track(shown);
                super::fades::on_progress(neighbour, progress);
            }
            Command::Settle { to, from, velocity } => self.settle(cx, to, from, velocity),
            Command::LeadingPull { distance } => crate::features::library::drag(distance),
            Command::LeadingRelease { distance, velocity } => {
                crate::features::library::release(distance, velocity);
                let center = self.center.get();
                self.settle(cx, center, self.last_shown.get(), 0.0);
            }
            Command::AddSpace => {
                let center = self.center.get();
                self.settle(cx, center, self.last_shown.get(), 0.0);
                // The new space's sheet opens once the strip is back (building it takes a
                // frame or three); a swipe that grabs the strip first cancels it.
                self.add_space.set(true);
            }
            Command::WheelStep(step) => {
                let target = self.gesture.borrow().selected() as i64 + i64::from(step);
                let id = self.order.borrow().get(target.max(0) as usize).copied();
                if let Some(id) = id.filter(|_| target >= 0) {
                    let _ = cx.controller.borrow_mut().switch_space(id);
                }
            }
        }
        true
    }

    /// Springs the strip from `from` to page `to`; switches the space at once if it changes.
    fn settle(&self, cx: &AppContext, to: usize, from: f64, velocity: f64) {
        super::frame_test::on_lift();
        let w = self.width();
        if !self.moving.get() || w <= 0.0 {
            return self.finish();
        }
        let id = self.order.borrow().get(to).copied();
        let current = cx.controller.borrow().current_space();
        let switching = id.filter(|&id| id != current);
        let goal = to as f64 * w;
        let duration = self.animate(from, goal, velocity);
        super::fades::on_settle(to, duration);
        if let Some(id) = switching {
            self.commit(id);
            crate::features::window::chrome::haptic();
        }
    }

    /// Moves the strip from raw `from` to raw `to`: a critically damped spring, or with Reduce
    /// Motion a short cross-fade. Calls [`Self::finish`] when it lands, unless grabbed first.
    /// Returns how long it takes.
    fn animate(&self, from: f64, to: f64, velocity: f64) -> f64 {
        let Some(layer) = self.band.layer() else {
            self.finish();
            return 0.0;
        };
        let id = self.motion.get() + 1;
        self.motion.set(id);
        self.settling.set(true);
        let center = self.center.get();
        let w = self.width();
        let (tx0, tx1) = (translation_for(from, center, w), translation_for(to, center, w));
        let done = RcBlock::new(move || {
            if let Some(p) = super::pager()
                && p.motion.get() == id
            {
                p.finish();
            }
        });
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        // SAFETY: the block is 'static and runs on the main thread when the animation ends.
        unsafe { CATransaction::setCompletionBlock(Some(&done)) };
        layer.setSublayerTransform(CATransform3D::new_translation(tx1, 0.0, 0.0));
        self.last_shown.set(to);
        let duration;
        if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() {
            super::fades::fade_strip(&layer);
            duration = super::fades::REDUCED;
        } else {
            let distance = (tx1 - tx0).abs();
            let s = Spring::settle(distance, velocity);
            let a = CASpringAnimation::animationWithKeyPath(Some(&NSString::from_str(KEY_PATH)));
            // SAFETY: NSNumber values for a CGFloat key path.
            unsafe {
                a.setFromValue(Some(&NSNumber::new_f64(tx0)));
                a.setToValue(Some(&NSNumber::new_f64(tx1)));
            }
            a.setMass(s.mass);
            a.setStiffness(s.stiffness);
            a.setDamping(s.damping);
            a.setInitialVelocity(s.initial_velocity);
            duration = s.settling_duration();
            a.setDuration(duration);
            layer.addAnimation_forKey(&a, Some(&NSString::from_str(SETTLE)));
        }
        CATransaction::commit();
        duration
    }

    /// A switch someone else made (keys, a space button, a menu): slide there from the last
    /// picture of the old space. Called before the window redraws the sidebar.
    pub(super) fn space_changed(&self, cx: &AppContext, new: Uuid) {
        // A switch this pager made at a lift (its event may come late, behind a newer one).
        let own = self.own_switch.borrow().iter().position(|&s| s == new);
        if let Some(at) = own {
            self.own_switch.borrow_mut().remove(at);
            return;
        }
        if self.gesture.borrow().is_dragging() || self.width() <= 0.0 {
            return;
        }
        self.adopt();
        let old = self.center.get();
        let old_id = self.order.borrow().get(old).copied();
        self.refresh_pages(cx);
        let order = self.order.borrow().clone();
        let Some(new_index) = order.iter().position(|&s| s == new) else {
            return;
        };
        let Some(old_index) = old_id.and_then(|o| order.iter().position(|&s| s == o)) else {
            return;
        };
        if new_index == old_index || !self.images.borrow().contains_key(&order[old_index]) {
            return self.finish();
        }
        // The new page sits next to the old one, whichever way it is.
        let dir = if new_index > old_index { 1 } else { -1 };
        let w = self.width();
        self.show(old_index);
        let slot = if dir > 0 { 2 } else { 0 };
        let image = self.images.borrow().get(&new).cloned();
        self.pages[slot].set_picture(image.as_deref());
        let from = old_index as f64 * w;
        let duration = self.animate(from, from + f64::from(dir) * w, 0.0);
        super::fades::on_keyboard(cx, new, dir, duration);
    }

    /// The current space's picture, taken now if there is none yet.
    fn ensure_current_image(&self, cx: &AppContext) {
        let current = cx.controller.borrow().current_space();
        if !self.images.borrow().contains_key(&current) && !self.moving.get() {
            self.capture(current);
        }
    }

    /// Pictures the live sidebar as the space `space`'s page (without its backdrop scrim).
    fn capture(&self, space: Uuid) {
        let bounds = self.sidebar.bounds();
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            return;
        }
        let Some(rep) = self.sidebar.bitmapImageRepForCachingDisplayInRect(bounds) else {
            return;
        };
        let arranged = self.sidebar.arrangedSubviews();
        let extras: Vec<_> = self
            .sidebar
            .subviews()
            .iter()
            .filter(|v| !arranged.containsObject(v) && !v.isHidden())
            .collect();
        for v in &extras {
            v.setHidden(true);
        }
        // While moving, the live sidebar is transparent under the strip: show it for the
        // picture, within the same turn so nothing on screen changes.
        let moving = self.moving.get();
        if moving {
            for v in arranged.iter() {
                v.setAlphaValue(1.0);
            }
            self.sidebar.layoutSubtreeIfNeeded();
        }
        self.sidebar.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
        if moving {
            for v in arranged.iter() {
                v.setAlphaValue(0.0);
            }
        }
        for v in &extras {
            v.setHidden(false);
        }
        let image = NSImage::initWithSize(NSImage::alloc(), bounds.size);
        image.addRepresentation(&rep);
        self.images.borrow_mut().insert(space, image);
    }

    /// Keeps a gesture's event back while its axis is open.
    pub(super) fn hold(&self, event: &objc2_app_kit::NSEvent) {
        self.held.borrow_mut().push(objc2::Message::retain(event));
    }

    /// The held events, taken (the swipe is the pager's, or they are about to be replayed).
    pub(super) fn take_held(&self) -> Vec<Retained<objc2_app_kit::NSEvent>> {
        std::mem::take(&mut *self.held.borrow_mut())
    }

    /// The middle slot is the selected space (the strip is at rest).
    pub(super) fn set_center_from_gesture(&self) {
        self.center.set(self.gesture.borrow().selected());
    }

    /// Drops every picture held (the app is in the background). Not while the strip moves.
    pub(super) fn purge(&self) {
        if self.moving.get() {
            return;
        }
        self.images.borrow_mut().clear();
        self.placeholders.borrow_mut().clear();
        for v in self.pages.iter().chain([&self.top.1, &self.bottom.1]) {
            v.set_picture(None);
        }
    }

    /// How many sidebar pictures are held (the self-test's check).
    pub(super) fn held(&self) -> usize {
        self.images.borrow().len() + self.placeholders.borrow().len()
    }

    /// Makes the sidebar stand-ins the ring needs (spaces with no picture of their own), one
    /// at a time in turns of their own, and the page stand-ins beside them.
    pub(super) fn ensure_stand_ins(&self) {
        super::fades::ensure_placeholders();
        if self.gesture.borrow().selected() + 1 == self.order.borrow().len() {
            // A pull past the last space opens the new-space sheet: build it now, in a turn of
            // its own, so presenting it costs a frame at most.
            crate::later(140, || prepare_when_quiet(40));
        }
        if self.gesture.borrow().selected() == 0 {
            // The pull past the first space shows the Library: build it now, in a turn of its
            // own, rather than on the first frame of the pull.
            crate::later(90, crate::features::library::prewarm);
        }
        let order = self.order.borrow().clone();
        // Two spaces either way, so a quick second swipe finds its neighbours ready.
        let center = self.center.get();
        let ids: Vec<Uuid> = (center.saturating_sub(2)..=(center + 2).min(order.len().saturating_sub(1)))
            .filter_map(|i| order.get(i).copied())
            .collect();
        self.placeholders.borrow_mut().retain(|id, _| ids.contains(id));
        for (n, id) in ids.into_iter().enumerate() {
            build_stand_in(id, 60 + 30 * n as u64, 40);
        }
    }

    /// Takes the current space's picture once the sidebar has been still for a moment, and
    /// forgets pictures of spaces that are not neighbours.
    pub(super) fn schedule_idle(&self) {
        let generation = self.idle.get() + 1;
        self.idle.set(generation);
        let when = dispatch2::DispatchTime::try_from(std::time::Duration::from_millis(300))
            .unwrap_or(dispatch2::DispatchTime::NOW);
        let _ = dispatch2::DispatchQueue::main().after(when, move || {
            let Some(p) = super::pager() else { return };
            if p.idle.get() != generation || p.moving.get() || p.gesture.borrow().is_dragging() {
                return;
            }
            let Some(cx) = crate::context::context() else { return };
            p.refresh_pages(&cx);
            let current = cx.controller.borrow().current_space();
            p.capture(current);
            p.center.set(p.gesture.borrow().selected());
            let keep: Vec<Uuid> = {
                let order = p.order.borrow();
                ring(p.center.get(), order.len())
                    .into_iter()
                    .flatten()
                    .map(|i| order[i])
                    .collect()
            };
            p.images.borrow_mut().retain(|id, _| keep.contains(id));
            p.ensure_stand_ins();
            super::fades::prepare(&cx, &keep);
            if let Some(b) = crate::features::window::normal() {
                b.schedule_spares(40);
            }
        });
    }
}

/// Gives `view` `image` unless it already shows that very picture: setting it again makes
/// AppKit convert and upload it again, a cost every `Begin` paid for five views.
fn set_image(view: &PictureView, image: Option<&NSImage>) {
    let same = match (view.picture(), image) {
        (Some(old), Some(new)) => std::ptr::eq(&*old, new),
        (None, None) => true,
        _ => false,
    };
    if !same {
        view.set_picture(image);
    }
}

/// Brings the neighbours' page pictures up to date once the pager is quiet (looks again every
/// 150 ms, `tries` times, while it is not).
pub(super) fn refresh_pictures_when_quiet(ms: u64, tries: u32) {
    crate::later(ms, move || {
        if super::is_quiet() {
            if let Some(cx) = crate::context::context() {
                super::fades::refresh_pictures(&cx);
            }
        } else if tries > 0 {
            refresh_pictures_when_quiet(150, tries - 1);
        }
    });
}

/// Builds the new-space sheet once the pager is quiet (tries again every 150 ms, `tries` times).
fn prepare_when_quiet(tries: u32) {
    if super::is_quiet() {
        crate::features::spaces::bar::prepare_new_space();
    } else if tries > 0 {
        crate::later(150, move || prepare_when_quiet(tries - 1));
    }
}

/// Makes `id`'s sidebar stand-in in `ms`, unless it has a picture or the stand-in is current;
/// while the strip moves it waits (up to `tries` times) rather than cost the swipe a frame.
fn build_stand_in(id: Uuid, ms: u64, tries: u32) {
    crate::later(ms, move || {
        let (Some(p), Some(cx)) = (super::pager(), crate::context::context()) else {
            return;
        };
        if !super::is_quiet() {
            if tries > 0 {
                build_stand_in(id, 120, tries - 1);
            }
            return;
        }
        if p.images.borrow().contains_key(&id) {
            return;
        }
        let size = p.sidebar.bounds().size;
        let Some(key) = super::placeholder::sidebar_key(&cx, id, size) else {
            return;
        };
        if p.placeholders.borrow().get(&id).is_some_and(|(k, _)| *k == key) {
            return;
        }
        let Some(spec) = super::placeholder::sidebar_spec(&cx, id, size) else {
            return;
        };
        super::placeholder::off_main(
            move || super::placeholder::render_sidebar(spec),
            move |image| {
                if let (Some(p), Some(image)) = (super::pager(), image) {
                    p.placeholders.borrow_mut().insert(id, (key, image));
                }
            },
        );
    });
}

/// The spaces in sidebar order.
pub(super) fn order(cx: &AppContext) -> Vec<Uuid> {
    let c = cx.controller.borrow();
    c.tree().ordered_spaces().iter().map(|s| s.id).collect()
}

fn selected_index(cx: &AppContext, order: &[Uuid]) -> usize {
    let current = cx.controller.borrow().current_space();
    order.iter().position(|&s| s == current).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_after_settle_centres_the_target() {
        assert_eq!(ring(0, 3), [None, Some(0), Some(1)]);
        assert_eq!(ring(1, 3), [Some(0), Some(1), Some(2)]);
        assert_eq!(ring(2, 3), [Some(1), Some(2), None]);
        assert_eq!(ring(0, 1), [None, Some(0), None]);
    }

    #[test]
    fn translation_puts_the_shown_page_in_the_middle_slot() {
        assert_eq!(translation_for(260.0, 1, 260.0), 0.0);
        // Moving toward the next page slides the strip left.
        assert_eq!(translation_for(300.0, 1, 260.0), -40.0);
        assert_eq!(translation_for(-30.0, 0, 260.0), 30.0);
    }
}
