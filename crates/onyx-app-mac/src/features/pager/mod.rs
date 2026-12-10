//! Step 5b: the stutter-free space swipe pager.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-5b.md`.
//!
//! Two fingers sideways over the sidebar move between spaces (Nook's pager, `onyx_core::pager`).
//! Every scroll event reaches [`Feature::on_event`] before AppKit, so the whole gesture is ours
//! wherever the pointer goes. Past the first space the Library comes out (5c's `drag` and
//! `release`); far past the last one a new space is offered.

mod fades;
mod frame_test;
pub mod picture;
mod placeholder;

/// The picture a split pane shows for a sleeping tab (see `placeholder::tab_stand_in`).
pub(crate) fn tab_stand_in(
    cx: &crate::context::AppContext,
    tab: uuid::Uuid,
    size: objc2_foundation::NSSize,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    placeholder::tab_stand_in(cx, tab, size)
}

/// The self-test's check of a split stand-in's theme (see `placeholder::probe_tab_stand_in`).
pub(crate) fn probe_tab_stand_in(
    cx: &crate::context::AppContext,
    tab: uuid::Uuid,
    dir: &std::path::Path,
) -> Result<String, String> {
    placeholder::probe_tab_stand_in(cx, tab, dir)
}

/// Writes sample page and sidebar stand-ins (dark and light) as PNGs, for the self-test.
pub fn write_stand_in_samples(dir: &std::path::Path) {
    placeholder::write_samples(dir);
}
mod view;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2_app_kit::{NSApplication, NSEvent, NSEventPhase, NSEventType};
use onyx_browser::Event;
use onyx_core::pager::{Phase, ScrollInput};
use onyx_settings::{Key, Registry as Settings};

use crate::context::AppContext;
use crate::features::{Feature, WindowEvent};
use view::SpacePager;

pub struct Pager;

pub static FEATURE: Pager = Pager;

struct Keys {
    swipe: Key<bool>,
    natural: Key<bool>,
}

thread_local! {
    static PAGER: RefCell<Option<Rc<SpacePager>>> = const { RefCell::new(None) };
    static KEYS: RefCell<Option<Keys>> = const { RefCell::new(None) };
}

fn pager() -> Option<Rc<SpacePager>> {
    PAGER.with(|p| p.borrow().clone())
}

/// Whether the sidebar is moving between spaces (fingers down or settling).
#[allow(dead_code, reason = "for other features that must wait for a swipe to end")]
pub fn is_moving() -> bool {
    pager().is_some_and(|p| p.is_moving())
}

/// A page was made (here, `ms` of main-thread time): the frame test notes how long after the
/// last scroll event, so it can say no page is made close behind a swipe.
pub fn page_made(ms: f64) {
    let since = LAST_ACTIVITY
        .with(|a| a.get())
        .map_or(f64::INFINITY, |t| t.elapsed().as_secs_f64() * 1000.0);
    frame_test::on_page_made(since, ms);
}

/// Main-thread time (ms) one piece of a switch's work took (the frame test keeps the worst of
/// each, to say which piece is slow).
pub fn note_piece(name: &str, ms: f64) {
    frame_test::on_piece(name, ms);
}

/// Main-thread time (ms) the window spent building a switch the pager made at lift.
pub fn note_switch_work(ms: f64) {
    frame_test::on_switch_work(ms);
}

/// The window built the sidebar and page of a switch the pager made at lift.
pub fn commit_built() {
    if let Some(p) = pager() {
        p.commit_built();
    }
}

thread_local! {
    /// The window context the pager is installed in (its address; 0 for none).
    static OWNER: Cell<usize> = const { Cell::new(0) };
}

