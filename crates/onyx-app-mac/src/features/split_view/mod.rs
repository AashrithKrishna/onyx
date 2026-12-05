//! Step 9: split view, Peek and compact mode.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-9.md`.
//!
//! One sub-folder per part; this file holds the one `FEATURE` and forwards each hook.

pub mod compact;
pub mod link_router;
pub mod peek;
pub mod split;

use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSView};
use onyx_browser::Event;
use onyx_engine_webkit::WebKitPage;
use onyx_engine::PageView;
use onyx_core::shortcuts::{Action, Binding, Registry};
use onyx_settings::Registry as Settings;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::{Feature, MenuItem};

pub struct SplitView;

pub static FEATURE: SplitView = SplitView;

/// The default key equivalent of `action`, for a menu item.
fn menu_key(action: Action) -> (String, NSEventModifierFlags) {
    let defaults = Registry::defaults();
    let Some((_, b)) = defaults.bindings().iter().find(|(a, _)| *a == action) else {
        return (String::new(), NSEventModifierFlags::empty());
    };
    let Binding {
        key,
        cmd,
        opt,
        ctrl,
        shift,
    } = *b;
    let mut mask = NSEventModifierFlags::empty();
    for (on, flag) in [
        (cmd, NSEventModifierFlags::Command),
        (opt, NSEventModifierFlags::Option),
        (ctrl, NSEventModifierFlags::Control),
        (shift, NSEventModifierFlags::Shift),
    ] {
        if on {
            mask |= flag;
        }
    }
    (key.to_string(), mask)
}

impl Feature for SplitView {
    fn register_settings(&self, settings: &mut Settings) {
        split::register_settings(settings);
        link_router::register_settings(settings);
        compact::register_settings(settings);
    }

    fn install(&self, cx: &AppContext) {
        link_router::install();
        compact::install(cx);
    }

    fn overlays(&self, cx: &AppContext) -> Vec<Retained<NSView>> {
        peek::overlay(cx).into_iter().collect()
    }

    fn page_created(&self, cx: &AppContext, tab: Uuid, page: &WebKitPage) {
        page.set_link_router(link_router::router_for(cx, tab));
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        let mut items = split::menu_items();
        items.extend(compact::menu_items());
        items
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        split::on_action(cx, action) || compact::on_action(cx, action)
    }

    fn on_event(&self, cx: &AppContext, event: &NSEvent) -> bool {
        if peek::on_event(cx, event) {
            return true;
        }
        split::on_event(cx, event);
        compact::on_event(cx, event);
        false
    }

    fn page_content(&self, cx: &AppContext, tab: Uuid) -> Option<Retained<NSView>> {
        split::page_content(cx, tab)
    }

    fn sidebar_row_badge(&self, cx: &AppContext, tab: Uuid) -> Option<(&'static str, String)> {
        split::sidebar_row_badge(cx, tab)
    }

    fn on_sidebar_click(&self, cx: &AppContext, tab: Uuid, m: NSEventModifierFlags) -> bool {
        split::on_sidebar_click(cx, tab, m)
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &onyx_engine::PageEvent) {
        split::on_page_event(cx, tab, event);
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        split::on_controller_event(cx, event);
        compact::on_controller_event(cx, event);
    }
}
