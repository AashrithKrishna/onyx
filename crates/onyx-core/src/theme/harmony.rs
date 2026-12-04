//! Zen's colour harmonies and the dot-position maths of its picker (`calculateCompliments`,
//! `getColorFromPosition`, `calculateInitialPosition`).
//!
//! Zen measures positions in pixels on a 364 px pad whose centre is (182, 182) and whose
//! radius is 182. Onyx stores the fraction (`px / 364`), so the centre is (0.5, 0.5) and the
//! radius 0.5. The wheel is the centre of the dot, where Zen's CSS offsets the dot's corner.

use super::color::{Rgb, hsb_to_rgb, hsl_to_rgb, rgb_to_hsl};
use super::{Dot, DotKind, Harmony, Point};

/// Zen's pad size in pixels.
pub const PAD: f64 = 364.0;

/// What happened to the dot list, for [`harmony_after`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DotAction {
    Add,
    Remove,
    Update,
}

const ALL: [Harmony; 6] = [
    Harmony::Complementary,
    Harmony::SingleAnalogous,
    Harmony::SplitComplementary,
    Harmony::Analogous,
    Harmony::Triadic,
    Harmony::Floating,
];

fn centre() -> Point {
    Point { x: 0.5, y: 0.5 }
}

/// The primary dot first, then one dot per harmony angle, at the primary's distance from the
/// centre (capped at the radius). A custom primary has no companions.
pub fn complements(primary: &Dot, harmony: Harmony) -> Vec<Dot> {
    let mut out = vec![primary.clone()];
    if primary.custom {
        return out;
    }
    let (dx, dy) = (primary.position.x - 0.5, primary.position.y - 0.5);
    let base = dy.atan2(dx).to_degrees().rem_euclid(360.0);
    let distance = dx.hypot(dy).min(0.5);
    for offset in harmony.angles() {
        let rad = ((base + offset) % 360.0).to_radians();
        let position = Point {
            x: centre().x + distance * rad.cos(),
            y: centre().y + distance * rad.sin(),
        };
        let (rgb, lightness) = color_from_position(position, primary.kind, primary.lightness);
        out.push(Dot {
            rgb,
            position,
            primary: false,
            lightness,
            kind: primary.kind,
            custom: false,
        });
    }
    out
}

/// The harmony after a dot is added or removed. `dots_after` is the dot count afterwards.
pub fn harmony_after(current: Harmony, dots_after: usize, action: DotAction) -> Harmony {
    let by_angles = |n: usize| ALL.iter().copied().find(|h| h.angles().len() == n);
    match action {
        DotAction::Update => current,
        DotAction::Add => by_angles(dots_after.saturating_sub(1)).unwrap_or(current),
        DotAction::Remove => {
            if dots_after == 0 {
                Harmony::Floating
            } else if current == Harmony::Analogous {
                // Zen: from three analogous dots, two left is single analogous.
                Harmony::SingleAnalogous
            } else {
                match current.angles().len() {
                    0 => current,
                    n => by_angles(n - 1).unwrap_or(current),
                }
            }
        }
    }
}

/// Zen's `getColorFromPosition`: the colour at `p` and the lightness it implies. `Wheel` and
/// `BlackWhite` dots take their lightness from the distance to the centre (dark in the middle,
/// light at the rim); `ExplicitLightness` dots keep `lightness` and use the distance as
/// saturation.
pub fn color_from_position(p: Point, kind: DotKind, lightness: u8) -> (Rgb, u8) {
    let (dx, dy) = ((p.x - 0.5) * PAD, (p.y - 0.5) * PAD);
    let radius = PAD / 2.0;
    let distance = dx.hypot(dy) - 0.2;
    let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
    let nd = 1.0 - (distance / radius).min(1.0);
    let rgb = match kind {
        DotKind::ExplicitLightness => {
            return (
                clamp(hsb_to_rgb(hue, nd, f64::from(lightness) / 100.0)),
                lightness,
            );
        }
        DotKind::BlackWhite => {
            let l = ((1.0 - nd) * 100.0).round().clamp(0.0, 100.0);
            return (clamp(hsl_to_rgb(0.0, 0.0, l / 100.0)), l as u8);
        }
        DotKind::Wheel => {
            let sat = 90.0 + (1.0 - nd) * 10.0;
            let l = ((1.0 - nd) * 100.0).round().clamp(0.0, 100.0);
            (hsl_to_rgb(hue / 360.0, sat / 100.0, l / 100.0), l as u8)
        }
    };
    (clamp(rgb.0), rgb.1)
}

fn clamp(c: Rgb) -> Rgb {
    Rgb(
        c.0.clamp(0.0, 255.0),
        c.1.clamp(0.0, 255.0),
        c.2.clamp(0.0, 255.0),
    )
}

/// Where the picker places a dot for a colour. Zen's `calculateInitialPosition` places it by
/// HSL saturation (divided by 100 although `rgbToHsl` already returns a fraction, which puts
/// every dot at the centre); this inverts [`color_from_position`] for `ExplicitLightness` dots
/// instead: the angle is the hue and the distance from the centre is `1 - saturation` (HSB).
pub fn initial_position(c: Rgb) -> Point {
    let (hue, _, _) = rgb_to_hsl(c);
    let (_, sat) = hsb_saturation_and_value(c);
    let (dist, rad) = ((1.0 - sat) * 0.5, hue.to_radians());
    Point {
        x: (0.5 + dist * rad.cos()).clamp(0.0, 1.0),
        y: (0.5 + dist * rad.sin()).clamp(0.0, 1.0),
    }
}

