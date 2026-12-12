//! The option catalogue: every option in technical-plan §5b (plus the step 10 keys), with the
//! crate or app feature that registers it and the step that ships it. `tests/audit.rs` checks
//! each row against a registry built from every register function.

/// One option the Settings window must offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Required {
    pub item: &'static str,
    pub key: &'static str,
    /// The registering crate (`onyx-browser::prefs`) or app feature (`app-mac/themes`).
    pub owner: &'static str,
    /// The plan that registers it: "4", "5b", "10", …
    pub step: &'static str,
    /// Whether code on this branch applies the value.
    pub applied: bool,
}

/// "5b" is 5.5, "10" is 10.0; an unparsable step sorts last.
pub fn step_number(step: &str) -> f32 {
    let digits: String = step.chars().take_while(char::is_ascii_digit).collect();
    let n: f32 = digits.parse().unwrap_or(f32::MAX);
    if step.len() > digits.len() {
        n + 0.5
    } else {
        n
    }
}

const fn r(
    item: &'static str,
    key: &'static str,
    owner: &'static str,
    step: &'static str,
    applied: bool,
) -> Required {
    Required {
        item,
        key,
        owner,
        step,
        applied,
    }
}

const PREFS: &str = "onyx-browser::prefs";
const SLEEPER: &str = "onyx-browser::sleeper";
const BAR: &str = "onyx-settings::bar_keys";
const SECURITY: &str = "onyx-security::keys";
const UNOWNED: &str = "onyx-settings::unowned";
const THEMES: &str = "app-mac/themes";
const PAGER: &str = "app-mac/pager";
const LIBRARY: &str = "app-mac/library";
const COMPACT: &str = "app-mac/compact";
const LITTLE: &str = "app-mac/little_window";
const STEP13: &str = "app-mac/step13";
const PRIVACY: &str = "app-mac/privacy";
const PASSWORDS: &str = "app-mac/passwords";

