//! Zen's gradient constants (`ZenGradientGenerator.mjs`, tag 1.25b, lines 7–30) and the
//! picker's macOS opacity range (`theme-picker.inc`). Copied exactly.

pub const MIN_LAYER_ALPHA: f64 = 0.2; // kMinLayerAlpha
pub const MAX_LAYER_ALPHA: f64 = 0.88; // kMaxLayerAlpha
pub const MIN_TRANSLUCENT_LAYER_ALPHA: f64 = 0.85; // kMinTranslucentLayerAlpha
pub const MIN_WINDOW_ALPHA: f64 = 0.35; // kMinWindowAlpha
pub const MAX_WINDOW_ALPHA: f64 = 1.0; // kMaxWindowAlpha
pub const TEXT_OPACITY: f64 = 0.9; // kTextOpacity
pub const TEXT_TINT: f64 = 0.12; // kTextTint
pub const GRADIENT_STOPS: usize = 12; // kGradientStops
pub const GRADIENT_CHROMA: f64 = 0.0; // kGradientChroma
pub const GRADIENT_HUE_EASE: f64 = 0.0; // kGradientHueEase
pub const BASE_GRADIENT_START: f64 = 0.0; // kBaseGradientStart
pub const BASE_GRADIENT_END: f64 = 0.75; // kBaseGradientEnd
pub const OVERLAY_START: f64 = 0.0; // kOverlayStart
pub const OVERLAY_END: f64 = 1.0; // kOverlayEnd
pub const OVERLAY_MAX_ALPHA: f64 = 0.9; // kOverlayMaxAlpha
pub const OVERLAY_STRIPS: usize = 64; // kOverlayStrips
pub const OVERLAY_ANGLE: f64 = 180.0; // kOverlayAngle
pub const OVERLAY_REFERENCE_ASPECT: f64 = 16.0 / 10.0; // kOverlayReferenceAspect
pub const DARK_UNDERLAY: [f64; 3] = [19.0, 19.0, 19.0]; // kDarkUnderlay
pub const LIGHT_UNDERLAY: [f64; 3] = [255.0, 255.0, 255.0]; // kLightUnderlay
pub const CUSTOM_GRADIENT_ANGLE: f64 = -30.0; // kCustomGradientAngle
pub const GRAIN_DEFAULT: f64 = 10.0 / 16.0; // kGrainDefault
/// The picker allows three dots.
pub const MAX_DOTS: usize = 3;
/// macOS opacity slider range and default (`theme-picker.inc`).
pub const MIN_OPACITY: f64 = 0.30;
pub const MAX_OPACITY: f64 = 0.80;
pub const DEFAULT_OPACITY: f64 = 0.4;

use super::color::{Rgb, contrast_ratio, hsl_to_rgb, mix_base, mix_in_linear, rgb_to_hsl};
use super::{DarkStyle, Dot, Scheme, SpaceTheme, Texture};

/// What the platform tells the resolver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Env {
    pub system_dark: bool,
    pub dark_style: DarkStyle,
    /// Zen's `zen.theme.dark-mode-bias`.
    pub dark_mode_bias: f64,
    /// Zen's `zen.theme.use-system-colors`.
    pub use_system_colors: bool,
    /// Zen's `acrylic-sidebar`: the toolbar paint lets the window show through.
    pub translucent_toolbar: bool,
    pub reduce_transparency: bool,
}

impl Default for Env {
    fn default() -> Self {
        Env {
            system_dark: false,
            dark_style: DarkStyle::Default,
            dark_mode_bias: 0.3,
            use_system_colors: false,
            translucent_toolbar: false,
            reduce_transparency: false,
        }
    }
}

/// A gradient stop: straight (not premultiplied) RGBA, each 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub rgba: [f64; 4],
    pub location: f64,
}

/// A theme turned into paint.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub dark: bool,
    /// What the colour layers sit over: Zen's `underlay`, black for the Night style.
    pub underlay: Rgb,
    /// `Some(deg)` (CSS angle) for a gradient with a custom colour; `None` runs `background`
    /// and `toolbar` along [`base_line`].
    pub angle: Option<f64>,
    pub background: Vec<Stop>,
    pub toolbar: Vec<Stop>,
    /// `OVERLAY_STRIPS` vertical strips (left to right), each top to bottom, when there are
    /// three dots. Drawn over `background` only.
    pub overlay: Option<Vec<Vec<Stop>>>,
    /// The title colour. Zen draws it at `TEXT_OPACITY`.
    pub text: Rgb,
    /// A quieter label colour: `text` softened 15% toward the underlay.
    pub secondary_text: Rgb,
    pub accent: Rgb,
    pub texture: Texture,
    pub texture_opacity: f64,
}

