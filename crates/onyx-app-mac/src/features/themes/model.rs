//! The editor's pure rules, ported from Zen's picker (`ZenGradientGenerator.mjs`): what a
//! click, a drag, "+" and "−", a harmony, a preset, a texture or a custom colour does to the
//! theme. No AppKit, so all of it is unit-tested.

use onyx_core::theme::color::rgb_to_hsl;
use onyx_core::theme::gradient::{GRAIN_DEFAULT, MAX_DOTS, MAX_OPACITY, MIN_OPACITY};
use onyx_core::theme::harmony::{
    DotAction, color_from_position, complements, harmony_after, initial_lightness,
    initial_position,
};
use onyx_core::theme::presets::Preset;
use onyx_core::theme::{Dot, DotKind, Harmony, Point, Rgb, SpaceTheme, Texture};

pub const HARMONIES: [Harmony; 6] = [
    Harmony::Complementary,
    Harmony::SingleAnalogous,
    Harmony::SplitComplementary,
    Harmony::Analogous,
    Harmony::Triadic,
    Harmony::Floating,
];

/// Zen's `kTextures`, in its cycling order.
pub const TEXTURES: [Texture; 5] = [
    Texture::None,
    Texture::Grain,
    Texture::Sand,
    Texture::Denim,
    Texture::Tweed,
];

/// A new space theme: clean, no texture (the user's call), Zen's other defaults.
pub fn blank() -> SpaceTheme {
    SpaceTheme {
        texture: 0.0,
        texture_kind: Texture::None,
        ..SpaceTheme::default()
    }
}

pub fn harmony_label(h: Harmony) -> &'static str {
    match h {
        Harmony::Complementary => "Complementary",
        Harmony::SingleAnalogous => "Single analogous",
        Harmony::SplitComplementary => "Split complementary",
        Harmony::Analogous => "Analogous",
        Harmony::Triadic => "Triadic",
        Harmony::Floating => "Free",
    }
}

pub fn texture_label(t: Texture) -> &'static str {
    match t {
        Texture::None => "None",
        Texture::Grain => "Grain",
        Texture::Sand => "Sand",
        Texture::Denim => "Denim",
        Texture::Tweed => "Tweed",
    }
}

/// Harmonies that fit `theme`'s dots: those with one angle per extra dot, plus free. A custom
/// colour paints exactly as picked, so only free fits it.
pub fn enabled_harmonies(theme: &SpaceTheme) -> Vec<Harmony> {
    let n = theme.dots.len();
    if theme.dots.iter().any(|d| d.custom) {
        return vec![Harmony::Floating];
    }
    HARMONIES
        .iter()
        .copied()
        .filter(|h| *h == Harmony::Floating || (n > 0 && h.angles().len() + 1 == n))
        .collect()
}

/// `p` pulled inside the wheel's circle (Zen clamps a dragged dot to the rim).
pub fn clamp_to_wheel(p: Point) -> Point {
    let (dx, dy) = (p.x - 0.5, p.y - 0.5);
    let d = dx.hypot(dy);
    if d <= 0.5 {
        return Point {
            x: p.x.clamp(0.0, 1.0),
            y: p.y.clamp(0.0, 1.0),
        };
    }
    Point {
        x: 0.5 + dx / d * 0.5,
        y: 0.5 + dy / d * 0.5,
    }
}

/// `p` moved by (`dx`, `dy`), kept on the wheel: the arrow keys' step.
pub fn nudge(p: Point, dx: f64, dy: f64) -> Point {
    clamp_to_wheel(Point {
        x: p.x + dx,
        y: p.y + dy,
    })
}

/// The wheel's primary: the primary among the wheel (non-custom) dots, else the first of them.
/// Custom colours live off the wheel, as in Zen.
fn primary_index(theme: &SpaceTheme) -> Option<usize> {
    theme
        .dots
        .iter()
        .position(|d| d.primary && !d.custom)
        .or_else(|| theme.dots.iter().position(|d| !d.custom))
}

/// Re-places the companions around the primary by the theme's harmony.
fn relayout(mut theme: SpaceTheme) -> SpaceTheme {
    if theme.harmony == Harmony::Floating {
        return theme;
    }
    if let Some(i) = primary_index(&theme) {
        theme.dots = complements(&theme.dots[i], theme.harmony);
    }
    theme
}

