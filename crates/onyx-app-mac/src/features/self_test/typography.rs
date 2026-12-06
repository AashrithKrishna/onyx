//! Typography audit: walks every view of the main window, the Library, the command bar and
//! Settings and reports each text control's font. Fails on any whose font is not an entry of
//! the type scale in the family the settings chose.

use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSControl, NSFont, NSUserInterfaceItemIdentification, NSView};

use onyx_core::fonts::{Role, Text, Weight};

use super::steps::cx;
use super::*;

/// One text control's font.
pub struct Row {
    pub class: String,
    pub text: String,
    pub family: String,
    pub size: f64,
    pub role: Role,
}

/// The text a control shows, if it shows any (icon-only buttons have none).
fn shown_text(v: &NSView) -> String {
    if let Some(b) = v.downcast_ref::<objc2_app_kit::NSButton>() {
        return b.title().to_string();
    }
    if let Some(t) = v.downcast_ref::<objc2_app_kit::NSTextField>() {
        return t.stringValue().to_string();
    }
    String::new()
}

/// The family and size of the first character's font attribute, as drawn.
fn drawn_font(v: &NSView) -> Option<(String, f64)> {
    // A button drawing an attributed title shows that font, not the control's own.
    let s = if let Some(b) = v.downcast_ref::<objc2_app_kit::NSButton>() {
        b.attributedTitle()
    } else {
        v.downcast_ref::<objc2_app_kit::NSTextField>()?.attributedStringValue()
    };
    if s.length() == 0 {
        return None;
    }
    // SAFETY: an immutable extern static attribute name.
    let attr = unsafe { s.attribute_atIndex_effectiveRange(objc2_app_kit::NSFontAttributeName, 0, std::ptr::null_mut()) }?;
    let f = attr.downcast::<NSFont>().ok()?;
    Some((f.familyName().map(|n| n.to_string()).unwrap_or_default(), f.pointSize()))
}

fn row(v: &NSView, c: &NSControl, font: &NSFont) -> Row {
    let (family, size) = drawn_font(v).unwrap_or_else(|| (font.familyName().map(|n| n.to_string()).unwrap_or_default(), font.pointSize()));
    let id = c.identifier().map(|i| i.to_string());
    Row {
        class: format!("{:?}", v.class()),
        text: shown_text(v).chars().take(40).collect(),
        family,
        size,
        role: crate::features::fonts::restyle::role_from_identifier(id.as_deref()),
    }
}

/// Every text field and button with text under `v`.
pub fn collect(v: &NSView, out: &mut Vec<Row>) {
    if let Some(c) = v.downcast_ref::<NSControl>()
        && let Some(f) = c.font()
        && !shown_text(v).is_empty()
        && !v.isHiddenOrHasHiddenAncestor()
    {
        out.push(row(v, c, &f));
    }
    for s in v.subviews().iter() {
        collect(&s, out);
    }
}

/// Every control of every window the app has.
pub fn collect_all() -> Vec<Row> {
    let mut out = Vec::new();
    let mtm = cx().mtm;
    for w in NSApplication::sharedApplication(mtm).windows().iter().filter(|w| w.isVisible()) {
        if let Some(c) = w.contentView() {
            // SAFETY: a getter on the main thread.
            let root: Retained<NSView> = unsafe { c.superview() }.unwrap_or(c);
            collect(&root, &mut out);
        }
    }
    out
}

/// Controls whose font is not a scale entry in the family their role should have. Code fields
/// (monospaced) keep their own family but still use a scale size.
pub fn offenders(rows: &[Row]) -> Vec<String> {
    let s = crate::context::Typography.settings();
    rows.iter()
        .filter(|r| {
            let want = family_of(&crate::context::resolve_font(s.choice(r.role), 13.0, Weight::Regular));
            let family_ok = r.family == want || r.family.contains("Monospaced");
            let size_ok = Text::ALL.iter().any(|t| (s.scaled(t.points()) - r.size).abs() < 0.05);
            !(family_ok && size_ok)
        })
        .map(|r| format!("{} {:?} is {} {:.1}", r.class, r.text, r.family, r.size))
        .collect()
}

fn family_of(f: &NSFont) -> String {
    f.familyName().map(|n| n.to_string()).unwrap_or_default()
}

