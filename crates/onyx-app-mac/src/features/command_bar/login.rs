//! Open at login: `general.open_at_login` registers or removes Onyx as a login item
//! (`SMAppService`, macOS 13 and later). The system call sits behind `Backend` so a test (and a
//! build the system won't register) never touches the user's login items.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

pub trait Backend {
    fn is_on(&self) -> bool;
    fn set(&self, on: bool) -> Result<(), String>;
}

/// Makes the system agree with `want`; does nothing when it already does.
pub fn sync(want: bool, backend: &dyn Backend) -> Result<bool, String> {
    if backend.is_on() == want {
        return Ok(false);
    }
    backend.set(want)?;
    Ok(true)
}

/// The system's login item for this app.
pub struct System;

fn service() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"SMAppService")?;
    // SAFETY: +[SMAppService mainAppService] takes no arguments and returns an object.
    unsafe { msg_send![class, mainAppService] }
}

impl Backend for System {
    fn is_on(&self) -> bool {
        let Some(s) = service() else { return false };
        // SAFETY: -status returns an NSInteger; 1 is SMAppServiceStatusEnabled.
        let status: isize = unsafe { msg_send![&*s, status] };
        status == 1
    }

    fn set(&self, on: bool) -> Result<(), String> {
        let s = service().ok_or("login items need macOS 13 or later")?;
        let mut err: Option<Retained<objc2_foundation::NSError>> = None;
        let ok: bool = if on {
            // SAFETY: -registerAndReturnError: takes an NSError** out parameter.
            unsafe { msg_send![&*s, registerAndReturnError: &mut err] }
        } else {
            // SAFETY: -unregisterAndReturnError: takes an NSError** out parameter.
            unsafe { msg_send![&*s, unregisterAndReturnError: &mut err] }
        };
        match (ok, err) {
            (true, _) => Ok(()),
            (false, Some(e)) => Err(e.localizedDescription().to_string()),
            (false, None) => Err("the system refused".into()),
        }
    }
}

thread_local! {
    /// Under the self-test: what would have been sent to the system.
    static TEST_LOG: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
}

struct Recording;
impl Backend for Recording {
    fn is_on(&self) -> bool {
        TEST_LOG.with(|l| l.borrow().last().copied().unwrap_or(false))
    }
    fn set(&self, on: bool) -> Result<(), String> {
        TEST_LOG.with(|l| l.borrow_mut().push(on));
        Ok(())
    }
}

pub fn test_log() -> Vec<bool> {
    TEST_LOG.with(|l| l.borrow().clone())
}

/// Applies the setting. Returns the message to show when the system said no.
pub fn apply(want: bool) -> Option<String> {
    let result = if crate::features::self_test::instant() {
        sync(want, &Recording)
    } else {
        sync(want, &System)
    };
    result.err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake(Cell<bool>, bool);
    impl Backend for Fake {
        fn is_on(&self) -> bool {
            self.0.get()
        }
        fn set(&self, on: bool) -> Result<(), String> {
            if self.1 {
                return Err("no".into());
            }
            self.0.set(on);
            Ok(())
        }
    }

    #[test]
    fn sync_changes_the_system_only_when_it_differs() {
        let f = Fake(Cell::new(false), false);
        assert_eq!(sync(false, &f), Ok(false));
        assert_eq!(sync(true, &f), Ok(true));
        assert!(f.0.get());
        assert_eq!(sync(true, &f), Ok(false));
        assert_eq!(sync(false, &f), Ok(true));
        assert!(!f.0.get());
    }

    #[test]
    fn a_refusal_is_reported() {
        assert_eq!(sync(true, &Fake(Cell::new(false), true)), Err("no".into()));
    }
}
