//! What follows the swipe besides the sidebar: the page area cross-fades to the neighbour
//! space's last picture, and the theme behind everything cross-fades to the neighbour's.
//!
//! Everything shown mid-swipe is made beforehand, while nothing moves: the neighbours'
//! themes are painted into their own backdrops and their page pictures decoded. During the
//! gesture only opacities change.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSAccessibilityAnnouncementKey, NSAccessibilityAnnouncementRequestedNotification,
    NSAccessibilityPostNotificationWithUserInfo, NSAnimatablePropertyContainer,
    NSAnimationContext, NSAutoresizingMaskOptions, NSBox, NSColor, NSImage, NSView,
    NSWindowOrderingMode,
};
use objc2_foundation::{NSDictionary, NSSize, NSString};
use objc2_quartz_core::{CALayer, CAMediaTiming, CATransition, kCATransitionFade};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::look::{Backdrop, rounded_box};

/// Reduce Motion's settle: the pages cross-fade this long instead of sliding.
pub(super) const REDUCED: f64 = 0.15;
/// The page picture fades out this long after the live page is back.
const SHADE_OUT: f64 = 0.2;

struct Fades {
    shade: Retained<NSBox>,
    picture: Retained<super::picture::PictureView>,
    /// The previous and next spaces' themes, above the current one's.
    themes: [Retained<Backdrop>; 2],
    /// Which space each backdrop is painted for.
    painted: [Cell<Option<Uuid>>; 2],
    /// Decoded page pictures of the neighbours' selected tabs, by space.
    pictures: RefCell<HashMap<Uuid, (u64, Retained<NSImage>)>>,
    /// Stand-ins (the tab's name and icon over the space's theme) for neighbours that have no
    /// saved picture, so a swipe never shows a blank page area.
    placeholders: RefCell<HashMap<Uuid, (String, Retained<NSImage>)>>,
    /// The middle slot's index and the neighbour the shade shows now.
    center: Cell<usize>,
    showing: Cell<Option<usize>>,
    /// The space a settle is heading for, for the announcement.
    landing: Cell<Option<Uuid>>,
    /// Which stand-in theme a settle is fading in (0 previous, 1 next).
    landing_slot: Cell<Option<usize>>,
}

thread_local! {
    static FADES: RefCell<Option<std::rc::Rc<Fades>>> = const { RefCell::new(None) };
}

fn fades() -> Option<std::rc::Rc<Fades>> {
    FADES.with(|f| f.borrow().clone())
}

/// Drops every decoded picture (the app went to the background); they are made again by
/// `refresh_pictures` and the stand-in builders when it comes back.
pub(super) fn purge() {
    let Some(f) = fades() else { return };
    f.picture.set_picture(None);
    f.pictures.borrow_mut().clear();
    f.placeholders.borrow_mut().clear();
}

/// How many decoded page pictures are held (the self-test's check).
pub(super) fn held() -> usize {
    fades().map_or(0, |f| f.pictures.borrow().len() + f.placeholders.borrow().len())
}

/// The window the fades belonged to is going: nothing of them is left to find.
pub(super) fn uninstall() {
    FADES.with(|f| f.borrow_mut().take());
}

pub(super) fn install(cx: &AppContext) {
    let Some(b) = crate::features::window::normal() else {
        return;
    };
    let mtm = cx.mtm;
    let fill =
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    let shade = rounded_box(mtm, &NSColor::textBackgroundColor(), 0.0, NSSize::ZERO);
    let picture = super::picture::PictureView::new(mtm);
    shade.setContentView(Some(&picture));
    shade.setFrame(cx.content.bounds());
    shade.setAutoresizingMask(fill);
    shade.setHidden(true);
    // Only ever looked at: clicks and scrolling go to the page under it, also while it fades.
    let glass = crate::features::layout::link_status::see_through(mtm);
    glass.setFrame(cx.content.bounds());
    glass.setAutoresizingMask(fill);
    glass.addSubview(&shade);
    cx.content.addSubview(&glass);
    let backdrop = |_| {
        let v = Backdrop::new(mtm, b.backdrop.frame());
        v.setAutoresizingMask(fill);
        v.setAlphaValue(0.0);
        // SAFETY: the backdrop is in the window's view tree, read on the main thread.
        if let Some(root) = unsafe { b.backdrop.superview() } {
            root.addSubview_positioned_relativeTo(&v, NSWindowOrderingMode::Above, Some(&b.backdrop));
        }
        v
    };
    let f = Fades {
        shade,
        picture,
        themes: [0, 1].map(backdrop),
        painted: Default::default(),
        pictures: RefCell::default(),
        placeholders: RefCell::default(),
        center: Cell::new(0),
        showing: Cell::new(None),
        landing: Cell::new(None),
        landing_slot: Cell::new(None),
    };
    FADES.with(|s| *s.borrow_mut() = Some(std::rc::Rc::new(f)));
}