thread_local! {
    /// When the pager last saw a scroll event of a swipe.
    static LAST_ACTIVITY: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// How long the pager must have been still (no swipe moving or just ended) before work that
/// takes a frame or more starts, so it does not land on the first frames of the next swipe.
const QUIET: std::time::Duration = std::time::Duration::from_millis(250);

/// Whether nothing is swiping and nothing has for a moment: the time for work that costs a
/// frame or more (pre-building pages and pictures).
pub fn is_quiet() -> bool {
    is_quiet_for(QUIET)
}

/// [`is_quiet`] with a longer (or shorter) stillness: the spare web view, which has to be
/// made on the main thread and takes tens of milliseconds, waits for 1.5 s.
pub fn is_quiet_for(still: std::time::Duration) -> bool {
    !is_moving() && LAST_ACTIVITY.with(|a| a.get()).is_none_or(|t| t.elapsed() >= still)
}

/// Ends a settle now, as its landing would (the self-test's window is never on screen, so no
/// display refresh ever lands a spring).
pub fn settle_now() {
    if let Some(p) = pager() {
        p.finish();
    }
}

/// Whether the pager is installed in the window of `cx`.
pub(super) fn owned_by(cx: &AppContext) -> bool {
    OWNER.with(Cell::get) == std::ptr::from_ref(cx) as usize
}

/// Whether a point (window coordinates) is over the sidebar the space swipe belongs to. The
/// pager claims no horizontal gesture that starts anywhere else, so pages get theirs first.
pub fn over_sidebar(point: objc2_foundation::NSPoint) -> bool {
    pager().is_some_and(|p| p.contains(point))
}

thread_local! {
    /// The pictures were dropped (the app went to the background) and not yet made again.
    static PURGED: Cell<bool> = const { Cell::new(false) };
}

/// The app went to the background or the window was minimised: drops every picture the pager
/// holds (tens of MB), unless a swipe is moving.
pub fn purge() {
    if let Some(p) = pager().filter(|p| !p.is_moving()) {
        p.purge();
        fades::purge();
        PURGED.with(|c| c.set(true));
    }
}

/// Makes the pictures again, one idle turn after the app comes back (or a swipe begins first).
pub fn wake() {
    if PURGED.with(|c| c.replace(false))
        && let Some(p) = pager()
    {
        p.schedule_idle();
        p.ensure_stand_ins();
        view::refresh_pictures_when_quiet(100, 20);
    }
}

/// How many pictures the pager holds now (decoded pages, stand-ins, sidebar pictures).
pub fn held_pictures() -> usize {
    fades::held() + pager().map_or(0, |p| p.held())
}

/// Watches the app going to the background and coming back, and the window being minimised.
fn watch_activity() {
    use objc2_foundation::{NSNotification, NSNotificationCenter};
    thread_local! { static WATCHING: Cell<bool> = const { Cell::new(false) }; }
    if WATCHING.with(|w| w.replace(true)) {
        return;
    }
    let centre = NSNotificationCenter::defaultCenter();
    // SAFETY: immutable extern statics.
    let names = unsafe { [
        (objc2_app_kit::NSApplicationDidBecomeActiveNotification, false),
        (objc2_app_kit::NSWindowDidMiniaturizeNotification, true),
        (objc2_app_kit::NSWindowDidDeminiaturizeNotification, false),
    ] };
    for (name, drop) in names {
        let block = block2::RcBlock::new(move |_n: std::ptr::NonNull<NSNotification>| {
            if drop { purge() } else { wake() }
        });
        // SAFETY: the names are immutable extern statics; the observers live as long as the app.
        let o = unsafe { centre.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) };
        std::mem::forget(o);
    }
}

/// Whether fingers are on the pager now.
pub fn is_dragging() -> bool {
    pager().is_some_and(|p| p.gesture.borrow().is_dragging())
}

fn setting(cx: &AppContext, pick: fn(&Keys) -> &Key<bool>, default: bool) -> bool {
    KEYS.with(|k| {
        k.borrow()
            .as_ref()
            .map_or(default, |k| cx.settings.borrow().get(pick(k)))
    })
}

/// `NSEventPhase` bits to the pager's phase.
/// Whether swiping is on, and whether its direction is reversed.
pub fn swipe_prefs(cx: &AppContext) -> (bool, bool) {
    (
        setting(cx, |k| &k.swipe, true),
        setting(cx, |k| &k.natural, false),
    )
}

/// An event's `NSEventPhase` as the pager's phase.
pub fn phase_of_event(phase: NSEventPhase) -> Phase {
    phase_of(phase_bits(phase))
}

fn phase_of(bits: usize) -> Phase {
    match bits {
        0 => Phase::None,
        1 => Phase::Began,
        2 => Phase::Stationary,
        4 => Phase::Changed,
        8 => Phase::Ended,
        16 => Phase::Cancelled,
        32 => Phase::MayBegin,
        _ => Phase::Changed,
    }
}

fn phase_bits(p: NSEventPhase) -> usize {
    p.0
}

fn input_of(event: &NSEvent) -> ScrollInput {
    ScrollInput {
        phase: phase_of(phase_bits(event.phase())),
        momentum: phase_of(phase_bits(event.momentumPhase())),
        dx: event.scrollingDeltaX(),
        dy: event.scrollingDeltaY(),
        precise: event.hasPreciseScrollingDeltas(),
        time: event.timestamp(),
    }
}

