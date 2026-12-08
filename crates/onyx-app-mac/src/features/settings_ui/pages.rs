//! Page bodies the Settings window adds itself: the light or dark appearance (applied live),
//! "Make Onyx the default browser" on General, and theme files on Appearance.

use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSAppearance, NSApplication, NSButton,
    NSOpenPanel, NSSavePanel, NSView, NSWorkspace,
};
use objc2_foundation::{NSString, NSURL};
use onyx_core::theme::file::{FORMAT, MAX_THEME_FILE, ThemeFile};
use onyx_core::theme_extras::{self, ThemeExtras, ThemeFonts, ThemeIcon, ThemeLayout};
use onyx_settings::{Registry, Tab};
use serde_json::Value;

use crate::context::{AppContext, font_settings};

/// `ui.appearance` to an `NSAppearance` name; `auto` follows the system.
pub fn appearance_name(value: &str) -> Option<&'static str> {
    match value {
        "light" => Some("NSAppearanceNameAqua"),
        "dark" => Some("NSAppearanceNameDarkAqua"),
        _ => None,
    }
}

pub fn apply_appearance(cx: &AppContext) {
    let v = cx
        .settings
        .borrow()
        .value_json("ui.appearance")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let appearance =
        appearance_name(&v).and_then(|n| NSAppearance::appearanceNamed(&NSString::from_str(n)));
    NSApplication::sharedApplication(cx.mtm).setAppearance(appearance.as_deref());
}

fn text(reg: &Registry, key: &str, default: &str) -> String {
    reg.value_json(key)
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| default.to_string())
}

/// The fonts, icon and layout blocks for a saved theme, from the current settings.
pub fn extras_from_registry(reg: &Registry) -> ThemeExtras {
    let f = font_settings(reg);
    let flag = |k: &str| reg.value_json(k).and_then(|v| v.as_bool()).unwrap_or(false);
    ThemeExtras {
        fonts: Some(ThemeFonts {
            ui: f.ui.as_setting(),
            tab_titles: f.tab_titles.as_setting(),
            url_bar: f.url_bar.as_setting(),
            headings: f.headings.as_setting(),
            scale: f.scale,
            web_standard: f.web.standard.as_setting(),
            web_serif: f.web.serif.as_setting(),
            web_sans: f.web.sans.as_setting(),
            web_fixed: f.web.fixed.as_setting(),
        }),
        icons: Some(ThemeIcon {
            style: text(reg, "app_icon.style", onyx_core::app_icon::DEFAULT),
            follow_space: flag("app_icon.follow_space"),
        }),
        layout: Some(ThemeLayout {
            sidebar_width: reg
                .value_json("layout.sidebar_width")
                .and_then(|v| v.as_f64())
                .unwrap_or(260.0),
            sidebar_right: flag("layout.sidebar_right"),
            mode: text(reg, "layout.mode", "sidebar_toolbar"),
        }),
    }
}