#[rustfmt::skip]
pub static REQUIRED: &[Required] = &[
    // Favourites
    r("Favourites shared across spaces", "favorites.shared", PREFS, "4", true),
    r("Maximum favourites", "favorites.max", PREFS, "4", true),
    r("Favourite page previews", "favorites.previews", PREFS, "4", true),
    // Pinned tabs
    r("Pinned tab close behaviour", "pinned.close_behaviour", PREFS, "4", true),
    r("Restore pinned tabs to their home URL", "pinned.restore_home_on_launch", PREFS, "4", true),
    r("Middle click closes unloaded pinned tabs", "pinned.middle_click_closes_unloaded", PREFS, "4", true),
    r("Short names on pinned tabs and favourites", "pinned.auto_name", PREFS, "16", true),
    r("Close on back with no history", "tabs.close_on_back_without_history", PREFS, "4", true),
    r("Select the recent tab on close", "tabs.select_recent_on_close", PREFS, "4", true),
    // Spaces
    r("New tab when the last tab closes", "spaces.new_tab_when_last_closed", PREFS, "4", true),
    r("Drag to switch padding", "spaces.drag_switch_padding", PREFS, "4", true),
    r("Drag to switch delay", "spaces.drag_switch_delay_ms", PREFS, "4", true),
    r("Space switching key", "spaces.switch_modifier", BAR, "6", true),
    r("Swipe between spaces", "spaces.swipe", PAGER, "5b", true),
    r("Wrap around", "spaces.wrap_around", PAGER, "5b", true),
    r("Natural scroll", "spaces.natural_scroll", PAGER, "5b", true),
    // Folders
    r("Maximum subfolders", "folders.max_depth", PREFS, "4", true),
    r("Owned tabs in folders", "folders.owned_tabs", PREFS, "4", true),
    r("Folder search hover delay", "folders.search_hover_ms", PREFS, "4", true),
    r("Nest tabs from links", "tabs.nest_from_links", PREFS, "4", true),
    // Layout
    r("Layout", "layout.mode", UNOWNED, "10", true),
    r("Tab layout", "layout.tabs", UNOWNED, "10", true),
    r("Sidebar on the right", "layout.sidebar_right", UNOWNED, "10", true),
    r("Sidebar width", "layout.sidebar_width", UNOWNED, "10", true),
    r("Expand tabs", "layout.expand_tabs", UNOWNED, "1.2.7", true),
    r("Auto-play media", "privacy.autoplay_default", UNOWNED, "1.2.7", true),
    r("Never put these sites to sleep", "tabs.sleep.never_sites", UNOWNED, "1.2.7", true),
    r("Suggest pages from history", "bar.source_history", UNOWNED, "1.2.7", true),
    r("Suggest bookmarks", "bar.source_bookmarks", UNOWNED, "1.2.7", true),
    r("Suggest open tabs, favourites and pinned tabs", "bar.source_tabs", UNOWNED, "1.2.7", true),
    r("Mouse buttons 4 and 5 go back and forward", "window.mouse_buttons", UNOWNED, "1.2.7", true),
    r("Save page text so the address bar can search it", "privacy.index_page_text", UNOWNED, "1.2.7", true),
    r("Show a card when hovering a tab", "tabs.preview.enabled", UNOWNED, "1.2.7", true),
    r("Card shows a picture of the page", "tabs.preview.picture", UNOWNED, "1.2.7", true),
    r("Card shows the site name", "tabs.preview.address", UNOWNED, "1.2.7", true),
    r("New tab button position", "layout.new_tab_position", UNOWNED, "1.2.7", true),
    r("Hold Cmd-Q to quit", "window.hold_to_quit", UNOWNED, "1.2.7", true),
    r("Always open these sites in Reader", "websites.reader_sites", UNOWNED, "1.2.7", true),
    r("Toolbar buttons", "layout.toolbar_order", UNOWNED, "1.2.7", true),
    r("Toolbar buttons hidden", "layout.toolbar_hidden", UNOWNED, "1.2.7", true),
    r("Tab density", "layout.tab_density", UNOWNED, "1.2.7", true),
    r("Accent colour", "ui.accent", UNOWNED, "1.2.7", true),
    r("Always show the full address", "bar.show_full_url", UNOWNED, "1.2.7", true),
    r("Sidebar can be dragged", "layout.sidebar_draggable", UNOWNED, "10", true),
    r("New tab button", "layout.show_new_tab_button", UNOWNED, "10", true),
    r("Clear tabs button", "layout.show_clear_tabs_button", UNOWNED, "10", true),
    r("Scroll to selected tab button", "layout.show_scroll_to_selected_button", UNOWNED, "10", true),
    r("Grey out inactive windows", "layout.grey_inactive_windows", UNOWNED, "10", true),
    r("Link status bar", "layout.link_status_bar", UNOWNED, "10", true),
    r("Compact mode", "compact.enabled", COMPACT, "9", true),
    // Session
        r("Warn before quitting", "session.ask_before_quit", UNOWNED, "10", true),
    r("Maximum backups", "session.max_backups", UNOWNED, "10", true),
    r("Hours between backups", "session.backup_hours", UNOWNED, "10", true),
    r("Restore unsynced windows", "session.restore_unsynced_windows", UNOWNED, "10", true),
    r("Archive tabs after", "tabs.archive_after_hours", LIBRARY, "5c", true),
    // Tabs (step 3 sleeper)
    r("Memory saving", "memory.saving_level", SLEEPER, "3", true),
    r("Put frozen tabs to sleep after", "tabs.sleep_after", SLEEPER, "3", true),
    r("Hover preview delay", "tabs.preview.delay_ms", SLEEPER, "3", true),
    r("Freeze hidden tabs after", "tabs.freeze_after_secs", SLEEPER, "3", true),
    // Search bar and switcher (step 6)
    r("Search engine", "bar.search_engine", BAR, "6", true),
    r("Search suggestions", "bar.search_suggestions", BAR, "6", true),
    r("Remember what you read", "privacy.remember_reading", BAR, "6", true),
    r("Keep bar text after closing", "bar.wait_to_clear_secs", BAR, "6", true),
    r("Ctrl+Tab order", "tabs.switcher.order", BAR, "6", true),
    r("Ctrl+Tab scope", "tabs.switcher.scope", BAR, "6", true),
    // Media and downloads
    r("Media controls", "media.controls", STEP13, "13", true),
    r("Auto picture in picture", "media.auto_pip", STEP13, "13", true),
    r("Download animation", "downloads.animation", STEP13, "13", true),
    r("Download animation length", "downloads.animation_ms", STEP13, "13", true),
    r("Downloads popup position", "downloads.popup_position", STEP13, "13", true),
    r("Notify when a download finishes", "downloads.notify", STEP13, "13", true),
    r("Open safe files after downloading", "downloads.open_safe", STEP13, "13", true),
    r("Remove finished downloads from the list", "downloads.remove_after", STEP13, "13", true),
    r("Open Word documents with", "docs.open_word_with", STEP13, "13", true),
    r("Docs: smart quotes and dashes", "docs.prefs.smart_quotes", STEP13, "13", true),
    r("Docs: detect links", "docs.prefs.detect_links", STEP13, "13", true),
    r("Docs: detect lists while typing", "docs.prefs.auto_lists", STEP13, "13", true),
    r("Docs: correct spelling automatically", "docs.prefs.correct_spelling", STEP13, "13", true),
    r("Docs: use text replacements", "docs.prefs.replacements", STEP13, "13", true),
    r("Docs: capitalise the first letter of sentences", "docs.prefs.capitalise", STEP13, "13", true),
    // Feel
    r("Haptics", "ui.haptics", UNOWNED, "10", true),
    r("Opening animation", "ui.launch_intro", UNOWNED, "1.2.3", true),
    r("Window vibrancy", "ui.window_vibrancy", UNOWNED, "10", true),
    r("Window material", "ui.window_material", UNOWNED, "10", true),
    // Appearance
    r("Appearance", "ui.appearance", UNOWNED, "10", true),
    r("Dark style", "theme.dark_style", THEMES, "5a", true),
    r("Dark mode bias", "theme.dark_mode_bias", THEMES, "5a", true),
    r("Use system colours", "theme.use_system_colors", THEMES, "5a", true),
    r("App icon", "app_icon.style", UNOWNED, "10", true),
    r("App icon follows the space", "app_icon.follow_space", UNOWNED, "10", true),
    // Fonts
    r("Interface font", "ui.font", "app-mac/context", "1", true),
    r("Tab title font", "fonts.tab_titles", UNOWNED, "10", true),
    r("Address bar font", "fonts.url_bar", UNOWNED, "10", true),
    r("Heading font", "fonts.headings", UNOWNED, "10", true),
    r("Text size", "fonts.scale", UNOWNED, "10", true),
    r("Website standard font", "fonts.web.standard", UNOWNED, "10", true),
    r("Website serif font", "fonts.web.serif", UNOWNED, "10", true),
    r("Website sans serif font", "fonts.web.sans", UNOWNED, "10", true),
    r("Website fixed width font", "fonts.web.fixed", UNOWNED, "10", true),
    r("Website minimum font size", "fonts.web.minimum_size", UNOWNED, "10", true),
    r("Website default font size", "fonts.web.default_size", UNOWNED, "10", true),
    r("Website fixed width font size", "fonts.web.fixed_size", UNOWNED, "10", true),
    // Shortcuts
    r("Global shortcuts", "shortcuts.global_enabled", UNOWNED, "10", true),
    // Privacy and ad blocker (step 7)
    r("Ad blocker", "adblock.enabled", SECURITY, "7", true),
    r("Ad blocker allowlist", "adblock.allowlist", SECURITY, "7", true),
    r("Lighter mode sites", "page.lighter_sites", SECURITY, "7", true),
    r("Sites kept out of the automatic lighter mode", "page.lighter_off_sites", SECURITY, "1.3.4", true),
    r("Remove tracking parameters", "privacy.strip_tracking_params", SECURITY, "7", true),
    r("Skip tracking redirects", "privacy.skip_redirects", SECURITY, "7", true),
    r("Clear history when Onyx quits", "privacy.clear_history_on_quit", PRIVACY, "1.2.7", true),
    r("Clear cookies and site data when Onyx quits", "privacy.clear_cookies_on_quit", PRIVACY, "1.2.7", true),
    r("Clear cache when Onyx quits", "privacy.clear_cache_on_quit", PRIVACY, "1.2.7", true),
    r("Do Not Track", "privacy.do_not_track", PRIVACY, "1.2.7", true),
    r("Learn from how I switch tabs (stays on this Mac)", "privacy.usage_trace", "app-mac/usage_trace", "1.3.3", true),
    r("Global Privacy Control", "privacy.global_privacy_control", PRIVACY, "1.2.7", true),
    r("Search engine in private windows", "bar.private_search_engine", PRIVACY, "1.2.7", true),
    r("Dark mode for websites", "page.dark_mode", PRIVACY, "1.2.7", true),
    r("Browser each site is told it is", "page.user_agents", PRIVACY, "1.2.7", true),
    r("Annoyances filter list", "adblock.list.annoyances", SECURITY, "1.2.7", true),
    r("Cookie banners filter list", "adblock.list.cookie_banners", SECURITY, "1.2.7", true),
    r("Social widgets filter list", "adblock.list.social", SECURITY, "1.2.7", true),
    // Password manager (1.3)
    r("Password manager", "passwords.enabled", PASSWORDS, "1.3", true),
    r("Offer to save passwords", "passwords.offer_to_save", PASSWORDS, "1.3", true),
    r("Ask for Touch ID before filling", "passwords.autofill_auth", PASSWORDS, "1.3", true),
    r("Check passwords against known breaches", "passwords.breach_check", PASSWORDS, "1.3", true),
    r("Clear copied passwords after", "passwords.clear_clipboard_secs", PASSWORDS, "1.3", true),
    r("Sites that never save passwords", "passwords.never_save_sites", PASSWORDS, "1.3", true),
    r("Lock passwords after being idle", "passwords.idle_lock_mins", PASSWORDS, "1.3", true),
    r("Show Onyx's password prompts with 1Password or Bitwarden", "passwords.with_other_managers", PASSWORDS, "1.3", true),
    r("Offer to import passwords once", "passwords.offer_import", PASSWORDS, "1.3", true),
    // Links and windows
    r("Little window activation", "links.little_window_activation", LITTLE, "12", true),
    // Tweaks and Boosts
    r("YouTube: hide Shorts", "tweaks.youtube.hide_shorts", STEP13, "13", true),
    r("SponsorBlock", "tweaks.youtube.sponsorblock", STEP13, "13", true),
    r("YouTube: no video previews when hovering", "tweaks.youtube.no_hover_preview", STEP13, "13", true),
    r("YouTube: don't autoplay the next video", "tweaks.youtube.no_autoplay_next", STEP13, "13", true),
    r("Click-to-load embeds", "tweaks.embeds.facades", STEP13, "13", true),
    r("Sites where embeds always load", "tweaks.embeds.always_sites", STEP13, "13", true),
    r("Gmail: don't load Chat, Spaces and Meet", "tweaks.gmail.hide_chat_meet", STEP13, "13", true),
    r("Boosts", "boosts.enabled", STEP13, "13", true),
    // Developer
    r("Web Inspector", "developer.web_inspector", UNOWNED, "10", true),
];

/// The row for `key`, if the catalogue lists it.
pub fn required(key: &str) -> Option<&'static Required> {
    REQUIRED.iter().find(|r| r.key == key)
}
