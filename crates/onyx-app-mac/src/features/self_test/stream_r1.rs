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
