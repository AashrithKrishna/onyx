//! Zen's preset dots (`theme-picker.inc`, the single-dot presets of each page), minus every
//! one whose hue is pink, rose, magenta, salmon or peach (the owner's standing rule). Zen's
//! three-dot presets are not shipped: they are the single-dot ones with the analogous
//! harmony applied, which the editor does on demand, and several of their companion dots
//! land on excluded hues.

use super::color::{Rgb, rgb_to_hsl};
use super::harmony::PAD;
use super::{Dot, DotKind, Harmony, Point, SpaceTheme};

#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub rgb: [u8; 3],
    /// Pixels on Zen's 364 px pad.
    pub position: [u16; 2],
    pub lightness: u8,
}

impl Preset {
    /// A one-dot theme with Zen's defaults for everything else.
    pub fn theme(&self) -> SpaceTheme {
        SpaceTheme {
            dots: vec![Dot {
                rgb: Rgb(
                    f64::from(self.rgb[0]),
                    f64::from(self.rgb[1]),
                    f64::from(self.rgb[2]),
                ),
                position: Point {
                    x: f64::from(self.position[0]) / PAD,
                    y: f64::from(self.position[1]) / PAD,
                },
                primary: true,
                lightness: self.lightness,
                kind: DotKind::ExplicitLightness,
                custom: false,
            }],
            harmony: Harmony::Floating,
            ..SpaceTheme::default()
        }
    }
}

/// HSL hue in 290°–360° or 0°–20° with saturation of at least 0.25: pink, rose, magenta,
/// salmon and peach.
pub fn is_excluded_hue(c: Rgb) -> bool {
    let (hue, saturation, _) = rgb_to_hsl(c);
    (hue >= 290.0 || hue <= 20.0) && saturation >= 0.25
}

pub const PRESETS: &[Preset] = &[
    Preset {
        rgb: [242, 234, 228],
        position: [330, 248],
        lightness: 95,
    },
    Preset {
        rgb: [248, 213, 88],
        position: [217, 220],
        lightness: 97,
    },
    Preset {
        rgb: [52, 232, 149],
        position: [135, 191],
        lightness: 91,
    },
    Preset {
        rgb: [108, 186, 217],
        position: [84, 145],
        lightness: 85,
    },
    Preset {
        rgb: [102, 103, 137],
        position: [99, 54],
        lightness: 54,
    },
    Preset {
        rgb: [255, 249, 229],
        position: [288, 292],
        lightness: 100,
    },
    Preset {
        rgb: [222, 253, 235],
        position: [38, 265],
        lightness: 99,
    },
    Preset {
        rgb: [220, 243, 252],
        position: [17, 125],
        lightness: 99,
    },
    Preset {
        rgb: [197, 198, 229],
        position: [88, 36],
        lightness: 90,
    },
    Preset {
        rgb: [78, 58, 90],
        position: [188, 53],
        lightness: 35,
    },
    Preset {
        rgb: [177, 109, 64],
        position: [233, 199],
        lightness: 69,
    },
    Preset {
        rgb: [215, 179, 93],
        position: [232, 226],
        lightness: 84,
    },
    Preset {
        rgb: [205, 204, 164],
        position: [250, 299],
        lightness: 80,
    },
    Preset {
        rgb: [122, 169, 130],
        position: [85, 275],
        lightness: 66,
    },
    Preset {
        rgb: [34, 97, 73],
        position: [112, 197],
        lightness: 38,
    },
    Preset {
        rgb: [38, 69, 107],
        position: [117, 136],
        lightness: 42,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_preset_is_an_excluded_hue() {
        assert!(!PRESETS.is_empty());
        for p in PRESETS {
            let c = Rgb(
                f64::from(p.rgb[0]),
                f64::from(p.rgb[1]),
                f64::from(p.rgb[2]),
            );
            assert!(!is_excluded_hue(c), "{p:?}");
        }
    }

    #[test]
    fn the_filter_catches_pinks_and_keeps_others() {
        for pink in [
            [242, 155, 187],
            [255, 133, 88],
            [143, 64, 66],
            [255, 233, 243],
            [105, 53, 88],
        ] {
            assert!(
                is_excluded_hue(Rgb(
                    f64::from(pink[0]),
                    f64::from(pink[1]),
                    f64::from(pink[2])
                )),
                "{pink:?}"
            );
        }
        assert!(!is_excluded_hue(Rgb(52.0, 232.0, 149.0)));
        assert!(!is_excluded_hue(Rgb(128.0, 128.0, 128.0)));
    }

    #[test]
    fn preset_theme_is_a_primary_dot_on_the_pad() {
        let t = PRESETS[0].theme();
        assert_eq!(t.dots.len(), 1);
        assert!(t.dots[0].primary);
        assert!((0.0..=1.0).contains(&t.dots[0].position.x));
    }
}
