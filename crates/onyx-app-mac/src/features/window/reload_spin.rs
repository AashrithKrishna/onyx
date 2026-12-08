//! The reload button's loading cue: its arrow turns while the shown page loads (or, with Reduce
//! Motion on, its opacity pulses gently), and it rests again when loading ends.

use objc2_app_kit::{NSButton, NSWorkspace};
use objc2_foundation::{NSNumber, NSPoint, NSString};
use objc2_quartz_core::{CABasicAnimation, CAMediaTiming};

use crate::features::window::Browser;

const KEY: &str = "onyx.reload";

/// Whether the button carries the cue now (for the self-test).
pub(crate) fn active(button: &NSButton) -> bool {
    button
        .layer()
        // SAFETY: a plain lookup on a layer from the main thread.
        .is_some_and(|l| unsafe { l.animationForKey(&NSString::from_str(KEY)) }.is_some())
}

impl Browser {
    /// Starts or stops the reload button's cue to match the shown tab's loading state.
    pub(crate) fn sync_reload(&self) {
        let loading = self
            .shown()
            .is_some_and(|t| crate::features::layout::tab_status::row(t).loading);
        set(&self.reload, loading);
    }
}

pub(crate) fn set(button: &NSButton, on: bool) {
    button.setWantsLayer(true);
    let Some(layer) = button.layer() else { return };
    let key = NSString::from_str(KEY);
    // SAFETY: as above.
    if unsafe { layer.animationForKey(&key) }.is_some() == on {
        return;
    }
    // A view's layer turns about its corner: turn about its middle, then put it back.
    let frame = button.frame();
    if !on {
        layer.removeAnimationForKey(&key);
        layer.setAnchorPoint(NSPoint::ZERO);
        layer.setPosition(frame.origin);
        return;
    }
    let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    let anim = if reduce {
        let a = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("opacity")));
        // SAFETY: NSNumber values for an opacity animation.
        unsafe {
            a.setFromValue(Some(&NSNumber::new_f64(1.0)));
            a.setToValue(Some(&NSNumber::new_f64(0.35)));
        }
        a.setAutoreverses(true);
        a.setDuration(0.8);
        a
    } else {
        layer.setAnchorPoint(NSPoint::new(0.5, 0.5));
        layer.setPosition(NSPoint::new(
            frame.origin.x + frame.size.width / 2.0,
            frame.origin.y + frame.size.height / 2.0,
        ));
        let a = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str(
            "transform.rotation.z",
        )));
        // SAFETY: NSNumber values for a rotation animation; negative turns clockwise.
        unsafe {
            a.setFromValue(Some(&NSNumber::new_f64(0.0)));
            a.setToValue(Some(&NSNumber::new_f64(-std::f64::consts::TAU)));
        }
        a.setDuration(0.9);
        a
    };
    anim.setRepeatCount(f32::INFINITY);
    layer.addAnimation_forKey(&anim, Some(&key));
}