/// Animates each view's alpha over `duration`, then runs `then`.
fn fade(views: &[(&NSView, f64)], duration: f64, then: impl Fn() + 'static) {
    let targets: Vec<(Retained<NSView>, f64)> =
        views.iter().map(|(v, a)| (Retained::from(*v), *a)).collect();
    let changes = RcBlock::new(move |ctx: std::ptr::NonNull<NSAnimationContext>| {
        // SAFETY: AppKit passes a live context for the duration of the block.
        unsafe { ctx.as_ref() }.setDuration(duration);
        for (v, a) in &targets {
            v.animator().setAlphaValue(*a);
        }
    });
    let done = RcBlock::new(then);
    NSAnimationContext::runAnimationGroup_completionHandler(&changes, Some(&done));
}

fn space_theme(cx: &AppContext, space: Uuid) -> Option<onyx_core::theme::SpaceTheme> {
    let c = cx.controller.borrow();
    c.tree().space(space).map(onyx_browser::tint::space_theme)
}

/// While still: paints the neighbours' themes and decodes their page pictures. `keep` is the
/// current space and its neighbours.
pub(super) fn prepare(cx: &AppContext, keep: &[Uuid]) {
    let (Some(f), Some(p)) = (fades(), super::pager()) else {
        return;
    };
    paint_neighbours(cx);
    let center = p.center();
    for index in [center.checked_sub(1), Some(center + 1)] {
        let Some(space) = index.and_then(|i| p.space_at(i)) else {
            continue;
        };
        refresh_picture(cx, &f, space);
        if f.pictures.borrow().contains_key(&space) {
            f.placeholders.borrow_mut().remove(&space);
        }
    }
    f.pictures.borrow_mut().retain(|id, _| keep.contains(id));
    let near: Vec<Uuid> = (center.saturating_sub(2)..=center + 2).filter_map(|i| p.space_at(i)).collect();
    f.placeholders.borrow_mut().retain(|id, _| near.contains(id));
}

/// Paints (and rasterises) the previous and next spaces' themes into their backdrops, unless
/// they already are. Cheap when nothing changed, so it runs the moment a swipe lands and again
/// when the next one begins: the theme then cross-fades in step with the fingers from the
/// first frame, never waiting for the sidebar to be still.
pub(super) fn paint_neighbours(cx: &AppContext) {
    let (Some(f), Some(p)) = (fades(), super::pager()) else {
        return;
    };
    let center = p.center();
    f.center.set(center);
    for (slot, index) in [center.checked_sub(1), Some(center + 1)].into_iter().enumerate() {
        if let Some(space) = index.and_then(|i| p.space_at(i)) {
            paint(cx, &f, slot, space);
        }
    }
}

/// A neighbour's background image finished decoding: paint the neighbours again (not while a
/// swipe moves: the landing repaints them anyway).
fn background_ready() {
    let (Some(f), Some(cx)) = (fades(), crate::context::context()) else {
        return;
    };
    if super::is_moving() {
        return;
    }
    for p in &f.painted {
        p.set(None);
    }
    paint_neighbours(&cx);
}

fn paint(cx: &AppContext, f: &Fades, slot: usize, space: Uuid) {
    if f.painted[slot].get() != Some(space)
        && let Some(theme) = space_theme(cx, space)
    {
        // The theme's background image, from the cache: never decoded here (a swipe is under
        // way, or about to be). A miss starts a worker decode and the image is put up when it
        // lands (`background_ready`).
        let paint = theme.overrides.background.as_ref().and_then(|bg| {
            crate::features::themes::background::cached_or_warm(&cx.data_dir, bg, background_ready)
        });
        f.themes[slot].set_theme(theme, crate::features::themes::env(cx));
        f.themes[slot].set_background(paint);
        f.themes[slot].warm();
        f.painted[slot].set(Some(space));
    }
}

/// Makes the page stand-ins the neighbours need (the tab's name and icon over the space's
/// theme) when they have no saved picture, one at a time in turns of their own; kept while
/// the tab, its title and the theme stay as they are.
pub(super) fn ensure_placeholders() {
    let Some(p) = super::pager() else {
        return;
    };
    let center = p.center();
    // Two spaces either way, so a quick second swipe finds its neighbours ready.
    let spaces = [center.checked_sub(1), Some(center + 1), center.checked_sub(2), Some(center + 2)];
    for (n, index) in spaces.into_iter().enumerate() {
        if let Some(space) = index.and_then(|i| p.space_at(i)) {
            build_placeholder(space, 20 + 30 * n as u64, 40);
        }
    }
}

