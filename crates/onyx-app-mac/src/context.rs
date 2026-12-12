//! What every feature gets: the shared state of the running app, built once the window exists.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSControl, NSFont, NSFontManager, NSFontTraitMask, NSUserInterfaceItemIdentification, NSView,
    NSWindow,
};
use objc2_foundation::NSString;
use onyx_browser::Controller;
use onyx_core::fonts::{
    FontChoice, FontSettings, Role, Text, WebFontSettings, Weight, clamp_scale,
};
use onyx_settings::Registry as Settings;

/// Interface fonts, from `ui.font` and the `fonts.*` settings. The settings live in one
/// thread-wide slot, so every window's `Typography` is live: the fonts feature swaps them with
/// [`Typography::set_settings`] and restyles the views already built.
pub struct Typography;

thread_local! {
    static FONTS: RefCell<FontSettings> = RefCell::new(FontSettings::default());
}

/// Identifiers that give a text view a font role other than the interface font.
pub const ROLE_IDS: [(&str, Role); 3] = [
    ("onyx.font.tab_title", Role::TabTitle),
    ("onyx.font.url_bar", Role::UrlBar),
    ("onyx.font.heading", Role::Heading),
];

thread_local! {
    /// The current space's theme font, if it sets one.
    static THEME_FONT: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Sets the theme's interface font; the fonts feature re-reads the settings afterwards.
pub fn set_theme_font(family: Option<String>) {
    THEME_FONT.with(|f| *f.borrow_mut() = family);
}

/// `FontSettings` from the registry; a key that is not registered keeps its default.
pub fn font_settings(settings: &Settings) -> FontSettings {
    let text = |k: &str| {
        settings
            .value_json(k)
            .and_then(|v| v.as_str().map(FontChoice::parse))
    };
    let num = |k: &str| settings.value_json(k).and_then(|v| v.as_f64());
    let d = FontSettings::default();
    let web = WebFontSettings {
        standard: text("fonts.web.standard").unwrap_or(d.web.standard.clone()),
        serif: text("fonts.web.serif").unwrap_or(d.web.serif.clone()),
        sans: text("fonts.web.sans").unwrap_or(d.web.sans.clone()),
        fixed: text("fonts.web.fixed").unwrap_or(d.web.fixed.clone()),
        minimum_size: num("fonts.web.minimum_size").map_or(d.web.minimum_size, |n| n as u32),
        default_size: num("fonts.web.default_size").map_or(d.web.default_size, |n| n as u32),
        fixed_size: num("fonts.web.fixed_size").map_or(d.web.fixed_size, |n| n as u32),
    };
    // The theme's font fills in the interface font while the user hasn't chosen one.
    let ui = match (
        text("ui.font").unwrap_or(d.ui),
        THEME_FONT.with(|f| f.borrow().clone()),
    ) {
        (FontChoice::System, Some(family)) => FontChoice::Family(family),
        (ui, _) => ui,
    };
    FontSettings {
        ui,
        tab_titles: text("fonts.tab_titles").unwrap_or(d.tab_titles),
        url_bar: text("fonts.url_bar").unwrap_or(d.url_bar),
        headings: text("fonts.headings").unwrap_or(d.headings),
        scale: clamp_scale(num("fonts.scale").map_or(1.0, |n| n as f32)),
        web: onyx_core::fonts::clamp_web(&web),
    }
}

impl Typography {
    /// Registers `ui.font`, then reads it and every `fonts.*` key from the saved settings.
    pub fn from_settings(settings: &mut Settings, json: &serde_json::Value) -> Self {
        settings.register(
            "ui.font",
            "system".to_string(),
            "Interface font",
            &["font", "typeface"],
        );
        settings.load_json(json);
        let s = font_settings(settings);
        // Before any view is made, so the first labels already get the chosen family.
        crate::features::fonts::load::register_in_use(&s);
        FONTS.with(|f| *f.borrow_mut() = s);
        Self
    }

    pub fn settings(&self) -> FontSettings {
        FONTS.with(|f| f.borrow().clone())
    }

    /// Swaps the live settings and returns the old ones (the caller restyles).
    pub fn set_settings(&self, new: FontSettings) -> FontSettings {
        FONTS.with(|f| std::mem::replace(&mut *f.borrow_mut(), new))
    }

    /// The interface font for a scale entry.
    pub fn font(&self, text: Text, weight: Weight) -> Retained<NSFont> {
        self.font_for(Role::Ui, text, weight)
    }

    /// The role's font for a scale entry (times `fonts.scale`); an unavailable family is the
    /// system font.
    pub fn font_for(&self, role: Role, text: Text, weight: Weight) -> Retained<NSFont> {
        let s = self.settings();
        resolve_font(s.choice(role), s.scaled(text.points()), weight)
    }

    /// Sets `view`'s font for `role` and tags it so a restyle keeps the role.
    pub fn set_role_font(&self, view: &NSControl, role: Role, text: Text, weight: Weight) {
        if let Some((id, _)) = ROLE_IDS.iter().find(|(_, r)| *r == role) {
            view.setIdentifier(Some(&NSString::from_str(id)));
        }
        view.setFont(Some(&self.font_for(role, text, weight)));
    }

    /// The interface font for a scale entry in italics (emphasis in answers); the regular font
    /// when the family has no italic.
    pub fn italic(&self, text: Text) -> Retained<NSFont> {
        let f = self.font(text, Weight::Regular);
        let d = f
            .fontDescriptor()
            .fontDescriptorWithSymbolicTraits(objc2_app_kit::NSFontDescriptorSymbolicTraits::TraitItalic);
        NSFont::fontWithDescriptor_size(&d, f.pointSize()).unwrap_or(f)
    }

    /// A fixed-width font for code and file contents, at a scale entry's (scaled) size. It does
    /// not follow the interface family: code stays monospaced.
    pub fn code(&self, text: Text) -> Retained<NSFont> {
        NSFont::monospacedSystemFontOfSize_weight(self.settings().scaled(text.points()), 0.0)
    }

    /// The interface font with digits of equal width (timers, counts that tick).
    pub fn digits(&self, text: Text, weight: Weight) -> Retained<NSFont> {
        let s = self.settings();
        NSFont::monospacedDigitSystemFontOfSize_weight(
            s.scaled(text.points()),
            system_weight(weight),
        )
    }
}

/// The `NSFontWeight` of a weight, for the system font.
fn system_weight(w: Weight) -> f64 {
    // SAFETY: immutable extern statics.
    unsafe {
        match w {
            Weight::Regular => objc2_app_kit::NSFontWeightRegular,
            Weight::Medium => objc2_app_kit::NSFontWeightMedium,
            Weight::Semibold => objc2_app_kit::NSFontWeightSemibold,
            Weight::Bold => objc2_app_kit::NSFontWeightBold,
        }
    }
}

/// `choice` at `size` in `weight`; a family that is not installed or registered is the system
/// font. The one place a native font is made.
pub fn resolve_font(choice: &FontChoice, size: f64, weight: Weight) -> Retained<NSFont> {
    choice
        .family()
        .and_then(|f| family_font(f, size, weight))
        .unwrap_or_else(|| NSFont::systemFontOfSize_weight(size, system_weight(weight)))
}

/// `family` at `size`, or `None` when this Mac has no such family (not installed, not
/// registered yet). Core Text answers an unknown name with some other face (a serif one on
/// some systems), so a font of another family is refused instead of being used.
fn family_font(family: &str, size: f64, weight: Weight) -> Option<Retained<NSFont>> {
    let fm = NSFontManager::sharedFontManager(MainThreadMarker::new().expect("main thread"));
    let name = NSString::from_str(family);
    let bold = weight == Weight::Bold;
    let traits = if bold {
        NSFontTraitMask::BoldFontMask
    } else {
        NSFontTraitMask::empty()
    };
    let font = fm
        .fontWithFamily_traits_weight_size(&name, traits, weight.manager_weight(), size)
        .or_else(|| {
            let f = NSFont::fontWithName_size(&name, size)?;
            Some(if bold {
                fm.convertFont_toHaveTrait(&f, NSFontTraitMask::BoldFontMask)
            } else {
                f
            })
        })?;
    let same = |n: Option<Retained<NSString>>| {
        n.is_some_and(|n| n.to_string().eq_ignore_ascii_case(family))
    };
    (same(font.familyName()) || same(Some(font.fontName()))).then_some(font)
}

/// Handed to every [`crate::features::Feature`] hook. Lives as long as the browser window.
#[allow(dead_code, reason = "the fields are for the step 4–13 features")]
pub struct AppContext {
    pub mtm: MainThreadMarker,
    pub controller: Rc<RefCell<Controller>>,
    pub typography: Typography,
    /// `ONYX_DATA_DIR`, else `~/Library/Application Support/Onyx`.
    pub data_dir: PathBuf,
    /// Every registered setting, loaded from the saved file.
    pub settings: RefCell<Settings>,
    pub window: Retained<NSWindow>,
    /// The page area: web views, the snapshot cover, then overlays on top.
    pub content: Retained<NSView>,
}

thread_local! {
    static CONTEXT: RefCell<Option<Rc<AppContext>>> = const { RefCell::new(None) };
}

/// The running app's context, once the window exists.
pub fn context() -> Option<Rc<AppContext>> {
    CONTEXT.with(|c| c.borrow().clone())
}

pub(crate) fn set_context(cx: Rc<AppContext>) {
    CONTEXT.with(|c| *c.borrow_mut() = Some(cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_settings_read_every_key_and_default_the_rest() {
        let mut r = Settings::default();
        onyx_settings::unowned::register_unowned(&mut r);
        r.register("ui.font", "system".to_string(), "Interface font", &[]);
        assert_eq!(font_settings(&r), FontSettings::default());
        r.set_json("ui.font", "Inter".into()).unwrap();
        r.set_json("fonts.url_bar", "Menlo".into()).unwrap();
        r.set_json("fonts.scale", 3.0.into()).unwrap();
        r.set_json("fonts.web.default_size", 99.into()).unwrap();
        let s = font_settings(&r);
        assert_eq!(
            s.choice(Role::TabTitle),
            &FontChoice::Family("Inter".into())
        );
        assert_eq!(s.choice(Role::UrlBar), &FontChoice::Family("Menlo".into()));
        assert_eq!(s.scale, 1.4);
        assert_eq!(s.web.default_size, 32);
    }
}
