//! The space's look, as plain numbers: the sidebar's tones (ink, glass, hover, selection) for
//! dark and light, the scrim that keeps them readable over the space's theme, and the size the
//! painted gradient image is rendered at.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use onyx_core::theme::contrast::{self, Scrim, TextArea};
use onyx_core::theme::gradient::{Resolved, rasterize};
use onyx_core::theme::overrides::{BASE_RADIUS, BASE_ROW_HEIGHT, Overrides};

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

/// The theme's overrides as the sidebar, bar and toasts read them. Colours are sRGB 0–1;
/// `None` is Auto, which gives today's look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    pub ink: Option<Rgb>,
    pub ink2: Option<Rgb>,
    pub selected: Option<Rgb>,
    pub hover: Option<Rgb>,
    pub tint: Option<Rgb>,
    pub tint_alpha: f64,
    pub accent: Option<Rgb>,
    pub radius: f64,
    /// The theme sets a radius of its own (otherwise the square toast stays square).
    pub custom_radius: bool,
    pub row_height: f64,
    /// The accent comes from Settings, so selected rows take a soft wash of it.
    pub accent_wash: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            ink: None,
            ink2: None,
            selected: None,
            hover: None,
            tint: None,
            tint_alpha: 0.0,
            accent: None,
            radius: BASE_RADIUS,
            custom_radius: false,
            row_height: BASE_ROW_HEIGHT,
            accent_wash: false,
        }
    }
}

/// Alpha an overridden selected or hover colour is painted at (a picked colour must show).
const SELECTED_ALPHA: f64 = 0.55;
const HOVER_ALPHA: f64 = 0.35;
/// The tint's strength when it is set without an opacity.
const TINT_ALPHA: f64 = 0.5;

fn unit(c: onyx_core::theme::Rgb) -> Rgb {
    [c.0 / 255.0, c.1 / 255.0, c.2 / 255.0]
}

impl From<&Overrides> for Look {
    fn from(o: &Overrides) -> Look {
        Look {
            ink: o.text_primary.map(unit),
            ink2: o.text_secondary.map(unit),
            selected: o.selected_row.map(unit),
            hover: o.hover_row.map(unit),
            tint: o.sidebar_tint.map(unit),
            tint_alpha: if o.sidebar_tint.is_some() {
                o.sidebar_opacity.unwrap_or(TINT_ALPHA)
            } else {
                0.0
            },
            accent: o.accent.map(unit),
            radius: o.effective_radius(),
            custom_radius: o.corner_radius.is_some(),
            row_height: o.effective_row_height(),
            accent_wash: false,
        }
    }
}

impl Look {
    /// This look with the Settings accent (`ui.accent`) and tab density (`layout.tab_density`)
    /// applied: a space theme's own accent and row height win over the accent, the density
    /// scales the row height.
    pub(crate) fn with_globals(mut self, accent: &str, density: &str) -> Look {
        if self.accent.is_none()
            && let Some((_, _, hex)) = onyx_settings::unowned::ACCENT_COLOURS
                .iter()
                .find(|(name, _, _)| *name == accent)
            && let Some(c) = onyx_core::theme::Rgb::from_hex(hex)
        {
            self.accent = Some(unit(c));
            self.accent_wash = true;
        }
        let factor = match density {
            "compact" => 0.85,
            "roomy" => 1.15,
            _ => 1.0,
        };
        self.row_height = (self.row_height * factor).round().clamp(
            onyx_core::theme::overrides::ROW_HEIGHT_MIN,
            onyx_core::theme::overrides::ROW_HEIGHT_MAX,
        );
        self
    }

    /// The user picked their own text colours, so Onyx warns instead of adding a backdrop.
    pub(crate) fn has_text_override(&self) -> bool {
        self.ink.is_some() || self.ink2.is_some()
    }
}

static LOOK: Mutex<Look> = Mutex::new(Look {
    ink: None,
    ink2: None,
    selected: None,
    hover: None,
    tint: None,
    tint_alpha: 0.0,
    accent: None,
    radius: BASE_RADIUS,
    custom_radius: false,
    row_height: BASE_ROW_HEIGHT,
    accent_wash: false,
});