pub fn steps() -> Vec<Step> {
    use onyx_core::fonts::FontChoice;
    vec![
        step("typography", "a family this Mac lacks falls back to the system font", 0, || {
            let system = family_of(&NSFont::systemFontOfSize(13.0));
            let missing = FontChoice::Family("Definitely Not A Font".into());
            let plain = family_of(&crate::context::resolve_font(&missing, 13.0, Weight::Regular));
            let bold = family_of(&crate::context::resolve_font(&missing, 13.0, Weight::Bold));
            expect(plain == system && bold == system, "system font", format!("plain {plain}, bold {bold}"))
        }),
        step("typography", "a bundled family resolves to itself, not a substitute", 0, || {
            // Registered at start-up only when a setting uses it, so register it here.
            let s = onyx_core::fonts::FontSettings { ui: FontChoice::Family("Literata".into()), ..Default::default() };
            crate::features::fonts::load::register_in_use(&s);
            let f = family_of(&crate::context::resolve_font(&s.ui, 13.0, Weight::Regular));
            let b = family_of(&crate::context::resolve_font(&s.ui, 13.0, Weight::Bold));
            expect(f == "Literata" && b == "Literata", "Literata", format!("regular {f}, bold {b}"))
        }),
step("typography", "start: the welcome tour is out of the way", 300, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            pass("tour dismissed")
        }),
    ]
    .into_iter()
    .chain(surfaces("default font"))
    .chain([step("typography", "choose a bundled family for the whole interface", 400, || {
        let ok = crate::features::settings_ui::set(&cx(), "ui.font", "Literata".into());
        expect(ok, "ui.font is Literata", "ui.font was refused")
    })])
    .chain(surfaces("Literata"))
    .chain([step("typography", "put the interface font back", 300, || {
        crate::features::settings_ui::set(&cx(), "ui.font", "system".into());
        pass("system")
    })])
    .collect()
}

/// One step per surface: every text control on it must be a scale entry in the right family.
fn surfaces(tag: &'static str) -> Vec<Step> {
    let audit = |what: &str, shot_name: &str| {
        let rows = collect_all();
        let bad = offenders(&rows);
        let dir = with(|r| r.dir.clone());
        let text: String = rows.iter().map(|r| format!("{}\t{:.1}\t{}\t{}\n", r.family, r.size, r.class, r.text)).collect();
        let _ = std::fs::write(dir.join(format!("typography-{shot_name}.tsv")), text);
        shot(shot_name);
        expect(
            bad.is_empty(),
            format!("{what}: {} controls, all on the scale", rows.len()),
            format!("{what}: {} of {} off the scale: {}", bad.len(), rows.len(), bad.iter().take(8).cloned().collect::<Vec<_>>().join("; ")),
        )
    };
    let main = move || audit("main window", &format!("type-main-{}", tag.replace(' ', "-")));
    let library = move || {
        crate::features::library::open(None);
        audit("Library", &format!("type-library-{}", tag.replace(' ', "-")))
    };
    let bar = move || {
        crate::features::library::close();
        crate::features::command_bar::test_open_with("a");
        let r = audit("command bar", &format!("type-bar-{}", tag.replace(' ', "-")));
        crate::features::command_bar::test_close();
        r
    };
    let settings = move || {
        let mut bad = Vec::new();
        let mut total = 0;
        for tab in onyx_settings::Tab::ALL {
            crate::features::settings_ui::window::open_on(tab);
            let rows = collect_all();
            total += rows.len();
            bad.extend(offenders(&rows).into_iter().map(|b| format!("[{}] {b}", tab.title())));
        }
        shot(&format!("type-settings-{}", tag.replace(' ', "-")));
        expect(
            bad.is_empty(),
            format!("Settings: {total} controls over {} tabs, all on the scale", onyx_settings::Tab::ALL.len()),
            format!("Settings: {} off the scale: {}", bad.len(), bad.iter().take(8).cloned().collect::<Vec<_>>().join("; ")),
        )
    };
    vec![
        step("typography", leak(format!("{tag}: main window")), 300, main),
        step("typography", leak(format!("{tag}: Library")), 500, library),
        step("typography", leak(format!("{tag}: command bar")), 400, bar),
        step("typography", leak(format!("{tag}: Settings")), 500, settings),
    ]
}

/// A check name built at run time (the step list wants `&'static str`).
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}
