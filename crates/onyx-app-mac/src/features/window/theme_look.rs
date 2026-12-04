//! The space's look, as plain numbers: the sidebar's tones (ink, glass, hover, selection) for
//! dark and light, the scrim that keeps them readable over the space's theme, and the size the
//! painted gradient image is rendered at.

use std::sync::atomic::{AtomicBool, Ordering};

use onyx_core::theme::contrast::{self, Scrim, TextArea};
use onyx_core::theme::gradient::{Resolved, rasterize};

/// sRGB, each channel 0–1.
pub(crate) type Rgb = [f64; 3];

const DARK_INK: Rgb = rgb(0xeaf2f1);
const LIGHT_INK: Rgb = rgb(0x12292b);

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

static INCREASE_CONTRAST: AtomicBool = AtomicBool::new(false);

/// Follows the system's Increase Contrast; the backdrop sets it on each refresh.
pub(crate) fn set_increase_contrast(on: bool) {
    INCREASE_CONTRAST.store(on, Ordering::Relaxed);
}

/// A tone's colour and alpha.
pub(crate) fn tone(t: Tone, dark: bool) -> (Rgb, f64) {
    tone_for(t, dark, INCREASE_CONTRAST.load(Ordering::Relaxed))
}

/// With Increase Contrast every text tone is full ink, so it can reach 7:1.
fn tone_for(tone: Tone, dark: bool, high: bool) -> (Rgb, f64) {
    let ink = if dark { DARK_INK } else { LIGHT_INK };
    let white = [1.0; 3];
    match (tone, dark) {
        (Tone::Ink, _) => (ink, 1.0),
        (Tone::Ink2 | Tone::Ink3, _) if high => (ink, 1.0),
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

/// The painted gradient is rendered at a quarter of the window's pixels (a smooth gradient
/// upscales without loss), rounded up to 64 px, so a live resize rebuilds it only when it
/// crosses a 64 px step.
pub(crate) fn image_size_for(width_px: f64, height_px: f64) -> (u32, u32) {
    let step = |v: f64| (((v / 4.0).max(1.0) / 64.0).ceil() as u32).clamp(1, 64) * 64;
    (step(width_px), step(height_px))
}

/// Sample grid for the sidebar's own contrast pass, as `contrast::check` uses (16:10).
const SAMPLE: (u32, u32) = (64, 40);

/// Every painted pixel in the sidebar column (`width` is its share of the window), composited
/// over the underlay.
fn sidebar_pixels(resolved: &Resolved, width: f64) -> Vec<Rgb> {
    let (w, h) = SAMPLE;
    let px = rasterize(resolved, w, h);
    let cols = ((width * f64::from(w)).ceil() as u32).clamp(1, w);
    let u = resolved.underlay;
    let under = [u.0 / 255.0, u.1 / 255.0, u.2 / 255.0];
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..cols {
            let p = &px[((y * w + x) * 4) as usize..][..4];
            let rest = 1.0 - f64::from(p[3]) / 255.0;
            out.push(std::array::from_fn(|i| {
                f64::from(p[i]) / 255.0 + under[i] * rest
            }));
        }
    }
    out
}

/// The worst contrast of the sidebar's text tones (and the selected row) over `bg`.
fn worst_tone(bg: Rgb, dark: bool, high: bool) -> f64 {
    let (sel, a) = tone_for(Tone::Selected, dark, high);
    [Tone::Ink, Tone::Ink2, Tone::Ink3]
        .iter()
        .map(|&t| contrast(tone_for(t, dark, high), bg))
        .chain(std::iter::once(contrast(
            tone_for(Tone::Ink, dark, high),
            over(sel, a, bg),
        )))
        .fold(f64::INFINITY, f64::min)
}

/// The backdrop that keeps every sidebar text tone at `target` (4.5, or 7 with Increase
/// Contrast, where the tones are full ink) over the painted theme, or `None` when the gradient alone does. Starts from
/// `contrast::check` for the title ink, then raises the alpha until the faintest tone passes
/// too. Never lowers the target.
pub(crate) fn scrim(resolved: &Resolved, sidebar_share: f64, target: f64) -> Option<Scrim> {
    let high = target > contrast::WCAG_AA;
    let mut with_ink = resolved.clone();
    let ink = tone(Tone::Ink, resolved.dark).0;
    with_ink.text = onyx_core::theme::Rgb(ink[0] * 255.0, ink[1] * 255.0, ink[2] * 255.0);
    let area = TextArea {
        x: 0.0,
        y: 0.0,
        width: sidebar_share.clamp(0.0, 1.0),
        height: 1.0,
    };
    let first = contrast::check(&with_ink, &[area], target).scrim;
    let pixels = sidebar_pixels(resolved, area.width);
    let passes = |s: Option<&Scrim>| {
        pixels.iter().all(|&bg| {
            let bg = match s {
                None => bg,
                Some(s) => over(
                    [s.rgb.0 / 255.0, s.rgb.1 / 255.0, s.rgb.2 / 255.0],
                    s.alpha,
                    bg,
                ),
            };
            worst_tone(bg, resolved.dark, high) >= target
        })
    };
    if first.is_none() && passes(None) {
        return None;
    }
    let mut s = first.unwrap_or(Scrim {
        rgb: if resolved.dark {
            onyx_core::theme::Rgb(0.0, 0.0, 0.0)
        } else {
            onyx_core::theme::Rgb(255.0, 255.0, 255.0)
        },
        alpha: 0.0,
    });
    while s.alpha < 1.0 && !passes(Some(&s)) {
        s.alpha = ((s.alpha * 100.0).round() + 1.0) / 100.0;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::theme::gradient::Env;
    use onyx_core::theme::presets::PRESETS;
    use onyx_core::theme::{DarkStyle, Dot, DotKind, Harmony, Point, Scheme, SpaceTheme};

    fn dots(colours: &[[f64; 3]]) -> SpaceTheme {
        SpaceTheme {
            dots: colours
                .iter()
                .enumerate()
                .map(|(i, c)| Dot {
                    rgb: onyx_core::theme::Rgb(c[0], c[1], c[2]),
                    position: Point { x: 0.5, y: 0.5 },
                    primary: i == 0,
                    lightness: 80,
                    kind: DotKind::ExplicitLightness,
                    custom: false,
                })
                .collect(),
            harmony: Harmony::Floating,
            ..SpaceTheme::default()
        }
    }

    /// Presets plus synthetic one-, two- and three-dot gradients (no pink), in every scheme and
    /// dark style, with and without reduced transparency.
    fn themes() -> Vec<SpaceTheme> {
        let mut out: Vec<SpaceTheme> = PRESETS.iter().map(|p| p.theme()).collect();
        out.push(dots(&[[128.0, 128.0, 128.0]]));
        out.push(dots(&[[250.0, 250.0, 245.0], [240.0, 220.0, 60.0]]));
        out.push(dots(&[
            [40.0, 150.0, 140.0],
            [240.0, 200.0, 60.0],
            [27.0, 42.0, 74.0],
        ]));
        out.push(dots(&[
            [120.0, 200.0, 90.0],
            [70.0, 130.0, 220.0],
            [250.0, 240.0, 200.0],
        ]));
        let mut all = Vec::new();
        for t in out {
            for scheme in [Scheme::Auto, Scheme::Light, Scheme::Dark] {
                for opacity in [0.3, 0.55, 0.8] {
                    all.push(SpaceTheme {
                        scheme,
                        opacity,
                        ..t.clone()
                    });
                }
            }
        }
        all
    }

    #[test]
    fn every_tone_reads_after_the_scrim() {
        for target in [contrast::WCAG_AA, contrast::WCAG_AAA] {
            for theme in themes() {
                for dark_style in [DarkStyle::Default, DarkStyle::Night, DarkStyle::Colorful] {
                    for (system_dark, reduce) in [(false, false), (true, false), (true, true)] {
                        let env = Env {
                            system_dark,
                            dark_style,
                            reduce_transparency: reduce,
                            ..Env::default()
                        };
                        let r = theme.resolve(&env);
                        let s = scrim(&r, 0.2, target);
                        for bg in sidebar_pixels(&r, 0.2) {
                            let bg = match &s {
                                None => bg,
                                Some(s) => over(
                                    [s.rgb.0 / 255.0, s.rgb.1 / 255.0, s.rgb.2 / 255.0],
                                    s.alpha,
                                    bg,
                                ),
                            };
                            let c = worst_tone(bg, r.dark, target > contrast::WCAG_AA);
                            assert!(c >= target, "{theme:?} {env:?}: {c:.2} < {target}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn plain_dark_theme_needs_no_scrim() {
        let r = dots(&[[27.0, 42.0, 74.0]]).resolve(&Env::default());
        assert!(r.dark);
        assert_eq!(scrim(&r, 0.2, contrast::WCAG_AA), None);
    }

    #[test]
    fn image_size_rounds_up_to_64_at_quarter_scale() {
        assert_eq!(image_size_for(2560.0, 1600.0), (640, 448));
        assert_eq!(image_size_for(1.0, 1.0), (64, 64));
        // Within one step, a resize reuses the image.
        assert_eq!(
            image_size_for(2500.0, 1590.0),
            image_size_for(2540.0, 1600.0)
        );
    }
}
