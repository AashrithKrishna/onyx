//! Settings keys that no earlier step owns: fonts, appearance, the app icon, layout, session,
//! shortcuts and developer options. `register_unowned` skips a name that is already
//! registered, so a step that later registers the same key wins without a panic.

use serde::{Serialize, de::DeserializeOwned};

use crate::{Info, Registry, Widget, tab_for};

/// The app icon finishes, value and label, in picker order. The first is the default.
pub const APP_ICON_STYLES: &[(&str, &str)] = &[
    ("gold-onyx", "Gold on onyx"),
    ("silver-onyx", "Silver on onyx"),
    ("copper-onyx", "Copper on onyx"),
    ("gold-navy", "Gold on navy"),
    ("gold-emerald", "Gold on emerald"),
    ("gold-oxblood", "Gold on oxblood"),
    ("gold-porcelain", "Gold on porcelain"),
    ("onyx-porcelain", "Onyx on porcelain"),
    ("silver-graphite", "Silver on graphite"),
    ("mono-dark", "Mono dark"),
];

const APPEARANCE: &[(&str, &str)] = &[("auto", "Automatic"), ("light", "Light"), ("dark", "Dark")];
const MATERIAL: &[(&str, &str)] = &[
    ("sidebar", "Sidebar"),
    ("under_window", "Under window"),
    ("hud", "Heads-up display"),
];
const LAYOUT_MODE: &[(&str, &str)] = &[
    ("sidebar_toolbar", "Sidebar and top toolbar"),
    ("only_sidebar", "Only sidebar"),
    ("collapsed_sidebar", "Collapsed sidebar"),
];
const WINDOW_CONTROLS: &[(&str, &str)] = &[
    ("standard", "Standard"),
    ("mono", "Mono"),
    ("hidden", "Hidden"),
];
const STARTUP: &[(&str, &str)] = &[
    ("nothing", "Last tab only"),
    ("favorites", "Last tab and favourites"),
    ("favoritesAndSpace", "Last tab, favourites and space"),
];

fn stepper(min: f64, max: f64, step: f64) -> Widget {
    Widget::Stepper { min, max, step }
}

#[allow(clippy::too_many_arguments)]
fn add<T: Serialize + DeserializeOwned + Clone>(
    reg: &mut Registry,
    key: &'static str,
    default: T,
    label: &'static str,
    keywords: &'static [&'static str],
    widget: Option<Widget>,
    help: &'static str,
    applied: bool,
) {
    if reg.contains(key) {
        return;
    }
    reg.register(key, default, label, keywords);
    let inferred = reg.info(key).widget;
    reg.describe(
        key,
        Info {
            tab: tab_for(key),
            widget: widget.unwrap_or(inferred),
            help,
            applied,
        },
    );
}