/// The settings a loaded theme's blocks write, as (key, value).
pub fn extras_to_changes(e: &ThemeExtras) -> Vec<(&'static str, Value)> {
    let mut out: Vec<(&'static str, Value)> = Vec::new();
    if let Some(f) = &e.fonts {
        for (k, v) in [
            ("ui.font", &f.ui),
            ("fonts.tab_titles", &f.tab_titles),
            ("fonts.url_bar", &f.url_bar),
            ("fonts.headings", &f.headings),
            ("fonts.web.standard", &f.web_standard),
            ("fonts.web.serif", &f.web_serif),
            ("fonts.web.sans", &f.web_sans),
            ("fonts.web.fixed", &f.web_fixed),
        ] {
            out.push((k, Value::from(v.clone())));
        }
        out.push(("fonts.scale", Value::from((f64::from(f.scale) * 100.0).round() / 100.0)));
    }
    if let Some(i) = &e.icons {
        out.push(("app_icon.style", Value::from(i.style.clone())));
        out.push(("app_icon.follow_space", Value::from(i.follow_space)));
    }
    if let Some(l) = &e.layout {
        out.push(("layout.sidebar_width", Value::from(l.sidebar_width.round() as u64)));
        out.push(("layout.sidebar_right", Value::from(l.sidebar_right)));
        out.push(("layout.mode", Value::from(l.mode.clone())));
    }
    out
}

fn alert(mtm: MainThreadMarker, text: &str) {
    crate::features::window::sheet::notice(mtm, text, None);
}

fn save_theme(cx: &AppContext) {
    let (name, theme) = {
        let c = cx.controller.borrow();
        let Some(space) = c.tree().space(c.current_space()).cloned() else {
            return;
        };
        (space.name.clone(), onyx_browser::tint::space_theme(&space))
    };
    let mut file = ThemeFile {
        format: FORMAT,
        name: name.clone(),
        gradient: theme,
        radius: None,
        content_gap: None,
        fonts: None,
        icons: None,
        layout: None,
    };
    theme_extras::write(&mut file, &extras_from_registry(&cx.settings.borrow()));
    let panel = NSSavePanel::savePanel(cx.mtm);
    panel.setNameFieldStringValue(&NSString::from_str(&format!("{name}.theme")));
    panel.setMessage(Some(&NSString::from_str(
        "Save this space's theme with your fonts, app icon and layout",
    )));
    let (mtm, shown) = (cx.mtm, panel.clone());
    crate::features::window::sheet::panel(&panel, mtm, move |chosen| {
        let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() else {
            return;
        };
        if let Err(err) = std::fs::write(path.to_string(), file.to_bytes()) {
            eprintln!("onyx: couldn't save the theme: {err}");
            alert(mtm, "Onyx couldn't save the theme there.");
        }
    });
}

fn read_capped(path: &str) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_THEME_FILE as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn load_theme(cx: &AppContext) {
    let mtm = cx.mtm;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str("Choose a .theme file")));
    let shown = panel.clone();
    crate::features::window::sheet::panel(&panel, mtm, move |chosen| {
        let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() else {
            return;
        };
        if let Some(cx) = crate::context::context() {
            load_theme_from(&cx, &path.to_string());
        }
    });
}

/// Reads the `.theme` at `path` onto the current space, asking about its extras.
fn load_theme_from(cx: &AppContext, path: &str) {
    let mtm = cx.mtm;
    let file = match read_capped(path) {
        Ok(bytes) => ThemeFile::parse(&bytes),
        Err(_) => return alert(mtm, "Onyx couldn't read that file."),
    };
    let file = match file {
        Ok(f) => f,
        Err(e) => return alert(mtm, &e.to_string()),
    };
    let space = cx.controller.borrow().current_space();
    if let Err(err) = cx
        .controller
        .borrow_mut()
        .set_space_theme(space, Some(file.gradient.clone()))
    {
        eprintln!("onyx: couldn't save the space's theme: {err}");
    }
    let extras = theme_extras::read(&file);
    if extras.is_empty() {
        return;
    }
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str(
        "This theme also changes fonts, the app icon and layout. Apply them?",
    ));
    a.addButtonWithTitle(&NSString::from_str("Apply"));
    a.addButtonWithTitle(&NSString::from_str("Keep mine"));
    crate::features::window::sheet::alert(&a, mtm, move |response| {
        let Some(cx) = crate::context::context() else { return };
        if response != NSAlertFirstButtonReturn {
            return;
        }
        for (key, v) in extras_to_changes(&extras) {
            if cx.settings.borrow().contains(key) {
                super::set(&cx, key, v);
            }
        }
    });
}

/// Whether macOS opens web links with this app bundle.
fn is_default_browser() -> bool {
    let app = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.parent()?.parent()?.to_path_buf()));
    let handler = NSURL::URLWithString(&NSString::from_str("https://example.com"))
        .and_then(|u| NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&u))
        .and_then(|u| u.path())
        .map(|p| std::path::PathBuf::from(p.to_string()));
    matches!((app, handler), (Some(a), Some(h)) if a == h)
}

/// Asks macOS to make Onyx the default for web links; macOS shows its own confirmation.
fn make_default_browser() {
    // Contents/MacOS/onyx → Onyx.app
    let Some(app) = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.parent()?.parent()?.to_path_buf()))
        .filter(|p| p.extension().is_some_and(|x| x == "app"))
    else {
        eprintln!("onyx: not running from Onyx.app, so it can't be the default browser");
        return;
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&app.to_string_lossy()));
    let ws = NSWorkspace::sharedWorkspace();
    for scheme in ["http", "https"] {
        ws.setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
            &url,
            &NSString::from_str(scheme),
            None,
        );
    }
}