fn recolour(dot: &mut Dot) {
    if !dot.custom {
        let (rgb, lightness) = color_from_position(dot.position, dot.kind, dot.lightness);
        dot.rgb = rgb;
        dot.lightness = lightness;
    }
}

/// A click on the empty wheel: with no dots it places the primary there, otherwise it moves the
/// primary there (Zen's `onThemePickerClick`).
pub fn click(theme: &SpaceTheme, p: Point) -> SpaceTheme {
    let p = clamp_to_wheel(p);
    let mut t = theme.clone();
    match primary_index(&t) {
        None => {
            let mut dot = Dot {
                rgb: Rgb(0.0, 0.0, 0.0),
                position: p,
                primary: true,
                lightness: 50,
                kind: DotKind::Wheel,
                custom: false,
            };
            recolour(&mut dot);
            // Custom colours stay in the gradient after the new wheel colour (Zen); when the
            // gradient is full, the last custom colour makes room.
            if t.dots.len() >= MAX_DOTS {
                t.dots.truncate(MAX_DOTS - 1);
            }
            for d in &mut t.dots {
                d.primary = false;
            }
            t.dots.insert(0, dot);
            t.harmony = Harmony::Floating;
            t
        }
        Some(i) => drag(&t, i, p),
    }
}

/// Dot `index` dragged to `p`. The primary carries its companions by the harmony; with the free
/// harmony every dot moves on its own.
pub fn drag(theme: &SpaceTheme, index: usize, p: Point) -> SpaceTheme {
    let mut t = theme.clone();
    let Some(dot) = t.dots.get_mut(index) else {
        return t;
    };
    if !dot.primary && t.harmony != Harmony::Floating {
        return t;
    }
    dot.position = clamp_to_wheel(p);
    recolour(dot);
    relayout(t)
}

/// "+": one more dot, the harmony switching to the first that fits (Zen's `add`).
pub fn add_dot(theme: &SpaceTheme) -> SpaceTheme {
    let n = theme.dots.len();
    if n == 0 || n >= MAX_DOTS || theme.dots.iter().any(|d| d.custom) {
        return theme.clone();
    }
    let mut t = theme.clone();
    t.harmony = harmony_after(t.harmony, n + 1, DotAction::Add);
    if t.harmony == Harmony::Floating {
        return t;
    }
    relayout(t)
}

/// Removes dot `index` (the last one for "−"); the next dot becomes primary if needed.
pub fn remove_dot(theme: &SpaceTheme, index: usize) -> SpaceTheme {
    let mut t = theme.clone();
    if index >= t.dots.len() {
        return t;
    }
    let was_primary = t.dots.remove(index).primary;
    if was_primary && let Some(d) = t.dots.first_mut() {
        d.primary = true;
    }
    t.harmony = harmony_after(t.harmony, t.dots.len(), DotAction::Remove);
    // A remove that lands on a harmony needing more or fewer dots goes free.
    if t.harmony != Harmony::Floating && t.harmony.angles().len() + 1 != t.dots.len() {
        t.harmony = Harmony::Floating;
    }
    relayout(t)
}

pub fn set_harmony(theme: &SpaceTheme, h: Harmony) -> SpaceTheme {
    if !enabled_harmonies(theme).contains(&h) {
        return theme.clone();
    }
    relayout(SpaceTheme {
        harmony: h,
        ..theme.clone()
    })
}

/// A preset swaps the colours and keeps the opacity, texture and scheme (as Zen does).
pub fn apply_preset(theme: &SpaceTheme, preset: &Preset) -> SpaceTheme {
    let p = preset.theme();
    SpaceTheme {
        dots: p.dots,
        harmony: p.harmony,
        ..theme.clone()
    }
}

/// Zen's three-colour pages: a preset with its analogous companions.
pub fn apply_trio(theme: &SpaceTheme, preset: &Preset) -> SpaceTheme {
    let mut t = apply_preset(theme, preset);
    t.harmony = Harmony::Analogous;
    relayout(t)
}

