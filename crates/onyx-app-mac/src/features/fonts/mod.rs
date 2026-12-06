//! Step 10 fonts: registers the bundled families in use, keeps every window's text and the
//! website fonts in step with `ui.font` and `fonts.*`, and restyles live on a change.

pub mod load;
pub mod page;
pub mod restyle;

use onyx_core::fonts::{FontChoice, FontSettings};
use onyx_engine::{PageView, WebFonts};

use crate::context::{AppContext, Typography, font_settings};
use crate::features::Feature;

pub struct Fonts;

pub static FEATURE: Fonts = Fonts;

/// A settings change that touches fonts.
fn is_font_key(action: &str) -> bool {
    action
        .strip_prefix("settings.changed:")
        .is_some_and(|k| k == "ui.font" || k.starts_with("fonts."))
}

fn web_family(c: &FontChoice) -> Option<String> {
    c.family().map(str::to_string)
}

pub fn web_fonts(s: &FontSettings) -> WebFonts {
    WebFonts {
        standard: web_family(&s.web.standard),
        serif: web_family(&s.web.serif),
        sans: web_family(&s.web.sans),
        fixed: web_family(&s.web.fixed),
        default_size: s.web.default_size,
        fixed_size: s.web.fixed_size,
        minimum_size: s.web.minimum_size,
    }
}

/// Sends the website fonts to every live page and to pages made later.
fn push_web_fonts(s: &FontSettings) {
    let w = web_fonts(s);
    onyx_engine_webkit::fonts::set_current(&w);
    for b in crate::features::window::windows() {
        let pages = b.pages.borrow();
        for id in pages.ids() {
            if let Some(p) = pages.get(id) {
                p.set_web_fonts(&w);
            }
        }
    }
}

/// Reads the font settings again and, if they changed, restyles every window.
pub fn apply(cx: &AppContext) {
    let new = font_settings(&cx.settings.borrow());
    load::register_in_use(&new);
    let old = Typography.set_settings(new.clone());
    if old == new {
        return;
    }
    restyle::restyle_all(cx.mtm, &old, &new);
    restyle::adopt_all(cx.mtm);
    // Text drawn from attributed strings (the address, the sidebar's "Clear") is rebuilt.
    for b in crate::features::window::windows() {
        b.show_display();
        b.field.setPlaceholderAttributedString(Some(&crate::features::window::colored(
            "Search or enter address",
            &Typography.font_for(onyx_core::fonts::Role::UrlBar, onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Regular),
            &crate::features::window::look::color(crate::features::window::theme_look::Tone::Ink3),
        )));
        b.sidebar.reload();
    }
    restyle::adopt_all(cx.mtm);
    if old.web != new.web {
        push_web_fonts(&new);
    }
    crate::features::settings_ui::broadcast(cx, "fonts.changed");
}

impl Feature for Fonts {
    fn install(&self, cx: &AppContext) {
        let s = Typography.settings();
        load::register_in_use(&s);
        push_web_fonts(&s);
        if !crate::features::settings_ui::is_main(cx) {
            return;
        }
        // `ui.font` is registered by Typography (step 1); the Fonts page draws its picker.
        let info = cx.settings.borrow().info("ui.font");
        cx.settings.borrow_mut().describe(
            "ui.font",
            onyx_settings::Info {
                widget: onyx_settings::Widget::Custom,
                ..info
            },
        );
        crate::features::settings_ui::contribute(onyx_settings::Tab::Fonts, Box::new(page::body));
    }

    fn on_launched(&self, cx: &AppContext, _opened_urls: bool) {
        restyle::adopt_all(cx.mtm);
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if is_font_key(action) {
            apply(cx);
        }
        // A broadcast: never swallow it.
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_keys_are_recognised() {
        assert!(is_font_key("settings.changed:ui.font"));
        assert!(is_font_key("settings.changed:fonts.web.serif"));
        assert!(!is_font_key("settings.changed:ui.appearance"));
        assert!(!is_font_key("fonts.changed"));
    }

    #[test]
    fn web_fonts_leave_system_to_webkit() {
        let mut s = FontSettings::default();
        s.web.serif = FontChoice::Family("Literata".into());
        let w = web_fonts(&s);
        assert_eq!(w.serif.as_deref(), Some("Literata"));
        assert!(w.standard.is_none());
        assert_eq!(w.default_size, 16);
    }
}