// MARK: - The feature

impl Feature for Pager {
    fn register_settings(&self, settings: &mut Settings) {
        let keys = Keys {
            swipe: settings.register(
                "spaces.swipe",
                true,
                "Swipe between spaces with two fingers",
                &["swipe", "trackpad", "gesture", "spaces"],
            ),
            natural: settings.register(
                "spaces.natural_scroll",
                false,
                "Reverse the space swipe direction",
                &["natural", "swipe", "direction", "spaces"],
            ),
        };
        KEYS.with(|k| *k.borrow_mut() = Some(keys));
    }

    fn install(&self, cx: &AppContext) {
        let Some(b) = crate::features::window::normal() else {
            return;
        };
        // `install` runs once for every window (a private one, a second normal one); the pager
        // belongs to the first normal window only. Installing again would replace its pager and
        // put the page shade in the other window.
        if pager().is_some() || !std::ptr::eq(Rc::as_ptr(&b.cx), cx) {
            return;
        }
        fades::install(cx);
        let p = SpacePager::new(cx, &b);
        p.gesture.borrow_mut().set_leading(true);
        p.schedule_idle();
        PAGER.with(|slot| *slot.borrow_mut() = Some(p));
        OWNER.with(|o| o.set(std::ptr::from_ref(cx) as usize));
        watch_activity();
        frame_test::start(cx);
    }

    /// The window the pager belongs to is closing and another normal window remains: the pager
    /// and its fades move to that one (it would otherwise have none, or a dead one's).
    fn on_window_event(&self, cx: &AppContext, event: WindowEvent) {
        let closing = std::ptr::from_ref(cx) as usize;
        if event != WindowEvent::WillClose || OWNER.with(Cell::get) != closing {
            return;
        }
        PAGER.with(|p| p.borrow_mut().take());
        fades::uninstall();
        OWNER.with(|o| o.set(0));
        // After the window has left the list (`Browser::closed` removes it right after this).
        crate::later(80, move || {
            if pager().is_some() {
                return;
            }
            if let Some(b) = crate::features::window::normal()
                && Rc::as_ptr(&b.cx) as usize != closing
            {
                FEATURE.install(&b.cx);
            }
        });
    }

    fn on_event(&self, cx: &AppContext, event: &NSEvent) -> bool {
        let Some(p) = pager() else {
            return false;
        };
        let dragging = p.gesture.borrow().is_dragging();
        if event.r#type() != NSEventType::ScrollWheel {
            // Cmd-Tab away mid-swipe: settle on the nearest page.
            if dragging && !NSApplication::sharedApplication(p.mtm).isActive() {
                let cancel = ScrollInput {
                    phase: Phase::Cancelled,
                    momentum: Phase::None,
                    dx: 0.0,
                    dy: 0.0,
                    precise: true,
                    time: event.timestamp(),
                };
                let command = p.gesture.borrow_mut().handle(&cancel, None);
                p.apply(cx, command);
            }
            return false;
        }
        if !dragging {
            let ours = event
                .window(p.mtm)
                .map_or(frame_test::active(), |w| std::ptr::eq(&*w, &*cx.window));
            let momentum = event.momentumPhase() != NSEventPhase::None;
            // The open Library covers the sidebar: its own swipe (shutting it) is not ours.
            if !ours
                || (!momentum
                    && (crate::features::library::is_open() || !p.contains(event.locationInWindow())))
            {
                return false;
            }
            if !setting(cx, |k| &k.swipe, true) {
                return false;
            }
        }
        let ours = run_gesture(cx, &p, input_of(event));
        // AppKit never sees a gesture whose axis is open: a scroll view that got its `Began`
        // would latch the gesture and the rest would skip `sendEvent`. A vertical one is
        // handed over, from its start, once it shows itself.
        if p.gesture.borrow().is_holding() {
            p.hold(event);
        } else if p.gesture.borrow_mut().take_replay() {
            for held in p.take_held() {
                cx.window.sendEvent(&held);
            }
        } else {
            p.take_held();
        }
        ours
    }

    /// Resign-active (see `memory.rs`) or system memory pressure: the pictures go.
    fn on_memory_pressure(&self, _cx: &AppContext) {
        purge();
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        pager_controller_event(cx, event);
    }
}