/// The presets offered as trios: those whose three colours all stay off the excluded hues.
pub fn trio_presets() -> Vec<usize> {
    use onyx_core::theme::presets::{PRESETS, is_excluded_hue};
    (0..PRESETS.len())
        .filter(|&i| {
            let t = apply_trio(&blank(), &PRESETS[i]);
            t.dots.len() == 3 && t.dots.iter().all(|d| !is_excluded_hue(d.rgb))
        })
        .collect()
}

/// Zen's black-and-white page: nine greys from near white to black.
pub const GREYS: [u8; 9] = [240, 224, 192, 160, 128, 96, 64, 32, 0];

/// Grey `i` of Zen's black-and-white page, on the wheel's horizontal radius.
pub fn apply_grey(theme: &SpaceTheme, i: usize) -> SpaceTheme {
    let v = f64::from(GREYS[i.min(GREYS.len() - 1)]);
    let pad = onyx_core::theme::harmony::PAD;
    SpaceTheme {
        dots: vec![Dot {
            rgb: Rgb(v, v, v),
            position: Point {
                x: (360.0 - 22.5 * i as f64) / pad,
                y: 0.5,
            },
            primary: true,
            lightness: (v / 255.0 * 100.0).round() as u8,
            kind: DotKind::BlackWhite,
            custom: false,
        }],
        harmony: Harmony::Floating,
        ..theme.clone()
    }
}

/// A custom colour, painted exactly as picked. It joins as a free dot (or the primary).
pub fn add_custom(theme: &SpaceTheme, rgb: Rgb) -> SpaceTheme {
    let mut t = theme.clone();
    if t.dots.len() >= MAX_DOTS {
        return t;
    }
    t.dots.push(Dot {
        rgb,
        position: initial_position(rgb),
        primary: t.dots.is_empty(),
        lightness: initial_lightness(rgb),
        kind: DotKind::ExplicitLightness,
        custom: true,
    });
    t.harmony = Harmony::Floating;
    t
}

pub fn set_opacity(theme: &SpaceTheme, opacity: f64) -> SpaceTheme {
    SpaceTheme {
        opacity: opacity.clamp(MIN_OPACITY, MAX_OPACITY),
        ..theme.clone()
    }
}

/// Zen's `cycleTexture`: none clears the strength; a texture with none gets the default.
pub fn set_texture(theme: &SpaceTheme, kind: Texture) -> SpaceTheme {
    let texture = match kind {
        Texture::None => 0.0,
        _ if theme.texture <= 0.0 => GRAIN_DEFAULT,
        _ => theme.texture,
    };
    SpaceTheme {
        texture_kind: kind,
        texture,
        ..theme.clone()
    }
}

pub fn cycle_texture(theme: &SpaceTheme, step: isize) -> SpaceTheme {
    let i = TEXTURES
        .iter()
        .position(|t| *t == theme.texture_kind)
        .unwrap_or(0) as isize;
    let n = TEXTURES.len() as isize;
    set_texture(theme, TEXTURES[(i + step).rem_euclid(n) as usize])
}

/// Zen's knob: strength snaps to sixteenths; a full turn is none. Turning it up from no texture
/// picks grain.
pub fn set_texture_strength(theme: &SpaceTheme, strength: f64) -> SpaceTheme {
    let mut s = (strength.clamp(0.0, 1.0) * 16.0).round() / 16.0;
    if s >= 1.0 {
        s = 0.0;
    }
    let kind = match theme.texture_kind {
        Texture::None if s > 0.0 => Texture::Grain,
        k => k,
    };
    SpaceTheme {
        texture: s,
        texture_kind: kind,
        ..theme.clone()
    }
}

/// Twelve hue names for VoiceOver. 290°–360° reads as purple or red: no pink, rose or magenta.
pub fn hue_name(deg: f64) -> &'static str {
    const NAMES: [&str; 12] = [
        "Red",
        "Orange",
        "Yellow",
        "Yellow-green",
        "Green",
        "Teal",
        "Cyan",
        "Azure",
        "Blue",
        "Violet",
        "Purple",
        "Red-purple",
    ];
    NAMES[((deg.rem_euclid(360.0) + 15.0) / 30.0) as usize % 12]
}

