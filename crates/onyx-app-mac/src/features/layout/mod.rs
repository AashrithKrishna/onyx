//! Applies the `layout.*` settings to every window when one changes (the window applies them at
//! launch itself, in `Browser::open`).

pub(crate) mod hover;
pub(crate) mod tab_status;

use crate::context::AppContext;
use onyx_engine::PageEvent;
use uuid::Uuid;
use crate::features::Feature;
use crate::features::window::windows;

pub struct Layout;

pub static FEATURE: Layout = Layout;

impl Feature for Layout {
    fn install(&self, cx: &AppContext) {
        tab_status::start_polling();
        hover::install(cx);
    }

    fn on_event(&self, cx: &AppContext, event: &objc2_app_kit::NSEvent) -> bool {
        hover::on_event(cx, event)
    }

    fn on_page_event(&self, _cx: &AppContext, tab: Uuid, event: &PageEvent) {
        tab_status::page_event(tab, event);
    }

    fn on_tab_closed(&self, _cx: &AppContext, tab: Uuid) {
        tab_status::tab_closed(tab);
    }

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

/// The saved layout mode.
pub(crate) fn mode_of(settings: &onyx_settings::Registry) -> onyx_core::layout::LayoutMode {
    crate::features::window::layout::read(settings).mode
}