/// Position of the slider inside its range, 0–1 (Zen's `layerIntensity`).
pub fn layer_intensity(opacity: f64) -> f64 {
    ((opacity - MIN_OPACITY) / (MAX_OPACITY - MIN_OPACITY)).clamp(0.0, 1.0)
}

/// Alpha of the colour layer over the underlay (Zen's `layerAlpha`).
pub fn layer_alpha(opacity: f64) -> f64 {
    MIN_LAYER_ALPHA + (MAX_LAYER_ALPHA - MIN_LAYER_ALPHA) * layer_intensity(opacity).powi(2)
}

fn translucent_layer_alpha(opacity: f64) -> f64 {
    MIN_TRANSLUCENT_LAYER_ALPHA
        + (MAX_LAYER_ALPHA - MIN_TRANSLUCENT_LAYER_ALPHA) * layer_intensity(opacity).powi(2)
}

fn window_alpha(opacity: f64) -> f64 {
    MIN_WINDOW_ALPHA + (MAX_WINDOW_ALPHA - MIN_WINDOW_ALPHA) * layer_intensity(opacity).powi(2)
}

/// Zen's `blendColors`: `a * p + b * (1 - p)`, rounded, `p` as a percentage.
fn blend(a: Rgb, b: Rgb, percent: f64) -> Rgb {
    let p = percent / 100.0;
    Rgb(
        (a.0 * p + b.0 * (1.0 - p)).round(),
        (a.1 * p + b.1 * (1.0 - p)).round(),
        (a.2 * p + b.2 * (1.0 - p)).round(),
    )
}

/// Zen's `titleColors`: (light theme's text, dark theme's text).
fn title_colors(accent: Rgb) -> (Rgb, Rgb) {
    (
        blend(accent, Rgb(0.0, 0.0, 0.0), TEXT_TINT * 100.0),
        blend(accent, Rgb(255.0, 255.0, 255.0), TEXT_TINT * 100.0),
    )
}

/// Zen's `shouldBeDarkMode` on the translucent path.
pub fn should_be_dark(primary: Rgb, env: &Env) -> bool {
    if env.use_system_colors {
        return env.system_dark;
    }
    let (light_title, dark_title) = title_colors(primary);
    let bias = if env.dark_mode_bias.is_finite() {
        env.dark_mode_bias
    } else {
        0.0
    };
    let dark_text = blend(dark_title, primary, TEXT_OPACITY * 100.0);
    let light_text = blend(light_title, primary, (TEXT_OPACITY - bias) * 100.0);
    contrast_ratio(primary, dark_text) > contrast_ratio(primary, light_text)
}

/// Zen's `getAccentColorForUI`.
fn accent_for_ui(accent: Rgb, dark: bool, system_dark: bool) -> Rgb {
    if dark || (accent.0 == accent.1 && accent.1 == accent.2) {
        return accent;
    }
    let (h, s, l) = rgb_to_hsl(accent);
    let target = if system_dark { 0.62 } else { 0.42 };
    hsl_to_rgb(h / 360.0, (s + 0.3).min(1.0), l * 0.4 + target * 0.6)
}

/// The gradient line of the base gradient, as pixel points `(start, end)`: stop location `p`
/// sits at `start + p * (end - start)`, and colours run along `end - start`. This is Zen's
/// `zen-browser-ui.css` geometry with tilt 1.
pub fn base_line(width: f64, height: f64) -> ([f64; 2], [f64; 2]) {
    let tan = height / width;
    let dx = width.min(width / tan);
    let dy = height.min(height * tan);
    let (x0, y0) = ((width - dx) / 2.0, (height - dy) / 2.0);
    ([x0, y0], [x0 + dx, y0 + dy])
}

struct Paint {
    dark_style: DarkStyle,
    opacity: f64,
    underlay: [f64; 3],
    reduce: bool,
}

impl Paint {
    fn styled(&self, alpha: f64) -> f64 {
        match self.dark_style {
            DarkStyle::Night => alpha.min(MIN_LAYER_ALPHA),
            DarkStyle::Colorful => MAX_LAYER_ALPHA,
            DarkStyle::Default => alpha,
        }
    }