/// Registers and describes every step 10 key that is not registered yet.
pub fn register_unowned(reg: &mut Registry) {
    let r = reg;
    // Fonts. The interface family stays `ui.font` (step 1).
    let roles: [(&'static str, &'static str, &'static [&'static str]); 3] = [
        (
            "fonts.tab_titles",
            "Tab title font",
            &["font", "tabs", "sidebar"],
        ),
        (
            "fonts.url_bar",
            "Address bar font",
            &["font", "url", "address"],
        ),
        (
            "fonts.headings",
            "Heading font",
            &["font", "title", "heading"],
        ),
    ];
    for (key, label, kw) in roles {
        add(r, key, "inherit".to_string(), label, kw, Some(Widget::Custom), "", true);
    }
    add(
        r,
        "fonts.scale",
        1.0f64,
        "Text size",
        &["font", "scale", "zoom", "bigger", "smaller"],
        Some(Widget::Slider { min: 0.8, max: 1.4 }),
        "Scales every interface font.",
        true,
    );
    let web: [(&'static str, &'static str, &'static [&'static str]); 4] = [
        (
            "fonts.web.standard",
            "Website standard font",
            &["font", "web", "page"],
        ),
        (
            "fonts.web.serif",
            "Website serif font",
            &["font", "web", "serif"],
        ),
        (
            "fonts.web.sans",
            "Website sans serif font",
            &["font", "web", "sans"],
        ),
        (
            "fonts.web.fixed",
            "Website fixed width font",
            &["font", "web", "monospace", "code"],
        ),
    ];
    for (key, label, kw) in web {
        add(
            r,
            key,
            "system".to_string(),
            label,
            kw,
            Some(Widget::Custom),
            "Websites that set their own fonts keep them.",
            true,
        );
    }
    add(
        r,
        "fonts.web.minimum_size",
        0u32,
        "Website minimum font size",
        &["font", "web", "minimum", "small text"],
        Some(stepper(0.0, 24.0, 1.0)),
        "",
        true,
    );
    add(
        r,
        "fonts.web.default_size",
        16u32,
        "Website default font size",
        &["font", "web", "size"],
        Some(stepper(9.0, 32.0, 1.0)),
        "",
        true,
    );
    add(
        r,
        "fonts.web.fixed_size",
        13u32,
        "Website fixed width font size",
        &["font", "web", "monospace", "size"],
        Some(stepper(9.0, 32.0, 1.0)),
        "",
        true,
    );

    // Appearance and feel.
    add(
        r,
        "ui.appearance",
        "auto".to_string(),
        "Appearance",
        &["dark mode", "light mode", "theme"],
        Some(Widget::Popup(APPEARANCE)),
        "",
        true,
    );
    add(
        r,
        "ui.window_vibrancy",
        true,
        "Window vibrancy",
        &["translucent", "blur", "vibrancy"],
        None,
        "",
        false,
    );
    add(
        r,
        "ui.window_material",
        "sidebar".to_string(),
        "Window material",
        &["material", "vibrancy", "blur"],
        Some(Widget::Popup(MATERIAL)),
        "",
        false,
    );
    add(
        r,
        "ui.haptics",
        true,
        "Haptics",
        &["trackpad", "feedback", "vibration"],
        None,
        "",
        false,
    );
    add(
        r,
        "ui.smooth_tab_scroll",
        true,
        "Smooth scrolling in the tab list",
        &["scroll", "animation", "sidebar"],
        None,
        "",
        false,
    );
    add(
        r,
        "app_icon.style",
        APP_ICON_STYLES[0].0.to_string(),
        "App icon",
        &["icon", "dock", "app icon", "kintsugi"],
        Some(Widget::Popup(APP_ICON_STYLES)),
        "",
        true,
    );
    add(
        r,
        "app_icon.follow_space",
        false,
        "App icon follows the current space",
        &["icon", "dock", "space", "colour"],
        None,
        "Picks the finish nearest the space's colour.",
        true,
    );

    // Layout (Zen's view.yaml defaults). Applied once the window layout task lands.
    add(
        r,
        "layout.mode",
        "sidebar_toolbar".to_string(),
        "Layout",
        &["toolbar", "sidebar", "layout"],
        Some(Widget::Popup(LAYOUT_MODE)),
        "",
        false,
    );
    add(
        r,
        "layout.tabs_on_top",
        false,
        "Tabs on top",
        &["tab strip", "horizontal tabs"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.sidebar_right",
        false,
        "Sidebar on the right",
        &["sidebar", "right", "side"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.sidebar_width",
        260u32,
        "Sidebar width",
        &["sidebar", "width"],
        Some(stepper(180.0, 500.0, 10.0)),
        "",
        false,
    );
    add(
        r,
        "layout.sidebar_expand_on_hover",
        false,
        "Expand sidebar on hover",
        &["sidebar", "hover", "compact"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.sidebar_draggable",
        true,
        "Sidebar can be resized by dragging",
        &["sidebar", "resize", "drag"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.show_new_tab_button",
        true,
        "New tab button",
        &["new tab", "button"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.show_clear_tabs_button",
        true,
        "Clear tabs button",
        &["clear", "close tabs"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.show_scroll_to_selected_button",
        true,
        "Scroll to selected tab button",
        &["scroll", "selected"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.window_controls",
        "mono".to_string(),
        "Window controls",
        &["traffic lights", "close button", "window buttons"],
        Some(Widget::Popup(WINDOW_CONTROLS)),
        "",
        false,
    );
    add(
        r,
        "layout.grey_inactive_windows",
        true,
        "Grey out inactive windows",
        &["inactive", "dim", "background window"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.drag_from_content",
        true,
        "Drag the window from the page's top edge",
        &["drag", "move window"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.drag_from_content_percent",
        5u32,
        "Drag area height (percent)",
        &["drag", "move window"],
        Some(stepper(1.0, 30.0, 1.0)),
        "",
        false,
    );
    add(
        r,
        "layout.hide_content_border",
        false,
        "Hide the page border",
        &["border", "edge"],
        None,
        "",
        false,
    );
    add(
        r,
        "layout.link_status_bar",
        true,
        "Link status bar",
        &["status", "hover link", "url"],
        None,
        "",
        false,
    );

    // Session.
    add(
        r,
        "session.startup_mode",
        "favoritesAndSpace".to_string(),
        "On startup, open",
        &["startup", "launch", "restore"],
        Some(Widget::Popup(STARTUP)),
        "",
        false,
    );
    add(
        r,
        "session.continue_where_left_off",
        true,
        "Continue where you left off",
        &["restore", "session", "startup"],
        None,
        "",
        false,
    );
    add(
        r,
        "session.ask_before_quit",
        false,
        "Ask before quitting",
        &["quit", "confirm"],
        None,
        "",
        false,
    );
    add(
        r,
        "session.max_backups",
        7u32,
        "Backups to keep",
        &["backup", "restore"],
        Some(stepper(1.0, 30.0, 1.0)),
        "",
        false,
    );
    add(
        r,
        "session.backup_hours",
        24u32,
        "Hours between backups",
        &["backup"],
        Some(stepper(1.0, 168.0, 1.0)),
        "",
        false,
    );
    add(
        r,
        "session.restore_unsynced_windows",
        true,
        "Restore unsynced windows",
        &["windows", "restore", "session"],
        None,
        "",
        false,
    );

    // Shortcuts (Zen) and developer.
    add(
        r,
        "shortcuts.override_page",
        false,
        "Onyx shortcuts win over a page's own",
        &["shortcuts", "keyboard", "override"],
        None,
        "",
        false,
    );
    add(
        r,
        "shortcuts.global_enabled",
        false,
        "Global shortcuts",
        &["shortcuts", "global", "hotkey"],
        None,
        "",
        false,
    );
    add(
        r,
        "developer.web_inspector",
        true,
        "Allow Web Inspector",
        &["inspector", "devtools", "developer"],
        None,
        "Lets Safari's Develop menu inspect pages.",
        false,
    );
}
