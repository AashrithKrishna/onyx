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
    f("teal", "Teal stone", "#246b64", "#a4c0bd", "#2a8a80"),
    f("dark", "Dark", "#262a2d", "#9b9e9e", "#3a3f44"),
    f("ocean", "Ocean stone", "#095a6e", "#a9c5c8", "#0b7590"),
    f("forest", "Forest stone", "#385837", "#b9c0a4", "#4a7a48"),
    f(
        "midnight",
        "Midnight stone",
        "#1a3f69",
        "#a9bccb",
        "#24569a",
    ),
    f(
        "graphite",
        "Graphite stone",
        "#33373a",
        "#bec0c2",
        "#55595c",
    ),
    f("ember", "Ember stone", "#7a4114", "#cbb799", "#a3561a"),
    f("banded", "Banded onyx", "#262a2d", "#9b9e9e", "#2e3236"),
    f(
        "spectral",
        "Spectral stone",
        "#246b64",
        "#a4c0bd",
        "#2f7f76",
    ),
    f("light", "Light", "#ebeee9", "#979899", "#d8ddd6"),
];

pub const DEFAULT: &str = "teal";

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
        assert_eq!(finish("nope").slug, "teal");
        assert_eq!(
            finish("gold-onyx").slug,
            "teal",
            "old Kintsugi finishes fall back"
        );
        assert_eq!(finish("ocean").slug, "ocean");
    }

    #[test]
    fn nearest_picks_by_colour() {
        let pick = |h: &str| nearest(hex(h)).slug;
        assert_eq!(pick("#1e3a8a"), "midnight");
        assert_eq!(pick("#2e8b57"), "forest");
        assert_eq!(pick("#c26a2e"), "ember");
        assert_eq!(pick("#ffffff"), "light");
        assert_eq!(pick("#2a8a80"), "teal");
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
            spec_key: "teal".into(),
            updated: 1.5,
        };
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["specKey"], "teal");
        let mut with_extra = json.clone();
        with_extra["other"] = serde_json::json!(1);
        assert_eq!(serde_json::from_value::<DockRecord>(with_extra).unwrap(), r);
    }
}
