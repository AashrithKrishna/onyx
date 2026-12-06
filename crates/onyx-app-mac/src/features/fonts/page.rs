//! The Fonts page body: a family picker for each interface role and website family, and a
//! preview line per role. The scale slider and size steppers are the page's generated rows.

use objc2::rc::Retained;
use onyx_core::fonts::{Text, Weight};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSLayoutAttribute, NSMenuItem, NSPopUpButton, NSStackView, NSTextField,
    NSUserInterfaceItemIdentification, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSRect, NSString};
use onyx_core::fonts::{BUNDLED, Role};
use serde_json::Value;

use super::load;
use crate::context::{AppContext, Typography};

pub const PREVIEW: &str = "The quick brown fox jumps over the lazy dog 0123456789";
pub const UNSUPPORTED: &str = "This version of macOS can't change that font.";

const TAG_FAMILY: isize = 0;
const TAG_SYSTEM: isize = 1;
const TAG_INHERIT: isize = 2;

/// (key, label, the private selector it needs, whether "Same as interface" is offered)
const PICKERS: [(&str, &str, Option<&str>, bool); 8] = [
    ("ui.font", "Interface", None, false),
    ("fonts.tab_titles", "Tab titles", None, true),
    ("fonts.url_bar", "Address bar", None, true),
    ("fonts.headings", "Headings", None, true),
    ("fonts.web.standard", "Website standard", Some("_setStandardFontFamily:"), false),
    ("fonts.web.serif", "Website serif", Some("_setSerifFontFamily:"), false),
    ("fonts.web.sans", "Website sans serif", Some("_setSansSerifFontFamily:"), false),
    ("fonts.web.fixed", "Website fixed width", Some("_setFixedPitchFontFamily:"), false),
];

#[derive(Debug, Clone, PartialEq)]
pub enum MenuEntry {
    /// (setting value, title)
    Item(String, String),
    Header(&'static str),
    Separator,
}

/// System, "Same as interface", the bundled families, then the installed ones (minus any that
/// are also bundled).
pub fn font_menu(installed: &[String], bundled: &[&str], include_inherit: bool) -> Vec<MenuEntry> {
    let mut out = vec![MenuEntry::Item("system".into(), "System".into())];
    if include_inherit {
        out.push(MenuEntry::Item("inherit".into(), "Same as interface".into()));
    }
    if !bundled.is_empty() {
        out.push(MenuEntry::Separator);
        out.push(MenuEntry::Header("Included with Onyx"));
        out.extend(bundled.iter().map(|f| MenuEntry::Item((*f).into(), (*f).into())));
    }
    let rest: Vec<_> = installed
        .iter()
        .filter(|f| !bundled.iter().any(|b| b.eq_ignore_ascii_case(f)))
        .collect();
    if !rest.is_empty() {
        out.push(MenuEntry::Separator);
        out.push(MenuEntry::Header("Installed on this Mac"));
        out.extend(rest.into_iter().map(|f| MenuEntry::Item(f.clone(), f.clone())));
    }
    out
}

/// Bundled families whose files are in the app (a missing download is not offered).
pub(crate) fn bundled_available() -> Vec<&'static str> {
    let dir = load::fonts_dir();
    BUNDLED
        .iter()
        .filter(|b| b.files.iter().all(|f| dir.join(b.slug).join(f).is_file()))
        .map(|b| b.family)
        .collect()
}

define_class!(
    /// Receives the font pickers' choices.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxFontPickTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(pick:))]
        fn pick(&self, sender: &NSPopUpButton) {
            let (Some(key), Some(item), Some(cx)) =
                (sender.identifier(), sender.selectedItem(), crate::context::context())
            else {
                return;
            };
            let value = match item.tag() {
                TAG_SYSTEM => "system".to_string(),
                TAG_INHERIT => "inherit".to_string(),
                _ => item.title().to_string(),
            };
            crate::features::settings_ui::set(&cx, &key.to_string(), Value::String(value));
        }
    }
);

thread_local! {
    static TARGET: std::cell::OnceCell<Retained<Target>> = const { std::cell::OnceCell::new() };
}

fn target(mtm: MainThreadMarker) -> Retained<Target> {
    TARGET.with(|t| {
        t.get_or_init(|| {
            // SAFETY: NSObject's `init`.
            unsafe { msg_send![Target::alloc(mtm), init] }
        })
        .clone()
    })
}

