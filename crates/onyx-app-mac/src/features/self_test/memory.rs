//! Memory: going to the background purges caches and hands malloc's free pages back.

use objc2_app_kit::{NSApplication, NSApplicationDidResignActiveNotification};
use objc2_foundation::NSNotificationCenter;

use super::*;

pub fn steps() -> Vec<Step> {
    let before = std::rc::Rc::new(std::cell::Cell::new((0, 0)));
    let b0 = before.clone();
    vec![
        step("memory", "losing focus purges once and malloc gives pages back", 300, move || {
            let (p0, r0) = crate::features::memory::counts();
            let mtm = objc2::MainThreadMarker::new().expect("main thread");
            // SAFETY: reading an immutable AppKit constant.
            let name = unsafe { NSApplicationDidResignActiveNotification };
            // The app delegate hears this like a real resign-active.
            // SAFETY: posting a public notification with the application as its object.
            unsafe {
                NSNotificationCenter::defaultCenter()
                    .postNotificationName_object(name, Some(&*NSApplication::sharedApplication(mtm)));
            }
            b0.set((p0, r0));
            expect(crate::features::memory::counts().0 == p0 + 1, "purged once", "no purge ran")
        }),
        step("memory", "the malloc relief worker finished", 300, move || {
            let (_, r0) = before.get();
            let r = crate::features::memory::counts().1;
            expect(r > r0, format!("{r} reliefs done"), "the relief worker never finished")
        })
        .retry(5),
    ]
}
