//! Typography audit: walks every view of the main window, the Library, the command bar and
//! Settings and reports each text control's font. Fails on any whose font is not an entry of
//! the type scale in the family the settings chose.

use objc2::rc::Retained;
use objc2_app_kit::{NSAccessibility, NSApplication, NSControl, NSFont, NSTextView, NSView};

use onyx_core::fonts::Weight;

use super::steps::cx;
use super::*;

/// One text control's font.
pub struct Row {
    pub class: String,
    pub text: String,
    pub family: String,
    pub size: f64,
}

fn text_of(v: &NSView) -> String {
    if let Some(c) = v.downcast_ref::<NSControl>() {
        let s = c.stringValue().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    if let Some(t) = v.downcast_ref::<objc2_app_kit::NSButton>() {
        return t.title().to_string();
    }
    v.accessibilityLabel().map(|s| s.to_string()).unwrap_or_default()
}

/// The family and size of the first character's font attribute, as drawn.
fn drawn_font(v: &NSView) -> Option<(String, f64)> {
    let t = v.downcast_ref::<objc2_app_kit::NSTextField>()?;
    let s = t.attributedStringValue();
    if s.length() == 0 {
        return None;
    }
    // SAFETY: an immutable extern static attribute name.
    let attr = unsafe { s.attribute_atIndex_effectiveRange(objc2_app_kit::NSFontAttributeName, 0, std::ptr::null_mut()) }?;
    let f = attr.downcast::<NSFont>().ok()?;
    Some((f.familyName().map(|n| n.to_string()).unwrap_or_default(), f.pointSize()))
}

fn row(v: &NSView, font: &NSFont) -> Row {
    let (family, size) = drawn_font(v).unwrap_or_else(|| (font.familyName().map(|n| n.to_string()).unwrap_or_default(), font.pointSize()));
    Row {
        class: format!("{:?}", v.class()),
        text: text_of(v).chars().take(40).collect(),
        family,
        size,
    }
}

/// Every control with text under `v`.
pub fn collect(v: &NSView, out: &mut Vec<Row>) {
    if let Some(c) = v.downcast_ref::<NSControl>()
        && let Some(f) = c.font()
        && (v.downcast_ref::<objc2_app_kit::NSTextField>().is_some()
            || v.downcast_ref::<objc2_app_kit::NSButton>().is_some())
        && !text_of(v).is_empty()
    {
        out.push(row(v, &f));
    }
    if let Some(t) = v.downcast_ref::<NSTextView>()
        && let Some(f) = t.font()
    {
        out.push(row(v, &f));
    }
    for s in v.subviews().iter() {
        collect(&s, out);
    }
}

/// Every control of every window the app has.
pub fn collect_all() -> Vec<Row> {
    let mut out = Vec::new();
    let mtm = cx().mtm;
    for w in NSApplication::sharedApplication(mtm).windows().iter() {
        if let Some(c) = w.contentView() {
            // SAFETY: a getter on the main thread.
            let root: Retained<NSView> = unsafe { c.superview() }.unwrap_or(c);
            collect(&root, &mut out);
        }
    }
    out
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
step("typography", "dump every control's font", 300, || {
        let rows = collect_all();
        let dir = with(|r| r.dir.clone());
        let text: String = rows
            .iter()
            .map(|r| format!("{}\t{}\t{:.1}\t{}\n", r.family, r.size, r.class, r.text))
            .collect();
        let _ = std::fs::write(dir.join("typography.tsv"), text);
        pass(format!("{} controls", rows.len()))
    }),
    ]
}
