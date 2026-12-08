//! Applies the `layout.*` settings to every window when one changes (the window applies them at
//! launch itself, in `Browser::open`).

pub(crate) mod hold_quit;
pub(crate) mod hover;
pub(crate) mod link_status;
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
        hold_quit::on_event(cx, event) || mouse_buttons(cx, event) || hover::on_event(cx, event)
    }

    fn overlays(&self, cx: &AppContext) -> Vec<objc2::rc::Retained<objc2_app_kit::NSView>> {
        link_status::overlay(cx).into_iter().collect()
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        tab_status::page_event(tab, event);
        link_status::page_event(cx, tab, event);
    }

    fn on_controller_event(&self, cx: &AppContext, event: &onyx_browser::Event) {
        if matches!(event, onyx_browser::Event::SelectionChanged(_))
            && let Some(b) = crate::features::window::for_context(cx)
        {
            link_status::hide(b.id);
        }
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
                | "layout.tabs"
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
        if key == "bar.show_full_url" {
            for b in windows() {
                if b.field.currentEditor().is_none() {
                    b.show_display();
                }
            }
        }
        if key == "layout.link_status_bar" {
            for b in windows() {
                link_status::hide(b.id);
            }
        }
        if matches!(
            key,
            "layout.show_new_tab_button"
                | "layout.new_tab_position"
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

/// `window.mouse_buttons`: the extra mouse buttons 4 and 5 go back and forward.
fn mouse_buttons(cx: &AppContext, event: &objc2_app_kit::NSEvent) -> bool {
    use objc2_app_kit::NSEventType;
    if event.r#type() != NSEventType::OtherMouseDown {
        return false;
    }
    let on = cx.settings.borrow().value_json("window.mouse_buttons").and_then(|v| v.as_bool()) != Some(false);
    let Some(b) = crate::features::window::for_context(cx) else { return false };
    let ours = event.window(cx.mtm).is_some_and(|w| w == b.window);
    if !on || !ours {
        return false;
    }
    // SAFETY: a click on our own button, on the main thread.
    unsafe {
        match event.buttonNumber() {
            3 => b.back.performClick(None),
            4 => b.forward.performClick(None),
            _ => return false,
        }
    }
    true
}
