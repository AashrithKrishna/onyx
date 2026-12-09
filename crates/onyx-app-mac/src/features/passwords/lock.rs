//! When the vault locks and drops its key: screen lock, system sleep, `passwords.idle_lock_mins`
//! of no vault use, and the last browser window closing (`on_last_window_closed`). Holds the
//! unlocked key (zeroized on drop) and a generation counter that changes on every unlock and
//! lock, so decrypted rows cached elsewhere can tell they are stale.

#![allow(dead_code, reason = "round 2 wires these into the page, the save bar and the fill menu")]

use std::cell::RefCell;
use std::sync::{Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSWorkspace, NSWorkspaceWillSleepNotification};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationSuspensionBehavior, NSString,
};
use zeroize::Zeroizing;

pub const SCREEN_LOCKED: &str = "com.apple.screenIsLocked";
const DEFAULT_IDLE: Duration = Duration::from_secs(10 * 60);
const POLL: Duration = Duration::from_millis(500);

struct State {
    key: Option<Zeroizing<[u8; 32]>>,
    generation: u64,
    last_use: Option<Instant>,
    idle: Duration,
}

static STATE: Mutex<State> =
    Mutex::new(State { key: None, generation: 0, last_use: None, idle: DEFAULT_IDLE });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Unlocks with the vault key (copied; the caller should zeroize its own copy).
pub fn unlock(key: &[u8; 32]) {
    let mut s = state();
    s.key = Some(Zeroizing::new(*key));
    s.generation += 1;
    s.last_use = Some(Instant::now());
}

/// Drops the key and forgets the fill check. Safe to call when already locked.
pub fn lock() {
    let mut s = state();
    if s.key.take().is_some() {
        s.generation += 1;
    }
    drop(s);
    super::gate::forget();
    super::page::clear_copied();
}

pub fn is_unlocked() -> bool {
    state().key.is_some()
}

/// Changes on every unlock and every lock.
pub fn generation() -> u64 {
    state().generation
}

/// Runs `f` with a copy of the key (zeroized after), and counts as vault use for the idle timer.
/// `f` runs outside the lock, so it may call `lock()`. None when locked.
pub fn with_key<R>(f: impl FnOnce(&[u8; 32]) -> R) -> Option<R> {
    let key = {
        let mut s = state();
        let key = Zeroizing::new(**s.key.as_ref()?);
        s.last_use = Some(Instant::now());
        key
    };
    Some(f(&key))
}

/// Sets the idle limit (`passwords.idle_lock_mins` as minutes; call again when the setting changes).
pub fn set_idle_limit(limit: Duration) {
    state().idle = limit;
}

fn idle_expired(last_use: Option<Instant>, limit: Duration, now: Instant) -> bool {
    last_use.is_some_and(|t| now.saturating_duration_since(t) >= limit)
}

/// Locks if the vault has been unused for the idle limit. The poll thread calls this.
pub fn check_idle() {
    let expired = {
        let s = state();
        s.key.is_some() && idle_expired(s.last_use, s.idle, Instant::now())
    };
    if expired {
        lock();
    }
}

/// The last browser window closed (round 2 calls this from the window-close path).
pub fn on_last_window_closed() {
    lock();
}

define_class!(
    /// Receives the screen-lock and sleep notifications.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxVaultLockObserver"]
    pub struct Observer;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Observer {}

    impl Observer {
        #[unsafe(method(vaultShouldLock:))]
        fn vault_should_lock(&self, _n: &NSNotification) {
            lock();
        }
    }
);

thread_local! {
    static OBSERVER: RefCell<Option<Retained<Observer>>> = const { RefCell::new(None) };
}

/// Starts watching for screen lock and sleep, and the idle timer. Once; main thread.
pub fn install(mtm: MainThreadMarker) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let o: Retained<Observer> = unsafe { msg_send![Observer::alloc(mtm), init] };
        let sel = sel!(vaultShouldLock:);
        // SAFETY: `sel` is the method defined above; the observer lives for the app's lifetime.
        unsafe {
            NSDistributedNotificationCenter::defaultCenter()
                .addObserver_selector_name_object_suspensionBehavior(
                    &o,
                    sel,
                    Some(&NSString::from_str(SCREEN_LOCKED)),
                    None,
                    NSNotificationSuspensionBehavior::DeliverImmediately,
                );
            NSWorkspace::sharedWorkspace().notificationCenter().addObserver_selector_name_object(
                &o,
                sel,
                Some(NSWorkspaceWillSleepNotification),
                None,
            );
        }
        OBSERVER.with(|slot| *slot.borrow_mut() = Some(o));
        std::thread::Builder::new()
            .name("onyx-vault-idle".into())
            .spawn(|| loop {
                std::thread::sleep(POLL);
                check_idle();
            })
            .ok();
    });
}

/// Serialises the tests that touch the shared state (this file's and the gate's).
#[cfg(test)]
pub static TEST_SERIAL: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn serial() -> MutexGuard<'static, ()> {
        TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn unlock_with_key_and_lock() {
        let _g = serial();
        lock();
        assert!(!is_unlocked() && with_key(|_| ()).is_none());
        let g0 = generation();
        unlock(&[5; 32]);
        assert!(is_unlocked());
        assert_eq!(with_key(|k| k[0]), Some(5));
        assert_eq!(generation(), g0 + 1);
        lock();
        assert!(!is_unlocked());
        assert_eq!(generation(), g0 + 2);
        lock();
        assert_eq!(generation(), g0 + 2, "locking twice is not a change");
        unlock(&[5; 32]);
        on_last_window_closed();
        assert!(!is_unlocked());
    }

    #[test]
    fn idle_locks_only_after_the_limit_and_use_resets_it() {
        let _g = serial();
        let now = Instant::now();
        let limit = Duration::from_secs(60);
        assert!(!idle_expired(None, limit, now));
        assert!(!idle_expired(Some(now), limit, now));
        assert!(idle_expired(now.checked_sub(limit), limit, now) || now.checked_sub(limit).is_none());
        set_idle_limit(Duration::from_millis(1));
        unlock(&[1; 32]);
        std::thread::sleep(Duration::from_millis(5));
        check_idle();
        assert!(!is_unlocked());
        set_idle_limit(DEFAULT_IDLE);
        unlock(&[1; 32]);
        check_idle();
        assert!(is_unlocked());
        lock();
    }
}
