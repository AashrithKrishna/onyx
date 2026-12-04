//! `.theme` files: a space theme plus the reserved slots later steps fill. Untrusted input:
//! size-capped, clamped, never executed or fetched from.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::SpaceTheme;
use super::gradient::{MAX_DOTS, MAX_OPACITY, MIN_OPACITY};

pub const MAX_THEME_FILE: usize = 64 * 1024;
/// The newest `onyxTheme` marker this build reads.
pub const FORMAT: u32 = 1;
const MAX_LENGTH: f64 = 24.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeFile {
    pub format: u32,
    pub name: String,
    pub gradient: SpaceTheme,
    pub radius: Option<f64>,
    pub content_gap: Option<f64>,
    /// Kept and written back unchanged for step 10.
    pub fonts: Option<Value>,
    pub icons: Option<Value>,
    pub layout: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeFileError {
    TooLarge,
    NotATheme,
    NewerFormat(u32),
    Invalid(String),
}

impl std::fmt::Display for ThemeFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => f.write_str("This theme file is too large."),
            Self::NotATheme => f.write_str("This file is not an Onyx theme."),
            Self::NewerFormat(_) => f.write_str("This theme was made by a newer version of Onyx."),
            Self::Invalid(why) => write!(f, "This theme file is damaged: {why}"),
        }
    }
}

impl std::error::Error for ThemeFileError {}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    onyx_theme: u32,
    #[serde(default)]
    name: String,
    gradient: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_gap: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fonts: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icons: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout: Option<Value>,
}

/// A number in a theme must be finite; serde_json can't produce NaN from JSON text, but a
/// string or null where a number belongs is just as hostile, so check the raw gradient.
fn check_numbers(v: &Value) -> Result<(), ThemeFileError> {
    match v {
        Value::Number(n) if !n.as_f64().is_some_and(f64::is_finite) => {
            Err(ThemeFileError::Invalid("a number is not finite".into()))
        }
        Value::Array(a) => a.iter().try_for_each(check_numbers),
        Value::Object(o) => o.values().try_for_each(check_numbers),
        _ => Ok(()),
    }
}

fn length(v: Option<f64>, what: &str) -> Result<Option<f64>, ThemeFileError> {
    match v {
        Some(x) if !x.is_finite() => Err(ThemeFileError::Invalid(format!("{what} is not finite"))),
        Some(x) => Ok(Some(x.clamp(0.0, MAX_LENGTH))),
        None => Ok(None),
    }
}

impl ThemeFile {
    pub fn parse(bytes: &[u8]) -> Result<ThemeFile, ThemeFileError> {
        if bytes.len() > MAX_THEME_FILE {
            return Err(ThemeFileError::TooLarge);
        }
        // serde_json refuses nesting deeper than 128, so a hostile file errors, not overflows.
        let value: Value =
            serde_json::from_slice(bytes).map_err(|e| ThemeFileError::Invalid(e.to_string()))?;
        let format = value
            .get("onyxTheme")
            .and_then(Value::as_u64)
            .ok_or(ThemeFileError::NotATheme)?;
        if format > u64::from(FORMAT) {
            return Err(ThemeFileError::NewerFormat(
                u32::try_from(format).unwrap_or(u32::MAX),
            ));
        }
        check_numbers(&value["gradient"])?;
        let wire: Wire =
            serde_json::from_value(value).map_err(|e| ThemeFileError::Invalid(e.to_string()))?;
        let mut gradient: SpaceTheme = serde_json::from_value(wire.gradient)
            .map_err(|e| ThemeFileError::Invalid(e.to_string()))?;
        gradient.dots.truncate(MAX_DOTS);
        gradient.opacity = gradient.opacity.clamp(MIN_OPACITY, MAX_OPACITY);
        gradient.texture = gradient.texture.clamp(0.0, 1.0);
        Ok(ThemeFile {
            format: wire.onyx_theme,
            name: wire.name,
            gradient,
            radius: length(wire.radius, "radius")?,
            content_gap: length(wire.content_gap, "content gap")?,
            fonts: wire.fonts,
            icons: wire.icons,
            layout: wire.layout,
        })
    }

