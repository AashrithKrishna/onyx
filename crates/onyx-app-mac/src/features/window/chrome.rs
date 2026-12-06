//! Settings that restyle the window's chrome: the gap around the page, the window blur
//! (`ui.window_vibrancy`, `ui.window_material`), greying a window that is not in front, and the
//! haptic taps' off switch.

use objc2::rc::Retained;
use objc2_app_kit::{NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView};
use onyx_settings::Registry;

use super::{Browser, layout::DragObserver, look};

/// Alpha of the sidebar while its window is not the front one.
const INACTIVE_ALPHA: f64 = 0.55;

fn flag(s: &Registry, key: &str, default: bool) -> bool {
    s.value_json(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

/// The blur material a `ui.window_material` value names.
pub(crate) fn material(name: &str) -> NSVisualEffectMaterial {
    match name {
        "under_window" => NSVisualEffectMaterial::UnderWindowBackground,
        "hud" => NSVisualEffectMaterial::HUDWindow,
        _ => NSVisualEffectMaterial::Sidebar,
    }
}

/// Whether haptic taps are on (`ui.haptics`).
pub(crate) fn haptics_on() -> bool {
    crate::context::context().is_none_or(|cx| flag(&cx.settings.borrow(), "ui.haptics", true))
}

/// One alignment tap on the trackpad, unless the user turned haptics off.
pub(crate) fn haptic() {
    use objc2_app_kit::{
        NSHapticFeedbackManager, NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime,
        NSHapticFeedbackPerformer,
    };
    if !haptics_on() {
        return;
    }
    NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
        NSHapticFeedbackPattern::Alignment,
        NSHapticFeedbackPerformanceTime::Now,
    );
}

impl Browser {
    /// The window root: the blur view behind the space gradient.
    pub(crate) fn root_effect(&self) -> Option<Retained<NSVisualEffectView>> {
        let v = self.window.contentView()?;
        Retained::downcast::<NSVisualEffectView>(v).ok()
    }

    /// Applies the gap, blur and greying settings.
    pub(crate) fn apply_chrome(&self, s: &Registry) {
        let gap = s
            .value_json("layout.content_gap")
            .and_then(|v| v.as_f64())
            .unwrap_or(look::GAP);
        if (look::gap() - gap).abs() > f64::EPSILON {
            look::set_gap(gap);
            self.split.splitView().adjustSubviews();
        }
        if let Some(root) = self.root_effect() {
            root.setState(if flag(s, "ui.window_vibrancy", true) {
                NSVisualEffectState::Active
            } else {
                NSVisualEffectState::Inactive
            });
            let name = s
                .value_json("ui.window_material")
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            root.setMaterial(material(&name));
        }
        self.sync_active_look(flag(s, "layout.grey_inactive_windows", true));
    }

    /// Greys the sidebar while the window is not in front (and `grey` is on).
    pub(crate) fn sync_active_look(&self, grey: bool) {
        let dim = grey && self.window.isVisible() && !self.window.isKeyWindow();
        self.sidebar
            .view()
            .setAlphaValue(if dim { INACTIVE_ALPHA } else { 1.0 });
    }

    /// The sidebar's current alpha, for the self-test.
    pub(crate) fn sidebar_alpha(&self) -> f64 {
        self.sidebar.view().alphaValue()
    }

    /// Re-greys on every change of which window is in front.
    pub(crate) fn watch_active(&self) {
        use objc2_app_kit::{NSWindowDidBecomeKeyNotification, NSWindowDidResignKeyNotification};
        let me = self.id;
        let block = block2::RcBlock::new(
            move |_n: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                if let (Some(b), Some(cx)) = (super::find(me), crate::context::context()) {
                    let grey = flag(&cx.settings.borrow(), "layout.grey_inactive_windows", true);
                    b.sync_active_look(grey);
                }
            },
        );
        // SAFETY: immutable extern statics.
        let names = unsafe {
            [
                NSWindowDidBecomeKeyNotification,
                NSWindowDidResignKeyNotification,
            ]
        };
        for name in names {
            // SAFETY: the block is retained by the centre until the
            // `DragObserver` (dropped with this window) removes the observer.
            let observer = unsafe {
                objc2_foundation::NSNotificationCenter::defaultCenter()
                    .addObserverForName_object_queue_usingBlock(
                        Some(name),
                        Some(&self.window),
                        None,
                        &block,
                    )
            };
            self.top_row_observers
                .borrow_mut()
                .push(DragObserver::new(observer));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_names_map_and_unknown_is_sidebar() {
        assert_eq!(material("hud"), NSVisualEffectMaterial::HUDWindow);
        assert_eq!(
            material("under_window"),
            NSVisualEffectMaterial::UnderWindowBackground
        );
        assert_eq!(material("zzz"), NSVisualEffectMaterial::Sidebar);
    }
}