/// Makes `space`'s page stand-in in `ms`; while the strip moves it waits (up to `tries`
/// times) rather than cost the swipe a frame.
fn build_placeholder(space: Uuid, ms: u64, tries: u32) {
    crate::later(ms, move || {
        let (Some(f), Some(cx)) = (fades(), crate::context::context()) else {
            return;
        };
        if !super::is_quiet() {
            if tries > 0 {
                build_placeholder(space, 120, tries - 1);
            }
            return;
        }
        if f.pictures.borrow().contains_key(&space) {
            return;
        }
        let size = cx.content.bounds().size;
        let Some(key) = super::placeholder::page_key(&cx, space, size) else {
            return;
        };
        if f.placeholders.borrow().get(&space).is_some_and(|(k, _)| *k == key) {
            return;
        }
        let Some(spec) = super::placeholder::page_spec(&cx, space, size) else {
            return;
        };
        // Drawn off the main thread; only the swap-in below runs here.
        super::placeholder::off_main(
            move || super::placeholder::render_page(spec),
            move |image| {
                if let (Some(f), Some(image)) = (fades(), image) {
                    f.placeholders.borrow_mut().insert(space, (key, image));
                }
            },
        );
    });
}

/// Decodes `space`'s selected tab's last picture again if it is not the one held: a space that
/// stays a neighbour must not cross-fade to the page as it was the first time it was decoded
/// (the snapshot is rewritten each time the tab is hidden).
fn refresh_picture(cx: &AppContext, f: &Fades, space: Uuid) {
    let Some(b) = crate::features::window::normal() else {
        return;
    };
    let tab = {
        let c = cx.controller.borrow();
        c.device()
            .windows
            .first()
            .and_then(|w| w.selected_item_by_space.get(&space).copied())
    };
    let Some(tab) = tab else {
        f.pictures.borrow_mut().remove(&space);
        return;
    };
    let Some(jpeg) = b.pages.borrow().cache().snapshot(tab) else {
        f.pictures.borrow_mut().remove(&space);
        return;
    };
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        tab.hash(&mut h);
        jpeg.hash(&mut h);
        h.finish()
    };
    if f.pictures.borrow().get(&space).is_some_and(|(k, _)| *k == key) {
        return;
    }
    super::frame_test::on_decode();
    // One pixel to a point (the picture is only ever seen moving, and the live page replaces it
    // at the end): a quarter of the memory of the page's own Retina size.
    let size = cx.content.bounds().size;
    let image = crate::features::spaces::icons::thumbnail(&jpeg, size.width.max(size.height), 1.0);
    if let Some(image) = image {
        f.pictures.borrow_mut().insert(space, (key, image));
    }
}

/// Brings the neighbours' page pictures up to date (call when the pager is quiet).
pub(super) fn refresh_pictures(cx: &AppContext) {
    let (Some(f), Some(p)) = (fades(), super::pager()) else {
        return;
    };
    let center = p.center();
    for index in [center.checked_sub(1), Some(center + 1)] {
        if let Some(space) = index.and_then(|i| p.space_at(i)) {
            refresh_picture(cx, &f, space);
            if f.pictures.borrow().contains_key(&space) {
                f.placeholders.borrow_mut().remove(&space);
            }
        }
    }
}

pub(super) fn on_begin(cx: &AppContext, center: usize) {
    let Some(f) = fades() else { return };
    f.center.set(center);
    paint_neighbours(cx);
    f.showing.set(None);
    f.landing.set(None);
    for t in &f.themes {
        if let Some(l) = t.layer() {
            l.removeAllAnimations();
        }
        t.setAlphaValue(0.0);
    }
    if let Some(l) = f.shade.layer() {
            l.removeAllAnimations();
        }
    f.shade.setAlphaValue(0.0);
    f.shade.setHidden(false);
}

pub(super) fn on_progress(neighbour: Option<usize>, progress: f64) {
    let (Some(f), Some(p)) = (fades(), super::pager()) else {
        return;
    };
    let center = f.center.get();
    let slot = neighbour.map(|n| usize::from(n > center));
    for (i, t) in f.themes.iter().enumerate() {
        t.setAlphaValue(if slot == Some(i) { progress } else { 0.0 });
    }
    if f.showing.replace(neighbour) != neighbour {
        let space = neighbour.and_then(|n| p.space_at(n));
        let image = space.and_then(|s| {
            let picture = f.pictures.borrow().get(&s).map(|(_, i)| i.clone());
            picture.or_else(|| f.placeholders.borrow().get(&s).map(|(_, i)| i.clone()))
        });
        if image.is_none() && space.is_some() {
            super::frame_test::on_blank();
        }
        // Never a decode mid-gesture.
        f.picture.set_picture(image.as_deref());
    }
    f.shade
        .setAlphaValue(if neighbour.is_some() { progress } else { 0.0 });
}

