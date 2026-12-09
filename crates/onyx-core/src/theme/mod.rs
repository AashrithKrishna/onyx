//! Space themes in Zen's model: up to three colour dots on a wheel, a harmony, an opacity, a
//! texture and a light/dark scheme. Pure; no platform code.
//!
//! Wire shape mirrors Zen's `getTheme` (`type`, `gradientColors`, `opacity`, `texture`,
//! `textureType`) plus Onyx's `harmony` and `scheme`. When `harmony` and `scheme` are both
//! absent the JSON is Zen's own and dot positions are pixels on its 364 px pad.

pub mod catalogue;
pub mod color;
pub mod contrast;
pub mod file;
pub mod gradient;
pub mod harmony;
pub mod nook;
pub mod overrides;
pub mod package;
pub mod presets;
pub mod schedule;
pub mod texture;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use color::Rgb;
use gradient::{DEFAULT_OPACITY, GRAIN_DEFAULT, MAX_DOTS};
use harmony::{PAD, initial_lightness, initial_position};
pub use overrides::Overrides;

/// A position on the picker's square, 0–1, origin top left.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Zen's dot `type`: none, `explicit-lightness`, `explicit-black-white`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DotKind {
    Wheel,
    ExplicitLightness,
    BlackWhite,
}

impl DotKind {
    fn wire(self) -> Option<&'static str> {
        match self {
            DotKind::Wheel => None,
            DotKind::ExplicitLightness => Some("explicit-lightness"),
            DotKind::BlackWhite => Some("explicit-black-white"),
        }
    }

    fn from_wire(s: Option<&str>) -> DotKind {
        match s {
            Some("explicit-lightness") => DotKind::ExplicitLightness,
            Some("explicit-black-white") => DotKind::BlackWhite,
            _ => DotKind::Wheel,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dot {
    pub rgb: Rgb,
    pub position: Point,
    pub primary: bool,
    /// 0–100, Zen's `lightness`.
    pub lightness: u8,
    pub kind: DotKind,
    /// A custom colour is painted exactly as picked.
    pub custom: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Harmony {
    Complementary,
    SingleAnalogous,
    SplitComplementary,
    Analogous,
    Triadic,
    Floating,
}

impl Harmony {
    /// Zen's `colorHarmonies` angles, in degrees.
    pub fn angles(&self) -> &'static [f64] {
        match self {
            Harmony::Complementary => &[180.0],
            Harmony::SingleAnalogous => &[310.0],
            Harmony::SplitComplementary => &[150.0, 210.0],
            Harmony::Analogous => &[50.0, 310.0],
            Harmony::Triadic => &[120.0, 240.0],
            Harmony::Floating => &[],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Harmony::Complementary => "complementary",
            Harmony::SingleAnalogous => "singleAnalogous",
            Harmony::SplitComplementary => "splitComplementary",
            Harmony::Analogous => "analogous",
            Harmony::Triadic => "triadic",
            Harmony::Floating => "floating",
        }
    }

    /// Zen writes the harmony per dot as `algorithm`; its presets say "float".
    fn from_name(s: &str) -> Option<Harmony> {
        Some(match s {
            "complementary" => Harmony::Complementary,
            "singleAnalogous" => Harmony::SingleAnalogous,
            "splitComplementary" => Harmony::SplitComplementary,
            "analogous" => Harmony::Analogous,
            "triadic" => Harmony::Triadic,
            "floating" | "float" => Harmony::Floating,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Texture {
    None,
    Grain,
    Sand,
    Denim,
    Tweed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Auto,
    Light,
    Dark,
}

/// Onyx's own dark variants (Zen's tag only ships their names). Used only when the resolved
/// theme is dark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DarkStyle {
    Default,
    Night,
    Colorful,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpaceTheme {
    pub dots: Vec<Dot>,
    pub harmony: Harmony,
    pub opacity: f64,
    /// Texture strength, 0–1 (Zen's `texture`).
    pub texture: f64,
    pub texture_kind: Texture,
    pub scheme: Scheme,
    /// Optional overrides; all `None` is "Auto".
    pub overrides: Overrides,
}

impl Default for SpaceTheme {
    fn default() -> Self {
        SpaceTheme {
            dots: Vec::new(),
            harmony: Harmony::Floating,
            opacity: DEFAULT_OPACITY,
            texture: GRAIN_DEFAULT,
            texture_kind: Texture::Grain,
            scheme: Scheme::Auto,
            overrides: Overrides::default(),
        }
    }
}

// MARK: - Wire

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DotWire {
    #[serde(default)]
    c: Value,
    #[serde(default)]
    is_custom: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    algorithm: Option<String>,
    #[serde(default)]
    is_primary: bool,
    #[serde(default)]
    lightness: Option<f64>,
    #[serde(default)]
    position: Option<Point>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    #[serde(rename = "type", default = "gradient_tag")]
    kind: String,
    #[serde(default)]
    gradient_colors: Vec<DotWire>,
    #[serde(default = "default_opacity")]
    opacity: f64,
    #[serde(default = "default_texture")]
    texture: f64,
    #[serde(default = "default_texture_kind")]
    texture_type: Texture,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harmony: Option<Harmony>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scheme: Option<Scheme>,
    #[serde(flatten)]
    overrides: overrides::OverridesWire,
}

fn gradient_tag() -> String {
    "gradient".into()
}
fn default_opacity() -> f64 {
    DEFAULT_OPACITY
}
fn default_texture() -> f64 {
    GRAIN_DEFAULT
}
fn default_texture_kind() -> Texture {
    Texture::Grain
}

fn finite(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

/// A dot's colour: `[r, g, b]` for a picked colour, a CSS string for a custom one.
fn parse_colour(v: &Value) -> Option<Rgb> {
    match v {
        Value::Array(a) if a.len() >= 3 => {
            let ch = |i: usize| a[i].as_f64().filter(|x| x.is_finite());
            Some(Rgb(
                ch(0)?.clamp(0.0, 255.0),
                ch(1)?.clamp(0.0, 255.0),
                ch(2)?.clamp(0.0, 255.0),
            ))
        }
        Value::String(s) => {
            let s = s.trim();
            if let Some(c) = Rgb::from_hex(s) {
                return Some(c);
            }
            let inner = s.strip_prefix("rgb")?.trim_start_matches('a');
            let nums: Vec<f64> = inner
                .split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .filter(|p| !p.is_empty())
                .filter_map(|p| p.parse().ok())
                .collect();
            (nums.len() >= 3)
                .then(|| Rgb(nums[0].min(255.0), nums[1].min(255.0), nums[2].min(255.0)))
        }
        _ => None,
    }
}

impl From<Wire> for SpaceTheme {
    fn from(w: Wire) -> SpaceTheme {
        // Onyx always writes `harmony`; Zen never does, and Zen's positions are pixels.
        let onyx = w.harmony.is_some() || w.scheme.is_some();
        let first_algorithm = w.gradient_colors.first().and_then(|d| d.algorithm.clone());
        let mut dots: Vec<Dot> = w
            .gradient_colors
            .iter()
            .filter_map(|d| {
                let rgb = parse_colour(&d.c)?;
                let kind = DotKind::from_wire(d.kind.as_deref());
                let scale = if onyx { 1.0 } else { PAD };
                let position = match d.position {
                    Some(p) if p.x.is_finite() && p.y.is_finite() => Point {
                        x: (p.x / scale).clamp(0.0, 1.0),
                        y: (p.y / scale).clamp(0.0, 1.0),
                    },
                    _ => initial_position(rgb),
                };
                let lightness = d.lightness.filter(|l| l.is_finite()).map_or_else(
                    || initial_lightness(rgb),
                    |l| l.round().clamp(0.0, 100.0) as u8,
                );
                Some(Dot {
                    rgb,
                    position,
                    primary: d.is_primary,
                    lightness,
                    kind,
                    custom: d.is_custom,
                })
            })
            .take(MAX_DOTS)
            .collect();
        // Zen's `fixTheme`: a theme with dots always has a primary.
        if !dots.is_empty() && !dots.iter().any(|d| d.primary) {
            dots[0].primary = true;
        }
        SpaceTheme {
            dots,
            harmony: w
                .harmony
                .or_else(|| first_algorithm.as_deref().and_then(Harmony::from_name))
                .unwrap_or(Harmony::Floating),
            opacity: finite(w.opacity, DEFAULT_OPACITY).clamp(0.0, 1.0),
            texture: finite(w.texture, GRAIN_DEFAULT).clamp(0.0, 1.0),
            texture_kind: w.texture_type,
            scheme: w.scheme.unwrap_or(Scheme::Auto),
            overrides: w.overrides.into(),
        }
    }
}

impl From<&SpaceTheme> for Wire {
    fn from(t: &SpaceTheme) -> Wire {
        Wire {
            kind: gradient_tag(),
            gradient_colors: t
                .dots
                .iter()
                .map(|d| DotWire {
                    c: if d.custom {
                        Value::String(d.rgb.hex())
                    } else {
                        Value::from(d.rgb.to_u8().to_vec())
                    },
                    is_custom: d.custom,
                    algorithm: Some(t.harmony.name().to_owned()),
                    is_primary: d.primary,
                    lightness: Some(f64::from(d.lightness)),
                    position: Some(d.position),
                    kind: d.kind.wire().map(str::to_owned),
                })
                .collect(),
            opacity: t.opacity,
            texture: t.texture,
            texture_type: t.texture_kind,
            harmony: Some(t.harmony),
            scheme: Some(t.scheme),
            overrides: (&t.overrides).into(),
        }
    }
}

impl Serialize for SpaceTheme {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Wire::from(self).serialize(s)
    }
}

impl<'de> Deserialize<'de> for SpaceTheme {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Wire::deserialize(d).map(SpaceTheme::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_round_trip_default() {
        let t = SpaceTheme::default();
        let back: SpaceTheme = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn serde_round_trip_with_dots() {
        let primary = Dot {
            rgb: Rgb(40.0, 90.0, 200.0),
            position: Point { x: 0.7, y: 0.4 },
            primary: true,
            lightness: 80,
            kind: DotKind::ExplicitLightness,
            custom: false,
        };
        let custom = Dot {
            rgb: Rgb(1.0, 2.0, 3.0),
            custom: true,
            primary: false,
            ..primary.clone()
        };
        let t = SpaceTheme {
            dots: vec![primary, custom],
            harmony: Harmony::Complementary,
            opacity: 0.55,
            texture: 0.3,
            texture_kind: Texture::Denim,
            scheme: Scheme::Dark,
            overrides: Overrides::default(),
        };
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(json["type"], "gradient");
        assert_eq!(json["gradientColors"][1]["c"], "#010203");
        let back: SpaceTheme = serde_json::from_value(json).unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn zen_shape_decodes() {
        let json = r#"{"type":"gradient","gradientColors":[
            {"c":[166,114,157],"isCustom":false,"algorithm":"analogous","isPrimary":true,"lightness":65,"position":{"x":255,"y":75},"type":"explicit-lightness"},
            {"c":[166,114,114],"isCustom":false,"algorithm":"analogous","isPrimary":false,"lightness":65,"position":{"x":91,"y":182},"type":"explicit-lightness"},
            {"c":"rgb(10, 20, 30)","isCustom":true,"algorithm":"analogous","isPrimary":false,"lightness":65,"position":{"x":182,"y":364},"type":null}
        ],"opacity":0.5,"texture":0.25,"textureType":"sand","extra":1}"#;
        let t: SpaceTheme = serde_json::from_str(json).unwrap();
        assert_eq!(t.dots.len(), 3);
        assert!(t.dots[0].primary);
        assert_eq!(
            t.dots[0].position,
            Point {
                x: 255.0 / 364.0,
                y: 75.0 / 364.0
            }
        );
        assert_eq!(t.dots[2].position, Point { x: 0.5, y: 1.0 });
        assert!(t.dots[2].custom);
        assert_eq!(t.dots[2].rgb, Rgb(10.0, 20.0, 30.0));
        assert_eq!(t.dots[2].kind, DotKind::Wheel);
        assert_eq!(t.harmony, Harmony::Analogous);
        assert_eq!(t.texture_kind, Texture::Sand);
        assert_eq!(t.opacity, 0.5);
        assert_eq!(t.scheme, Scheme::Auto);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let t: SpaceTheme = serde_json::from_str("{}").unwrap();
        assert_eq!(t, SpaceTheme::default());
    }

    #[test]
    fn dots_are_capped_and_given_a_primary() {
        let dot = r#"{"c":[1,2,3]}"#;
        let json = format!(r#"{{"gradientColors":[{dot},{dot},{dot},{dot},{dot}]}}"#);
        let t: SpaceTheme = serde_json::from_str(&json).unwrap();
        assert_eq!(t.dots.len(), MAX_DOTS);
        assert!(t.dots[0].primary);
    }
}
