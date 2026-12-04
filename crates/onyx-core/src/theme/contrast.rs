//! WCAG contrast of sidebar and toolbar text on the painted background, and the scrim that
//! lifts it to the target when the gradient alone can't.

use super::color::{Rgb, contrast_ratio, luminance};
use super::gradient::{Resolved, TEXT_OPACITY, rasterize};

pub const WCAG_AA: f64 = 4.5;
pub const WCAG_AAA: f64 = 7.0;

/// The reference raster: 16:10, as Zen's overlay.
const SAMPLE_W: u32 = 64;
const SAMPLE_H: u32 = 40;

/// A rectangle in 0–1 of the window, origin top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextArea {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrim {
    pub rgb: Rgb,
    pub alpha: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contrast {
    /// The lowest ratio over every sampled pixel, before any scrim.
    pub worst: f64,
    /// Set when `worst` is under the target.
    pub scrim: Option<Scrim>,
}

/// The default areas the app passes: the sidebar column and the toolbar strip.
pub const SIDEBAR_AREAS: [TextArea; 2] = [
    TextArea {
        x: 0.0,
        y: 0.06,
        width: 0.22,
        height: 0.94,
    },
    TextArea {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 0.06,
    },
];

/// Painted background pixels inside `areas`, composited over the underlay.
fn samples(resolved: &Resolved, areas: &[TextArea]) -> Vec<Rgb> {
    let px = rasterize(resolved, SAMPLE_W, SAMPLE_H);
    let mut out = Vec::new();
    for a in areas {
        let x0 = ((a.x * f64::from(SAMPLE_W)).floor().max(0.0)) as u32;
        let y0 = ((a.y * f64::from(SAMPLE_H)).floor().max(0.0)) as u32;
        let x1 = (((a.x + a.width) * f64::from(SAMPLE_W)).ceil() as u32).clamp(x0 + 1, SAMPLE_W);
        let y1 = (((a.y + a.height) * f64::from(SAMPLE_H)).ceil() as u32).clamp(y0 + 1, SAMPLE_H);
        for y in y0.min(SAMPLE_H - 1)..y1 {
            for x in x0.min(SAMPLE_W - 1)..x1 {
                let p = &px[((y * SAMPLE_W + x) * 4) as usize..][..4];
                let under = 1.0 - f64::from(p[3]) / 255.0;
                let ch = |i: usize, u: f64| f64::from(p[i]) + u * under;
                out.push(Rgb(
                    ch(0, resolved.underlay.0),
                    ch(1, resolved.underlay.1),
                    ch(2, resolved.underlay.2),
                ));
            }
        }
    }
    out
}

/// Zen draws title text at `TEXT_OPACITY`, so the effective colour is blended with the pixel.
fn ratio(bg: Rgb, text: Rgb) -> f64 {
    let eff = Rgb(
        text.0 * TEXT_OPACITY + bg.0 * (1.0 - TEXT_OPACITY),
        text.1 * TEXT_OPACITY + bg.1 * (1.0 - TEXT_OPACITY),
        text.2 * TEXT_OPACITY + bg.2 * (1.0 - TEXT_OPACITY),
    );
    contrast_ratio(bg, eff)
}

fn under_scrim(bg: Rgb, scrim: Option<&Scrim>) -> Rgb {
    match scrim {
        None => bg,
        Some(s) => {
            let m = |b: f64, c: f64| b * (1.0 - s.alpha) + c * s.alpha;
            Rgb(m(bg.0, s.rgb.0), m(bg.1, s.rgb.1), m(bg.2, s.rgb.2))
        }
    }
}

/// The worst ratio of `resolved.text` over the painted background in `areas`, with `scrim`
/// laid over it if given.
pub fn worst_with_scrim(resolved: &Resolved, areas: &[TextArea], scrim: Option<&Scrim>) -> f64 {
    samples(resolved, areas)
        .into_iter()
        .map(|bg| ratio(under_scrim(bg, scrim), resolved.text))
        .fold(f64::INFINITY, f64::min)
}

