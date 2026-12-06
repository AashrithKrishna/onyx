//! Applies the `layout.*` settings to every window when one changes (the window applies them at
//! launch itself, in `Browser::open`).

use crate::context::AppContext;
use crate::features::Feature;
use crate::features::window::windows;

pub struct Layout;

pub static FEATURE: Layout = Layout;

impl Feature for Layout {
    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        let Some(key) = action.strip_prefix("settings.changed:") else {
            return false;
        };
        if matches!(
            key,
            "layout.mode"
                | "layout.sidebar_right"
                | "layout.sidebar_width"
                | "layout.content_gap"
                | "layout.sidebar_draggable"
                | "layout.grey_inactive_windows"
                | "ui.window_vibrancy"
                | "ui.window_material"
        ) {
            for b in windows() {
                b.apply_layout(&cx.settings.borrow());
            }
        }
        if matches!(
            key,
            "layout.show_new_tab_button"
                | "layout.show_clear_tabs_button"
                | "layout.show_scroll_to_selected_button"
        ) {
            for b in windows() {
                b.sidebar.reload();
            }
        }
        false
    }
}
