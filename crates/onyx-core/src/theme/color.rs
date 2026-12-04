//! Colour maths ported from Zen's `ZenGradientGenerator.mjs` (tag 1.25b). Channels are 0–255
//! unless a function says otherwise, as in Zen.

use super::gradient::{GRADIENT_CHROMA, GRADIENT_HUE_EASE};

/// An sRGB colour, 0–255 per channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub f64, pub f64, pub f64);

impl Rgb {
    /// `#rgb`, `rgb`, `#rrggbb` or `rrggbb` (Zen's `hexToRgb`, which accepts both lengths).
    pub fn from_hex(s: &str) -> Option<Rgb> {
        let h = s.strip_prefix('#').unwrap_or(s);
        if !h.is_ascii() {
            return None;
        }
        let full: String = match h.len() {
            3 => h.chars().flat_map(|c| [c, c]).collect(),
            6 => h.to_owned(),
            _ => return None,
        };
        let ch = |i: usize| u8::from_str_radix(&full[i..i + 2], 16).ok().map(f64::from);
        Some(Rgb(ch(0)?, ch(2)?, ch(4)?))
    }

    pub fn to_u8(&self) -> [u8; 3] {
        [self.0, self.1, self.2].map(|v| v.round().clamp(0.0, 255.0) as u8)
    }

    pub fn hex(&self) -> String {
        let [r, g, b] = self.to_u8();
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

/// Zen's `srgbToLinear`: one 0–255 channel to linear light 0–1.
pub fn srgb_to_linear(channel: f64) -> f64 {
    let c = channel / 255.0;
    let a = c.abs();
    c.signum()
        * if a <= 0.04045 {
            a / 12.92
        } else {
            ((a + 0.055) / 1.055).powf(2.4)
        }
}

/// Zen's `linearToSrgb`: linear light 0–1 to one 0–255 channel, clamped.
pub fn linear_to_srgb(c: f64) -> f64 {
    let a = c.abs();
    let g = c.signum()
        * if a <= 0.003_130_8 {
            a * 12.92
        } else {
            1.055 * a.powf(1.0 / 2.4) - 0.055
        };
    (g * 255.0).clamp(0.0, 255.0)
}

pub fn rgb_to_oklab(c: Rgb) -> [f64; 3] {
    let (lr, lg, lb) = (
        srgb_to_linear(c.0),
        srgb_to_linear(c.1),
        srgb_to_linear(c.2),
    );
    let l = (0.412_221_470_8 * lr + 0.536_332_536_3 * lg + 0.051_445_992_9 * lb).cbrt();
    let m = (0.211_903_498_2 * lr + 0.680_699_545_1 * lg + 0.107_396_956_6 * lb).cbrt();
    let s = (0.088_302_461_9 * lr + 0.281_718_837_6 * lg + 0.629_978_700_5 * lb).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s,
    ]
}

pub fn oklab_to_rgb(c: [f64; 3]) -> Rgb {
    let l = (c[0] + 0.396_337_777_4 * c[1] + 0.215_803_757_3 * c[2]).powi(3);
    let m = (c[0] - 0.105_561_345_8 * c[1] - 0.063_854_172_8 * c[2]).powi(3);
    let s = (c[0] - 0.089_484_177_5 * c[1] - 1.291_485_548 * c[2]).powi(3);
    Rgb(
        linear_to_srgb(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s),
        linear_to_srgb(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s),
        linear_to_srgb(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s),
    )
}

fn hue_to_rgb(p: f64, q: f64, mut t: f64) -> f64 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

/// Zen's `hslToRgb`: `h`, `s`, `l` all 0–1; the result is rounded to whole channels.
pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> Rgb {
    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        (
            hue_to_rgb(p, q, h + 1.0 / 3.0),
            hue_to_rgb(p, q, h),
            hue_to_rgb(p, q, h - 1.0 / 3.0),
        )
    };
    Rgb(
        (r * 255.0).round(),
        (g * 255.0).round(),
        (b * 255.0).round(),
    )
}

/// Zen's `rgbToHsl`, returning (hue in degrees, saturation 0–1, lightness 0–1). Zen 1.25b
/// returns saturation and lightness as fractions, not percents; its hue can be negative and
/// is here wrapped into 0–360 (the same colour once Zen's `hueToRgb` wraps it).
pub fn rgb_to_hsl(c: Rgb) -> (f64, f64, f64) {
    let (r, g, b) = (c.0 / 255.0, c.1 / 255.0, c.2 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d) % 6.0
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        // Zen 1.25b writes `(b - r) / d + 4` here, which turns blue into magenta; this is the
        // standard formula.
        (r - g) / d + 4.0
    };
    let l = (min + max) / 2.0;
    let s = if d == 0.0 {
        0.0
    } else {
        d / (1.0 - (2.0 * l - 1.0).abs())
    };
    ((h * 60.0).rem_euclid(360.0), s, l)
}