/// Rasterises the background at 64 x 40, samples every pixel inside `areas` against
/// `resolved.text`, and returns the worst ratio. When it is under `target`, also returns the
/// smallest scrim (alpha in steps of 0.01; black under light text, white under dark text) that
/// lifts the worst sample to `target`. If even a full scrim can't, alpha is 1.
pub fn check(resolved: &Resolved, areas: &[TextArea], target: f64) -> Contrast {
    let bgs = samples(resolved, areas);
    let worst_of = |scrim: Option<&Scrim>| {
        bgs.iter()
            .map(|&bg| ratio(under_scrim(bg, scrim), resolved.text))
            .fold(f64::INFINITY, f64::min)
    };
    let worst = worst_of(None);
    if worst >= target {
        return Contrast { worst, scrim: None };
    }
    let rgb = if luminance(resolved.text) > 0.18 {
        Rgb(0.0, 0.0, 0.0)
    } else {
        Rgb(255.0, 255.0, 255.0)
    };
    let at = |k: u32| Scrim {
        rgb,
        alpha: f64::from(k) / 100.0,
    };
    // The ratio only rises with alpha, so search for the first step that reaches the target.
    let (mut lo, mut hi) = (0u32, 100u32);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if worst_of(Some(&at(mid))) >= target {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Contrast {
        worst,
        scrim: Some(at(hi)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::gradient::Env;
    use crate::theme::presets::PRESETS;
    use crate::theme::{DarkStyle, Dot, DotKind, Harmony, Point, Scheme, SpaceTheme};

    fn theme(colours: &[[f64; 3]], scheme: Scheme) -> SpaceTheme {
        SpaceTheme {
            dots: colours
                .iter()
                .enumerate()
                .map(|(i, c)| Dot {
                    rgb: Rgb(c[0], c[1], c[2]),
                    position: Point { x: 0.5, y: 0.5 },
                    primary: i == 0,
                    lightness: 80,
                    kind: DotKind::ExplicitLightness,
                    custom: false,
                })
                .collect(),
            harmony: Harmony::Floating,
            scheme,
            ..SpaceTheme::default()
        }
    }

    #[test]
    fn onyx_theme_passes_without_scrim_in_both_appearances() {
        for system_dark in [true, false] {
            let env = Env {
                system_dark,
                ..Env::default()
            };
            let r = crate::theme::presets::onyx_theme().resolve(&env);
            let c = check(&r, &SIDEBAR_AREAS, WCAG_AA);
            assert!(c.worst >= WCAG_AA && c.scrim.is_none(), "{}", c.worst);
        }
    }

    #[test]
    fn plain_dark_theme_passes_without_scrim() {
        let r = theme(&[[27.0, 42.0, 74.0]], Scheme::Dark).resolve(&Env::default());
        let c = check(&r, &SIDEBAR_AREAS, WCAG_AA);
        assert!(c.worst >= WCAG_AA, "{}", c.worst);
        assert_eq!(c.scrim, None);
    }

    #[test]
    fn mid_grey_gradient_gets_a_scrim_that_reaches_target() {
        // Zen's own text always passes, so force a white title over a light gradient.
        let mut r = theme(
            &[[140.0, 140.0, 140.0], [150.0, 150.0, 150.0]],
            Scheme::Light,
        )
        .resolve(&Env::default());
        r.text = Rgb(255.0, 255.0, 255.0);
        let c = check(&r, &SIDEBAR_AREAS, WCAG_AA);
        assert!(c.worst < WCAG_AA, "{}", c.worst);
        let scrim = c.scrim.expect("needs a scrim");
        assert!(worst_with_scrim(&r, &SIDEBAR_AREAS, Some(&scrim)) >= WCAG_AA);
    }

    #[test]
    fn scrim_alpha_is_minimal() {
        let mut r = theme(&[[140.0, 140.0, 140.0]], Scheme::Light).resolve(&Env::default());
        r.text = Rgb(255.0, 255.0, 255.0);
        let scrim = check(&r, &SIDEBAR_AREAS, WCAG_AA).scrim.unwrap();
        assert!(scrim.alpha > 0.0);
        let less = Scrim {
            alpha: scrim.alpha - 0.01,
            ..scrim
        };
        assert!(worst_with_scrim(&r, &SIDEBAR_AREAS, Some(&less)) < WCAG_AA);
    }

    fn assert_readable(t: &SpaceTheme, env: &Env, label: &str) {
        let r = t.resolve(env);
        for target in [WCAG_AA, WCAG_AAA] {
            let c = check(&r, &SIDEBAR_AREAS, target);
            let after = worst_with_scrim(&r, &SIDEBAR_AREAS, c.scrim.as_ref());
            assert!(
                after >= target,
                "{label} at {target}: worst {after}, scrim {:?}",
                c.scrim
            );
        }
    }

    #[test]
    fn every_preset_passes_after_scrim() {
        for (i, p) in PRESETS.iter().enumerate() {
            for scheme in [Scheme::Auto, Scheme::Light, Scheme::Dark] {
                for style in [DarkStyle::Default, DarkStyle::Night, DarkStyle::Colorful] {
                    for opacity in [0.30, 0.55, 0.80] {
                        let mut t = p.theme();
                        t.scheme = scheme;
                        t.opacity = opacity;
                        let env = Env {
                            dark_style: style,
                            ..Env::default()
                        };
                        assert_readable(
                            &t,
                            &env,
                            &format!("preset {i} {scheme:?} {style:?} {opacity}"),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn three_dot_sample_gradients_pass() {
        let near_white = theme(
            &[
                [250.0, 250.0, 245.0],
                [235.0, 245.0, 250.0],
                [245.0, 250.0, 235.0],
            ],
            Scheme::Auto,
        );
        let saturated_yellow = theme(
            &[
                [255.0, 214.0, 0.0],
                [255.0, 240.0, 80.0],
                [200.0, 255.0, 0.0],
            ],
            Scheme::Auto,
        );
        let mixed = theme(
            &[
                [20.0, 110.0, 170.0],
                [250.0, 220.0, 90.0],
                [40.0, 160.0, 90.0],
            ],
            Scheme::Auto,
        );
        for (name, t) in [
            ("near white", near_white),
            ("yellow", saturated_yellow),
            ("mixed", mixed),
        ] {
            for dark_env in [false, true] {
                for scheme in [Scheme::Auto, Scheme::Light, Scheme::Dark] {
                    let mut t = t.clone();
                    t.scheme = scheme;
                    let env = Env {
                        system_dark: dark_env,
                        ..Env::default()
                    };
                    assert_readable(
                        &t,
                        &env,
                        &format!("{name} {scheme:?} system_dark {dark_env}"),
                    );
                }
            }
        }
    }
}