/// At lift: the fades finish toward the page the strip lands on.
pub(super) fn on_settle(to: usize, duration: f64) {
    let (Some(f), Some(p)) = (fades(), super::pager()) else {
        return;
    };
    let center = f.center.get();
    let changes = to != center;
    f.landing.set(changes.then(|| p.space_at(to)).flatten());
    f.landing_slot.set(changes.then_some(usize::from(to > center)));
    let slot = usize::from(to > center);
    let level = if changes { 1.0 } else { 0.0 };
    fade(
        &[
            (&f.themes[slot], level),
            (&f.themes[1 - slot], 0.0),
            (&f.shade, level),
        ],
        duration,
        || {},
    );
}

/// A switch by keys or a click: the theme fades to the new space's while the strip slides.
pub(super) fn on_keyboard(cx: &AppContext, new: Uuid, dir: i32, duration: f64) {
    let Some(f) = fades() else { return };
    let slot = usize::from(dir > 0);
    paint(cx, &f, slot, new);
    f.landing.set(Some(new));
    fade(&[(&f.themes[slot], 1.0)], duration, || {});
}

/// The strip landed: the window's own backdrop now paints the new space, and its live page is
/// attached, so the stand-ins go.
pub(super) fn after_settle(cx: &AppContext) {
    let Some(f) = fades() else { return };
    for (t, painted) in f.themes.iter().zip(&f.painted) {
        if let Some(l) = t.layer() {
            l.removeAllAnimations();
        }
        t.setAlphaValue(0.0);
        // The slots now mean different spaces.
        painted.set(None);
    }
    if !f.shade.isHidden() {
        let shade = f.shade.clone();
        fade(&[(&f.shade, 0.0)], SHADE_OUT, move || shade.setHidden(true));
    }
    if let Some(space) = f.landing.take() {
        announce(cx, space);
    }
    // The slots now mean other spaces: paint them before the next swipe, not after idle.
    paint_neighbours(cx);
}

/// Whether the settle that is landing is heading for another space.
pub(super) fn is_landing_elsewhere() -> bool {
    fades().is_some_and(|f| f.landing.get().is_some())
}

/// Forgets which spaces the stand-in backdrops are painted for and paints them again now (the
/// frame test's cache-miss check: the backgrounds are then asked of an empty cache).
pub(super) fn repaint_neighbours(cx: &AppContext) {
    let Some(f) = fades() else { return };
    for p in &f.painted {
        p.set(None);
    }
    paint_neighbours(cx);
}

/// Whether each stand-in backdrop (previous, next) has a background image up.
pub(super) fn standin_backgrounds() -> [bool; 2] {
    fades().map_or([false; 2], |f| [f.themes[0].has_background(), f.themes[1].has_background()])
}

/// Whether the stand-in theme a settle is fading in has the theme's background image (`None`
/// when the settle goes nowhere).
pub(super) fn landing_standin_has_background() -> Option<bool> {
    let f = fades()?;
    f.landing_slot.get().map(|slot| f.themes[slot].has_background())
}

/// The highest opacity a stand-in theme has on screen now (the landing one's, at the end of a
/// settle).
pub(super) fn standin_alpha() -> f64 {
    let Some(f) = fades() else { return 0.0 };
    f.themes
        .iter()
        .filter_map(|t| t.layer())
        // SAFETY: reading the presentation layer of a layer this view owns, on the main thread.
        .map(|l| f64::from(unsafe { l.presentationLayer() }.unwrap_or(l).opacity()))
        .fold(0.0, f64::max)
}

/// VoiceOver: "Space 2 of 3, School".
fn announce(cx: &AppContext, space: Uuid) {
    let order = super::view::order(cx);
    let Some(index) = order.iter().position(|&s| s == space) else {
        return;
    };
    let name = {
        let c = cx.controller.borrow();
        c.tree().space(space).map(|s| s.name.clone()).unwrap_or_default()
    };
    let text = NSString::from_str(&format!("Space {} of {}, {name}", index + 1, order.len()));
    let value: &AnyObject = &text;
    // SAFETY: immutable extern statics; the dictionary maps the announcement key to a string.
    unsafe {
        let info = NSDictionary::from_slices(&[NSAccessibilityAnnouncementKey], &[value]);
        NSAccessibilityPostNotificationWithUserInfo(
            &cx.window,
            NSAccessibilityAnnouncementRequestedNotification,
            Some(&info),
        );
    }
}

/// Reduce Motion: the strip's jump to its target cross-fades instead of sliding.
pub(super) fn fade_strip(layer: &CALayer) {
    let t = CATransition::animation();
    // SAFETY: an immutable extern static.
    t.setType(unsafe { kCATransitionFade });
    t.setDuration(REDUCED);
    layer.addAnimation_forKey(&t, Some(&NSString::from_str("fade")));
}
