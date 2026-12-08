//! The reload button's loading cue: its arrow turns while the shown page loads (or, with Reduce
//! Motion on, its opacity pulses gently), and it rests again when loading ends.

use objc2::rc::Retained;
use objc2_app_kit::{NSButton, NSWorkspace};
use objc2_foundation::{NSArray, NSNumber, NSString, NSValue};
use objc2_quartz_core::{
    CAAnimation, CABasicAnimation, CAKeyframeAnimation, CAMediaTiming, CATransform3D,
};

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
    if !on {
        layer.removeAnimationForKey(&key);
        return;
    }
    let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    let anim: Retained<CAAnimation> = if reduce {
        let a = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("opacity")));
        // SAFETY: NSNumber values for an opacity animation.
        unsafe {
            a.setFromValue(Some(&NSNumber::new_f64(1.0)));
            a.setToValue(Some(&NSNumber::new_f64(0.35)));
        }
        a.setAutoreverses(true);
        a.setDuration(0.8);
        Retained::into_super(Retained::into_super(a))
    } else {
        // Turn about the middle by moving there inside the transform: AppKit owns the layer's
        // anchor and position and resets them on every layout, which made the arrow wobble.
        let b = layer.bounds();
        let (cx, cy) = (b.size.width / 2.0, b.size.height / 2.0);
        let values: Vec<Retained<NSValue>> = (0..=8)
            .map(|i| {
                let angle = -std::f64::consts::TAU * f64::from(i) / 8.0;
                let t: CATransform3D = CATransform3D::new_translation(cx, cy, 0.0)
                    .rotate(angle, 0.0, 0.0, 1.0)
                    .translate(-cx, -cy, 0.0);
                // SAFETY: NSValue boxes a CATransform3D (QuartzCore's NSValue category).
                unsafe { objc2::msg_send![objc2::class!(NSValue), valueWithCATransform3D: t] }
            })
            .collect();
        let a = CAKeyframeAnimation::animationWithKeyPath(Some(&NSString::from_str("transform")));
        let array = NSArray::from_retained_slice(&values);
        // SAFETY: an array of NSValue-wrapped transforms for a transform animation.
        // SAFETY: an NSArray of NSValue is an NSArray of objects.
        let array: Retained<NSArray> = unsafe { Retained::cast_unchecked(array) };
        // SAFETY: an array of NSValue-wrapped transforms for a transform animation.
        unsafe { a.setValues(Some(&array)) };
        a.setDuration(0.9);
        Retained::into_super(Retained::into_super(a))
    };
    anim.setRepeatCount(f32::INFINITY);
    layer.addAnimation_forKey(&anim, Some(&key));
}