/// The 0–100 lightness [`color_from_position`] needs to rebuild `c` as an `ExplicitLightness`
/// dot (HSB brightness).
pub fn initial_lightness(c: Rgb) -> u8 {
    (hsb_saturation_and_value(c).0 * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

/// (value, saturation) in HSB, both 0–1.
fn hsb_saturation_and_value(c: Rgb) -> (f64, f64) {
    let max = c.0.max(c.1).max(c.2) / 255.0;
    let min = c.0.min(c.1).min(c.2) / 255.0;
    (max, if max == 0.0 { 0.0 } else { (max - min) / max })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot_at(x: f64, y: f64, kind: DotKind) -> Dot {
        let position = Point { x, y };
        let (rgb, lightness) = color_from_position(position, kind, 80);
        Dot {
            rgb,
            position,
            primary: true,
            lightness,
            kind,
            custom: false,
        }
    }

    fn angle(p: Point) -> f64 {
        (p.y - 0.5).atan2(p.x - 0.5).to_degrees().rem_euclid(360.0)
    }

    fn dist(p: Point) -> f64 {
        (p.x - 0.5).hypot(p.y - 0.5)
    }

    #[test]
    fn complementary_dot_is_opposite() {
        let a = 30f64.to_radians();
        let primary = dot_at(
            0.5 + 0.3 * a.cos(),
            0.5 + 0.3 * a.sin(),
            DotKind::ExplicitLightness,
        );
        let dots = complements(&primary, Harmony::Complementary);
        assert_eq!(dots.len(), 2);
        assert!((angle(dots[1].position) - 210.0).abs() < 1e-6);
        assert!((dist(dots[1].position) - 0.3).abs() < 1e-9);
        assert!(!dots[1].primary);
    }

    #[test]
    fn split_complementary_angles() {
        let primary = dot_at(0.8, 0.5, DotKind::ExplicitLightness);
        let dots = complements(&primary, Harmony::SplitComplementary);
        assert_eq!(dots.len(), 3);
        assert!((angle(dots[1].position) - 150.0).abs() < 1e-6);
        assert!((angle(dots[2].position) - 210.0).abs() < 1e-6);
    }

    #[test]
    fn distance_capped_at_radius() {
        let mut primary = dot_at(0.5, 0.5, DotKind::ExplicitLightness);
        primary.position = Point { x: 1.0, y: 1.0 }; // corner of the square, past the circle
        let dots = complements(&primary, Harmony::Complementary);
        assert!((dist(dots[1].position) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn remove_from_three_analogous_gives_single_analogous() {
        assert_eq!(
            harmony_after(Harmony::Analogous, 2, DotAction::Remove),
            Harmony::SingleAnalogous
        );
        assert_eq!(
            harmony_after(Harmony::Complementary, 1, DotAction::Remove),
            Harmony::Floating
        );
        assert_eq!(
            harmony_after(Harmony::Triadic, 2, DotAction::Remove),
            Harmony::Complementary
        );
        assert_eq!(
            harmony_after(Harmony::Complementary, 0, DotAction::Remove),
            Harmony::Floating
        );
    }

    #[test]
    fn add_to_complementary_gives_split_or_triadic_by_count() {
        // The first harmony with angles.len() + 1 == dots, as in Zen: split complementary.
        assert_eq!(
            harmony_after(Harmony::Complementary, 3, DotAction::Add),
            Harmony::SplitComplementary
        );
        assert_eq!(
            harmony_after(Harmony::Floating, 2, DotAction::Add),
            Harmony::Complementary
        );
        assert_eq!(
            harmony_after(Harmony::Triadic, 2, DotAction::Update),
            Harmony::Triadic
        );
    }

    #[test]
    fn color_from_position_centre_is_dark_for_wheel() {
        let (centre_rgb, l0) = color_from_position(Point { x: 0.5, y: 0.5 }, DotKind::Wheel, 50);
        let (rim_rgb, l1) = color_from_position(Point { x: 0.99, y: 0.5 }, DotKind::Wheel, 50);
        assert!(l0 <= 1 && l1 > 90, "{l0} {l1}");
        assert!(
            crate::theme::color::luminance(centre_rgb) < crate::theme::color::luminance(rim_rgb)
        );
    }

    #[test]
    fn black_white_dot_is_grey() {
        let (c, l) = color_from_position(Point { x: 0.7, y: 0.6 }, DotKind::BlackWhite, 10);
        assert!(c.0 == c.1 && c.1 == c.2);
        assert!(l > 0);
    }

    #[test]
    fn initial_position_inverts_color_from_position() {
        for (x, y) in [(0.8, 0.5), (0.3, 0.2), (0.45, 0.85), (0.9, 0.7)] {
            let p = Point { x, y };
            let (rgb, l) = color_from_position(p, DotKind::ExplicitLightness, 85);
            let back = initial_position(rgb);
            assert_eq!(initial_lightness(rgb), l);
            let dh = (angle(back) - angle(p) + 540.0).rem_euclid(360.0) - 180.0;
            assert!(dh.abs() < 2.0, "{p:?} -> {back:?}");
            assert!((dist(back) - dist(p)).abs() < 0.02, "{p:?} -> {back:?}");
        }
    }
}