pub(crate) fn look() -> Look {
    *LOOK.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn set_look(l: Look) {
    *LOOK.lock().unwrap_or_else(|e| e.into_inner()) = l;
}

/// A tone's colour and alpha.
pub(crate) fn tone(t: Tone, dark: bool) -> (Rgb, f64) {
    tone_for(t, dark, INCREASE_CONTRAST.load(Ordering::Relaxed), &look())
}

/// A tone under an explicit `look` (the editor's preview draws with its own, not the window's).
pub(crate) fn tone_with(l: &Look, t: Tone, dark: bool) -> (Rgb, f64) {
    tone_for(t, dark, false, l)
}

/// With Increase Contrast every text tone is full ink, so it can reach 7:1. An override
/// replaces the ink (and the quieter text tones) but never the Increase Contrast rule.
fn tone_for(tone: Tone, dark: bool, high: bool, l: &Look) -> (Rgb, f64) {
    let ink = l.ink.unwrap_or(if dark { DARK_INK } else { LIGHT_INK });
    let quiet = l.ink2.unwrap_or(ink);
    let white = [1.0; 3];
    match (tone, dark) {
        (Tone::Ink, _) => (ink, 1.0),
        (Tone::Ink2 | Tone::Ink3, _) if high => (quiet, 1.0),
        (Tone::Ink2, _) if l.ink2.is_some() => (quiet, 1.0),
        (Tone::Ink3, _) if l.ink2.is_some() => (quiet, 0.85),
        (Tone::Ink2, _) => (ink, 0.82),
        (Tone::Ink3, _) => (ink, 0.74),
        (Tone::Glass, true) => (white, 0.07),
        (Tone::Glass, false) => (white, 0.5),
        (Tone::Glass2, true) => (white, 0.12),
        (Tone::Glass2, false) => (white, 0.7),
        (Tone::Hover, _) if l.hover.is_some() => (l.hover.unwrap_or(white), HOVER_ALPHA),
        (Tone::Hover, true) => (white, 0.07),
        (Tone::Hover, false) => (white, 0.3),
        (Tone::Selected, _) if l.selected.is_some() => {
            (l.selected.unwrap_or(white), SELECTED_ALPHA)
        }
        (Tone::Selected, _) if l.accent_wash => {
            (l.accent.unwrap_or(white), if dark { 0.38 } else { 0.28 })
        }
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
fn sidebar_pixels(resolved: &Resolved, width: f64, l: &Look) -> Vec<Rgb> {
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
            let px: Rgb = std::array::from_fn(|i| f64::from(p[i]) / 255.0 + under[i] * rest);
            out.push(match l.tint {
                Some(t) => over(t, l.tint_alpha, px),
                None => px,
            });
        }
    }
    out
}

/// The worst contrast of the sidebar's text tones (and the selected row) over `bg`.
fn worst_tone(bg: Rgb, dark: bool, high: bool, l: &Look) -> f64 {
    let (sel, a) = tone_for(Tone::Selected, dark, high, l);
    [Tone::Ink, Tone::Ink2, Tone::Ink3]
        .iter()
        .map(|&t| contrast(tone_for(t, dark, high, l), bg))
        .chain(std::iter::once(contrast(
            tone_for(Tone::Ink, dark, high, l),
            over(sel, a, bg),
        )))
        .fold(f64::INFINITY, f64::min)
}

/// The backdrop that keeps every sidebar text tone at `target` (4.5, or 7 with Increase
/// Contrast, where the tones are full ink) over the painted theme and the sidebar tint, or
/// `None` when they already do. Starts from `contrast::check` for the title ink, then raises
/// the alpha until the faintest tone passes too. Never lowers the target. Text colours the
/// user picked are theirs: no backdrop, the editor warns instead (see [`text_warnings`]).
pub(crate) fn scrim(
    resolved: &Resolved,
    sidebar_share: f64,
    target: f64,
    l: &Look,
) -> Option<Scrim> {
    if l.has_text_override() {
        return None;
    }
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
    // The check over the bare gradient doesn't know about the tint; the loop below does.
    let first = if l.tint.is_some() {
        None
    } else {
        contrast::check(&with_ink, &[area], target).scrim
    };
    let pixels = sidebar_pixels(resolved, area.width, l);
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
            worst_tone(bg, resolved.dark, high, l) >= target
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

/// Warnings for text colours the user picked: the worst contrast of each over the sidebar,
/// when under 4.5:1. Empty when the text is Auto (the scrim keeps that readable).
pub(crate) fn text_warnings(resolved: &Resolved, share: f64, l: &Look) -> Vec<(&'static str, f64)> {
    if !l.has_text_override() {
        return Vec::new();
    }
    let pixels = sidebar_pixels(resolved, share, l);
    let high = false;
    let worst = |t: Tone| {
        pixels
            .iter()
            .map(|&bg| contrast(tone_for(t, resolved.dark, high, l), bg))
            .fold(f64::INFINITY, f64::min)
    };
    let mut out = Vec::new();
    if l.ink.is_some() && worst(Tone::Ink) < contrast::WCAG_AA {
        out.push(("Primary text", worst(Tone::Ink)));
    }
    if l.ink2.is_some() && worst(Tone::Ink2) < contrast::WCAG_AA {
        out.push(("Secondary text", worst(Tone::Ink2)));
    }
    out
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
                        let s = scrim(&r, 0.2, target, &Look::default());
                        for bg in sidebar_pixels(&r, 0.2, &Look::default()) {
                            let bg = match &s {
                                None => bg,
                                Some(s) => over(
                                    [s.rgb.0 / 255.0, s.rgb.1 / 255.0, s.rgb.2 / 255.0],
                                    s.alpha,
                                    bg,
                                ),
                            };
                            let c = worst_tone(
                                bg,
                                r.dark,
                                target > contrast::WCAG_AA,
                                &Look::default(),
                            );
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
        assert_eq!(scrim(&r, 0.2, contrast::WCAG_AA, &Look::default()), None);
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

    fn look_of(f: impl FnOnce(&mut Overrides)) -> Look {
        let mut o = Overrides::default();
        f(&mut o);
        Look::from(&o)
    }

    #[test]
    fn auto_overrides_leave_the_tones_as_they_were() {
        let l = Look::from(&Overrides::default());
        assert_eq!(l, Look::default());
        for dark in [false, true] {
            for t in [
                Tone::Ink,
                Tone::Ink2,
                Tone::Ink3,
                Tone::Glass,
                Tone::Hover,
                Tone::Selected,
            ] {
                let (c, a) = tone_for(t, dark, false, &l);
                let ink = if dark { DARK_INK } else { LIGHT_INK };
                match t {
                    Tone::Ink => assert_eq!((c, a), (ink, 1.0)),
                    Tone::Ink2 => assert_eq!((c, a), (ink, 0.82)),
                    Tone::Ink3 => assert_eq!((c, a), (ink, 0.74)),
                    _ => assert_eq!(c, [1.0; 3]),
                }
            }
        }
    }

    #[test]
    fn overrides_replace_the_tones() {
        let red = onyx_core::theme::Rgb(255.0, 0.0, 0.0);
        let blue = onyx_core::theme::Rgb(0.0, 0.0, 255.0);
        let l = look_of(|o| {
            o.text_primary = Some(red);
            o.selected_row = Some(blue);
            o.hover_row = Some(blue);
        });
        assert_eq!(tone_for(Tone::Ink, true, false, &l), ([1.0, 0.0, 0.0], 1.0));
        // Secondary text follows the primary until it has its own colour.
        assert_eq!(
            tone_for(Tone::Ink2, true, false, &l),
            ([1.0, 0.0, 0.0], 0.82)
        );
        assert_eq!(
            tone_for(Tone::Selected, false, false, &l).0,
            [0.0, 0.0, 1.0]
        );
        assert_eq!(tone_for(Tone::Hover, true, false, &l).0, [0.0, 0.0, 1.0]);
        let l2 = look_of(|o| o.text_secondary = Some(blue));
        assert_eq!(
            tone_for(Tone::Ink2, true, false, &l2),
            ([0.0, 0.0, 1.0], 1.0)
        );
        assert_eq!(
            tone_for(Tone::Ink3, true, false, &l2),
            ([0.0, 0.0, 1.0], 0.85)
        );
    }

    #[test]
    fn geometry_and_tint_follow_the_overrides() {
        let l = look_of(|o| {
            o.corner_radius = Some(16.0);
            o.row_height = Some(44.0);
            o.sidebar_tint = Some(onyx_core::theme::Rgb(0.0, 128.0, 128.0));
        });
        assert_eq!((l.radius, l.row_height, l.tint_alpha), (16.0, 44.0, 0.5));
        let l = look_of(|o| {
            o.sidebar_tint = Some(onyx_core::theme::Rgb(0.0, 0.0, 0.0));
            o.sidebar_opacity = Some(0.9);
        });
        assert_eq!(l.tint_alpha, 0.9);
        // An opacity with no tint paints nothing.
        assert_eq!(look_of(|o| o.sidebar_opacity = Some(0.9)).tint_alpha, 0.0);
    }

    #[test]
    fn text_the_user_picked_is_warned_about_not_scrimmed() {
        let r = dots(&[[27.0, 42.0, 74.0]]).resolve(&Env::default());
        assert!(r.dark);
        let dim = look_of(|o| o.text_primary = Some(onyx_core::theme::Rgb(40.0, 55.0, 90.0)));
        assert_eq!(scrim(&r, 0.2, contrast::WCAG_AA, &dim), None);
        let w = text_warnings(&r, 0.2, &dim);
        assert_eq!(w.len(), 1);
        assert!(w[0].1 < 4.5);
        let fine = look_of(|o| o.text_primary = Some(onyx_core::theme::Rgb(255.0, 255.0, 255.0)));
        assert!(text_warnings(&r, 0.2, &fine).is_empty());
        assert!(text_warnings(&r, 0.2, &Look::default()).is_empty());
    }

    #[test]
    fn a_light_tint_over_a_dark_theme_gets_a_scrim_for_auto_text() {
        let r = dots(&[[27.0, 42.0, 74.0]]).resolve(&Env::default());
        let l = look_of(|o| {
            o.sidebar_tint = Some(onyx_core::theme::Rgb(250.0, 250.0, 250.0));
            o.sidebar_opacity = Some(1.0);
        });
        let s = scrim(&r, 0.2, contrast::WCAG_AA, &l).expect("light light ink needs help");
        assert!(s.alpha > 0.0);
    }
}
