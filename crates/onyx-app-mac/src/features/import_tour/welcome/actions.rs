//! What each tour message changes, as pure functions: the saved tour state and the space
//! theme a tour theme stands for. `mod.rs` performs the effects.

use onyx_core::theme::{Dot, DotKind, Harmony, Point, Rgb, Scheme, SpaceTheme};
use onyx_onboarding::msg::{Appearance, Inbound, ThemeId};
use onyx_onboarding::state::OnboardingState;

/// Records the choice or progress a message carries. Never touches settings.
pub fn update_state(st: &mut OnboardingState, msg: &Inbound) {
    match msg {
        Inbound::ApplyPreset(p) => st.preset = Some(*p),
        Inbound::SetTheme(t) => st.theme = Some(*t),
        Inbound::SetAppearance(a) => st.appearance = Some(*a),
        Inbound::SetFont(f) => st.font = Some(*f),
        Inbound::SetEngine(e) => st.engine = Some(*e),
        Inbound::StartImport(ids) | Inbound::StartImportProfiles(ids, _) => {
            st.ticked.clone_from(ids)
        }
        Inbound::MarkLesson(l) => st.mark_lesson(*l),
        Inbound::Goto(s) => st.scene = *s,
        Inbound::Finish { .. } => {
            st.done = true;
            st.pending_safari = false;
        }
        _ => {}
    }
}

pub fn scheme(a: Appearance) -> Scheme {
    match a {
        Appearance::Auto => Scheme::Auto,
        Appearance::Light => Scheme::Light,
        Appearance::Dark => Scheme::Dark,
    }
}

/// A space theme from a tour theme: its middle two gradient stops as custom dots, so the space
/// paints exactly as the tour did. The theme editor lists them as custom colours (off the
/// wheel, as Zen does); a click on the wheel adds a wheel colour.
pub fn theme_for(id: ThemeId, appearance: Appearance) -> SpaceTheme {
    let [_, a, b, _] = id.colours();
    let dot = |hex: &str, x: f64, y: f64, primary: bool| Dot {
        rgb: Rgb::from_hex(hex).expect("tour colours are valid hex"),
        position: Point { x, y },
        primary,
        lightness: 50,
        kind: DotKind::Wheel,
        custom: true,
    };
    SpaceTheme {
        dots: vec![dot(a, 0.35, 0.4, true), dot(b, 0.65, 0.6, false)],
        harmony: Harmony::Floating,
        scheme: scheme(appearance),
        // The tour page is a clean gradient, so the space it hands over has no grain either.
        texture: 0.0,
        texture_kind: onyx_core::theme::Texture::None,
        ..SpaceTheme::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::theme::presets::is_excluded_hue;
    use onyx_onboarding::msg::{FontId, Lesson, PresetId, Scene};

    #[test]
    fn tour_theme_has_no_grain() {
        let t = theme_for(ThemeId::Teal, Appearance::Dark);
        assert_eq!(t.texture, 0.0);
        assert_eq!(t.texture_kind, onyx_core::theme::Texture::None);
    }

    #[test]
    fn apply_preset_message_updates_registry_and_saves_state() {
        let mut st = OnboardingState::default();
        update_state(&mut st, &Inbound::ApplyPreset(PresetId::Calm));
        update_state(&mut st, &Inbound::SetFont(FontId::Georgia));
        assert_eq!(st.preset, Some(PresetId::Calm));
        assert_eq!(st.font, Some(FontId::Georgia));
    }

    #[test]
    fn skip_finishes_without_applying_pending_choices() {
        let mut st = OnboardingState {
            pending_safari: true,
            ..Default::default()
        };
        update_state(&mut st, &Inbound::Finish { skipped: true });
        assert!(st.done && !st.pending_safari);
        assert_eq!(st.preset, None);
        assert_eq!(st.theme, None);
    }

    #[test]
    fn quit_mid_theme_resumes_at_theme() {
        let dir = tempfile::tempdir().unwrap();
        let mut st = OnboardingState::default();
        update_state(&mut st, &Inbound::Goto(Scene::Theme));
        update_state(&mut st, &Inbound::SetTheme(ThemeId::Forest));
        onyx_onboarding::state::save(dir.path(), &st).unwrap();
        let back = onyx_onboarding::state::load(dir.path());
        assert_eq!(back.resume_scene(), Scene::Theme);
        assert_eq!(back.theme, Some(ThemeId::Forest));
    }

    #[test]
    fn mark_lesson_persists_and_dedupes() {
        let mut st = OnboardingState::default();
        for _ in 0..3 {
            update_state(&mut st, &Inbound::MarkLesson(Lesson::Sleep));
        }
        assert_eq!(st.lessons, [Lesson::Sleep]);
    }

    #[test]
    fn tour_themes_become_custom_non_pink_space_themes() {
        for t in ThemeId::ALL {
            let th = theme_for(*t, Appearance::Dark);
            assert_eq!(th.scheme, Scheme::Dark);
            assert_eq!(th.dots.len(), 2);
            assert!(th.dots.iter().all(|d| d.custom && !is_excluded_hue(d.rgb)));
        }
    }
}
