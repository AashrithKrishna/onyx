//! The restyle pass: walks every window's views and swaps the font of each text control whose
//! family is the old family for its role, keeping size (rescaled), bold and italic. Fonts it
//! did not set (a monospaced label, a font another feature chose) are left alone.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSControl, NSFont, NSFontManager, NSFontTraitMask,
    NSUserInterfaceItemIdentification, NSView, NSWindow,
};
use onyx_core::fonts::{FontSettings, Role, Text, Weight, clamp_scale};

use crate::context::{ROLE_IDS, resolve_font};

/// The role a view's identifier names; anything else is the interface font.
pub fn role_from_identifier(id: Option<&str>) -> Role {
    id.and_then(|id| ROLE_IDS.iter().find(|(i, _)| *i == id))
        .map_or(Role::Ui, |(_, r)| *r)
}

/// `size` drawn at `old_scale`, redrawn at `new_scale`.
pub fn rescale(size: f64, old_scale: f32, new_scale: f32) -> f64 {
    size / f64::from(clamp_scale(old_scale)) * f64::from(clamp_scale(new_scale))
}

fn family(f: &NSFont) -> String {
    f.familyName().map(|n| n.to_string()).unwrap_or_default()
}

/// The font for `role` under `new`, if `font` is what `old` gave that role.
pub fn restyled(
    mtm: MainThreadMarker,
    font: &NSFont,
    role: Role,
    old: &FontSettings,
    new: &FontSettings,
) -> Option<Retained<NSFont>> {
    let old_family = family(&resolve_font(old.choice(role), 13.0, Weight::Regular));
    if family(font) != old_family {
        return None;
    }
    let size = rescale(font.pointSize(), old.scale, new.scale);
    let fm = NSFontManager::sharedFontManager(mtm);
    let weight = Weight::from_manager(fm.weightOfFont(font));
    let mut out = resolve_font(new.choice(role), size, weight);
    if fm.traitsOfFont(font).contains(NSFontTraitMask::ItalicFontMask) {
        out = fm.convertFont_toHaveTrait(&out, NSFontTraitMask::ItalicFontMask);
    }
    Some(out)
}

/// Restyles `root` and everything under it.
pub fn restyle_view(mtm: MainThreadMarker, root: &NSView, old: &FontSettings, new: &FontSettings) {
    if let Some(control) = root.downcast_ref::<NSControl>()
        && let Some(font) = control.font()
    {
        let id = control.identifier().map(|s| s.to_string());
        let role = role_from_identifier(id.as_deref());
        if let Some(f) = restyled(mtm, &font, role, old, new) {
            control.setFont(Some(&f));
        }
    }
    for sub in root.subviews() {
        restyle_view(mtm, &sub, old, new);
    }
}

/// Makes every text control under `root` follow the type scale. A label or button nobody styled
/// is on the system font at the system's 13 points, so it takes its role's font (the chosen
/// family, `fonts.scale` applied) at the nearest scale size. A control another feature gave its
/// own family (a monospaced code field) is left alone.
pub fn adopt_view(mtm: MainThreadMarker, root: &NSView, s: &FontSettings, system: &str) {
    if let Some(control) = root.downcast_ref::<NSControl>()
        && let Some(font) = control.font()
        && family(&font) == system
    {
        let id = control.identifier().map(|i| i.to_string());
        let role = role_from_identifier(id.as_deref());
        let fm = NSFontManager::sharedFontManager(mtm);
        let text = Text::nearest(font.pointSize() / f64::from(clamp_scale(s.scale)));
        let weight = Weight::from_manager(fm.weightOfFont(&font));
        let want = resolve_font(s.choice(role), s.scaled(text.points()), weight);
        // The default is already right (system family at a scale size); don't churn.
        if family(&want) != system || (want.pointSize() - font.pointSize()).abs() > 0.01 {
            control.setFont(Some(&want));
        }
    }
    for sub in root.subviews() {
        adopt_view(mtm, &sub, s, system);
    }
}

