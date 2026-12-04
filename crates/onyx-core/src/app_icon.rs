//! The app icon finishes: the Kintsugi O in ten ready-made colourways
//! (`crates/onyx-app-mac/resources/icons/<slug>.png`), and picking one for a space.

use serde::{Deserialize, Serialize};

use crate::theme::color::rgb_to_oklab;
use crate::theme::gradient::Env;
use crate::theme::{Rgb, SpaceTheme};

#[derive(Debug, PartialEq, Eq)]
pub struct Finish {
    /// The setting value and the PNG's file stem.
    pub slug: &'static str,
    pub label: &'static str,
    /// The lacquer tile, sampled from the PNG.
    pub tile: &'static str,
    /// The metal of the ring.
    pub metal: &'static str,
    /// The colour "follow the space" matches against: the tile, saturated so a space's
    /// accent can find it.
    pub matches: &'static str,
}

const fn f(
    slug: &'static str,
    label: &'static str,
    tile: &'static str,
    metal: &'static str,
    matches: &'static str,
) -> Finish {
    Finish {
        slug,
        label,
        tile,
        metal,
        matches,
    }
}

/// Picker order; the first is the default (also `Onyx.icns`).
pub static FINISHES: &[Finish] = &[
    f("gold-onyx", "Gold on onyx", "#0c0c0f", "#e8b54b", "#c9a03a"),
    f(
        "silver-onyx",
        "Silver on onyx",
        "#0e0f10",
        "#c6cad1",
        "#8a9099",
    ),
    f(
        "copper-onyx",
        "Copper on onyx",
        "#0d0b0b",
        "#d5884c",
        "#b8693a",
    ),
    f("gold-navy", "Gold on navy", "#0e1735", "#e8b54b", "#2c4a9a"),
    f(
        "gold-emerald",
        "Gold on emerald",
        "#0a241b",
        "#e8b54b",
        "#1f7a55",
    ),
    f(
        "gold-oxblood",
        "Gold on oxblood",
        "#2f080b",
        "#e8b54b",
        "#8a1f2a",
    ),
    f(
        "gold-porcelain",
        "Gold on porcelain",
        "#e9e6df",
        "#dba53e",
        "#e6dcc4",
    ),
    f(
        "onyx-porcelain",
        "Onyx on porcelain",
        "#e9e9ec",
        "#222427",
        "#f2f2f5",
    ),
    f(
        "silver-graphite",
        "Silver on graphite",
        "#1f2226",
        "#c6cad1",
        "#4a5058",
    ),
    f("mono-dark", "Mono dark", "#090909", "#e5e5e5", "#101010"),
];

pub const DEFAULT: &str = "gold-onyx";

/// The finish named `slug`, or the default for an unknown value.
pub fn finish(slug: &str) -> &'static Finish {
    FINISHES
        .iter()
        .find(|f| f.slug == slug)
        .unwrap_or(&FINISHES[0])
}

fn hex(s: &str) -> Rgb {
    Rgb::from_hex(s).expect("finish colours are valid hex")
}

/// The finish whose match colour is nearest `rgb` in OKLab; ties go to the earlier one.
pub fn nearest(rgb: Rgb) -> &'static Finish {
    let target = rgb_to_oklab(rgb);
    let dist = |f: &Finish| {
        let c = rgb_to_oklab(hex(f.matches));
        (0..3).map(|i| (c[i] - target[i]).powi(2)).sum::<f64>()
    };
    FINISHES
        .iter()
        .fold(None::<(&Finish, f64)>, |best, f| {
            let d = dist(f);
            match best {
                Some((_, bd)) if bd <= d => best,
                _ => Some((f, d)),
            }
        })
        .map(|(f, _)| f)
        .unwrap_or(&FINISHES[0])
}

/// The finish for a space: nearest its resolved accent (the primary dot's colour).
pub fn for_space(theme: &SpaceTheme, env: &Env) -> &'static Finish {
    nearest(theme.resolve(env).accent)
}

/// What the app writes for the Dock tile plug-in: the PNG it draws while Onyx is closed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockRecord {
    pub png: String,
    pub spec_key: String,
    pub updated: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::rgb_to_hsl;

    #[test]
    fn ten_finishes_unique_and_gold_onyx_first() {
        assert_eq!(FINISHES.len(), 10);
        assert_eq!(FINISHES[0].slug, DEFAULT);
        let mut s: Vec<_> = FINISHES.iter().map(|f| f.slug).collect();
        s.sort_unstable();
        s.dedup();
        assert_eq!(s.len(), 10);
        for f in FINISHES {
            for c in [f.tile, f.metal, f.matches] {
                assert!(Rgb::from_hex(c).is_some(), "{}: {c}", f.slug);
            }
            let first = f.label.chars().next().unwrap();
            assert!(first.is_uppercase() && !f.label.ends_with('.'));
        }
    }

    #[test]
    fn unknown_slug_falls_back_to_default() {
        assert_eq!(finish("nope").slug, "gold-onyx");
        assert_eq!(finish("gold-navy").slug, "gold-navy");
    }

    #[test]
    fn nearest_picks_by_colour() {
        let pick = |h: &str| nearest(hex(h)).slug;
        assert_eq!(pick("#1e3a8a"), "gold-navy");
        assert_eq!(pick("#d4a017"), "gold-onyx");
        assert_eq!(pick("#2e8b57"), "gold-emerald");
        assert_eq!(pick("#8b0000"), "gold-oxblood");
        assert_eq!(pick("#c26a2e"), "copper-onyx");
        assert_eq!(pick("#ffffff"), "onyx-porcelain");
        assert_eq!(pick("#000000"), "mono-dark");
        assert_eq!(pick("#555a60"), "silver-graphite");
    }

    #[test]
    fn for_space_uses_primary_dot() {
        let env = Env::default();
        for p in crate::theme::presets::PRESETS {
            let t = p.theme();
            assert_eq!(for_space(&t, &env), nearest(t.resolve(&env).accent));
        }
    }

    #[test]
    fn no_finish_is_pink() {
        for f in FINISHES {
            for c in [f.tile, f.metal, f.matches] {
                let (h, s, _) = rgb_to_hsl(hex(c));
                assert!(
                    !((290.0..345.0).contains(&h) && s >= 0.25),
                    "{}: {c}",
                    f.slug
                );
            }
        }
    }

    #[test]
    fn dock_record_round_trips_and_ignores_unknown_fields() {
        let r = DockRecord {
            png: "/tmp/x.png".into(),
            spec_key: "gold-onyx".into(),
            updated: 1.5,
        };
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["specKey"], "gold-onyx");
        let mut with_extra = json.clone();
        with_extra["other"] = serde_json::json!(1);
        assert_eq!(serde_json::from_value::<DockRecord>(with_extra).unwrap(), r);
    }
}
