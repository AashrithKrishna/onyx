//! Checks for the password manager's key, gate and lock glue: the self-test key store is in
//! memory and add-only, the Touch ID test hook answers, and each lock trigger drops the key.

use std::time::Duration;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSWorkspace, NSWorkspaceWillSleepNotification};
use objc2_foundation::{NSDistributedNotificationCenter, NSString};
use onyx_passwords::Error;

use super::*;
use crate::features::passwords::AutofillAuth;
use crate::features::passwords::gate::{self, Action};
use crate::features::passwords::{keychain, lock};

const F: &str = "passwords keys";
const KEY: [u8; 32] = [9; 32];

fn unlock() {
    lock::unlock(&KEY);
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "the key store is in memory, add-only, and never the real Keychain", 100, || {
            let s = keychain::store();
            let _ = s.delete();
            let ok = s.load() == Ok(None)
                && s.create_new_add_only(&KEY).is_ok()
                && s.create_new_add_only(&[1; 32]) == Err(Error::KeyExists)
                && s.load() == Ok(Some(KEY));
            let _ = s.delete();
            expect(ok, "add-only", "store misbehaved")
        }),
        step(F, "the Touch ID hook answers yes and no for show and export, and fill asks per setting", 100, || {
            gate::forget();
            let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            for (yes, action) in [(true, Action::Show), (false, Action::Show), (true, Action::Export), (true, Action::Fill)] {
                gate::set_test_answer(yes);
                let g = got.clone();
                gate::authorize(action, AutofillAuth::EveryTime, move |ok| g.borrow_mut().push(ok));
            }
            // The fill passed, so a five-minute setting is now fresh even though the hook says no.
            gate::set_test_answer(false);
            let g = got.clone();
            gate::authorize(Action::Fill, AutofillAuth::FiveMin, move |ok| g.borrow_mut().push(ok));
            gate::forget();
            let g = got.borrow().clone();
            expect(g == [true, false, true, true, true], "answers followed the hook", format!("got {g:?}"))
        }),
        step(F, "unlocking with a test key opens the vault state", 100, || {
            let Some(mtm) = MainThreadMarker::new() else { return fail("not on main") };
            lock::install(mtm);
            lock::set_idle_limit(Duration::from_secs(600));
            unlock();
            expect(lock::is_unlocked() && lock::with_key(|k| *k == KEY) == Some(true), "unlocked", "not unlocked")
        }),
        step(F, "system sleep locks it", 100, || {
            // SAFETY: an immutable extern static.
            let name = unsafe { NSWorkspaceWillSleepNotification };
            unsafe { NSWorkspace::sharedWorkspace().notificationCenter().postNotificationName_object(name, None) };
            expect(!lock::is_unlocked() && lock::with_key(|_| ()).is_none(), "locked", "still unlocked")
        }),
        step(F, "screen lock is posted to the distributed centre", 100, || {
            unlock();
            // SAFETY: a plain notification with no payload.
            unsafe {
                NSDistributedNotificationCenter::defaultCenter().postNotificationName_object_userInfo_deliverImmediately(
                    &NSString::from_str(lock::SCREEN_LOCKED),
                    None,
                    None,
                    true,
                )
            };
            pass("posted")
        }),
        step(F, "screen lock locks it", 1500, || {
            expect(!lock::is_unlocked(), "locked", "still unlocked")
        })
        .retry(3),
        step(F, "the last window closing locks it", 100, || {
            unlock();
            lock::on_last_window_closed();
            expect(!lock::is_unlocked(), "locked", "still unlocked")
        }),
        step(F, "idle with a short limit starts the timer", 100, || {
            lock::set_idle_limit(Duration::from_millis(300));
            unlock();
            expect(lock::is_unlocked(), "unlocked", "not unlocked")
        }),
        step(F, "idle locks it and the limit is restored", 1500, || {
            let locked = !lock::is_unlocked();
            if locked {
                lock::set_idle_limit(Duration::from_secs(600));
            }
            expect(locked, "locked after idling", "still unlocked")
        })
        .retry(3),
    ]
}
