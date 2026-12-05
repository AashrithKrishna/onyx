//! A space's paint: its theme (or one made from its accent), and the bar's tint, two gradient
//! stops taken from the resolved theme plus the text colour that reads best on them.
use onyx_core::model::SpaceRecord;
use onyx_core::theme::gradient::{Env, Stop};
use onyx_core::theme::harmony::{initial_lightness, initial_position};
use onyx_core::theme::{Dot, DotKind, Harmony, SpaceTheme, Texture};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tint {
    pub g1: Rgb,
    pub g2: Rgb,
    pub light_text: bool,
}

/// The mockup's teal, for a space with neither a theme nor a usable accent.
const TEAL: &str = "#1d5a52";
const MIN_CONTRAST: f64 = 4.5;

/// The space's theme; a space without one gets a clean one-dot theme from its accent.
pub fn space_theme(space: &SpaceRecord) -> SpaceTheme {
    space
        .theme
        .clone()
        .unwrap_or_else(|| theme_from_accent(&space.accent_hex))
}

/// A one-dot theme for an accent colour, no texture (the user's clean default).
pub fn theme_from_accent(hex: &str) -> SpaceTheme {
    let rgb = onyx_core::theme::Rgb::from_hex(hex)
        .or_else(|| onyx_core::theme::Rgb::from_hex(TEAL))
        .expect("TEAL parses");
    SpaceTheme {
        dots: vec![Dot {
            rgb,
            position: initial_position(rgb),
            primary: true,
            lightness: initial_lightness(rgb),
            kind: DotKind::ExplicitLightness,
            custom: false,
        }],
        harmony: Harmony::Floating,
        texture: 0.0,
        texture_kind: Texture::None,
        ..SpaceTheme::default()
    }
}

fn toward_black(c: Rgb, keep: f64) -> Rgb {
    let f = |v: u8| (f64::from(v) * keep).round() as u8;
    Rgb(f(c.0), f(c.1), f(c.2))
}

fn luminance(c: Rgb) -> f64 {
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

/// WCAG contrast ratio, 1.0 to 21.0.
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `stop` composited over the theme's underlay, as opaque 8-bit sRGB.
fn opaque(stop: Option<&Stop>, under: onyx_core::theme::Rgb) -> Rgb {
    let [r, g, b, a] = stop.map_or([0.0; 4], |s| s.rgba);
    let ch = |c: f64, u: f64| (c * 255.0 * a + u * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
    Rgb(ch(r, under.0), ch(g, under.1), ch(b, under.2))
}

pub fn tint_for_theme(theme: &SpaceTheme) -> Tint {
    // A sidebar tint the user picked is the bar's tint too, with whichever text reads better.
    if let Some(c) = theme.overrides.sidebar_tint {
        let [r, g, b] = c.to_u8();
        let t = Rgb(r, g, b);
        let (white, black) = (Rgb(255, 255, 255), Rgb(0, 0, 0));
        return Tint {
            g1: t,
            g2: t,
            light_text: contrast_ratio(white, t) >= contrast_ratio(black, t),
        };
    }
    let resolved = theme.resolve(&Env::default());
    let stops = &resolved.background;
    let (mut g1, mut g2) = (
        opaque(stops.first(), resolved.underlay),
        opaque(stops.last(), resolved.underlay),
    );
    // Text must read on both stops, so judge by the worse one.
    let white = Rgb(255, 255, 255);
    let black = Rgb(0, 0, 0);
    let worst = |t: Rgb, a: Rgb, b: Rgb| contrast_ratio(t, a).min(contrast_ratio(t, b));
    // A mid-tone theme can leave neither text colour at 4.5:1; darken until white does.
    while worst(white, g1, g2) < MIN_CONTRAST && worst(black, g1, g2) < MIN_CONTRAST {
        (g1, g2) = (toward_black(g1, 0.95), toward_black(g2, 0.95));
    }
    Tint {
        g1,
        g2,
        light_text: worst(white, g1, g2) >= worst(black, g1, g2),
    }
}

pub fn tint_for_space(space: &SpaceRecord) -> Tint {
    tint_for_theme(&space_theme(space))
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::theme::presets::PRESETS;

    fn text_reads(t: Tint) -> bool {
        let text = if t.light_text {
            Rgb(255, 255, 255)
        } else {
            Rgb(0, 0, 0)
        };
        [t.g1, t.g2]
            .iter()
            .all(|&s| contrast_ratio(text, s) >= MIN_CONTRAST)
    }

    #[test]
    fn text_contrast_at_least_4_5_on_accents_and_presets() {
        // Sample accents in the mockup chips' families (teal, forest, ember, midnight, graphite).
        for hex in ["#2AA6A0", "#2F7D4F", "#E0662B", "#1B2A5C", "#4A4D55"] {
            assert!(text_reads(tint_for_theme(&theme_from_accent(hex))), "{hex}");
        }
        for p in PRESETS {
            assert!(text_reads(tint_for_theme(&p.theme())), "{:?}", p.rgb);
        }
    }

    #[test]
    fn a_picked_sidebar_tint_is_the_bars_tint() {
        let mut t = theme_from_accent("#2AA6A0");
        t.overrides.sidebar_tint = onyx_core::theme::Rgb::from_hex("#101820");
        let tint = tint_for_theme(&t);
        assert_eq!((tint.g1, tint.g2), (Rgb(16, 24, 32), Rgb(16, 24, 32)));
        assert!(tint.light_text);
        t.overrides.sidebar_tint = onyx_core::theme::Rgb::from_hex("#F5F5F0");
        assert!(!tint_for_theme(&t).light_text);
    }

    #[test]
    fn invalid_accent_falls_back_to_teal_without_panic() {
        let fallback = theme_from_accent(TEAL);
        for bad in ["", "#", "nope", "#12345", "#GGGGGG", "#é2345", "#1234567"] {
            assert_eq!(theme_from_accent(bad), fallback, "{bad:?}");
        }
    }

    #[test]
    fn accent_theme_is_clean() {
        let t = theme_from_accent("#2F7D4F");
        assert_eq!(t.texture_kind, Texture::None);
        assert_eq!(t.dots.len(), 1);
    }

    #[test]
    fn light_theme_picks_dark_text() {
        assert!(!tint_for_theme(&theme_from_accent("#FFE066")).light_text);
        assert!(tint_for_theme(&theme_from_accent("#1B2A5C")).light_text);
    }
}
