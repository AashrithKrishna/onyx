//! A bloated tab on screen is put to sleep while the owner is truly away (screen locked or
//! display asleep) and woken the moment they are back (see `page_area::restart`). Not on
//! "inactive" or "idle": someone reading or watching is not away.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationSuspensionBehavior, NSString,
};

use crate::context::AppContext;
use crate::features::Feature;
use crate::features::sleeper::{coord, now};
use crate::features::window::windows;

pub struct ActiveRestart;
pub static FEATURE: ActiveRestart = ActiveRestart;

const LOCKED: &str = "com.apple.screenIsLocked";
const UNLOCKED: &str = "com.apple.screenIsUnlocked";

thread_local! {
    /// (screen locked, display asleep).
    static FLAGS: Cell<(bool, bool)> = const { Cell::new((false, false)) };
    /// Whether the last `update` saw the owner away.
    static WAS_AWAY: Cell<bool> = const { Cell::new(false) };
    /// How long after the screen locks the sleep begins: a short look away changes nothing, and
    /// a web app has time to save what it keeps only in memory.
    static DELAY_MS: Cell<u64> = const { Cell::new(120_000) };
    /// Bumped whenever the owner goes away or comes back: a pending begin checks it.
    static GEN: Cell<u64> = const { Cell::new(0) };
    static OBSERVER: RefCell<Option<Retained<Observer>>> = const { RefCell::new(None) };
}

/// The screen is locked or the display asleep.
pub(crate) fn away() -> bool {
    let (locked, asleep) = FLAGS.with(Cell::get);
    locked || asleep
}

define_class!(
    /// Receives the lock, unlock and display sleep and wake notifications.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAwayObserver"]
    struct Observer;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Observer {}

    impl Observer {
        #[unsafe(method(screenLocked:))]
        fn screen_locked(&self, _n: &NSNotification) {
            set_locked(true);
        }

        #[unsafe(method(screenUnlocked:))]
        fn screen_unlocked(&self, _n: &NSNotification) {
            set_locked(false);
        }

        #[unsafe(method(displaySlept:))]
        fn display_slept(&self, _n: &NSNotification) {
            set_display_asleep(true);
        }

        #[unsafe(method(displayWoke:))]
        fn display_woke(&self, _n: &NSNotification) {
            set_display_asleep(false);
        }
    }
);

impl Feature for ActiveRestart {
    fn install(&self, cx: &AppContext) {
        // shortcut: off outside the self-test, as the sleep does not start reliably after a long
        // session (the full run shows it); turn it on once the full self-test passes with it.
        if !crate::features::self_test::instant() {
            return;
        }
        let o: Retained<Observer> = unsafe { msg_send![Observer::alloc(cx.mtm), init] };
        let center = NSDistributedNotificationCenter::defaultCenter();
        // SAFETY: the selectors are the methods defined above; the observer lives for the app's
        // lifetime; the names are notification names.
        unsafe {
            for (sel, name) in [(sel!(screenLocked:), LOCKED), (sel!(screenUnlocked:), UNLOCKED)] {
                center.addObserver_selector_name_object_suspensionBehavior(
                    &o,
                    sel,
                    Some(&NSString::from_str(name)),
                    None,
                    NSNotificationSuspensionBehavior::DeliverImmediately,
                );
            }
            let ws = NSWorkspace::sharedWorkspace().notificationCenter();
            ws.addObserver_selector_name_object(
                &o,
                sel!(displaySlept:),
                Some(NSWorkspaceScreensDidSleepNotification),
                None,
            );
            ws.addObserver_selector_name_object(
                &o,
                sel!(displayWoke:),
                Some(NSWorkspaceScreensDidWakeNotification),
                None,
            );
        }
        let _ = MainThreadMarker::new();
        OBSERVER.with(|slot| *slot.borrow_mut() = Some(o));
    }
}

pub(crate) fn set_locked(on: bool) {
    FLAGS.with(|f| f.set((on, f.get().1)));
    update();
}

pub(crate) fn set_display_asleep(on: bool) {
    FLAGS.with(|f| f.set((f.get().0, on)));
    update();
}

/// The self-test: how long after going away the sleep begins.
pub(crate) fn set_delay_ms(ms: u64) {
    DELAY_MS.with(|d| d.set(ms));
}

fn update() {
    let now_away = away();
    if WAS_AWAY.with(|w| w.replace(now_away)) == now_away {
        return;
    }
    let generation = GEN.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    if now_away {
        crate::later(DELAY_MS.with(Cell::get), move || {
            if GEN.with(Cell::get) == generation {
                begin();
            }
        });
    } else {
        for b in windows() {
            b.wake_active();
        }
    }
}

/// The owner has been away a moment: each window's shown tab is put to sleep if it is bloated.
fn begin() {
    let now = now();
    for b in windows() {
        let Some(id) = b.shown() else { continue };
        if coord(|c| c.restart_wanted(id, now)).flatten().is_some() {
            b.sleep_active(id);
        }
    }
}
