//! The flight animation: a file icon flies from where the download began to the indicator.
//! One layer in the page area, one animation, removed when it ends; it never takes a click.

/// The setting's range, in milliseconds.
pub const MIN_MS: u32 = 200;
pub const MAX_MS: u32 = 3000;

pub fn duration_ms(setting: u32) -> u32 {
    setting.clamp(MIN_MS, MAX_MS)
}

/// Whether to fly at all.
pub fn should_fly(animation_on: bool, reduce_motion: bool) -> bool {
    animation_on && !reduce_motion
}

/// Whether the indicator pulses once instead (off, but motion is allowed).
pub fn should_pulse(animation_on: bool, reduce_motion: bool) -> bool {
    !animation_on && !reduce_motion
}

/// Three points of the path: the start, a point above the middle (the small arc), the end.
pub fn arc(from: (f64, f64), to: (f64, f64)) -> [(f64, f64); 3] {
    let lift = ((to.0 - from.0).hypot(to.1 - from.1) * 0.15).clamp(12.0, 60.0);
    [from, ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0 + lift), to]
}

// MARK: - The layer

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSImage, NSView};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSValue};
use objc2_quartz_core::{
    CAAnimation, CAAnimationGroup, CABasicAnimation, CAKeyframeAnimation, CALayer, CAMediaTimingFunction,
    CAMediaTiming, CATransaction, kCAMediaTimingFunctionEaseOut,
};

fn into_animation(a: Retained<objc2_quartz_core::CAPropertyAnimation>) -> Retained<CAAnimation> {
    Retained::into_super(a)
}

/// Flies a file icon across `content` from `from` to `to` (points in `content`'s coordinates).
pub fn fly(content: &NSView, from: (f64, f64), to: (f64, f64), setting_ms: u32) {
    content.setWantsLayer(true);
    let Some(root) = content.layer() else { return };
    let Some(icon) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("doc.fill"),
        None,
    ) else {
        return;
    };
    let layer = CALayer::new();
    layer.setBounds(NSRect::new(NSPoint::ZERO, NSSize::new(32.0, 32.0)));
    // SAFETY: an NSImage is valid layer contents on macOS.
    unsafe { layer.setContents(Some(&*icon as &AnyObject)) };
    layer.setPosition(NSPoint::new(to.0, to.1));
    layer.setOpacity(0.0);
    root.addSublayer(&layer);

    let secs = f64::from(duration_ms(setting_ms)) / 1000.0;
    let ease = CAMediaTimingFunction::functionWithName(
        // SAFETY: an immutable extern static.
        unsafe { kCAMediaTimingFunctionEaseOut },
    );
    let points: Vec<Retained<NSValue>> = arc(from, to)
        .iter()
        // SAFETY: a plain value constructor.
        .map(|p| unsafe { NSValue::valueWithPoint(NSPoint::new(p.0, p.1)) })
        .collect();
    let objects: Vec<Retained<AnyObject>> = points.into_iter().map(Retained::into_super).map(Retained::into_super).collect();
    let path = CAKeyframeAnimation::animationWithKeyPath(Some(&NSString::from_str("position")));
    // SAFETY: the values are NSValue points, which a position animation takes.
    unsafe { path.setValues(Some(&NSArray::from_retained_slice(&objects))) };
    let fade = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("opacity")));
    // SAFETY: NSNumber values for an opacity animation.
    unsafe {
        fade.setFromValue(Some(&objc2_foundation::NSNumber::new_f64(1.0)));
        fade.setToValue(Some(&objc2_foundation::NSNumber::new_f64(0.2)));
    }
    let group = CAAnimationGroup::animation();
    group.setDuration(secs);
    group.setTimingFunction(Some(&ease));
    group.setAnimations(Some(&NSArray::from_retained_slice(&[
            into_animation(Retained::into_super(path)),
            into_animation(Retained::into_super(fade)),
    ])));
    let gone = layer.clone();
    CATransaction::begin();
    let done = block2::RcBlock::new(move || gone.removeFromSuperlayer());
    // SAFETY: the block is retained by Core Animation until the transaction completes.
    unsafe { CATransaction::setCompletionBlock(Some(&done)) };
    layer.addAnimation_forKey(&group, Some(&NSString::from_str("onyx.flight")));
    CATransaction::commit();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flight_skipped_when_setting_off_or_reduce_motion() {
        assert!(should_fly(true, false));
        assert!(!should_fly(false, false));
        assert!(!should_fly(true, true));
        assert!(should_pulse(false, false));
        assert!(!should_pulse(false, true), "Reduce Motion: no pulse either");
        assert!(!should_pulse(true, false));
    }

    #[test]
    fn flight_duration_clamped_200_to_3000() {
        assert_eq!(duration_ms(0), 200);
        assert_eq!(duration_ms(1000), 1000);
        assert_eq!(duration_ms(99_999), 3000);
    }

    #[test]
    fn the_arc_rises_above_the_straight_line_a_little() {
        let [a, mid, b] = arc((0.0, 0.0), (100.0, 0.0));
        assert_eq!((a, b), ((0.0, 0.0), (100.0, 0.0)));
        assert_eq!(mid.0, 50.0);
        assert!((12.0..=60.0).contains(&mid.1));
    }
}
