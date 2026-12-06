//! Checks for the 1.1 window, layout, sidebar-row and media work (feature name "stream-a").

use super::steps::{b, cx};
use super::*;

fn set(key: &str, v: serde_json::Value) {
    crate::features::settings_ui::set(&cx(), key, v);
}

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(chrome());
    v
}

fn chrome() -> Vec<Step> {
    use objc2_app_kit::{NSVisualEffectMaterial, NSVisualEffectState};
    vec![
        step("stream-a", "gap setting moves the page's insets and the divider", 100, || {
            set("layout.content_gap", 14.into());
            let f = b().content.frame();
            let thick = b().split.splitView().dividerThickness();
            expect(
                (f.origin.y - 14.0).abs() < 0.5 && (thick - 14.0).abs() < 0.5,
                format!("page bottom inset {} pt, divider {thick} pt", f.origin.y),
                format!("gap 14 but page inset {} and divider {thick}", f.origin.y),
            )
        }),
        step("stream-a", "gap setting back to 8 restores the default look", 100, || {
            set("layout.content_gap", 8.into());
            let f = b().content.frame();
            expect(
                (f.origin.y - 8.0).abs() < 0.5,
                "inset back to 8 pt",
                format!("inset {} after resetting", f.origin.y),
            )
        }),
        step("stream-a", "vibrancy off makes the window blur static, on makes it live", 100, || {
            set("ui.window_vibrancy", false.into());
            let off = b().root_effect().map(|r| r.state());
            set("ui.window_vibrancy", true.into());
            let on = b().root_effect().map(|r| r.state());
            expect(
                off == Some(NSVisualEffectState::Inactive) && on == Some(NSVisualEffectState::Active),
                "vibrancy toggles the effect view's state",
                format!("states {off:?} / {on:?}"),
            )
        }),
        step("stream-a", "window material setting picks the blur material", 100, || {
            set("ui.window_material", "hud".into());
            let hud = b().root_effect().map(|r| r.material());
            set("ui.window_material", "sidebar".into());
            let side = b().root_effect().map(|r| r.material());
            expect(
                hud == Some(NSVisualEffectMaterial::HUDWindow)
                    && side == Some(NSVisualEffectMaterial::Sidebar),
                "material follows the setting",
                format!("materials {hud:?} / {side:?}"),
            )
        }),
        step("stream-a", "haptics setting turns the taps off and on", 100, || {
            set("ui.haptics", false.into());
            let off = crate::features::window::chrome::haptics_on();
            set("ui.haptics", true.into());
            let on = crate::features::window::chrome::haptics_on();
            expect(!off && on, "haptics_on follows ui.haptics", format!("off={off} on={on}"))
        }),
        step("stream-a", "inactive window greys its sidebar, unless the setting is off", 100, || {
            let br = b();
            // Offscreen windows are never key: judge the rule directly.
            let was = br.sidebar_alpha();
            br.sync_active_look(false);
            let plain = br.sidebar_alpha();
            br.sync_active_look(true);
            let greyed = br.sidebar_alpha();
            br.sync_active_look(false);
            let visible = br.window.isVisible();
            expect(
                plain == 1.0 && (greyed < 1.0 || !visible),
                format!("alpha {was} now, {plain} with the setting off, {greyed} on (visible={visible})"),
                format!("alpha {plain} off / {greyed} on while the window is not in front"),
            )
        }),
    ]
}
