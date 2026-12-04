//! The `fonts`, `icons` and `layout` blocks of a `.theme` file (reserved by step 5a). Read
//! leniently: a block of the wrong type is dropped, a bad field inside one takes its default.

use serde_json::{Map, Value, json};

use crate::app_icon;
use crate::fonts::{FontChoice, clamp_scale};
use crate::layout::{LayoutMode, clamp_width};
use crate::theme::file::ThemeFile;

/// A block larger than this (as JSON) is dropped.
const MAX_BLOCK: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct ThemeFonts {
    pub ui: String,
    pub tab_titles: String,
    pub url_bar: String,
    pub headings: String,
    pub scale: f32,
    pub web_standard: String,
    pub web_serif: String,
    pub web_sans: String,
    pub web_fixed: String,
}

impl Default for ThemeFonts {
    fn default() -> Self {
        Self {
            ui: "system".into(),
            tab_titles: "inherit".into(),
            url_bar: "inherit".into(),
            headings: "inherit".into(),
            scale: 1.0,
            web_standard: "system".into(),
            web_serif: "system".into(),
            web_sans: "system".into(),
            web_fixed: "system".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThemeIcon {
    /// An app icon finish slug.
    pub style: String,
    pub follow_space: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThemeLayout {
    pub sidebar_width: f64,
    pub sidebar_right: bool,
    /// A `layout.mode` value.
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThemeExtras {
    pub fonts: Option<ThemeFonts>,
    pub icons: Option<ThemeIcon>,
    pub layout: Option<ThemeLayout>,
}

impl ThemeExtras {
    pub fn is_empty(&self) -> bool {
        self.fonts.is_none() && self.icons.is_none() && self.layout.is_none()
    }
}

/// The block as an object, or `None` when it is missing, not an object or too large.
fn block(v: Option<&Value>) -> Option<&Map<String, Value>> {
    let o = v?.as_object()?;
    (serde_json::to_vec(o).ok()?.len() <= MAX_BLOCK).then_some(o)
}

fn font(o: &Map<String, Value>, k: &str, default: &str) -> String {
    o.get(k).and_then(Value::as_str).map_or_else(
        || default.to_string(),
        |s| FontChoice::parse(s).as_setting(),
    )
}

fn number(o: &Map<String, Value>, k: &str) -> Option<f64> {
    o.get(k).and_then(Value::as_f64).filter(|n| n.is_finite())
}

pub fn read(file: &ThemeFile) -> ThemeExtras {
    let d = ThemeFonts::default();
    let fonts = block(file.fonts.as_ref()).map(|o| ThemeFonts {
        ui: font(o, "ui", &d.ui),
        tab_titles: font(o, "tabTitles", &d.tab_titles),
        url_bar: font(o, "urlBar", &d.url_bar),
        headings: font(o, "headings", &d.headings),
        scale: clamp_scale(number(o, "scale").map_or(1.0, |n| n as f32)),
        web_standard: font(o, "webStandard", &d.web_standard),
        web_serif: font(o, "webSerif", &d.web_serif),
        web_sans: font(o, "webSans", &d.web_sans),
        web_fixed: font(o, "webFixed", &d.web_fixed),
    });
    let icons = block(file.icons.as_ref()).map(|o| ThemeIcon {
        style: app_icon::finish(o.get("style").and_then(Value::as_str).unwrap_or(""))
            .slug
            .to_string(),
        follow_space: o
            .get("followSpace")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    });
    let layout = block(file.layout.as_ref()).map(|o| ThemeLayout {
        sidebar_width: clamp_width(number(o, "sidebarWidth").unwrap_or(260.0)),
        sidebar_right: o
            .get("sidebarRight")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        mode: LayoutMode::from_setting(o.get("mode").and_then(Value::as_str).unwrap_or(""))
            .as_setting()
            .to_string(),
    });
    ThemeExtras {
        fonts,
        icons,
        layout,
    }
}

/// Replaces the three reserved blocks; every other field is untouched.
pub fn write(file: &mut ThemeFile, extras: &ThemeExtras) {
    file.fonts = extras.fonts.as_ref().map(|f| {
        json!({
            "ui": f.ui, "tabTitles": f.tab_titles, "urlBar": f.url_bar, "headings": f.headings,
            "scale": f.scale, "webStandard": f.web_standard, "webSerif": f.web_serif,
            "webSans": f.web_sans, "webFixed": f.web_fixed,
        })
    });
    file.icons = extras
        .icons
        .as_ref()
        .map(|i| json!({ "style": i.style, "followSpace": i.follow_space }));
    file.layout = extras.layout.as_ref().map(|l| {
        json!({ "sidebarWidth": l.sidebar_width, "sidebarRight": l.sidebar_right, "mode": l.mode })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::SpaceTheme;
    use crate::theme::file::MAX_THEME_FILE;

    fn file() -> ThemeFile {
        ThemeFile {
            format: 1,
            name: "Dusk".into(),
            gradient: SpaceTheme::default(),
            radius: Some(8.0),
            content_gap: Some(4.0),
            fonts: None,
            icons: None,
            layout: None,
        }
    }

    fn full() -> ThemeExtras {
        ThemeExtras {
            fonts: Some(ThemeFonts {
                ui: "Inter".into(),
                scale: 1.2,
                web_serif: "Literata".into(),
                ..Default::default()
            }),
            icons: Some(ThemeIcon {
                style: "gold-navy".into(),
                follow_space: true,
            }),
            layout: Some(ThemeLayout {
                sidebar_width: 320.0,
                sidebar_right: true,
                mode: "only_sidebar".into(),
            }),
        }
    }

    #[test]
    fn round_trip_keeps_fonts_icon_and_layout() {
        let mut f = file();
        write(&mut f, &full());
        let back = ThemeFile::parse(&f.to_bytes()).unwrap();
        assert_eq!(read(&back), full());
    }

    #[test]
    fn missing_blocks_are_none_and_gradient_untouched() {
        let f = file();
        assert!(read(&f).is_empty());
        assert_eq!(f.gradient, SpaceTheme::default());
    }

    #[test]
    fn wrong_typed_block_is_none_not_error() {
        let mut f = file();
        f.fonts = Some(json!("x"));
        f.icons = Some(json!(5));
        f.layout = Some(json!([1, 2]));
        assert!(read(&f).is_empty());
    }

    #[test]
    fn control_chars_and_long_names_are_cleaned() {
        let mut f = file();
        f.fonts = Some(json!({ "ui": "x".repeat(10_000), "urlBar": "In\u{1}ter" }));
        // 10 000 characters is over the block cap, so the block is dropped whole.
        assert!(read(&f).fonts.is_none());
        f.fonts = Some(json!({ "ui": "y".repeat(500), "urlBar": "In\u{1}ter" }));
        let fonts = read(&f).fonts.unwrap();
        assert_eq!(fonts.ui.chars().count(), 64);
        assert_eq!(fonts.url_bar, "Inter");
    }

    #[test]
    fn nan_and_out_of_range_numbers_are_clamped_or_dropped() {
        let mut f = file();
        f.fonts = Some(json!({ "scale": 99 }));
        f.layout = Some(json!({ "sidebarWidth": 5, "mode": 3 }));
        let e = read(&f);
        assert_eq!(e.fonts.unwrap().scale, 1.4);
        let l = e.layout.unwrap();
        assert_eq!(l.sidebar_width, 180.0);
        assert_eq!(l.mode, "sidebar_toolbar");
        f.fonts = Some(json!({ "scale": "big" }));
        assert_eq!(read(&f).fonts.unwrap().scale, 1.0);
    }

    #[test]
    fn unknown_icon_style_takes_default_style_but_keeps_other_fields() {
        let mut f = file();
        f.icons = Some(json!({ "style": "rainbow", "followSpace": true }));
        let i = read(&f).icons.unwrap();
        assert_eq!(i.style, "gold-onyx");
        assert!(i.follow_space);
    }

    #[test]
    fn write_replaces_only_reserved_blocks() {
        let mut f = file();
        let before = f.clone();
        write(&mut f, &full());
        assert_eq!(
            (&f.name, &f.gradient, f.radius, f.content_gap),
            (
                &before.name,
                &before.gradient,
                before.radius,
                before.content_gap
            )
        );
        write(&mut f, &ThemeExtras::default());
        assert_eq!(f, before);
    }

    #[test]
    fn hostile_deep_nesting_in_layout_block_is_none() {
        let mut v = json!(1);
        for _ in 0..1000 {
            v = Value::Array(vec![v]);
        }
        let mut f = file();
        f.layout = Some(v);
        assert!(read(&f).layout.is_none());
    }

    #[test]
    fn exported_file_stays_under_64_kb_with_defaults() {
        let mut f = file();
        write(
            &mut f,
            &ThemeExtras {
                fonts: Some(ThemeFonts::default()),
                ..full()
            },
        );
        assert!(f.to_bytes().len() < MAX_THEME_FILE);
    }
}