    fn paint_alpha(&self, translucent: bool) -> f64 {
        self.styled(if translucent {
            translucent_layer_alpha(self.opacity)
        } else {
            layer_alpha(self.opacity)
        })
    }

    /// How much of the window shows through (Zen's `windowAlpha`); none when reduced.
    fn show_through(&self, translucent: bool) -> f64 {
        if translucent && !self.reduce {
            window_alpha(self.opacity)
        } else {
            1.0
        }
    }

    fn composite(&self, rgb: Rgb, alpha: f64) -> [f64; 3] {
        let ch = |c: f64, u: f64| c * alpha + u * (1.0 - alpha);
        [
            ch(rgb.0, self.underlay[0]),
            ch(rgb.1, self.underlay[1]),
            ch(rgb.2, self.underlay[2]),
        ]
    }

    /// Zen's `#colorStop`.
    fn color_stop(&self, rgb: Rgb, translucent: bool, alpha_scale: f64) -> [f64; 4] {
        let c = self.composite(rgb, self.paint_alpha(translucent));
        [
            c[0].round() / 255.0,
            c[1].round() / 255.0,
            c[2].round() / 255.0,
            self.show_through(translucent) * alpha_scale,
        ]
    }

    /// Zen's `#solveOverlayStop`: the colour and alpha of an overlay stop such that painting
    /// it over `under` gives `target`.
    fn solve_overlay_stop(
        &self,
        base: Rgb,
        overlay: Rgb,
        t: f64,
        translucent: bool,
    ) -> ([f64; 3], f64) {
        let a = self.paint_alpha(translucent);
        let under = self.composite(base, a);
        let target = self.composite(mix_in_linear(base, overlay, t * OVERLAY_MAX_ALPHA), a);
        let mut alpha = t * OVERLAY_MAX_ALPHA;
        for ch in 0..3 {
            let (u, v) = (under[ch], target[ch]);
            if v < u && u > 0.0 {
                alpha = alpha.max((u - v) / u);
            } else if v > u && u < 255.0 {
                alpha = alpha.max((v - u) / (255.0 - u));
            }
        }
        let alpha = alpha.min(1.0);
        let colour =
            [0, 1, 2].map(|c| ((target[c] - under[c] * (1.0 - alpha)) / alpha).clamp(0.0, 255.0));
        (colour, alpha)
    }
}