/// "Primary colour, Teal, 60% saturation" / "Colour 2, …".
pub fn dot_label(dot: &Dot, index: usize) -> String {
    let (h, s, l) = rgb_to_hsl(dot.rgb);
    let name = if s < 0.08 {
        match l {
            l if l < 0.15 => "Black",
            l if l > 0.9 => "White",
            _ => "Grey",
        }
    } else {
        hue_name(h)
    };
    let which = if dot.primary {
        "Primary colour".to_string()
    } else {
        format!("Colour {}", index + 1)
    };
    format!("{which}, {name}, {}% saturation", (s * 100.0).round())
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::theme::presets::PRESETS;

    fn one_dot() -> SpaceTheme {
        click(&blank(), Point { x: 0.8, y: 0.5 })
    }

    #[test]
    fn blank_theme_has_no_texture() {
        assert_eq!(blank().texture_kind, Texture::None);
        assert_eq!(blank().texture, 0.0);
    }

    #[test]
    fn hue_names_have_no_pink() {
        assert_eq!(hue_name(330.0), "Red-purple");
        assert_eq!(hue_name(0.0), "Red");
        assert_eq!(hue_name(359.0), "Red");
        assert_eq!(hue_name(180.0), "Cyan");
        for d in 0..360 {
            let n = hue_name(f64::from(d)).to_lowercase();
            assert!(!["pink", "rose", "magenta"].iter().any(|w| n.contains(w)), "{d}");
        }
    }

    #[test]
    fn nudge_stays_on_the_wheel() {
        let p = nudge(Point { x: 0.95, y: 0.5 }, 0.1, 0.0);
        assert!(((p.x - 0.5).hypot(p.y - 0.5) - 0.5).abs() < 1e-9);
        let q = nudge(Point { x: 0.5, y: 0.5 }, 0.02, 0.0);
        assert!((q.x - 0.52).abs() < 1e-9);
    }

    #[test]
    fn enabled_harmonies_follow_the_dot_count() {
        assert_eq!(enabled_harmonies(&blank()), vec![Harmony::Floating]);
        let one = one_dot();
        assert_eq!(enabled_harmonies(&one), vec![Harmony::Floating]);
        let two = add_dot(&one);
        assert_eq!(
            enabled_harmonies(&two),
            vec![
                Harmony::Complementary,
                Harmony::SingleAnalogous,
                Harmony::Floating
            ]
        );
        let three = add_dot(&two);
        assert_eq!(three.dots.len(), 3);
        assert_eq!(
            enabled_harmonies(&three),
            vec![
                Harmony::SplitComplementary,
                Harmony::Analogous,
                Harmony::Triadic,
                Harmony::Floating
            ]
        );
        assert_eq!(add_dot(&three).dots.len(), 3, "at most three dots");
    }

    #[test]
    fn click_places_then_moves_the_primary() {
        let one = one_dot();
        assert_eq!(one.dots.len(), 1);
        assert!(one.dots[0].primary);
        let moved = click(&add_dot(&one), Point { x: 0.2, y: 0.5 });
        assert_eq!(moved.dots.len(), 2);
        assert!((moved.dots[0].position.x - 0.2).abs() < 1e-9);
        // Complementary: the companion sits opposite.
        assert!(moved.dots[1].position.x > 0.5);
    }

    #[test]
    fn dragging_a_companion_only_works_when_free() {
        let two = add_dot(&one_dot());
        let same = drag(&two, 1, Point { x: 0.5, y: 0.1 });
        assert_eq!(same, two);
        let free = set_harmony(&two, Harmony::Floating);
        let moved = drag(&free, 1, Point { x: 0.5, y: 0.1 });
        assert!((moved.dots[1].position.y - 0.1).abs() < 1e-9);
        assert_eq!(moved.dots[0], free.dots[0]);
    }

    #[test]
    fn remove_primary_promotes_the_next() {
        let three = add_dot(&add_dot(&one_dot()));
        let t = remove_dot(&three, 0);
        assert_eq!(t.dots.len(), 2);
        assert!(t.dots[0].primary);
        assert!(enabled_harmonies(&t).contains(&t.harmony));
        let none = remove_dot(&remove_dot(&t, 1), 0);
        assert!(none.dots.is_empty());
        assert_eq!(none.harmony, Harmony::Floating);
    }

    #[test]
    fn wheel_click_on_a_custom_only_theme_adds_a_wheel_colour() {
        let t = onyx_core::theme::presets::onyx_theme();
        assert!(t.dots.iter().all(|d| d.custom));
        let c = click(&t, Point { x: 0.8, y: 0.5 });
        assert_eq!(c.dots.len(), MAX_DOTS, "a full custom gradient makes room");
        let wheel: Vec<_> = c.dots.iter().filter(|d| !d.custom).collect();
        assert_eq!(wheel.len(), 1);
        assert!(wheel[0].primary);
        assert_eq!(c.dots.iter().filter(|d| d.primary).count(), 1);
        // A second click moves that wheel colour, it does not add another.
        let d = click(&c, Point { x: 0.2, y: 0.5 });
        assert_eq!(d.dots.len(), c.dots.len());
        assert_ne!(d.dots[0].rgb, c.dots[0].rgb);
    }

    #[test]
    fn custom_colour_is_exact_and_free() {
        let t = add_custom(&one_dot(), Rgb(40.0, 150.0, 140.0));
        assert_eq!(t.dots[1].rgb, Rgb(40.0, 150.0, 140.0));
        assert_eq!(t.harmony, Harmony::Floating);
        assert_eq!(enabled_harmonies(&t), vec![Harmony::Floating]);
        // Dragging it keeps the colour.
        let moved = drag(&t, 1, Point { x: 0.1, y: 0.5 });
        assert_eq!(moved.dots[1].rgb, Rgb(40.0, 150.0, 140.0));
    }

    #[test]
    fn trio_presets_have_three_non_pink_colours() {
        let trios = trio_presets();
        assert!(trios.len() >= 9, "only {} trios", trios.len());
        for i in trios {
            let t = apply_trio(&blank(), &PRESETS[i]);
            assert_eq!(t.dots.len(), 3);
            assert_eq!(t.harmony, Harmony::Analogous);
        }
    }

    #[test]
    fn greys_run_from_light_to_black() {
        let first = apply_grey(&blank(), 0);
        let last = apply_grey(&blank(), GREYS.len() - 1);
        assert_eq!(first.dots[0].kind, DotKind::BlackWhite);
        assert!(first.dots[0].rgb.0 > last.dots[0].rgb.0);
        assert_eq!(last.dots[0].rgb, Rgb(0.0, 0.0, 0.0));
    }

    #[test]
    fn preset_keeps_texture_and_opacity() {
        let t = set_opacity(&set_texture(&blank(), Texture::Denim), 0.7);
        let p = apply_preset(&t, &PRESETS[0]);
        assert_eq!(p.texture_kind, Texture::Denim);
        assert_eq!(p.opacity, 0.7);
        assert_eq!(p.dots.len(), 1);
    }

    #[test]
    fn texture_rules_match_zen() {
        let t = set_texture(&blank(), Texture::Sand);
        assert_eq!(t.texture, GRAIN_DEFAULT);
        assert_eq!(set_texture(&t, Texture::None).texture, 0.0);
        assert_eq!(cycle_texture(&blank(), 1).texture_kind, Texture::Grain);
        assert_eq!(cycle_texture(&blank(), -1).texture_kind, Texture::Tweed);
        let s = set_texture_strength(&blank(), 0.26);
        assert_eq!((s.texture_kind, s.texture), (Texture::Grain, 0.25));
        assert_eq!(set_texture_strength(&s, 0.99).texture, 0.0);
    }

    #[test]
    fn opacity_is_clamped_to_the_mac_range() {
        assert_eq!(set_opacity(&blank(), 0.1).opacity, MIN_OPACITY);
        assert_eq!(set_opacity(&blank(), 2.0).opacity, MAX_OPACITY);
    }

    #[test]
    fn dot_labels_read_well() {
        let t = add_custom(&blank(), Rgb(40.0, 150.0, 140.0));
        assert!(dot_label(&t.dots[0], 0).starts_with("Primary colour, Cyan"));
        let g = add_custom(&blank(), Rgb(128.0, 128.0, 128.0));
        assert!(dot_label(&g.dots[0], 0).contains("Grey"));
    }
}
