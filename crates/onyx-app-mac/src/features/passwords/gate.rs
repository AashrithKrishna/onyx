//! The Touch ID / Mac password gate (`LAContext` with `deviceOwnerAuthentication`): asked before
//! showing a password, before filling (per `passwords.autofill_auth`) and before export. Reveal
//! and export always ask; a fill asks per the setting. The answer arrives on the main thread.
//! Under `--self-test` and in unit tests nothing is shown: `set_test_answer` decides (default no).

#![allow(dead_code, reason = "round 2 wires these into the page, the save bar and the fill menu")]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};

use super::AutofillAuth;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    Fill,
    Export,
}

impl Action {
    /// What the system sheet says ("Onyx is trying to <reason>").
    pub fn reason(self) -> &'static str {
        match self {
            Action::Show => "show a password",
            Action::Fill => "fill a password",
            Action::Export => "export passwords",
        }
    }
}

const FIVE_MIN: Duration = Duration::from_secs(300);

/// When the last successful fill check was; None until one passes (or after `forget`).
static LAST_OK: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether this action must show the sheet now.
fn needs_prompt(action: Action, mode: AutofillAuth, last_ok: Option<Instant>, now: Instant) -> bool {
    if action != Action::Fill {
        return true;
    }
    match (mode, last_ok) {
        (AutofillAuth::Never, _) => false,
        (AutofillAuth::EveryTime, _) | (_, None) => true,
        (AutofillAuth::FiveMin, Some(t)) => now.saturating_duration_since(t) >= FIVE_MIN,
        (AutofillAuth::PerLaunch, Some(_)) => false,
    }
}

/// Records a passed fill check, unless the vault locked (or unlocked) since `generation` was read.
fn remember_fill_ok(generation: u64) {
    if super::lock::generation() == generation {
        *LAST_OK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
}

/// Forgets the fill check, so the next fill asks again (the vault locking calls this).
pub fn forget() {
    *LAST_OK.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Asks for `action`, then calls `done(allowed)` on the main thread. `mode` only matters for
/// `Action::Fill`; a fresh enough earlier check answers at once without a sheet.
pub fn authorize(action: Action, mode: AutofillAuth, done: impl FnOnce(bool) + 'static) {
    let fresh = !needs_prompt(action, mode, *LAST_OK.lock().unwrap_or_else(|e| e.into_inner()), Instant::now());
    if fresh {
        return done(true);
    }
    // A lock while the sheet is open makes this answer stale: it must not start a fresh window.
    let generation = super::lock::generation();
    let finish = move |ok: bool| {
        if ok && action == Action::Fill {
            remember_fill_ok(generation);
        }
        done(ok)
    };
    if hooked() {
        PROMPTS.fetch_add(1, Ordering::SeqCst);
        return finish(TEST_ANSWER.load(Ordering::SeqCst) == YES);
    }
    // `finish` is made on the main thread, carried by the reply, and only run on the main queue.
    let held = Mutex::new(Some(MainOnly(finish)));
    let reply = RcBlock::new(move |ok: Bool, _err: *mut NSError| {
        let ok = ok.as_bool();
        let Some(f) = held.lock().ok().and_then(|mut h| h.take()) else { return };
        DispatchQueue::main().exec_async(move || f.into_inner()(ok));
    });
    // SAFETY: a fresh context; LocalAuthentication retains the reply block until it runs.
    unsafe {
        let context = LAContext::new();
        context.evaluatePolicy_localizedReason_reply(
            LAPolicy::DeviceOwnerAuthentication,
            &NSString::from_str(action.reason()),
            &reply,
        );
    }
}

struct MainOnly<T>(T);
impl<T> MainOnly<T> {
    fn into_inner(self) -> T {
        self.0
    }
}
// SAFETY: the value is only called on the main thread; other threads just carry it.
unsafe impl<T> Send for MainOnly<T> {}

const YES: u8 = 1;
const NO: u8 = 2;
static TEST_ANSWER: AtomicU8 = AtomicU8::new(NO);
static PROMPTS: AtomicU32 = AtomicU32::new(0);

fn hooked() -> bool {
    cfg!(test) || crate::features::self_test::instant()
}

/// Test hook: what the next prompts answer. Only honoured under `--self-test` and in tests.
pub fn set_test_answer(yes: bool) {
    TEST_ANSWER.store(if yes { YES } else { NO }, Ordering::SeqCst);
}

/// How many prompts the test hook has answered (a fresh fill check does not count).
pub fn test_prompts() -> u32 {
    PROMPTS.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_name_the_action() {
        assert_eq!(Action::Show.reason(), "show a password");
        assert_eq!(Action::Fill.reason(), "fill a password");
        assert_eq!(Action::Export.reason(), "export passwords");
    }

    #[test]
    fn fill_freshness_follows_the_setting() {
        let now = Instant::now();
        let old = now.checked_sub(FIVE_MIN + Duration::from_secs(1));
        let recent = now.checked_sub(Duration::from_secs(10));
        let ask = |a, m, t| needs_prompt(a, m, t, now);
        assert!(ask(Action::Fill, AutofillAuth::EveryTime, recent));
        assert!(ask(Action::Fill, AutofillAuth::FiveMin, None));
        assert!(!ask(Action::Fill, AutofillAuth::FiveMin, recent));
        if old.is_some() {
            assert!(ask(Action::Fill, AutofillAuth::FiveMin, old));
        }
        assert!(!ask(Action::Fill, AutofillAuth::PerLaunch, old));
        assert!(ask(Action::Fill, AutofillAuth::PerLaunch, None));
        assert!(!ask(Action::Fill, AutofillAuth::Never, None));
        // Reveal and export always ask.
        for m in [AutofillAuth::EveryTime, AutofillAuth::FiveMin, AutofillAuth::PerLaunch, AutofillAuth::Never] {
            assert!(ask(Action::Show, m, recent) && ask(Action::Export, m, recent));
        }
    }

    #[test]
    fn a_lock_during_the_prompt_does_not_start_a_fresh_window() {
        let _g = super::super::lock::TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        let g0 = super::super::lock::generation();
        super::super::lock::unlock(&[5; 32]);
        super::super::lock::lock();
        remember_fill_ok(g0);
        assert!(LAST_OK.lock().unwrap_or_else(|e| e.into_inner()).is_none());
        remember_fill_ok(super::super::lock::generation());
        assert!(LAST_OK.lock().unwrap_or_else(|e| e.into_inner()).is_some());
        forget();
    }

    #[test]
    fn hook_answers_and_a_fill_stays_fresh() {
        let _g = super::super::lock::TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use std::cell::Cell;
        use std::rc::Rc;
        forget();
        let got = Rc::new(Cell::new(None));
        let g = got.clone();
        set_test_answer(false);
        authorize(Action::Fill, AutofillAuth::FiveMin, move |ok| g.set(Some(ok)));
        assert_eq!(got.get(), Some(false));
        set_test_answer(true);
        let g = got.clone();
        authorize(Action::Fill, AutofillAuth::FiveMin, move |ok| g.set(Some(ok)));
        assert_eq!(got.get(), Some(true));
        // Fresh now: a denying hook is not even asked.
        set_test_answer(false);
        let g = got.clone();
        authorize(Action::Fill, AutofillAuth::FiveMin, move |ok| g.set(Some(ok)));
        assert_eq!(got.get(), Some(true), "a fresh check skips the sheet");
        forget();
    }
}
