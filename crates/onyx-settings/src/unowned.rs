//! Settings keys that no earlier step owns: fonts, appearance, the app icon, layout, session,
//! shortcuts and developer options. `register_unowned` skips a name that is already
//! registered, so a step that later registers the same key wins without a panic.

use serde::{Serialize, de::DeserializeOwned};

use crate::{Info, Registry, Widget, tab_for};

/// The default app icon finish (`onyx_core::app_icon::FINISHES` lists all ten).
pub const APP_ICON_DEFAULT: &str = "teal";

const APPEARANCE: &[(&str, &str)] = &[("auto", "Automatic"), ("light", "Light"), ("dark", "Dark")];
const MATERIAL: &[(&str, &str)] = &[
    ("sidebar", "Sidebar"),
    ("under_window", "Under window"),
    ("hud", "Heads-up display"),
];
pub const EXPAND_TABS: &[(&str, &str)] = &[
    ("default", "By default"),
    ("hover", "On hover"),
    ("never", "Never"),
];
pub const AUTOPLAY_DEFAULT: &[(&str, &str)] = &[
    ("allow", "Allow all"),
    ("no_sound", "Stop media with sound"),
    ("never", "Never"),
];
pub const NEW_TAB_POSITION: &[(&str, &str)] =
    &[("top", "Top of the list"), ("bottom", "Bottom of the list")];
pub const TAB_DENSITY: &[(&str, &str)] = &[
    ("compact", "Compact"),
    ("default", "Default"),
    ("roomy", "Roomy"),
];
/// Accent choices: the name saved, its label and its sRGB hex (`system` follows macOS).
pub const ACCENT_COLOURS: &[(&str, &str, &str)] = &[
    ("blue", "Blue", "#2f6fed"),
    ("purple", "Purple", "#7c4dd6"),
    ("green", "Green", "#2e9e5b"),
    ("teal", "Teal", "#1f9ea3"),
    ("orange", "Orange", "#e07a1f"),
    ("red", "Red", "#d6403a"),
    ("graphite", "Graphite", "#6b7078"),
];
const ACCENTS: &[(&str, &str)] = &[
    ("system", "System"),
    ("blue", "Blue"),
    ("purple", "Purple"),
    ("green", "Green"),
    ("teal", "Teal"),
    ("orange", "Orange"),
    ("red", "Red"),
    ("graphite", "Graphite"),
];
const LAYOUT_MODE: &[(&str, &str)] = &[
    ("sidebar_toolbar", "Sidebar and top toolbar"),
    ("only_sidebar", "Only sidebar"),
    ("collapsed_sidebar", "Collapsed sidebar"),
];

