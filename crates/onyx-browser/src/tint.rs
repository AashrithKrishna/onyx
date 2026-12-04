//! The bar's space tint: two gradient stops from the space's accent, and the text colour that
//! reads best on them. Step 5a replaces the body with the real theme; the signature stays.
use onyx_core::model::SpaceRecord;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tint {
    pub g1: Rgb,
    pub g2: Rgb,
    pub light_text: bool,
}

const GRAPHITE: Rgb = Rgb(0x4A, 0x4D, 0x55);
/// Share of the accent kept in each stop (the rest is black), from the mockup.
const G1_KEEP: f64 = 0.88;
const G2_KEEP: f64 = 0.82;
const MIN_CONTRAST: f64 = 4.5;

fn parse_hex(hex: &str) -> Option<Rgb> {
    let h = hex.strip_prefix('#').unwrap_or(hex);
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some(Rgb(byte(0)?, byte(2)?, byte(4)?))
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

fn tint_for_hex(hex: &str) -> Tint {
    let base = parse_hex(hex).unwrap_or(GRAPHITE);
    let (mut g1, mut g2) = (toward_black(base, G1_KEEP), toward_black(base, G2_KEEP));
    // Text must read on both stops, so judge by the worse one.
    let white = Rgb(255, 255, 255);
    let black = Rgb(0, 0, 0);
    let worst = |t: Rgb, a: Rgb, b: Rgb| contrast_ratio(t, a).min(contrast_ratio(t, b));
    // A mid-tone accent can leave neither text colour at 4.5:1; darken until white does.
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
    tint_for_hex(&space.accent_hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_contrast_at_least_4_5_on_five_sample_accents() {
        // Sample accents in the mockup chips' families (teal, forest, ember, midnight, graphite).
        for hex in ["#2AA6A0", "#2F7D4F", "#E0662B", "#1B2A5C", "#4A4D55"] {
            let t = tint_for_hex(hex);
            let text = if t.light_text {
                Rgb(255, 255, 255)
            } else {
                Rgb(0, 0, 0)
            };
            for stop in [t.g1, t.g2] {
                let c = contrast_ratio(text, stop);
                assert!(c >= 4.5, "{hex}: {c}");
            }
        }
    }

    #[test]
    fn invalid_accent_falls_back_without_panic() {
        let fallback = tint_for_hex("#4A4D55");
        for bad in ["", "#", "nope", "#12345", "#GGGGGG", "#é2345", "#1234567"] {
            assert_eq!(tint_for_hex(bad), fallback, "{bad:?}");
        }
    }

    #[test]
    fn light_accent_picks_dark_text() {
        assert!(!tint_for_hex("#FFE066").light_text);
        assert!(tint_for_hex("#1B2A5C").light_text);
    }

    #[test]
    fn stops_are_mixed_toward_black() {
        let t = tint_for_hex("#646464");
        assert_eq!(t.g1, Rgb(88, 88, 88));
        assert_eq!(t.g2, Rgb(82, 82, 82));
    }
}
