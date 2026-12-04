//! The real `biometric::Platform`: Touch ID through LocalAuthentication, the key through the
//! Keychain. Blocking; never call it on the main thread.

use std::sync::mpsc;

use block2::RcBlock;
use core_foundation::base::{CFType, TCFType};
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};
use security_framework::item::{ItemClass, ItemSearchOptions, Limit, SearchResult};

use crate::biometric::{KEYCHAIN_SERVICE, Platform, Status, key_to_base64, keychain_account};

// LAError codes.
const BIOMETRY_NOT_AVAILABLE: isize = -6;
const BIOMETRY_NOT_ENROLLED: isize = -7;
const BIOMETRY_LOCKOUT: isize = -8;
const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

pub struct TouchId;

const POLICY: LAPolicy = LAPolicy::DeviceOwnerAuthenticationWithBiometrics;

/// Prompt for Touch ID on `context` and wait for the answer.
fn evaluate(context: &LAContext, reason: &str) -> bool {
    let (tx, rx) = mpsc::channel();
    let reply = RcBlock::new(move |ok: Bool, _err: *mut NSError| {
        let _ = tx.send(ok.as_bool());
    });
    // SAFETY: the reply block is retained by LocalAuthentication until it runs.
    unsafe {
        context.evaluatePolicy_localizedReason_reply(POLICY, &NSString::from_str(reason), &reply)
    };
    rx.recv().unwrap_or(false)
}

fn search(user_id: &str) -> ItemSearchOptions {
    let mut options = ItemSearchOptions::new();
    options
        .class(ItemClass::generic_password())
        .service(KEYCHAIN_SERVICE)
        .account(&keychain_account(user_id));
    options
}

impl Platform for TouchId {
    fn biometrics(&self) -> Status {
        // SAFETY: a fresh context, used on this thread only.
        let context = unsafe { LAContext::new() };
        match unsafe { context.canEvaluatePolicy_error(POLICY) } {
            Ok(()) => Status::Available,
            Err(e) => match e.code() {
                BIOMETRY_NOT_ENROLLED => Status::ManualSetupNeeded,
                BIOMETRY_LOCKOUT => Status::UnlockNeeded,
                BIOMETRY_NOT_AVAILABLE => Status::HardwareUnavailable,
                _ => Status::HardwareUnavailable,
            },
        }
    }

    fn has_key(&self, user_id: &str) -> bool {
        // Never prompts: an item that needs Touch ID answers "interaction not allowed", which
        // still means it exists.
        match search(user_id)
            .skip_authenticated_items(true)
            .load_attributes(true)
            .search()
        {
            Ok(found) => !found.is_empty(),
            Err(e) => e.code() == ERR_SEC_INTERACTION_NOT_ALLOWED,
        }
    }

    fn authenticate(&self, reason: &str) -> bool {
        // SAFETY: a fresh context, used on this thread only.
        let context = unsafe { LAContext::new() };
        evaluate(&context, reason)
    }

    fn unlock(&self, user_id: &str) -> Option<String> {
        // Touch ID first: an item stored without a biometric ACL would otherwise come back
        // unprompted. The read reuses the evaluated context, so an item with an ACL doesn't
        // prompt twice.
        // SAFETY: a fresh context, used on this thread only.
        let context: Retained<LAContext> = unsafe { LAContext::new() };
        if !evaluate(&context, crate::biometric::TOUCH_ID_REASON) {
            return None;
        }
        // SAFETY: LAContext is an Objective-C object, which is a valid CFTypeRef; get rule
        // retains it for the CFType's lifetime.
        let cf_context = unsafe { CFType::wrap_under_get_rule(Retained::as_ptr(&context).cast()) };
        let found = search(user_id)
            .load_data(true)
            .limit(Limit::Max(1))
            .local_authentication_context(Some(cf_context))
            .search()
            .ok()?;
        match found.into_iter().next()? {
            SearchResult::Data(bytes) => Some(key_to_base64(&bytes)),
            _ => None,
        }
    }
}