/// Zen's `hsbToRgb`: `hue_deg` in degrees, `s` and `b` 0–1; rounded to whole channels.
pub fn hsb_to_rgb(hue_deg: f64, s: f64, b: f64) -> Rgb {
    let c = b * s;
    let x = c * (1.0 - ((hue_deg / 60.0) % 2.0 - 1.0).abs());
    let m = b - c;
    let sector = ((hue_deg % 360.0 + 360.0) % 360.0 / 60.0).floor() as usize % 6;
    let (r, g, bl) = [
        (c, x, 0.0),
        (x, c, 0.0),
        (0.0, c, x),
        (0.0, x, c),
        (x, 0.0, c),
        (c, 0.0, x),
    ][sector];
    Rgb(
        ((r + m) * 255.0).round(),
        ((g + m) * 255.0).round(),
        ((bl + m) * 255.0).round(),
    )
}

/// Relative luminance with Zen's 0.03928 threshold.
pub fn luminance(c: Rgb) -> f64 {
    let f = |v: f64| {
        let v = v / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    f(c.0) * 0.2126 + f(c.1) * 0.7152 + f(c.2) * 0.0722
}

pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

pub fn mix_in_linear(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let f = |x: f64, y: f64| {
        linear_to_srgb(srgb_to_linear(x) + (srgb_to_linear(y) - srgb_to_linear(x)) * t)
    };
    Rgb(f(a.0, b.0), f(a.1, b.1), f(a.2, b.2))
}

pub fn mix_in_oklab(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let (la, lb) = (rgb_to_oklab(a), rgb_to_oklab(b));
    oklab_to_rgb([0, 1, 2].map(|i| la[i] + (lb[i] - la[i]) * t))
}

fn wrap(mut a: f64) -> f64 {
    use std::f64::consts::PI;
    while a > PI {
        a -= 2.0 * PI;
    }
    while a < -PI {
        a += 2.0 * PI;
    }
    a
}

/// Zen's `mixBase` with the two tuning constants (`GRADIENT_CHROMA`, `GRADIENT_HUE_EASE`)
/// as parameters. With Zen's chroma of 0 the hue arc (and `via`) has no effect.
pub fn mix_base_with(
    a: Rgb,
    b: Rgb,
    t: f64,
    via: Option<Rgb>,
    chroma_k: f64,
    hue_ease: f64,
) -> Rgb {
    use std::f64::consts::PI;
    let (l1, l2) = (rgb_to_oklab(a), rgb_to_oklab(b));
    let plain: [f64; 3] = [0, 1, 2].map(|i| l1[i] + (l2[i] - l1[i]) * t);
    let (c1, c2) = (l1[1].hypot(l1[2]), l2[1].hypot(l2[2]));
    let (h1, h2) = (l1[2].atan2(l1[1]), l2[2].atan2(l2[1]));
    let mut dh = wrap(h2 - h1);
    if let Some(v) = via.map(rgb_to_oklab).filter(|v| v[1].hypot(v[2]) > 1e-4) {
        let to_via = wrap(v[2].atan2(v[1]) - h1);
        let on_short_arc = if dh >= 0.0 {
            (0.0..=dh).contains(&to_via)
        } else {
            (dh..=0.0).contains(&to_via)
        };
        if !on_short_arc {
            let sign = if dh == 0.0 { 1.0 } else { dh.signum() };
            dh -= sign * 2.0 * PI;
        }
    }
    let smooth = t * t * (3.0 - 2.0 * t);
    let eased = t + (smooth - t) * hue_ease;
    let hue = if c1 < 1e-4 {
        h2
    } else if c2 < 1e-4 {
        h1
    } else {
        h1 + dh * eased
    };
    let chroma = c1 + (c2 - c1) * t;
    let vivid = [plain[0], chroma * hue.cos(), chroma * hue.sin()];
    oklab_to_rgb([0, 1, 2].map(|i| plain[i] + (vivid[i] - plain[i]) * chroma_k))
}

/// Zen's `mixBase` as Zen ships it.
pub fn mix_base(a: Rgb, b: Rgb, t: f64, via: Option<Rgb>) -> Rgb {
    mix_base_with(a, b, t, via, GRADIENT_CHROMA, GRADIENT_HUE_EASE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Rgb, b: Rgb, tol: f64) -> bool {
        (a.0 - b.0).abs() <= tol && (a.1 - b.1).abs() <= tol && (a.2 - b.2).abs() <= tol
    }

    #[test]
    fn hsl_round_trips_primaries() {
        for c in [
            Rgb(255.0, 0.0, 0.0),
            Rgb(0.0, 255.0, 0.0),
            Rgb(0.0, 0.0, 255.0),
            Rgb(255.0, 255.0, 255.0),
            Rgb(0.0, 0.0, 0.0),
            Rgb(128.0, 128.0, 128.0),
        ] {
            let (h, s, l) = rgb_to_hsl(c);
            assert!(near(hsl_to_rgb(h / 360.0, s, l), c, 0.5), "{c:?}");
        }
    }

    #[test]
    fn oklab_of_red_matches_reference() {
        let lab = rgb_to_oklab(Rgb(255.0, 0.0, 0.0));
        for (got, want) in lab.iter().zip([0.6280, 0.2249, 0.1258]) {
            assert!((got - want).abs() < 1e-3, "{lab:?}");
        }
    }

    /// A fixed-seed xorshift, so the test is deterministic.
    fn colours(n: usize) -> Vec<Rgb> {
        let mut s = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % 256) as f64
        };
        (0..n).map(|_| Rgb(next(), next(), next())).collect()
    }

    #[test]
    fn oklab_round_trip() {
        for c in colours(100) {
            assert!(near(oklab_to_rgb(rgb_to_oklab(c)), c, 0.5), "{c:?}");
        }
    }

    #[test]
    fn contrast_black_white_is_21() {
        let r = contrast_ratio(Rgb(0.0, 0.0, 0.0), Rgb(255.0, 255.0, 255.0));
        assert!((r - 21.0).abs() < 1e-9);
    }

    #[test]
    fn contrast_is_symmetric() {
        let (a, b) = (Rgb(10.0, 80.0, 200.0), Rgb(240.0, 230.0, 20.0));
        assert_eq!(contrast_ratio(a, b), contrast_ratio(b, a));
    }

    #[test]
    fn mix_base_t0_and_t1_return_ends() {
        let (a, b) = (Rgb(200.0, 30.0, 40.0), Rgb(20.0, 90.0, 220.0));
        assert!(near(mix_base(a, b, 0.0, None), a, 0.5));
        assert!(near(mix_base(a, b, 1.0, None), b, 0.5));
        assert!(near(mix_base_with(a, b, 0.0, Some(b), 1.0, 0.0), a, 0.5));
        assert!(near(mix_base_with(a, b, 1.0, Some(b), 1.0, 0.0), b, 0.5));
    }

    #[test]
    fn mix_base_follows_via_arc() {
        let (red, blue, green) = (
            Rgb(255.0, 0.0, 0.0),
            Rgb(0.0, 0.0, 255.0),
            Rgb(0.0, 200.0, 0.0),
        );
        // Zen ships chroma 0, where `via` is ignored; chroma 1 shows the arc rule.
        let hue = |c: Rgb| {
            let l = rgb_to_oklab(c);
            l[2].atan2(l[1]).to_degrees().rem_euclid(360.0)
        };
        let via = hue(mix_base_with(red, blue, 0.5, Some(green), 1.0, 0.0));
        let none = hue(mix_base_with(red, blue, 0.5, None, 1.0, 0.0));
        let green_hue = hue(green);
        assert!(
            (via - green_hue).abs() < 60.0,
            "via {via} green {green_hue}"
        );
        assert!((none - green_hue).abs() > 60.0, "none {none}");
        // With Zen's constants `via` changes nothing.
        assert_eq!(
            mix_base(red, blue, 0.5, Some(green)),
            mix_base(red, blue, 0.5, None)
        );
    }

    #[test]
    fn hex_parses_both_lengths() {
        assert_eq!(Rgb::from_hex("#fa0").unwrap().hex(), "#FFAA00");
        assert_eq!(Rgb::from_hex("1b2a4a").unwrap().hex(), "#1B2A4A");
        assert!(Rgb::from_hex("#12345").is_none());
        assert!(Rgb::from_hex("#gggggg").is_none());
        assert!(Rgb::from_hex("é1234").is_none());
    }
}