/// Zen's `#baseMixAt(u, v)`: how far along the base gradient the point (u, v) of the unit
/// window is, for a 16:10 reference window.
fn base_mix_at(u: f64, v: f64) -> f64 {
    let tan = 1.0 / OVERLAY_REFERENCE_ASPECT;
    let dx = (1.0_f64).min(1.0 / tan);
    let dy = (1.0_f64).min(tan);
    let (ax, ay) = (0.5 - dx / 2.0, 0.5 - dy / 2.0);
    let t = (((u - ax) * dx + (v - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((t - BASE_GRADIENT_START) / (BASE_GRADIENT_END - BASE_GRADIENT_START)).clamp(0.0, 1.0)
}

/// How strong a texture is at the knob's maximum. Nook's `themeGrainOpacity`: the speck tiles
/// are full black and white, so anything much above 0.4 reads as noise over the sidebar text
/// (Zen's own grain image is far fainter than ours, so its 0.7 does not carry over).
fn texture_alpha(t: Texture) -> f64 {
    match t {
        Texture::None => 0.0,
        _ => 0.4,
    }
}

fn flat(rgba: [f64; 4]) -> Vec<Stop> {
    vec![
        Stop {
            rgba,
            location: 0.0,
        },
        Stop {
            rgba,
            location: 1.0,
        },
    ]
}

impl SpaceTheme {
    /// Turns the theme into gradient stops, text colours and an accent (Zen's `getGradient`,
    /// `shouldBeDarkMode`, `titleColors` and `getAccentColorForUI`).
    pub fn resolve(&self, env: &Env) -> Resolved {
        let mut dots: Vec<&Dot> = self.dots.iter().take(MAX_DOTS).collect();
        dots.sort_by_key(|d| !d.primary); // stable: the primary first
        let dark = match self.scheme {
            Scheme::Dark => true,
            Scheme::Light => false,
            Scheme::Auto => match dots.first() {
                Some(d) => should_be_dark(d.rgb, env),
                None => env.system_dark,
            },
        };
        let style = if dark {
            env.dark_style
        } else {
            DarkStyle::Default
        };
        let underlay = match (dark, style) {
            (true, DarkStyle::Night) => [0.0; 3],
            (true, _) => DARK_UNDERLAY,
            (false, _) => LIGHT_UNDERLAY,
        };
        let paint = Paint {
            dark_style: style,
            opacity: self.opacity,
            underlay,
            reduce: env.reduce_transparency,
        };
        let tb = env.translucent_toolbar;
        let (text_base, accent_base) = match dots.first() {
            Some(d) => (d.rgb, d.rgb),
            None => (Rgb(128.0, 128.0, 128.0), Rgb(128.0, 128.0, 128.0)),
        };
        let (light_title, dark_title) = title_colors(text_base);
        let mut text = if dark { dark_title } else { light_title };
        if dots.is_empty() {
            text = if dark {
                Rgb(235.0, 235.0, 240.0)
            } else {
                Rgb(30.0, 30.0, 34.0)
            };
        }
        let underlay_rgb = Rgb::from_arr3(underlay);
        let secondary_text = blend(text, underlay_rgb, 85.0);
        let (mut angle, mut overlay) = (None, None);
        let (background, toolbar);
        match dots.len() {
            0 => {
                // Zen's empty theme; the opaque fallbacks when transparency is reduced.
                let bg = match (env.reduce_transparency, dark) {
                    (true, true) => [19.0 / 255.0, 19.0 / 255.0, 19.0 / 255.0, 1.0],
                    (true, false) => [233.0 / 255.0, 233.0 / 255.0, 233.0 / 255.0, 1.0],
                    (false, true) => [0.0, 0.0, 0.0, 0.4],
                    (false, false) => [0.0, 0.0, 0.0, 0.0],
                };
                let base = if dark {
                    [23.0, 23.0, 26.0]
                } else {
                    [240.0, 240.0, 244.0]
                };
                let a = if tb && !env.reduce_transparency {
                    0.6
                } else {
                    1.0
                };
                background = flat(bg);
                toolbar = flat([base[0] / 255.0, base[1] / 255.0, base[2] / 255.0, a]);
            }
            1 => {
                let one = |translucent: bool| {
                    if dots[0].custom {
                        let c = dots[0].rgb;
                        [c.0 / 255.0, c.1 / 255.0, c.2 / 255.0, 1.0]
                    } else {
                        paint.color_stop(dots[0].rgb, translucent, 1.0)
                    }
                };
                background = flat(one(true));
                toolbar = flat(one(tb));
            }
            n if dots.iter().any(|d| d.custom) => {
                angle = Some(CUSTOM_GRADIENT_ANGLE);
                let stops = |translucent: bool| -> Vec<Stop> {
                    dots.iter()
                        .enumerate()
                        .map(|(i, d)| Stop {
                            rgba: if d.custom {
                                [d.rgb.0 / 255.0, d.rgb.1 / 255.0, d.rgb.2 / 255.0, 1.0]
                            } else {
                                paint.color_stop(d.rgb, translucent, 1.0)
                            },
                            location: i as f64 / (n - 1) as f64,
                        })
                        .collect()
                };
                background = stops(true);
                toolbar = stops(tb);
            }
            n => {
                let (a, b) = (dots[0].rgb, dots[1].rgb);
                let via = dots.get(2).map(|d| d.rgb);
                let base = |translucent: bool| -> Vec<Stop> {
                    (0..GRADIENT_STOPS)
                        .map(|i| {
                            let position = i as f64 / (GRADIENT_STOPS - 1) as f64;
                            let t = ((position - BASE_GRADIENT_START)
                                / (BASE_GRADIENT_END - BASE_GRADIENT_START))
                                .clamp(0.0, 1.0);
                            Stop {
                                rgba: paint.color_stop(mix_base(a, b, t, via), translucent, 1.0),
                                location: position,
                            }
                        })
                        .collect()
                };
                background = base(true);
                toolbar = base(tb);
                if n > 2 {
                    let third = dots[2].rgb;
                    let show = paint.show_through(true);
                    overlay = Some(
                        (0..OVERLAY_STRIPS)
                            .map(|i| {
                                let u = (i as f64 + 0.5) / OVERLAY_STRIPS as f64;
                                let mut stops = vec![Stop {
                                    rgba: [0.0; 4],
                                    location: OVERLAY_START,
                                }];
                                for j in 1..GRADIENT_STOPS {
                                    let t = j as f64 / (GRADIENT_STOPS - 1) as f64;
                                    let v = OVERLAY_START + t * (OVERLAY_END - OVERLAY_START);
                                    let mix = mix_base(a, b, base_mix_at(u, v), Some(third));
                                    let (c, alpha) = paint.solve_overlay_stop(mix, third, t, true);
                                    stops.push(Stop {
                                        rgba: [
                                            c[0] / 255.0,
                                            c[1] / 255.0,
                                            c[2] / 255.0,
                                            show * alpha,
                                        ],
                                        location: v,
                                    });
                                }
                                stops
                            })
                            .collect(),
                    );
                }
            }
        }
        Resolved {
            dark,
            underlay: underlay_rgb,
            angle,
            background,
            toolbar,
            overlay,
            text,
            secondary_text,
            accent: accent_for_ui(accent_base, dark, env.system_dark),
            texture: self.texture_kind,
            texture_opacity: self.texture * texture_alpha(self.texture_kind),
        }
    }
}

impl Rgb {
    fn from_arr3(a: [f64; 3]) -> Rgb {
        Rgb(a[0], a[1], a[2])
    }
}

/// One colour of `stops` at `p`, interpolated in premultiplied space like CSS; before the first
/// stop and after the last it holds the end colour. Returns premultiplied RGBA 0–1.
fn sample(stops: &[Stop], p: f64) -> [f64; 4] {
    let pm = |s: &Stop| {
        [
            s.rgba[0] * s.rgba[3],
            s.rgba[1] * s.rgba[3],
            s.rgba[2] * s.rgba[3],
            s.rgba[3],
        ]
    };
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
        return [0.0; 4];
    };
    if p <= first.location {
        return pm(first);
    }
    for w in stops.windows(2) {
        if p <= w[1].location {
            let span = w[1].location - w[0].location;
            let f = if span <= 0.0 {
                1.0
            } else {
                (p - w[0].location) / span
            };
            let (a, b) = (pm(&w[0]), pm(&w[1]));
            return [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * f);
        }
    }
    pm(last)
}

/// Paints the background layers into premultiplied RGBA8 (row-major, top row first): the base
/// gradient, then the overlay strips. This is the paint layer only; the window material or the
/// underlay shows through its alpha. Used for the three-dot image and for contrast sampling.
pub fn rasterize(resolved: &Resolved, width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (f64::from(width), f64::from(height));
    let mut out = Vec::with_capacity(width as usize * height as usize * 4);
    let (p0, p1) = base_line(w, h);
    let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
    let css = resolved.angle.map(|deg| {
        // A CSS gradient line through the centre at `deg` (0 = up, clockwise).
        let rad = deg.to_radians();
        let dir = (rad.sin(), -rad.cos());
        (dir, rad.sin().abs() * w + rad.cos().abs() * h)
    });
    let strips = resolved.overlay.as_deref();
    for y in 0..height {
        let py = f64::from(y) + 0.5;
        for x in 0..width {
            let px = f64::from(x) + 0.5;
            let p = match css {
                Some((dir, len)) => ((px - w / 2.0) * dir.0 + (py - h / 2.0) * dir.1) / len + 0.5,
                None => ((px - p0[0]) * dx + (py - p0[1]) * dy) / (dx * dx + dy * dy),
            };
            let mut c = sample(&resolved.background, p.clamp(0.0, 1.0));
            if let Some(strips) = strips {
                let i = ((px / w * strips.len() as f64) as usize).min(strips.len() - 1);
                let o = sample(&strips[i], (py / h).clamp(0.0, 1.0));
                c = [0, 1, 2, 3].map(|k| o[k] + c[k] * (1.0 - o[3]));
            }
            out.extend(c.map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{DotKind, Harmony, Point};

    fn dot(rgb: [f64; 3], primary: bool) -> Dot {
        Dot {
            rgb: Rgb(rgb[0], rgb[1], rgb[2]),
            position: Point { x: 0.5, y: 0.5 },
            primary,
            lightness: 80,
            kind: DotKind::ExplicitLightness,
            custom: false,
        }
    }

    fn theme(colours: &[[f64; 3]]) -> SpaceTheme {
        SpaceTheme {
            dots: colours
                .iter()
                .enumerate()
                .map(|(i, c)| dot(*c, i == 0))
                .collect(),
            harmony: Harmony::Floating,
            ..SpaceTheme::default()
        }
    }

    const NAVY: [f64; 3] = [27.0, 42.0, 74.0];
    const PALE: [f64; 3] = [242.0, 234.0, 228.0];
    const TEAL: [f64; 3] = [40.0, 150.0, 140.0];
    const GOLD: [f64; 3] = [240.0, 200.0, 60.0];

    #[test]
    fn layer_alpha_at_slider_ends() {
        assert!((layer_alpha(0.30) - MIN_LAYER_ALPHA).abs() < 1e-12);
        assert!((layer_alpha(0.80) - MAX_LAYER_ALPHA).abs() < 1e-12);
        let i = (0.55 - 0.30) / 0.50;
        assert!((layer_alpha(0.55) - (0.2 + 0.68 * i * i)).abs() < 1e-12);
        // Out-of-range opacities clamp.
        assert_eq!(layer_alpha(5.0), layer_alpha(0.80));
    }

    #[test]
    fn two_dots_give_twelve_stops_ending_at_second_colour() {
        let t = theme(&[NAVY, TEAL]);
        let r = t.resolve(&Env {
            system_dark: false,
            ..Env::default()
        });
        assert_eq!(r.background.len(), GRADIENT_STOPS);
        assert_eq!(r.background[0].location, 0.0);
        assert!((r.background[11].location - 1.0).abs() < 1e-12);
        assert!(r.overlay.is_none());
        let paint = Paint {
            dark_style: DarkStyle::Default,
            opacity: t.opacity,
            underlay: if r.dark {
                DARK_UNDERLAY
            } else {
                LIGHT_UNDERLAY
            },
            reduce: false,
        };
        let want = paint.color_stop(Rgb(TEAL[0], TEAL[1], TEAL[2]), true, 1.0);
        for (a, b) in r.background[11].rgba.iter().zip(want) {
            assert!(
                (a - b).abs() < 2.0 / 255.0,
                "{:?} vs {want:?}",
                r.background[11].rgba
            );
        }
    }

    #[test]
    fn three_dots_add_64_overlay_strips() {
        let r = theme(&[NAVY, TEAL, GOLD]).resolve(&Env::default());
        let strips = r.overlay.unwrap();
        assert_eq!(strips.len(), OVERLAY_STRIPS);
        assert!(
            strips
                .iter()
                .all(|s| s.len() == GRADIENT_STOPS && s[0].rgba == [0.0; 4])
        );
        assert!(strips[0].last().unwrap().rgba[3] > 0.0);
    }

    #[test]
    fn scheme_forces_dark_and_light() {
        let mut t = theme(&[PALE]);
        t.scheme = Scheme::Dark;
        assert!(t.resolve(&Env::default()).dark);
        let mut t = theme(&[NAVY]);
        t.scheme = Scheme::Light;
        assert!(
            !t.resolve(&Env {
                system_dark: true,
                ..Env::default()
            })
            .dark
        );
    }

    #[test]
    fn auto_picks_dark_for_dark_primary_and_light_for_pale_primary() {
        assert!(theme(&[NAVY]).resolve(&Env::default()).dark);
        assert!(!theme(&[PALE]).resolve(&Env::default()).dark);
    }

    #[test]
    fn use_system_colors_follows_system() {
        let env = |d| Env {
            system_dark: d,
            use_system_colors: true,
            ..Env::default()
        };
        assert!(theme(&[PALE]).resolve(&env(true)).dark);
        assert!(!theme(&[NAVY]).resolve(&env(false)).dark);
    }

    #[test]
    fn night_style_uses_black_underlay() {
        let mut t = theme(&[NAVY, TEAL]);
        t.scheme = Scheme::Dark;
        let night = t.resolve(&Env {
            dark_style: DarkStyle::Night,
            ..Env::default()
        });
        assert_eq!(night.underlay, Rgb(0.0, 0.0, 0.0));
        let default = t.resolve(&Env::default());
        assert_eq!(default.underlay, Rgb(19.0, 19.0, 19.0));
        // Capped layer alpha leaves the colour mostly black.
        assert!(night.background[0].rgba[0] < default.background[0].rgba[0]);
        // The style is ignored when the theme is light.
        let mut l = t.clone();
        l.scheme = Scheme::Light;
        let light = l.resolve(&Env {
            dark_style: DarkStyle::Night,
            ..Env::default()
        });
        assert_eq!(light.underlay, Rgb(255.0, 255.0, 255.0));
    }

    #[test]
    fn colorful_style_uses_max_alpha() {
        let mut t = theme(&[TEAL]);
        t.scheme = Scheme::Dark;
        t.opacity = 0.30;
        let colorful = t.resolve(&Env {
            dark_style: DarkStyle::Colorful,
            ..Env::default()
        });
        let default = t.resolve(&Env::default());
        let paint = Paint {
            dark_style: DarkStyle::Colorful,
            opacity: 0.30,
            underlay: DARK_UNDERLAY,
            reduce: false,
        };
        assert_eq!(paint.paint_alpha(true), MAX_LAYER_ALPHA);
        assert!(colorful.background[0].rgba[1] > default.background[0].rgba[1] - 1e-9);
    }

    #[test]
    fn reduce_transparency_makes_every_stop_opaque() {
        let env = Env {
            reduce_transparency: true,
            translucent_toolbar: true,
            ..Env::default()
        };
        for colours in [
            &[][..],
            &[TEAL][..],
            &[NAVY, TEAL][..],
            &[NAVY, TEAL, GOLD][..],
        ] {
            for dark in [false, true] {
                let mut t = theme(colours);
                t.scheme = if dark { Scheme::Dark } else { Scheme::Light };
                let r = t.resolve(&env);
                assert!(
                    r.background
                        .iter()
                        .chain(&r.toolbar)
                        .all(|s| s.rgba[3] == 1.0),
                    "{colours:?}"
                );
                if colours.len() == 3 {
                    let px = rasterize(&r, 16, 10);
                    assert!(px.chunks(4).all(|p| p[3] == 255));
                }
            }
        }
    }

    #[test]
    fn no_dots_uses_zen_empty_background() {
        let light = SpaceTheme::default().resolve(&Env::default());
        assert_eq!(light.background[0].rgba, [0.0; 4]);
        assert_eq!(
            light.toolbar[0].rgba,
            [240.0 / 255.0, 240.0 / 255.0, 244.0 / 255.0, 1.0]
        );
        let dark = SpaceTheme::default().resolve(&Env {
            system_dark: true,
            translucent_toolbar: true,
            ..Env::default()
        });
        assert_eq!(dark.background[0].rgba, [0.0, 0.0, 0.0, 0.4]);
        assert_eq!(dark.toolbar[0].rgba[3], 0.6);
    }

    #[test]
    fn rasterize_corners_match_first_and_last_stop() {
        let r = theme(&[NAVY, TEAL]).resolve(&Env {
            reduce_transparency: true,
            ..Env::default()
        });
        let (w, h) = (64u32, 40u32);
        let px = rasterize(&r, w, h);
        let at = |x: u32, y: u32| &px[((y * w + x) * 4) as usize..][..4];
        let want = |s: &Stop| s.rgba.map(|v| (v * 255.0).round());
        let (first, last) = (want(&r.background[0]), want(r.background.last().unwrap()));
        for (got, want) in at(0, 0).iter().zip(first) {
            assert!(
                (f64::from(*got) - want).abs() <= 2.0,
                "{:?} vs {first:?}",
                at(0, 0)
            );
        }
        for (got, want) in at(w - 1, h - 1).iter().zip(last) {
            assert!(
                (f64::from(*got) - want).abs() <= 2.0,
                "{:?} vs {last:?}",
                at(w - 1, h - 1)
            );
        }
    }

    #[test]
    fn custom_dot_paints_exactly_and_uses_the_custom_angle() {
        let mut t = theme(&[TEAL, NAVY]);
        t.dots[1].custom = true;
        let r = t.resolve(&Env::default());
        assert_eq!(r.angle, Some(CUSTOM_GRADIENT_ANGLE));
        assert_eq!(
            r.background[1].rgba,
            [NAVY[0] / 255.0, NAVY[1] / 255.0, NAVY[2] / 255.0, 1.0]
        );
        assert_eq!(r.background.len(), 2);
    }

    #[test]
    fn base_line_for_16_10_window() {
        let (p0, p1) = base_line(1600.0, 1000.0);
        assert_eq!(p0, [0.0, 187.5]);
        assert_eq!(p1, [1600.0, 812.5]);
    }
}