fn fill(popup: &NSPopUpButton, entries: &[MenuEntry], current: &str, mtm: MainThreadMarker) {
    popup.removeAllItems();
    let menu = popup.menu();
    if let Some(m) = &menu {
        m.setAutoenablesItems(false);
    }
    let mut selected = false;
    for e in entries {
        let item = match e {
            MenuEntry::Separator => NSMenuItem::separatorItem(mtm),
            MenuEntry::Header(t) => {
                let i = NSMenuItem::new(mtm);
                i.setTitle(&NSString::from_str(t));
                i.setEnabled(false);
                i.setTag(-1);
                i
            }
            MenuEntry::Item(value, title) => {
                let i = NSMenuItem::new(mtm);
                i.setTitle(&NSString::from_str(title));
                i.setTag(match value.as_str() {
                    "system" => TAG_SYSTEM,
                    "inherit" => TAG_INHERIT,
                    _ => TAG_FAMILY,
                });
                i
            }
        };
        if let Some(m) = &menu {
            m.addItem(&item);
        }
        if matches!(e, MenuEntry::Item(v, _) if v == current) && !selected {
            popup.selectItem(Some(&item));
            selected = true;
        }
    }
    if !selected {
        // A family that isn't installed: keep showing the saved name.
        let i = NSMenuItem::new(mtm);
        i.setTitle(&NSString::from_str(current));
        if let Some(m) = &menu {
            m.addItem(&i);
        }
        popup.selectItem(Some(&i));
    }
}

/// The page body, contributed to the Fonts tab: a card of font choices and a preview card
/// (side by side on a wide window).
pub fn body(cx: &AppContext) -> Retained<NSView> {
    use crate::features::settings_ui::style::ink;
    use crate::features::settings_ui::window as sw;
    let mtm = cx.mtm;
    let unsupported = onyx_engine_webkit::fonts::unsupported(mtm);
    let bundled = bundled_available();
    let mut popups = Vec::new();
    let mut rows = Vec::new();
    for (key, title, selector, inherit) in PICKERS {
        let current = cx
            .settings
            .borrow()
            .value_json(key)
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "system".into());
        let popup =
            NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
        fill(&popup, &font_menu(&[], &bundled, inherit), &current, mtm);
        popup.setIdentifier(Some(&NSString::from_str(key)));
        popup.setAccessibilityLabel(Some(&NSString::from_str(&format!("{title} font"))));
        popup.widthAnchor().constraintEqualToConstant(210.0).setActive(true);
        let t = target(mtm);
        // SAFETY: `Target` implements `pick:` and lives for the whole session.
        unsafe {
            popup.setTarget(Some(&*t as &AnyObject));
            popup.setAction(Some(sel!(pick:)));
        }
        let no = selector.is_some_and(|s| unsupported.contains(&s));
        popup.setEnabled(!no);
        rows.push(sw::simple_row(mtm, title, if no { UNSUPPORTED } else { "" }, &[&popup]));
        popups.push((popup, current, inherit));
    }
    // The long installed list arrives from a background thread.
    load::available_families(Box::new(move |installed| {
        let mtm = MainThreadMarker::new().expect("main thread");
        let bundled = bundled_available();
        for (popup, current, inherit) in &popups {
            fill(popup, &font_menu(&installed, &bundled, *inherit), current, mtm);
        }
    }));
    let choices = sw::titled_card(mtm, "Typefaces", &rows);

    let mut preview = Vec::new();
    for role in [Role::Ui, Role::TabTitle, Role::UrlBar, Role::Heading] {
        let p = NSTextField::wrappingLabelWithString(&NSString::from_str(PREVIEW), mtm);
        Typography.set_role_font(&p, role, Text::Body, Weight::Regular);
        p.setTextColor(Some(&ink(0.95)));
        p.setAccessibilityLabel(Some(&NSString::from_str(&format!("Preview, {}", role_name(role)))));
        preview.push(sw::wide_row(mtm, &p, 10.0, 10.0));
    }
    let foot = sw::secondary(mtm, "Websites that set their own fonts keep them.", Text::Caption);
    preview.push(sw::wide_row(mtm, &foot, 10.0, 10.0));
    let preview = sw::titled_card(mtm, "Preview", &preview);

    if sw::columns() == 2 {
        return sw::pair_view(mtm, &choices, &preview);
    }
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(20.0);
    for v in [&choices, &preview] {
        stack.addArrangedSubview(v);
        v.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    }
    Retained::into_super(stack)
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Ui => "interface",
        Role::TabTitle => "tab titles",
        Role::UrlBar => "address bar",
        _ => "headings",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(m: &[MenuEntry]) -> Vec<String> {
        m.iter()
            .map(|e| match e {
                MenuEntry::Item(_, t) => t.clone(),
                MenuEntry::Header(h) => format!("# {h}"),
                MenuEntry::Separator => "-".into(),
            })
            .collect()
    }

    #[test]
    fn font_menu_orders_system_included_then_installed() {
        let installed = vec!["Avenir".to_string(), "inter".to_string(), "Menlo".to_string()];
        let m = font_menu(&installed, &["Inter"], true);
        assert_eq!(
            titles(&m),
            [
                "System",
                "Same as interface",
                "-",
                "# Included with Onyx",
                "Inter",
                "-",
                "# Installed on this Mac",
                "Avenir",
                "Menlo"
            ]
        );
        let ui = font_menu(&[], &[], false);
        assert_eq!(titles(&ui), ["System"]);
    }

    #[test]
    fn every_picker_key_is_a_registered_font_key() {
        let mut r = onyx_settings::Registry::default();
        onyx_settings::unowned::register_unowned(&mut r);
        for (key, ..) in PICKERS.iter().skip(1) {
            assert!(r.contains(key), "{key}");
        }
    }
}