pub(crate) fn stepper(min: f64, max: f64, step: f64) -> Widget {
    Widget::Stepper { min, max, step }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn add<T: Serialize + DeserializeOwned + Clone>(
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
        add(
            r,
            key,
            "inherit".to_string(),
            label,
            kw,
            Some(Widget::Custom),
            "",
            true,
        );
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
        true,
    );
    add(
        r,
        "ui.window_material",
        "sidebar".to_string(),
        "Window material",
        &["material", "vibrancy", "blur"],
        Some(Widget::Popup(MATERIAL)),
        "",
        true,
    );
    add(
        r,
        "ui.launch_intro",
        true,
        "Opening animation",
        &["intro", "launch", "startup", "splash", "animation"],
        None,
        "",
        true,
    );
    add(
        r,
        "ui.haptics",
        true,
        "Haptics",
        &["trackpad", "feedback", "vibration"],
        None,
        "",
        true,
    );
    add(
        r,
        "app_icon.style",
        APP_ICON_DEFAULT.to_string(),
        "App icon",
        &["icon", "dock", "app icon", "kintsugi"],
        Some(Widget::Custom),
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

    // Layout (Zen's three layouts; the sidebar's side and width). Applied by the window.
    add(
        r,
        "layout.mode",
        "only_sidebar".to_string(),
        "Layout",
        &["toolbar", "sidebar", "layout"],
        Some(Widget::Popup(LAYOUT_MODE)),
        "",
        true,
    );
    // Where the tabs are listed: "vertical", "horizontal" or "both". The Layout tab's three
    // preview cards set it (a custom widget, so no second control is generated).
    add(
        r,
        "layout.tabs",
        "vertical".to_string(),
        "Tab layout",
        &[
            "tabs",
            "horizontal",
            "vertical",
            "strip",
            "sidebar",
            "layout",
        ],
        Some(Widget::Custom),
        "Vertical sidebar, horizontal tabs along the top, or both.",
        true,
    );
    add(
        r,
        "layout.sidebar_right",
        false,
        "Sidebar on the right",
        &["sidebar", "right", "side"],
        None,
        "",
        true,
    );
    add(
        r,
        "layout.sidebar_width",
        260u32,
        "Sidebar width",
        &["sidebar", "width"],
        Some(stepper(180.0, 500.0, 10.0)),
        "",
        true,
    );
    add(
        r,
        "layout.content_gap",
        8u32,
        "Gap around the page",
        &["gap", "padding", "margin", "page", "border"],
        Some(stepper(0.0, 16.0, 1.0)),
        "Space between the page and the window edge and sidebar.",
        true,
    );
    add(
        r,
        "layout.expand_tabs",
        "default".to_string(),
        "Expand tabs",
        &[
            "sidebar", "hover", "compact", "expand", "collapse", "reveal",
        ],
        Some(Widget::Popup(EXPAND_TABS)),
        "By default leaves the sidebar as the layout shows it. On hover slides a hidden sidebar in while the pointer rests at its edge. Never stops hover from revealing it, in the collapsed layout and in compact mode.",
        true,
    );
    add(
        r,
        "layout.tab_density",
        "default".to_string(),
        "Tab density",
        &[
            "density",
            "compact",
            "roomy",
            "row height",
            "spacing",
            "tabs",
        ],
        Some(Widget::Popup(TAB_DENSITY)),
        "How tall each tab row in the sidebar is.",
        true,
    );
    add(
        r,
        "ui.accent",
        "system".to_string(),
        "Accent colour",
        &["accent", "colour", "color", "highlight", "selection"],
        Some(Widget::Popup(ACCENTS)),
        "Used for selected tabs, progress and focus marks. A space's own theme accent wins in that space.",
        true,
    );
    add(
        r,
        "privacy.autoplay_default",
        "allow".to_string(),
        "Auto-play media",
        &["autoplay", "auto-play", "video", "sound", "mute", "media"],
        Some(Widget::Popup(AUTOPLAY_DEFAULT)),
        "What sites get unless you set the site itself (Onyx menu, Site settings). Takes effect on the next page load.",
        true,
    );
    add(
        r,
        "tabs.sleep.never_sites",
        Vec::<String>::new(),
        "Never put these sites to sleep",
        &[
            "sleep",
            "memory",
            "saver",
            "exceptions",
            "keep awake",
            "sites",
        ],
        None,
        "One site per line, such as mail.example.com. Its tabs stay awake, and so do its subdomains.",
        true,
    );
    for (key, label, help) in [
        (
            "bar.source_history",
            "Suggest pages from history",
            "Pages you visited, and the site the bar completes as you type.",
        ),
        (
            "bar.source_bookmarks",
            "Suggest bookmarks",
            "Bookmarks that match what you type.",
        ),
        (
            "bar.source_tabs",
            "Suggest open tabs, favourites and pinned tabs",
            "Switch to a tab instead of opening the page again.",
        ),
    ] {
        add(
            r,
            key,
            true,
            label,
            &[
                "address bar",
                "suggestions",
                "autocomplete",
                "sources",
                "command bar",
            ],
            None,
            help,
            true,
        );
    }
    add(
        r,
        "window.mouse_buttons",
        true,
        "Mouse buttons 4 and 5 go back and forward",
        &["mouse", "side buttons", "back", "forward", "navigation"],
        None,
        "The two buttons at the side of many mice.",
        true,
    );
    add(
        r,
        "privacy.index_page_text",
        true,
        "Save page text so the address bar can search it",
        &[
            "history",
            "page text",
            "index",
            "search",
            "privacy",
            "words",
        ],
        None,
        "Off stops saving the words of pages you visit (visits are still in history). You are asked whether to delete the text already saved.",
        true,
    );
    for (key, label, help) in [
        (
            "tabs.preview.enabled",
            "Show a card when hovering a tab",
            "Off hides the card. The delay below is how long to hover first.",
        ),
        (
            "tabs.preview.picture",
            "Card shows a picture of the page",
            "A small snapshot of the tab.",
        ),
        (
            "tabs.preview.address",
            "Card shows the site name",
            "The site under the title.",
        ),
    ] {
        add(
            r,
            key,
            true,
            label,
            &["hover", "card", "preview", "tab", "tooltip"],
            None,
            help,
            true,
        );
    }
    add(
        r,
        "layout.new_tab_position",
        "top".to_string(),
        "New tab button position",
        &["new tab", "plus", "button", "top", "bottom"],
        Some(Widget::Popup(NEW_TAB_POSITION)),
        "Above the tab list, or below the last tab.",
        true,
    );
    add(
        r,
        "window.hold_to_quit",
        false,
        "Hold Cmd-Q to quit",
        &["quit", "cmd q", "hold", "accidental", "close"],
        None,
        "Cmd-Q only quits when you hold it for a second, so a slip does not close Onyx. The warning for open downloads and many tabs still applies.",
        true,
    );
    add(
        r,
        "websites.reader_sites",
        Vec::<String>::new(),
        "Always open these sites in Reader",
        &["reader", "article", "sites", "websites", "always"],
        None,
        "One site per line, such as example.com. Pages there open in Reader when they have an article; the Reader command in the View menu brings back the original.",
        true,
    );
    // Home and Customize start hidden so the sidebar's toolbar isn't crowded (Customize turns
    // them on; the panel is also in the View menu and the command bar).
    for (key, default) in [
        ("layout.toolbar_order", Vec::<String>::new()),
        (
            "layout.toolbar_hidden",
            vec!["home".to_owned(), "customize".to_owned()],
        ),
    ] {
        add(
            r,
            key,
            default,
            "Toolbar buttons",
            &["toolbar", "buttons", "customize", "home", "share"],
            Some(Widget::Custom),
            "Which toolbar buttons show and their order, set in Customize (View menu).",
            true,
        );
    }
    add(
        r,
        "bar.show_full_url",
        false,
        "Always show the full address",
        &["url", "address", "full", "path", "https", "host"],
        None,
        "Off shows the site name with the rest of the address dimmed and shortened. On shows the whole address, including https:// and the full path.",
        true,
    );
    add(
        r,
        "layout.sidebar_draggable",
        true,
        "Drag the sidebar to resize or close it",
        &["sidebar", "resize", "drag", "hide"],
        None,
        "Off keeps the sidebar at its width; Cmd-Ctrl-S still hides it.",
        true,
    );
    add(
        r,
        "layout.show_new_tab_button",
        true,
        "New tab button",
        &["new tab", "button"],
        None,
        "",
        true,
    );
    add(
        r,
        "layout.show_clear_tabs_button",
        true,
        "Clear tabs button",
        &["clear", "close tabs"],
        None,
        "",
        true,
    );
    add(
        r,
        "layout.show_scroll_to_selected_button",
        true,
        "Scroll to selected tab button",
        &["scroll", "selected"],
        None,
        "",
        true,
    );
    add(
        r,
        "layout.grey_inactive_windows",
        true,
        "Grey out inactive windows",
        &["inactive", "dim", "background window"],
        None,
        "",
        true,
    );
    add(
        r,
        "layout.link_status_bar",
        true,
        "Link status bar",
        &["status", "hover link", "url"],
        None,
        "",
        true,
    );

    // Session.
    add(
        r,
        "session.max_backups",
        7u32,
        "Backups to keep",
        &["backup", "restore"],
        Some(stepper(2.0, 30.0, 1.0)),
        "How many tab backups Onyx keeps. The oldest are deleted first.",
        true,
    );
    add(
        r,
        "session.backup_hours",
        24u32,
        "Hours between backups",
        &["backup"],
        Some(stepper(1.0, 168.0, 1.0)),
        "Onyx makes a backup of your tabs when the newest one is older than this.",
        true,
    );
    add(
        r,
        "session.restore_unsynced_windows",
        false,
        "Restore unsynced windows",
        &["windows", "restore", "session"],
        None,
        "",
        false,
    );

    crate::wired::register_wired(r);

    // Shortcuts (Zen) and developer.
    add(
        r,
        "shortcuts.global_enabled",
        false,
        "Global shortcuts",
        &["shortcuts", "global", "hotkey"],
        None,
        "Lets \"Bring Onyx to the front\" and \"New tab from anywhere\" work while another app is in front. Change their keys under Shortcuts.",
        true,
    );
    add(
        r,
        "developer.web_inspector",
        false,
        "Allow Web Inspector",
        &["inspector", "devtools", "developer"],
        None,
        "Lets \"Show developer tools\" and Safari's Develop menu inspect pages. Off unless you turn it on.",
        true,
    );
}