define_class!(
    /// The page bodies' buttons.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsPagesTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(saveTheme:))]
        fn save_theme(&self, _sender: Option<&AnyObject>) {
            if let Some(cx) = crate::context::context() {
                save_theme(&cx);
            }
        }

        #[unsafe(method(loadTheme:))]
        fn load_theme(&self, _sender: Option<&AnyObject>) {
            if let Some(cx) = crate::context::context() {
                load_theme(&cx);
            }
        }

        #[unsafe(method(resetAllChanged:))]
        fn reset_all_changed(&self, _sender: Option<&AnyObject>) {
            let Some(cx) = crate::context::context() else { return };
            let changed = changed_keys(&cx.settings.borrow());
            if changed.is_empty() {
                return;
            }
            let a = NSAlert::new(cx.mtm);
            a.setMessageText(&NSString::from_str(&format!(
                "Reset {} changed settings to their defaults?",
                changed.len()
            )));
            a.addButtonWithTitle(&NSString::from_str("Reset"));
            a.addButtonWithTitle(&NSString::from_str("Cancel"));
            crate::features::window::sheet::alert(&a, cx.mtm, move |response| {
                let Some(cx) = crate::context::context() else { return };
                if response != NSAlertFirstButtonReturn {
                    return;
                }
                for key in changed {
                    cx.settings.borrow_mut().reset(key);
                    super::window::changed(&cx, key);
                }
                super::window::refresh();
            });
        }

        #[unsafe(method(makeDefault:))]
        fn make_default(&self, _sender: Option<&AnyObject>) {
            make_default_browser();
        }
    }
);

thread_local! {
    static TARGET: std::cell::OnceCell<Retained<Target>> = const { std::cell::OnceCell::new() };
}

fn button(mtm: MainThreadMarker, title: &str, action: objc2::runtime::Sel) -> Retained<NSButton> {
    let t = TARGET.with(|t| {
        t.get_or_init(|| {
            // SAFETY: NSObject's `init`.
            unsafe { msg_send![Target::alloc(mtm), init] }
        })
        .clone()
    });
    // SAFETY: `Target` implements the action and lives for the whole session.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(title),
            Some(&*t as &AnyObject),
            Some(action),
            mtm,
        )
    };
    b.setAccessibilityLabel(Some(&NSString::from_str(title.trim_end_matches('…'))));
    b
}

/// A titled card with one row: `title`, a grey `note` and the `views` on the right.
fn section(
    mtm: MainThreadMarker,
    title: &str,
    row_title: &str,
    note: &str,
    views: &[&NSView],
) -> Retained<NSView> {
    super::window::titled_card(mtm, title, &[super::window::simple_row(mtm, row_title, note, views)])
}

thread_local! {
    /// The default-browser row and its button, so the note can follow macOS's own dialog.
    static DEFAULT_ROW: std::cell::RefCell<Option<(Retained<NSView>, Retained<NSButton>)>> =
        const { std::cell::RefCell::new(None) };
}

fn default_browser_text() -> String {
    if is_default_browser() {
        "Onyx is your default browser."
    } else {
        "Onyx isn't your default browser. macOS asks you to confirm."
    }
    .to_string()
}

fn first_text(view: &NSView) -> Option<Retained<objc2_app_kit::NSTextField>> {
    for v in view.subviews().iter() {
        if let Some(t) = v.downcast_ref::<objc2_app_kit::NSTextField>() {
            return Some(t.retain());
        }
        if let Some(t) = first_text(&v) {
            return Some(t);
        }
    }
    None
}

/// Re-reads whether Onyx is the default browser (called when the Settings window becomes key,
/// which is where the user lands after confirming in macOS).
pub fn refresh_default_browser() {
    DEFAULT_ROW.with(|d| {
        let Some((row, button)) = &*d.borrow() else { return };
        if let Some(t) = first_text(row) {
            t.setStringValue(&NSString::from_str(&default_browser_text()));
        }
        button.setEnabled(!is_default_browser());
    });
}

/// Keys with a saved value that differs from the default.
pub fn changed_keys(reg: &Registry) -> Vec<&'static str> {
    reg.entries()
        .into_iter()
        .filter(|e| e.modified)
        .map(|e| e.key)
        .collect()
}