/// `adopt_view` for a window's whole view tree (title bar included).
pub fn adopt_window(mtm: MainThreadMarker, w: &NSWindow) {
    let Some(content) = w.contentView() else { return };
    // SAFETY: a getter on the main thread; the frame view is retained by the window.
    let root = unsafe { content.superview() }.unwrap_or(content);
    let system = family(&NSFont::systemFontOfSize(13.0));
    adopt_view(mtm, &root, &crate::context::Typography.settings(), &system);
}

/// `adopt_window` for every window the app has.
pub fn adopt_all(mtm: MainThreadMarker) {
    for w in NSApplication::sharedApplication(mtm).windows().iter() {
        adopt_window(mtm, &w);
    }
}

/// Every window of the app, title bar included.
pub fn restyle_all(mtm: MainThreadMarker, old: &FontSettings, new: &FontSettings) {
    for w in NSApplication::sharedApplication(mtm).windows() {
        let Some(content) = w.contentView() else {
            continue;
        };
        // The frame view holds the title bar and toolbar too.
        // SAFETY: a getter on the main thread; the frame view is retained by the window.
        let root = unsafe { content.superview() }.unwrap_or(content);
        restyle_view(mtm, &root, old, new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::NSTextField;
    use objc2_foundation::NSString;
    use onyx_core::fonts::FontChoice;

    #[test]
    fn role_from_identifier_reads_the_tags() {
        assert_eq!(role_from_identifier(Some("onyx.font.url_bar")), Role::UrlBar);
        assert_eq!(role_from_identifier(Some("onyx.font.tab_title")), Role::TabTitle);
        assert_eq!(role_from_identifier(None), Role::Ui);
        assert_eq!(role_from_identifier(Some("something")), Role::Ui);
    }

    #[test]
    fn scale_applies_once_not_twice() {
        let once = rescale(13.0, 1.0, 1.2);
        assert!((once - 15.6).abs() < 1e-5);
        // Restyling again with the same scale leaves the size alone.
        assert!((rescale(once, 1.2, 1.2) - once).abs() < 1e-9);
    }

    /// Needs AppKit on the main thread, and libtest always runs tests on worker threads.
    #[test]
    #[ignore = "needs the main thread"]
    fn restyle_swaps_only_ui_family() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let old = FontSettings::default();
        let new = FontSettings {
            ui: FontChoice::Family("Georgia".into()),
            ..Default::default()
        };
        let plain = NSTextField::labelWithString(&NSString::from_str("a"), mtm);
        plain.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        let menlo = NSTextField::labelWithString(&NSString::from_str("b"), mtm);
        menlo.setFont(NSFont::fontWithName_size(&NSString::from_str("Menlo"), 13.0).as_deref());
        let bold = NSTextField::labelWithString(&NSString::from_str("c"), mtm);
        bold.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
        let root = NSView::new(mtm);
        for v in [&plain, &menlo, &bold] {
            root.addSubview(v);
        }
        restyle_view(mtm, &root, &old, &new);
        assert_eq!(family(&plain.font().unwrap()), "Georgia");
        assert_eq!(family(&menlo.font().unwrap()), "Menlo");
        let b = bold.font().unwrap();
        assert_eq!(family(&b), "Georgia");
        assert!(NSFontManager::sharedFontManager(mtm).traitsOfFont(&b).contains(NSFontTraitMask::BoldFontMask));
    }

    #[test]
    #[ignore = "needs the main thread"]
    fn unavailable_family_falls_back_to_system() {
        let Some(_mtm) = MainThreadMarker::new() else {
            return;
        };
        let f = resolve_font(&FontChoice::Family("No Such Font 123".into()), 13.0, Weight::Regular);
        assert_eq!(family(&f), family(&NSFont::systemFontOfSize(13.0)));
    }
}
