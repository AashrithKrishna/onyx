//! The "Download finished" notification (UserNotifications, called through the runtime so no
//! extra crate is needed). The first call makes macOS ask for permission; a "no" makes every later
//! call do nothing.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::msg_send;
use objc2_foundation::{NSBundle, NSError, NSString};
use uuid::Uuid;

#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

/// `UNAuthorizationOptionAlert`.
const ALERT: usize = 4;

/// Tells the person `name` is done. A no-op without a bundle (the center needs one), without
/// the framework, or when the person said no.
pub fn finished(name: &str) {
    // The notification center throws when the process has no app bundle (a bare test binary).
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return;
    }
    let Some(class) = AnyClass::get(c"UNUserNotificationCenter") else { return };
    // SAFETY: a class method with no arguments that returns the shared center.
    let center: Option<Retained<AnyObject>> = unsafe { msg_send![class, currentNotificationCenter] };
    let Some(center) = center else { return };
    let (title, body) = ("Download finished".to_string(), name.to_string());
    let post_to = center.clone();
    let done = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
        if granted.as_bool() {
            post(&post_to, &title, &body);
        }
    });
    // SAFETY: `requestAuthorizationWithOptions:completionHandler:` takes the option mask and a
    // block of (BOOL, NSError *).
    let _: () = unsafe { msg_send![&*center, requestAuthorizationWithOptions: ALERT, completionHandler: &*done] };
}

fn post(center: &AnyObject, title: &str, body: &str) {
    let (Some(content_class), Some(request_class)) =
        (AnyClass::get(c"UNMutableNotificationContent"), AnyClass::get(c"UNNotificationRequest"))
    else {
        return;
    };
    // SAFETY: UserNotifications' documented init, setters, factory and add call, with their types.
    unsafe {
        let content: Retained<AnyObject> = msg_send![msg_send![content_class, alloc], init];
        let _: () = msg_send![&*content, setTitle: &*NSString::from_str(title)];
        let _: () = msg_send![&*content, setBody: &*NSString::from_str(body)];
        let id = NSString::from_str(&Uuid::new_v4().to_string());
        let request: Option<Retained<AnyObject>> = msg_send![
            request_class,
            requestWithIdentifier: &*id,
            content: &*content,
            trigger: Option::<&AnyObject>::None
        ];
        if let Some(request) = request {
            let none: Option<&block2::Block<dyn Fn(*mut NSError)>> = None;
            let _: () = msg_send![center, addNotificationRequest: &*request, withCompletionHandler: none];
        }
    }
}