/// One scroll event of a swipe that is the pager's (after `on_event` has checked it is):
/// feeds the gesture and does what it asks. The frame test calls this directly with the
/// events it plays, so it needs no window on screen. Returns whether the event is swallowed.
pub(super) fn run_gesture(cx: &AppContext, p: &Rc<SpacePager>, input: ScrollInput) -> bool {
    LAST_ACTIVITY.with(|a| a.set(Some(std::time::Instant::now())));
    if input.phase == Phase::Began && let Some(b) = crate::features::window::browser() { b.hover_end(); }
    let dragging = p.gesture.borrow().is_dragging();
    {
        if input.phase == Phase::Changed {
            frame_test::on_finger(input.dx);
        }
        // A new gesture or a wheel notch starts from the spaces as they are now; so does a
        // sideways move with no `Began` before it (it starts the swipe).
        let fresh = matches!(input.phase, Phase::Began | Phase::None) && input.momentum == Phase::None;
        let sideways = input.phase == Phase::Changed
            && input.momentum == Phase::None
            && input.dx.abs() > input.dy.abs()
            && p.gesture.borrow().can_start();
        if (fresh || sideways) && !dragging {
            p.refresh_pages(cx);
            if PURGED.with(|c| c.replace(false)) {
                // A swipe on a window the app never came back to: the pictures before the first frame.
                fades::refresh_pictures(cx);
                p.schedule_idle();
            }
            crate::features::spaces::scroll::apply_tuning(cx);
            p.gesture
                .borrow_mut()
                .set_natural(setting(cx, |k| &k.natural, false));
        }
        let settling_at = (matches!(input.phase, Phase::Began | Phase::Changed) && !dragging)
            .then(|| p.presented())
            .flatten();
        let command = p.gesture.borrow_mut().handle(&input, settling_at);
        let ours = p.apply(cx, command);
        let followup = p.gesture.borrow_mut().take_followup();
        if let Some(next) = followup {
            p.apply(cx, next);
        }
        ours
    }
}

fn pager_controller_event(cx: &AppContext, event: &Event) {
    {
        let Some(p) = pager() else {
            return;
        };
        match event {
            Event::SpaceChanged(id) => p.space_changed(cx, *id),
            Event::SaveFailed(_) | Event::Notice(_) => {}
            // A new space, a new title: the neighbours' stand-ins follow, a moment later.
            Event::TreeChanged if !p.is_moving() => {
                p.schedule_idle();
                crate::later(120, || {
                    if let Some(p) = pager().filter(|p| !p.is_moving()) {
                        if let Some(cx) = crate::context::context() {
                            p.refresh_pages(&cx);
                        }
                        p.set_center_from_gesture();
                        p.ensure_stand_ins();
                    }
                });
            }
            _ if !p.is_moving() => p.schedule_idle(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_work_waits_for_stillness() {
        use std::time::{Duration, Instant};
        // No pager and no event yet: quiet.
        LAST_ACTIVITY.with(|a| a.set(None));
        assert!(is_quiet());
        // An event just now: not quiet for the short wait, nor the spare web view's long one.
        LAST_ACTIVITY.with(|a| a.set(Some(Instant::now())));
        assert!(!is_quiet());
        assert!(!is_quiet_for(Duration::from_millis(1500)));
        // 400 ms later: quiet for the short wait, not yet for the long one.
        LAST_ACTIVITY.with(|a| a.set(Instant::now().checked_sub(Duration::from_millis(400))));
        assert!(is_quiet());
        assert!(!is_quiet_for(Duration::from_millis(1500)));
        LAST_ACTIVITY.with(|a| a.set(Instant::now().checked_sub(Duration::from_secs(2))));
        assert!(is_quiet_for(Duration::from_millis(1500)));
        LAST_ACTIVITY.with(|a| a.set(None));
    }

    #[test]
    fn phases_map_from_appkit_bits() {
        let bits = |p: NSEventPhase| phase_of(phase_bits(p));
        assert_eq!(bits(NSEventPhase::None), Phase::None);
        assert_eq!(bits(NSEventPhase::Began), Phase::Began);
        assert_eq!(bits(NSEventPhase::Changed), Phase::Changed);
        assert_eq!(bits(NSEventPhase::Stationary), Phase::Stationary);
        assert_eq!(bits(NSEventPhase::Ended), Phase::Ended);
        assert_eq!(bits(NSEventPhase::Cancelled), Phase::Cancelled);
        assert_eq!(bits(NSEventPhase::MayBegin), Phase::MayBegin);
    }
}
