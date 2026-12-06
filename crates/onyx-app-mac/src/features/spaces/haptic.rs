//! The trackpad tick that goes with a space switch or a split handle crossing 50%, which the
//! "Haptics" setting (`ui.haptics`) turns off.

use objc2_app_kit::{
    NSHapticFeedbackManager, NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime, NSHapticFeedbackPerformer,
};

/// Whether `ui.haptics` is on (on when the setting is unknown).
pub fn enabled() -> bool {
    crate::context::context().is_none_or(|cx| {
        let s = cx.settings.borrow();
        s.existing_key::<bool>("ui.haptics").is_none_or(|k| s.get(&k))
    })
}

/// A tick, unless the setting is off.
pub fn tick() {
    if enabled() {
        NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
            NSHapticFeedbackPattern::Alignment,
            NSHapticFeedbackPerformanceTime::Now,
        );
    }
}
