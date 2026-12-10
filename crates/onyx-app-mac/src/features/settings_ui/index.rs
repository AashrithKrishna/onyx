//! What the Settings search finds besides settings rows: the cards, buttons and pages other
//! features add, and the keyboard shortcut names. Each is `(title, help, keywords, tab, anchor,
//! action)`; the anchor is the card header or row text the page scrolls to.

use onyx_settings::Tab;

use super::model::{Item, register_item};

const fn item(
    title: &'static str,
    help: &'static str,
    keywords: &'static [&'static str],
    tab: Tab,
    anchor: &'static str,
    action: Option<&'static str>,
) -> Item {
    Item { title, help, keywords, tab, anchor, action }
}

const ITEMS: &[Item] = &[
    item(
        "Import from another browser",
        "Bring over history, bookmarks, open tabs and extensions.",
        &["import", "browser", "chrome", "safari", "arc", "firefox", "bookmarks", "history", "nook", "zen", "migrate"],
        Tab::General,
        "Import",
        None,
    ),
    item(
        "Default browser",
        "Make Onyx the browser that opens links from other apps.",
        &["default", "make default", "links"],
        Tab::General,
        "Default browser",
        None,
    ),
    item(
        "Import passwords",
        "Bring passwords in from a CSV file or another browser's export.",
        &["passwords", "csv", "chrome", "safari", "arc", "firefox", "brave", "edge", "1password", "import", "browser"],
        Tab::Privacy,
        "",
        Some("passwords.import"),
    ),
    item(
        "Passwords",
        "See, add, import and export your passwords.",
        &["passwords", "logins", "keychain", "autofill", "export", "weak", "reused", "leaked"],
        Tab::Privacy,
        "",
        Some("passwords.show"),
    ),
    item(
        "Check for updates",
        "Look for a newer version of Onyx.",
        &["update", "upgrade", "version", "new version"],
        Tab::General,
        "",
        Some("updates.check"),
    ),
    item(
        "Customize",
        "Accent, theme, tab layout and toolbar buttons in one place.",
        &["customise", "toolbar", "accent", "layout", "buttons"],
        Tab::Appearance,
        "",
        Some("customize.open"),
    ),
    item(
        "Edit this space's theme",
        "Choose colours for the current space.",
        &["theme", "colours", "colors", "editor", "space"],
        Tab::Appearance,
        "Themes",
        Some("themes.edit"),
    ),
    item(
        "Theme files",
        "Save a theme to a file or load one.",
        &["theme", "save", "load", "export", "share", "look"],
        Tab::Appearance,
        "Theme files",
        None,
    ),
    item(
        "App icon",
        "Choose the Onyx icon in the Dock.",
        &["icon", "dock", "logo"],
        Tab::Appearance,
        "Choose an app icon",
        None,
    ),
    item(
        "Clear browsing data",
        "Delete cookies, history, cached files and site data.",
        &["cookies", "cache", "history", "delete", "erase", "site data", "privacy"],
        Tab::Privacy,
        "",
        None,
    ),
    item(
        "Ad blocker lists",
        "Turn filter lists on or off and update them.",
        &["adblock", "ads", "filters", "easylist", "block", "trackers"],
        Tab::AdBlocker,
        "",
        None,
    ),
    item(
        "Website settings",
        "Camera, microphone, location, pop-ups and notifications for each site.",
        &["websites", "site settings", "permissions", "camera", "microphone", "location", "popups", "notifications", "zoom"],
        Tab::Websites,
        "",
        None,
    ),
    item(
        "Extensions",
        "Install, enable and remove browser extensions.",
        &["extensions", "add-ons", "addons", "manager", "plugins"],
        Tab::Extensions,
        "Installed extensions",
        None,
    ),
    item(
        "Profiles",
        "Spaces that keep logins and cookies apart.",
        &["profile", "spaces", "accounts", "work", "personal", "separate", "new profile", "add profile", "create profile"],
        Tab::Spaces,
        "",
        Some("spaces.profiles"),
    ),
    item(
        "Keyboard shortcuts",
        "Every shortcut, with a button to change it.",
        &["keys", "keybindings", "hotkeys", "shortcuts", "record"],
        Tab::Shortcuts,
        "",
        None,
    ),
    item(
        "Tab strip",
        "How tabs look and behave in the sidebar or tab bar.",
        &["tabs", "sidebar", "vertical", "layout"],
        Tab::Layout,
        "",
        None,
    ),
    item(
        "Boosts",
        "Small page tweaks you can turn on per site.",
        &["boost", "css", "tweaks", "zap", "per site"],
        Tab::Boosts,
        "",
        None,
    ),
    item(
        "Reset all changed settings",
        "Put every changed setting back to its default.",
        &["reset", "defaults", "restore", "undo changes"],
        Tab::Advanced,
        "Reset",
        None,
    ),
];

/// Registers the items above and one per keyboard shortcut. Call once.
pub fn register_all() {
    if !super::model::items().is_empty() {
        return;
    }
    for it in ITEMS {
        register_item(*it);
    }
    for label in super::shortcuts::labels() {
        register_item(item(label, "Keyboard shortcut", &["shortcut", "keyboard", "keys"], Tab::Shortcuts, label, None));
    }
}
