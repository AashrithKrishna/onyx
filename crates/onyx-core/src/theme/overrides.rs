//! The optional overrides on top of a theme's gradient. Every field is `None` for "Auto", which
//! derives the value from the gradient exactly as before. Pure; the app applies them.

use serde::{Deserialize, Serialize};

use super::Rgb;

pub const RADIUS_MAX: f64 = 24.0;
pub const ROW_HEIGHT_MIN: f64 = 24.0;
pub const ROW_HEIGHT_MAX: f64 = 56.0;
pub const BLUR_MAX: f64 = 40.0;
pub const DIM_MAX: f64 = 0.8;
/// The sidebar row height before any override, in points.
pub const BASE_ROW_HEIGHT: f64 = 38.0;
/// The corner radius of the page and rows before any override.
pub const BASE_RADIUS: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    Comfortable,
    Spacious,
}

impl Density {
    pub fn factor(self) -> f64 {
        match self {
            Density::Compact => 0.85,
            Density::Comfortable => 1.0,
            Density::Spacious => 1.15,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    Cover,
    Contain,
    Stretch,
    Center,
}

/// A background image: `image` names a file (in the theme package, or in the app's image
/// store once imported).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Background {
    pub image: String,
    #[serde(default = "default_fit")]
    pub fit: Fit,
    #[serde(default)]
    pub blur: f64,
    #[serde(default)]
    pub dim: f64,
}

fn default_fit() -> Fit {
    Fit::Cover
}

impl Background {
    pub fn clamped(mut self) -> Background {
        self.blur = if self.blur.is_finite() {
            self.blur.clamp(0.0, BLUR_MAX)
        } else {
            0.0
        };
        self.dim = if self.dim.is_finite() {
            self.dim.clamp(0.0, DIM_MAX)
        } else {
            0.0
        };
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides {
    pub accent: Option<Rgb>,
    pub sidebar_tint: Option<Rgb>,
    /// 0–1: how strongly the tint covers the sidebar.
    pub sidebar_opacity: Option<f64>,
    pub text_primary: Option<Rgb>,
    pub text_secondary: Option<Rgb>,
    pub selected_row: Option<Rgb>,
    pub hover_row: Option<Rgb>,
    pub corner_radius: Option<f64>,
    pub row_height: Option<f64>,
    pub density: Option<Density>,
    /// A font family name (bundled or installed).
    pub font: Option<String>,
    pub background: Option<Background>,
}

impl Overrides {
    pub fn is_auto(&self) -> bool {
        *self == Overrides::default()
    }

    /// Row height in points: the override (or 38) scaled by density, kept 24–56.
    pub fn effective_row_height(&self) -> f64 {
        let base = self.row_height.unwrap_or(BASE_ROW_HEIGHT);
        let f = self.density.map_or(1.0, Density::factor);
        (base * f).round().clamp(ROW_HEIGHT_MIN, ROW_HEIGHT_MAX)
    }

    pub fn effective_radius(&self) -> f64 {
        self.corner_radius
            .unwrap_or(BASE_RADIUS)
            .clamp(0.0, RADIUS_MAX)
    }
}

/// The wire shape, flat in the theme's JSON. Invalid values read as "Auto" here; the strict
/// check for `.onyxtheme` files lives in `package`.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OverridesWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_tint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_opacity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_primary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_secondary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_row: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hover_row: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    corner_radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    row_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    density: Option<Density>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    background: Option<Background>,
}

fn num(v: Option<f64>, lo: f64, hi: f64) -> Option<f64> {
    v.filter(|x| x.is_finite()).map(|x| x.clamp(lo, hi))
}

impl From<OverridesWire> for Overrides {
    fn from(w: OverridesWire) -> Overrides {
        let c = |s: Option<String>| s.as_deref().and_then(|s| Rgb::from_hex(s.trim()));
        Overrides {
            accent: c(w.accent),
            sidebar_tint: c(w.sidebar_tint),
            sidebar_opacity: num(w.sidebar_opacity, 0.0, 1.0),
            text_primary: c(w.text_primary),
            text_secondary: c(w.text_secondary),
            selected_row: c(w.selected_row),
            hover_row: c(w.hover_row),
            corner_radius: num(w.corner_radius, 0.0, RADIUS_MAX),
            row_height: num(w.row_height, ROW_HEIGHT_MIN, ROW_HEIGHT_MAX),
            density: w.density,
            font: w
                .font
                .and_then(|f| match crate::fonts::FontChoice::parse(&f) {
                    crate::fonts::FontChoice::Family(f) => Some(f),
                    _ => None,
                }),
            background: w
                .background
                .filter(|b| !b.image.is_empty() && safe_file_name(&b.image))
                .map(Background::clamped),
        }
    }
}

impl From<&Overrides> for OverridesWire {
    fn from(o: &Overrides) -> OverridesWire {
        let h = |c: Option<Rgb>| c.map(|c| c.hex());
        OverridesWire {
            accent: h(o.accent),
            sidebar_tint: h(o.sidebar_tint),
            sidebar_opacity: o.sidebar_opacity,
            text_primary: h(o.text_primary),
            text_secondary: h(o.text_secondary),
            selected_row: h(o.selected_row),
            hover_row: h(o.hover_row),
            corner_radius: o.corner_radius,
            row_height: o.row_height,
            density: o.density,
            font: o.font.clone(),
            background: o.background.clone(),
        }
    }
}

/// A plain file name: no folders, no `..`, no scheme, only PNG, JPEG or HEIC by extension.
pub fn safe_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 128
        && !name.contains(['/', '\\', ':', '\0'])
        && !name.starts_with('.')
        && !name.contains("..")
        && [".png", ".jpg", ".jpeg", ".heic"]
            .iter()
            .any(|e| lower.ends_with(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_is_the_default() {
        assert!(Overrides::default().is_auto());
        assert_eq!(Overrides::default().effective_row_height(), 38.0);
        assert_eq!(Overrides::default().effective_radius(), 10.0);
    }

    #[test]
    fn density_scales_the_row_and_the_result_is_kept_in_range() {
        let o = |h, d| Overrides {
            row_height: h,
            density: d,
            ..Overrides::default()
        };
        assert_eq!(o(None, Some(Density::Compact)).effective_row_height(), 32.0);
        assert_eq!(
            o(None, Some(Density::Spacious)).effective_row_height(),
            44.0
        );
        assert_eq!(
            o(Some(56.0), Some(Density::Spacious)).effective_row_height(),
            56.0
        );
        assert_eq!(
            o(Some(24.0), Some(Density::Compact)).effective_row_height(),
            24.0
        );
        assert_eq!(o(Some(40.0), None).effective_row_height(), 40.0);
    }

    #[test]
    fn file_names_are_plain_images() {
        for ok in ["background.png", "a.JPG", "x.heic", "my pic.jpeg"] {
            assert!(safe_file_name(ok), "{ok}");
        }
        for bad in [
            "",
            "../a.png",
            "a/b.png",
            "a\\b.png",
            "http://x/a.png",
            "a.svg",
            "a.png.exe",
            ".png",
            "a..png",
            "c:a.png",
        ] {
            assert!(!safe_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn wire_clamps_and_drops_bad_values() {
        let w: OverridesWire = serde_json::from_str(
            r##"{"accent":"#2a9d8f","textPrimary":"nope","cornerRadius":99,"rowHeight":1,"font":"  Inter ","background":{"image":"../x.png"},"sidebarOpacity":3}"##,
        )
        .unwrap();
        let o = Overrides::from(w);
        assert_eq!(o.accent.unwrap().hex(), "#2A9D8F");
        assert_eq!(o.text_primary, None);
        assert_eq!(o.corner_radius, Some(24.0));
        assert_eq!(o.row_height, Some(24.0));
        assert_eq!(o.font.as_deref(), Some("Inter"));
        assert_eq!(o.background, None);
        assert_eq!(o.sidebar_opacity, Some(1.0));
    }
}
