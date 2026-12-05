//! Converts Nook's `SpaceTheme` (`SpaceTheme.swift`) to Zen's model, and the lenient
//! deserializer for `SpaceRecord.theme`: a theme that is neither shape loads as `None`, so a
//! bad value never fails the tab file.

use std::f64::consts::PI;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::color::{Rgb, linear_to_srgb, rgb_to_oklab};
use super::gradient::{MAX_OPACITY, MIN_OPACITY};
use super::harmony::{complements, initial_lightness, initial_position};
use super::{Dot, DotKind, Harmony, Point, Scheme, SpaceTheme, Texture};

/// Nook's `SpaceTheme.accentChroma`.
const ACCENT_CHROMA: f64 = 0.16;

/// Nook's point on its canvas: hue (OKLCH degrees) and saturation (0–1) of the unclamped x, y.
fn hue_and_saturation(x: f64, y: f64) -> (f64, f64) {
    let hue = (0.5 - y).atan2(x - 0.5).to_degrees().rem_euclid(360.0);
    (hue, ((x - 0.5).hypot(y - 0.5) / 0.5).min(1.0))
}

fn linear_rgb(l: f64, c: f64, hue: f64) -> [f64; 3] {
    let (a, b) = (c * (hue * PI / 180.0).cos(), c * (hue * PI / 180.0).sin());
    let l_ = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m_ = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s_ = (l - 0.089_484_177_5 * a - 1.291_485_548 * b).powi(3);
    [
        4.076_741_662_1 * l_ - 3.307_711_591_3 * m_ + 0.230_969_929_2 * s_,
        -1.268_438_004_6 * l_ + 2.609_757_401_1 * m_ - 0.341_319_396_5 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_614_7 * m_ + 1.707_614_701 * s_,
    ]
}

/// Nook's `OKLCH.rgb`: chroma is reduced until the colour fits sRGB, so the hue never shifts.
fn oklch_to_rgb(l: f64, c: f64, hue: f64) -> Rgb {
    let in_gamut = |v: [f64; 3]| v.iter().all(|x| (-1e-4..=1.0 + 1e-4).contains(x));
    let mut v = linear_rgb(l, c, hue);
    if !in_gamut(v) {
        let (mut low, mut high) = (0.0, c);
        v = linear_rgb(l, 0.0, hue);
        for _ in 0..16 {
            let mid = (low + high) / 2.0;
            let candidate = linear_rgb(l, mid, hue);
            if in_gamut(candidate) {
                v = candidate;
                low = mid;
            } else {
                high = mid;
            }
        }
    }
    Rgb(
        linear_to_srgb(v[0].clamp(0.0, 1.0)),
        linear_to_srgb(v[1].clamp(0.0, 1.0)),
        linear_to_srgb(v[2].clamp(0.0, 1.0)),
    )
}

/// The colour Nook's canvas shows for a point (`swatchColor`).
fn swatch_color(hue: f64, saturation: f64) -> Rgb {
    oklch_to_rgb(0.95 - 0.2 * saturation, 0.14 * saturation, hue)
}

/// Nook's `accentColor(point)`: what the converted theme's hue is compared to in tests.
pub fn accent_color(x: f64, y: f64) -> Rgb {
    let (hue, saturation) = hue_and_saturation(x, y);
    oklch_to_rgb(0.64, ACCENT_CHROMA * saturation, hue)
}

/// OKLCH hue of a colour, degrees.
pub fn oklch_hue(c: Rgb) -> f64 {
    let [_, a, b] = rgb_to_oklab(c);
    b.atan2(a).to_degrees().rem_euclid(360.0)
}

fn number(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|x| x.is_finite())
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// Nook's `[Point]` decode: all of them or none (then the centre).
fn first_point(v: &Value) -> Option<(f64, f64)> {
    let points = v.get("points")?.as_array()?;
    let decoded: Option<Vec<(f64, f64)>> = points
        .iter()
        .map(|p| Some((number(p.get("x"))?, number(p.get("y"))?)))
        .collect();
    Some(
        decoded
            .and_then(|d| d.first().copied())
            .unwrap_or((0.5, 0.5)),
    )
}

/// Converts a Nook theme. `None` when `points` is not an array; every other field decodes on
/// its own with Nook's defaults.
pub fn from_nook(v: &Value) -> Option<SpaceTheme> {
    let (x, y) = first_point(v)?;
    let (hue, saturation) = hue_and_saturation(x, y);
    let tone = number(v.get("tone")).map(|t| t.clamp(0.0, 1.0));
    let count = v
        .get("colorCount")
        .and_then(Value::as_f64)
        .filter(|c| c.fract() == 0.0)
        .map_or_else(
            || v["points"].as_array().map_or(1, Vec::len),
            |c| c as usize,
        )
        .clamp(1, 3);
    let analogous = text(v, "wheel") != Some("complementary");

    let (primary, harmony) = if let Some(tone) = tone {
        // A grey preset: lightness only, no hue companions.
        let lightness = (tone * 100.0).round() as u8;
        let l = f64::from(lightness);
        let angle = (-hue).to_radians();
        let distance = l / 200.0 + 0.0005; // inverse of `color_from_position` for BlackWhite
        let grey = l * 255.0 / 100.0;
        let dot = Dot {
            rgb: Rgb(grey, grey, grey),
            position: Point {
                x: 0.5 + distance * angle.cos(),
                y: 0.5 + distance * angle.sin(),
            },
            primary: true,
            lightness,
            kind: DotKind::BlackWhite,
            custom: false,
        };
        (dot, Harmony::Floating)
    } else {
        // Zen's dot colours are whole numbers.
        let Rgb(r, g, b) = swatch_color(hue, saturation);
        let rgb = Rgb(r.round(), g.round(), b.round());
        let dot = Dot {
            rgb,
            position: initial_position(rgb),
            primary: true,
            lightness: initial_lightness(rgb),
            kind: DotKind::ExplicitLightness,
            custom: false,
        };
        let harmony = match (count, analogous) {
            (1, _) => Harmony::Floating,
            (2, true) => Harmony::SingleAnalogous,
            (2, false) => Harmony::Complementary,
            (_, true) => Harmony::Analogous,
            (_, false) => Harmony::SplitComplementary,
        };
        (dot, harmony)
    };

    let intensity = number(v.get("intensity")).unwrap_or(0.6).clamp(0.0, 1.0);
    let grain = number(v.get("grain")).unwrap_or(0.0).clamp(0.0, 1.0);
    let texture_kind = match text(v, "overlay") {
        Some("sand") => Texture::Sand,
        Some("denim") => Texture::Denim,
        Some("tweed") => Texture::Tweed,
        _ => Texture::Grain,
    };
    let scheme = match text(v, "mode") {
        Some("light") => Scheme::Light,
        Some("dark") => Scheme::Dark,
        _ => Scheme::Auto,
    };
    Some(SpaceTheme {
        dots: complements(&primary, harmony),
        harmony,
        opacity: MIN_OPACITY + intensity * (MAX_OPACITY - MIN_OPACITY),
        texture: grain,
        texture_kind,
        scheme,
        overrides: Default::default(),
    })
}

/// For `SpaceRecord.theme`: Zen's shape (`"type": "gradient"`) or Nook's (has `points`);
/// anything else, or a Zen shape that fails to decode, is `None`. Never an error.
pub fn deserialize_theme<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SpaceTheme>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(if text(&v, "type") == Some("gradient") {
        serde_json::from_value(v).ok()
    } else if v.get("points").is_some() {
        from_nook(&v)
    } else {
        None
    })
}