/// Adds the bodies to their tabs. Call once, for the main window.
pub fn contribute_all() {
    super::contribute(
        Tab::General,
        Box::new(|cx| {
            let b = button(cx.mtm, "Make Onyx the default browser", sel!(makeDefault:));
            let row = super::window::simple_row(cx.mtm, &default_browser_text(), "", &[&b]);
            DEFAULT_ROW.with(|d| *d.borrow_mut() = Some((row.clone(), b)));
            super::window::titled_card(cx.mtm, "Default browser", &[row])
        }),
    );
    super::contribute(Tab::Websites, Box::new(super::websites::body));
    super::contribute(Tab::Shortcuts, Box::new(super::shortcuts::body));
    super::contribute(Tab::Layout, Box::new(crate::features::tab_strip::settings_body));
    super::contribute(
        Tab::Advanced,
        Box::new(|cx| {
            let b = button(cx.mtm, "Reset all changed settings…", sel!(resetAllChanged:));
            section(cx.mtm, "Reset", "Put every changed setting back to its default", "", &[&b])
        }),
    );
    super::contribute(
        Tab::Appearance,
        Box::new(|cx| {
            let save = button(cx.mtm, "Save theme…", sel!(saveTheme:));
            let load = button(cx.mtm, "Load theme…", sel!(loadTheme:));
            section(
                cx.mtm,
                "Theme files",
                "Share this space's look",
                "A theme file holds its colours plus your fonts, app icon and layout.",
                &[&save, &load],
            )
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> Registry {
        let mut r = Registry::default();
        onyx_settings::unowned::register_unowned(&mut r);
        r.register("ui.font", "system".to_string(), "Interface font", &[]);
        r
    }

    #[test]
    fn reset_all_modified_clears_every_saved_value() {
        let mut r = reg();
        r.set_json("fonts.scale", Value::from(1.2)).unwrap();
        r.set_json("layout.sidebar_width", Value::from(320)).unwrap();
        let keys = changed_keys(&r);
        assert_eq!(keys.len(), 2);
        for k in keys {
            r.reset(k);
        }
        assert!(changed_keys(&r).is_empty());
        assert_eq!(r.to_json(), serde_json::json!({}));
    }

    #[test]
    fn appearance_value_maps_to_ns_appearance_name() {
        assert_eq!(appearance_name("auto"), None);
        assert_eq!(appearance_name("light"), Some("NSAppearanceNameAqua"));
        assert_eq!(appearance_name("dark"), Some("NSAppearanceNameDarkAqua"));
        assert_eq!(appearance_name("purple"), None);
    }

    #[test]
    fn build_font_settings_from_registry_round_trips() {
        let mut r = reg();
        for (k, v) in [
            ("ui.font", Value::from("Inter")),
            ("fonts.headings", Value::from("Literata")),
            ("fonts.scale", Value::from(1.2)),
            ("app_icon.style", Value::from("ocean")),
            ("layout.sidebar_width", Value::from(320)),
            ("layout.mode", Value::from("only_sidebar")),
        ] {
            r.set_json(k, v).unwrap();
        }
        let extras = extras_from_registry(&r);
        let mut fresh = reg();
        for (k, v) in extras_to_changes(&extras) {
            fresh.set_json(k, v).unwrap();
        }
        assert_eq!(font_settings(&fresh), font_settings(&r));
        for k in ["app_icon.style", "layout.sidebar_width", "layout.mode"] {
            assert_eq!(fresh.value_json(k), r.value_json(k), "{k}");
        }
    }

    #[test]
    fn theme_export_includes_extras_and_gradient() {
        let mut f = ThemeFile {
            format: FORMAT,
            name: "Dusk".into(),
            gradient: onyx_core::theme::SpaceTheme::default(),
            radius: None,
            content_gap: None,
            fonts: None,
            icons: None,
            layout: None,
        };
        theme_extras::write(&mut f, &extras_from_registry(&reg()));
        let back = ThemeFile::parse(&f.to_bytes()).unwrap();
        assert_eq!(back.gradient, f.gradient);
        assert!(back.fonts.is_some() && back.icons.is_some() && back.layout.is_some());
    }

    #[test]
    fn theme_extras_confirmation_needed_only_when_blocks_present() {
        assert!(extras_to_changes(&ThemeExtras::default()).is_empty());
        assert!(ThemeExtras::default().is_empty());
        assert!(!extras_from_registry(&reg()).is_empty());
    }
}
