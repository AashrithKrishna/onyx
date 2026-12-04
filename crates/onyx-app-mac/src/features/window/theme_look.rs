//! The space's look, as plain numbers: the 3-stop gradient derived from its `accent_hex`, and
//! the sidebar's tones (ink, glass, hover, selection) for dark and light appearance.
//! Step 5a's theme editor replaces the derivation; the tones stay.

/// sRGB, each channel 0–1.
pub(crate) type Rgb = [f64; 3];

/// The mockup's teal, used when a space has no usable accent.
const TEAL: [Rgb; 3] = [rgb(0x0f3b40), rgb(0x1d5a52), rgb(0x2a6f6a)];
const DARK_INK: Rgb = rgb(0xeaf2f1);
const LIGHT_INK: Rgb = rgb(0x12292b);
/// Below this, secondary text over the gradient's middle stop fails WCAG AA (with margin for
/// the grain and the translucency).
const MIN_CONTRAST: f64 = 4.7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Titles.
    Ink,
    /// Icons, the URL's path, "New tab".
    Ink2,
    /// Section labels, placeholders.
    Ink3,
    /// The address pill.
    Glass,
    /// The current space's button.
    Glass2,
    Hover,
    Selected,
}

/// A tone's colour and alpha.
pub(crate) fn tone(tone: Tone, dark: bool) -> (Rgb, f64) {
    let ink = if dark { DARK_INK } else { LIGHT_INK };
    let white = [1.0; 3];
    match (tone, dark) {
        (Tone::Ink, _) => (ink, 1.0),
        (Tone::Ink2, _) => (ink, 0.82),
        (Tone::Ink3, _) => (ink, 0.74),
        (Tone::Glass, true) => (white, 0.07),
        (Tone::Glass, false) => (white, 0.5),
        (Tone::Glass2, true) => (white, 0.12),
        (Tone::Glass2, false) => (white, 0.7),
        (Tone::Hover, true) => (white, 0.07),
        (Tone::Hover, false) => (white, 0.3),
        (Tone::Selected, true) => (white, 0.16),
        (Tone::Selected, false) => (white, 0.6),
    }
}

/// The gradient's three stops (top-left to bottom-right) for a space's accent.
pub(crate) fn stops(accent_hex: &str, dark: bool) -> [Rgb; 3] {
    let accent = parse_hex(accent_hex);
    if dark && accent.is_none() {
        return TEAL;
    }
    let (h, s, _) = hsl(accent.unwrap_or(TEAL[0]));
    // The teal's own hue drift and saturation per stop; lightness is the mode's.
    let (mut l, step) = if dark {
        ([0.155, 0.233, 0.30], -0.01)
    } else {
        ([0.90, 0.86, 0.82], 0.01)
    };
    let sat = if dark {
        [0.62, 0.51, 0.45]
    } else {
        [0.40, 0.34, 0.30]
    };
    let shift = [0.0, -14.0, -10.0];
    loop {
        let out: [Rgb; 3] = std::array::from_fn(|i| from_hsl(h + shift[i], s.min(sat[i]), l[i]));
        // Bright hues (yellow, green) have more luminance at the same lightness: darken (or
        // lighten, in light mode) until the faintest text still reads over the middle stop.
        let ok = contrast(tone(Tone::Ink3, dark), out[1]) >= MIN_CONTRAST;
        if ok || l.iter().any(|v| !(0.02..=0.98).contains(v)) {
            return out;
        }
        l = l.map(|v| v + step);
    }
}

/// WCAG contrast of a tone composited over `bg`.
pub(crate) fn contrast((fg, alpha): (Rgb, f64), bg: Rgb) -> f64 {
    let fg = over(fg, alpha, bg);
    let (a, b) = (luminance(fg), luminance(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `fg` at `alpha` over `bg`.
pub(crate) fn over(fg: Rgb, alpha: f64, bg: Rgb) -> Rgb {
    std::array::from_fn(|i| fg[i] * alpha + bg[i] * (1.0 - alpha))
}

fn luminance(c: Rgb) -> f64 {
    let lin = |v: f64| {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

const fn rgb(hex: u32) -> Rgb {
    [
        ((hex >> 16) & 0xff) as f64 / 255.0,
        ((hex >> 8) & 0xff) as f64 / 255.0,
        (hex & 0xff) as f64 / 255.0,
    ]
}

fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6)
        .then(|| u32::from_str_radix(s, 16).ok())
        .flatten()
        .map(rgb)
}

/// (hue in degrees, saturation, lightness).
fn hsl([r, g, b]: Rgb) -> (f64, f64, f64) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> Rgb {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r + m, g + m, b + m]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENTS: &[&str] = &[
        "", "nonsense", "#0f3b40", "#007AFF", "#FFD60A", "#34C759", "#FF3B30", "#8E8E93",
        "#ffffff", "#000000", "AF52DE",
    ];

    #[test]
    fn text_meets_aa_over_the_sidebar_in_both_modes() {
        for dark in [true, false] {
            for accent in ACCENTS {
                let [g1, g2, _] = stops(accent, dark);
                for bg in [g1, g2] {
                    for t in [Tone::Ink, Tone::Ink2, Tone::Ink3] {
                        let c = contrast(tone(t, dark), bg);
                        assert!(c >= 4.5, "{accent} dark={dark} {t:?}: {c:.2}");
                    }
                    let (sel, a) = tone(Tone::Selected, dark);
                    let c = contrast(tone(Tone::Ink, dark), over(sel, a, bg));
                    assert!(c >= 4.5, "{accent} dark={dark} selected: {c:.2}");
                }
            }
        }
    }

    #[test]
    fn no_accent_is_the_mockup_teal() {
        assert_eq!(stops("", true), TEAL);
    }

    #[test]
    fn hsl_round_trips() {
        for c in TEAL {
            let (h, s, l) = hsl(c);
            let back = from_hsl(h, s, l);
            assert!(
                (0..3).all(|i| (back[i] - c[i]).abs() < 1e-9),
                "{c:?} {back:?}"
            );
        }
    }
}
