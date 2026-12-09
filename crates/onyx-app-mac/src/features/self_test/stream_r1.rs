//! Checks for the 1.2.7 customisation settings (feature name "r1custom").

use super::steps::{b, cx};
use super::*;
use crate::features::window::theme_look::look;

const F: &str = "r1custom";

fn set(key: &str, v: serde_json::Value) {
    crate::features::settings_ui::set(&cx(), key, v);
}

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(appearance());
    v.extend(customize_panel());
    v.extend(everyday());
    v.extend(visual());
    v
}

fn appearance() -> Vec<Step> {
    vec![
        step(F, "tab density changes the row height", 100, || {
            set("layout.tab_density", "default".into());
            let d = look().row_height;
            set("layout.tab_density", "compact".into());
            let c = look().row_height;
            set("layout.tab_density", "roomy".into());
            let r = look().row_height;
            set("layout.tab_density", "default".into());
            expect(c < d && d < r, format!("compact {c} < default {d} < roomy {r}"), format!("{c} / {d} / {r}"))
        }),
        step(F, "accent colour reaches the look and system resets it", 100, || {
            set("ui.accent", "teal".into());
            let on = look().accent.is_some() && look().accent_wash;
            set("ui.accent", "system".into());
            let off = look().accent.is_none();
            expect(on && off, "accent set then reset", format!("on {on} off {off}"))
        }),
        step(F, "full address shows the scheme and path", 100, || {
            let br = b();
            *br.current.borrow_mut() = url::Url::parse("https://www.example.com/a/b?q=1").ok();
            set("bar.show_full_url", true.into());
            let full = br.field.stringValue().to_string();
            set("bar.show_full_url", false.into());
            let short = br.field.stringValue().to_string();
            expect(
                full == "https://www.example.com/a/b?q=1" && !short.contains("https://"),
                format!("full {full:?}, short {short:?}"),
                format!("full {full:?}, short {short:?}"),
            )
        }),
    ]
}

/// A picture of the Customize panel's content on a window-coloured backing, in `appearance`.
fn panel_shot(name: &str, appearance: &str) {
    use objc2_app_kit::{NSAppearance, NSBox, NSBoxType, NSColor};
    use objc2_foundation::{NSPoint, NSRect, NSString};
    let br = b();
    let (view, _target) = crate::features::customize::build_content(&br);
    let size = view.frame().size;
    let backing = NSBox::new(cx().mtm);
    backing.setBoxType(NSBoxType::Custom);
    backing.setBorderWidth(0.0);
    backing.setFillColor(&NSColor::windowBackgroundColor());
    backing.setFrame(NSRect::new(NSPoint::ZERO, size));
    backing.setContentViewMargins(objc2_foundation::NSSize::new(0.0, 0.0));
    backing.setContentView(Some(&view));
    objc2_app_kit::NSAppearanceCustomization::setAppearance(&*backing, NSAppearance::appearanceNamed(&NSString::from_str(appearance)).as_deref());
    backing.layoutSubtreeIfNeeded();
    let dir = super::with(|r| r.dir.clone());
    super::snap::view(&backing, &dir.join(format!("{name}.png")));
}

fn customize_panel() -> Vec<Step> {
    vec![
        step(F, "customize panel builds and draws (light)", 100, || {
            set("ui.accent", "teal".into());
            panel_shot("customize-light", "NSAppearanceNameAqua");
            pass("picture taken")
        }),
        step(F, "customize panel draws (dark)", 100, || {
            panel_shot("customize-dark", "NSAppearanceNameDarkAqua");
            set("ui.accent", "system".into());
            pass("picture taken")
        }),
        step(F, "toolbar order and hidden buttons apply to the top row", 300, || {
            let br = b();
            set("layout.toolbar_hidden", serde_json::json!(["home"]));
            set("layout.toolbar_order", serde_json::json!(["customize", "share"]));
            br.sidebar.top_row().layoutSubtreeIfNeeded();
            let ids = br.sidebar.toolbar_ids();
            let editable: Vec<&str> = ids.iter().map(|(i, _)| *i).collect();
            let home_shown = ids.iter().find(|(i, _)| *i == "home").is_some_and(|(_, s)| *s);
            let first_two = editable.iter().take(2).copied().collect::<Vec<_>>();
            set("layout.toolbar_hidden", serde_json::json!(["home", "customize"]));
            set("layout.toolbar_order", serde_json::json!([]));
            expect(
                first_two == ["customize", "share"] && !home_shown,
                format!("row {editable:?}"),
                format!("row {editable:?}, home shown {home_shown}"),
            )
        }),
    ]
}

fn everyday() -> Vec<Step> {
    vec![
        step(F, "auto-play default reaches sites with no answer of their own", 100, || {
            use onyx_engine::Autoplay;
            let Some(shield) = crate::features::security::shield() else {
                return pass("no shield in this run");
            };
            set("privacy.autoplay_default", "never".into());
            let never = shield.perms.borrow().autoplay("anything.test");
            set("privacy.autoplay_default", "allow".into());
            let allow = shield.perms.borrow().autoplay("anything.test");
            expect(never == Autoplay::Never && allow == Autoplay::AllowAll, "default follows the setting", format!("{never:?} / {allow:?}"))
        }),
        step(F, "new tab button can sit below the tab list", 100, || {
            set("layout.new_tab_position", "bottom".into());
            let rows = b().sidebar.outline_keys();
            set("layout.new_tab_position", "top".into());
            let top = b().sidebar.outline_keys();
            let at = |r: &[String], k: &str| r.iter().position(|x| x == k);
            expect(
                at(&rows, "new-tab") > at(&rows, "tabs") && at(&top, "new-tab") < at(&top, "tabs"),
                "new tab after the tabs, then before them",
                format!("{rows:?} / {top:?}"),
            )
        }),
        step(F, "Websites page body builds", 100, || {
            let v = crate::features::settings_ui::websites::body(&cx());
            expect(v.fittingSize().height > 0.0, "body has content", "empty body")
        }),
    ]
}

fn visual() -> Vec<Step> {
    vec![
        step(F, "both layout: the sidebar is slim", 600, || {
            crate::features::import_tour::welcome::dismiss();
            set("layout.tabs", "both".into());
            let br = b();
            br.apply_layout(&cx().settings.borrow());
            if let Some(v) = br.window.contentView() {
                v.layoutSubtreeIfNeeded();
            }
            let w = br.sidebar_width();
            expect((w - onyx_core::layout::SIDEBAR_SLIM).abs() < 1.5, format!("sidebar {w} pt"), format!("sidebar {w} pt, wanted 72"))
        }),
        step(F, "picture: both layout, slim sidebar", 800, || {
            shot("r1-both-after");
            let row = b().sidebar.top_row();
            let win = |v: &objc2_app_kit::NSView| v.convertRect_toView(v.bounds(), None);
            let dump: Vec<String> = row
                .arrangedSubviews()
                .iter()
                .map(|v| {
                    let r = win(&v);
                    format!("{}x{}w{}{}", r.origin.x as i32, 0, r.size.width as i32, if v.isHidden() { "H" } else { "" })
                })
                .collect();
            pass(format!("taken; row {dump:?}"))
        }),
        step(F, "vertical layout brings the full sidebar back", 600, || {
            set("layout.tabs", "vertical".into());
            let br = b();
            br.apply_layout(&cx().settings.borrow());
            if let Some(v) = br.window.contentView() {
                v.layoutSubtreeIfNeeded();
            }
            let w = br.sidebar_width();
            expect(w > 150.0, format!("sidebar {w} pt"), format!("sidebar {w} pt"))
        }),
    ]
}
