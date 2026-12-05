//! The Layout settings that move the window's parts. Today: the sidebar's width.

use dispatch2::DispatchQueue;

use crate::context::AppContext;
use crate::features::Feature;
use crate::features::window::for_context;

pub struct Layout;

pub static FEATURE: Layout = Layout;

const KEY: &str = "layout.sidebar_width";

/// The saved width in points, kept inside the allowed range; `None` when the setting was never set.
pub(crate) fn width_from(value: Option<f64>) -> Option<f64> {
    value.map(onyx_core::layout::clamp_width)
}

/// `changed`: the setting was just edited, so apply it even if it equals the default.
fn apply(cx: &AppContext, changed: bool) {
    let (set, value) = {
        let s = cx.settings.borrow();
        (s.is_set(KEY), s.value_json(KEY).and_then(|v| v.as_f64()))
    };
    let Some(width) = width_from(value).filter(|_| set || changed) else {
        return;
    };
    if let Some(b) = for_context(cx) {
        b.split.splitView().setPosition_ofDividerAtIndex(width, 0);
    }
}

impl Feature for Layout {
    fn install(&self, _cx: &AppContext) {
        // After the window's first layout, which sets the default width.
        DispatchQueue::main().exec_async(|| {
            if let Some(cx) = crate::context::context() {
                apply(&cx, false);
            }
        });
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action == format!("settings.changed:{KEY}") {
            apply(cx, true);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_is_clamped_and_absent_stays_absent() {
        assert_eq!(width_from(None), None);
        assert_eq!(width_from(Some(260.0)), Some(260.0));
        let lo = width_from(Some(10.0)).unwrap();
        let hi = width_from(Some(5000.0)).unwrap();
        assert!(lo > 10.0 && hi < 5000.0, "{lo} {hi}");
    }
}