    /// Pretty JSON.
    pub fn to_bytes(&self) -> Vec<u8> {
        let wire = Wire {
            onyx_theme: self.format,
            name: self.name.clone(),
            gradient: serde_json::to_value(&self.gradient).unwrap_or(Value::Null),
            radius: self.radius,
            content_gap: self.content_gap,
            fonts: self.fonts.clone(),
            icons: self.icons.clone(),
            layout: self.layout.clone(),
        };
        serde_json::to_vec_pretty(&wire).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::presets::PRESETS;
    use serde_json::json;

    fn sample() -> ThemeFile {
        ThemeFile {
            format: 1,
            name: "Quiet".into(),
            gradient: PRESETS[2].theme(),
            radius: Some(12.0),
            content_gap: Some(8.0),
            fonts: Some(json!({"ui": "x", "later": [1, 2]})),
            icons: Some(json!("set")),
            layout: Some(json!({"sidebar": "right"})),
        }
    }

    fn with(f: impl FnOnce(&mut Value)) -> Vec<u8> {
        let mut v: Value = serde_json::from_slice(&sample().to_bytes()).unwrap();
        f(&mut v);
        serde_json::to_vec(&v).unwrap()
    }

    #[test]
    fn round_trip_keeps_reserved_fields() {
        let first = ThemeFile::parse(&sample().to_bytes()).unwrap();
        assert_eq!(first.fonts, sample().fonts);
        assert_eq!(first.icons, sample().icons);
        assert_eq!(first.layout, sample().layout);
        assert_eq!(first.name, "Quiet");
        assert_eq!(first.radius, Some(12.0));
        let second = ThemeFile::parse(&first.to_bytes()).unwrap();
        assert_eq!(first.fonts, second.fonts);
        assert_eq!(first.gradient.dots.len(), second.gradient.dots.len());
    }

    #[test]
    fn too_large_is_refused() {
        let mut bytes = sample().to_bytes();
        bytes.resize(MAX_THEME_FILE + 1, b' ');
        assert_eq!(ThemeFile::parse(&bytes), Err(ThemeFileError::TooLarge));
    }

    #[test]
    fn nan_is_invalid() {
        // NaN is not JSON, and a string where a number belongs is not a number either.
        let nan = br#"{"onyxTheme":1,"gradient":{"opacity":NaN}}"#;
        assert!(matches!(
            ThemeFile::parse(nan),
            Err(ThemeFileError::Invalid(_))
        ));
        let huge = br#"{"onyxTheme":1,"gradient":{"opacity":1e999}}"#;
        assert!(matches!(
            ThemeFile::parse(huge),
            Err(ThemeFileError::Invalid(_))
        ));
        let bytes = with(|v| v["radius"] = json!("12"));
        assert!(matches!(
            ThemeFile::parse(&bytes),
            Err(ThemeFileError::Invalid(_))
        ));
    }

    #[test]
    fn fifty_dots_are_cut_to_three() {
        let bytes = with(|v| {
            let dot = v["gradient"]["gradientColors"][0].clone();
            v["gradient"]["gradientColors"] = Value::Array(vec![dot; 50]);
        });
        assert_eq!(
            ThemeFile::parse(&bytes).unwrap().gradient.dots.len(),
            MAX_DOTS
        );
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let bytes = with(|v| {
            v["gradient"]["opacity"] = json!(5.0);
            v["gradient"]["texture"] = json!(-3.0);
            v["radius"] = json!(500.0);
            v["contentGap"] = json!(-4.0);
            let dot = &mut v["gradient"]["gradientColors"][0];
            dot["c"] = json!([900, -5, 300]);
            dot["position"] = json!({"x": 9.0, "y": -9.0});
        });
        let t = ThemeFile::parse(&bytes).unwrap();
        assert_eq!(t.gradient.opacity, MAX_OPACITY);
        assert_eq!(t.gradient.texture, 0.0);
        assert_eq!(t.radius, Some(24.0));
        assert_eq!(t.content_gap, Some(0.0));
        let dot = &t.gradient.dots[0];
        assert_eq!(dot.rgb.to_u8(), [255, 0, 255]);
        assert_eq!((dot.position.x, dot.position.y), (1.0, 0.0));
        let low = with(|v| v["gradient"]["opacity"] = json!(0.0));
        assert_eq!(
            ThemeFile::parse(&low).unwrap().gradient.opacity,
            MIN_OPACITY
        );
    }

    #[test]
    fn newer_format_is_refused() {
        let bytes = with(|v| v["onyxTheme"] = json!(2));
        assert_eq!(
            ThemeFile::parse(&bytes),
            Err(ThemeFileError::NewerFormat(2))
        );
    }

    #[test]
    fn json_without_marker_is_not_a_theme() {
        for text in ["{}", r#"{"gradient":{}}"#, "[1]", r#"{"onyxTheme":"1"}"#] {
            assert_eq!(
                ThemeFile::parse(text.as_bytes()),
                Err(ThemeFileError::NotATheme),
                "{text}"
            );
        }
        assert!(matches!(
            ThemeFile::parse(b"not json"),
            Err(ThemeFileError::Invalid(_))
        ));
    }

    #[test]
    fn deep_nesting_is_refused() {
        let depth = 10_000;
        let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        let text = format!(r#"{{"onyxTheme":1,"gradient":{{}},"layout":{nested}}}"#);
        assert!(text.len() < MAX_THEME_FILE);
        match ThemeFile::parse(text.as_bytes()) {
            Err(ThemeFileError::Invalid(m)) => assert!(m.contains("recursion limit"), "{m}"),
            other => panic!("{other:?}"),
        }
    }
}
