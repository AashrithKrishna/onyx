//! How the Settings window presents keys: which group a row sits in, human-readable titles for
//! enum values, units and ranges for numbers, short descriptions, and the sidebar tile of each
//! tab. All pure, so the window code only draws.

use onyx_settings::{Entry, Tab, Widget, tab_for};

/// The welcome tour's deep teal palette (`welcome.css`): gradient stops, highlight, ink.
pub const GRADIENT: [u32; 3] = [0x0f3b40, 0x1d5a52, 0x2a6f6a];
pub const HIGHLIGHT: u32 = 0x7fd1c4;
pub const INK: u32 = 0xf1f5f4;

/// The tab a key shows on: its own, except working keys the registry files under Advanced,
/// which belong with related settings.
pub fn home_tab(key: &str, registered: Tab) -> Tab {
    const MOVED: &[(&str, Tab)] = &[
        ("updates.", Tab::General),
        ("ai.", Tab::General),
        ("translate.", Tab::General),
        ("split.", Tab::Tabs),
        ("sync.", Tab::Tabs),
        ("peek.", Tab::Links),
        ("little.", Tab::Links),
    ];
    if registered != Tab::Advanced {
        return registered;
    }
    MOVED.iter().find(|(p, _)| key.starts_with(p)).map_or(registered, |(_, t)| *t)
}

/// Whether the sidebar leaves a gap before `tab`, splitting it into related runs.
pub fn gap_before(tab: Tab) -> bool {
    matches!(tab, Tab::Appearance | Tab::Spaces | Tab::AdBlocker | Tab::Tweaks | Tab::Shortcuts)
}

pub type Options = &'static [(&'static str, &'static str)];

/// A sidebar icon: a white SF Symbol on a tile whose rich gradient comes from `tint` (a light
/// base colour; the tile deepens it). No pink.
pub struct Tile {
    pub symbol: &'static str,
    pub tint: u32,
}

pub fn tile(tab: Tab) -> Tile {
    let (symbol, tint) = match tab {
        Tab::General => ("gearshape.2.fill", 0x8c99b2),
        Tab::Appearance => ("paintpalette.fill", 0xf2b366),
        Tab::Layout => ("rectangle.leftthird.inset.filled", 0x8080e6),
        Tab::Fonts => ("textformat", 0xffb359),
        Tab::Spaces => ("square.stack.3d.up.fill", 0x66ccd9),
        Tab::Tabs => ("square.on.square.fill", 0x66a6ff),
        Tab::PinnedTabs => ("pin.fill", 0xffa666),
        Tab::AdBlocker => ("shield.lefthalf.filled", 0x73d98c),
        Tab::Privacy => ("hand.raised.fill", 0x73b3ff),
        Tab::Websites => ("globe", 0x66bfe6),
        Tab::Tweaks => ("wand.and.stars", 0xbf8cf2),
        Tab::Boosts => ("flame.fill", 0xff994d),
        Tab::Links => ("link.circle.fill", 0x80bfff),
        Tab::Extensions => ("puzzlepiece.extension.fill", 0x73d9bf),
        Tab::Shortcuts => ("keyboard.fill", 0x99a6bf),
        Tab::Developer => ("terminal.fill", 0x99a6b3),
        Tab::Advanced => ("slider.horizontal.3", 0x9ea8bd),
    };
    Tile { symbol, tint }
}

pub const SEARCH_ENGINES: Options = &[
    ("google", "Google"),
    ("duckDuckGo", "DuckDuckGo"),
    ("bing", "Bing"),
    ("brave", "Brave"),
    ("yahoo", "Yahoo"),
    ("perplexity", "Perplexity"),
    ("unduck", "Unduck"),
    ("ecosia", "Ecosia"),
    ("kagi", "Kagi"),
    ("startpage", "Startpage"),
];
const SAVING_LEVEL: Options = &[
    ("balanced", "Balanced"),
    ("aggressive", "Aggressive"),
    ("maximum", "Maximum"),
];
const SLEEP_AFTER: Options = &[
    ("default", "Memory saving level's default"),
    ("5m", "5 minutes"),
    ("15m", "15 minutes"),
    ("30m", "30 minutes"),
    ("1h", "1 hour"),
    ("2h", "2 hours"),
    ("4h", "4 hours"),
    ("never", "Only when memory is needed"),
];
const PINNED_CLOSE: Options = &[
    ("close", "Close the tab"),
    ("reset", "Reset to its pinned page"),
    ("switch", "Switch to another tab"),
    ("reset-switch", "Reset, then switch to another tab"),
    ("unload-switch", "Unload, then switch to another tab"),
    ("reset-unload-switch", "Reset, unload, then switch to another tab"),
];
const DARK_STYLE: Options = &[
    ("default", "Default"),
    ("night", "Night"),
    ("colorful", "Colourful"),
];
const SPACE_KEY: Options = &[
    ("option", "Option and a number"),
    ("control", "Control and a number"),
    ("off", "Off"),
];
const SWITCHER_ORDER: Options = &[
    ("mru", "Most recently used"),
    ("sidebar", "Sidebar order"),
    ("reverse_sidebar", "Reverse sidebar order"),
    ("recently_opened", "Recently opened"),
];
const SWITCHER_SCOPE: Options = &[("space", "Current space"), ("all", "All spaces")];
const CLICK: Options = &[
    ("none", "Off"),
    ("shift", "Shift-click"),
    ("alt", "Option-click"),
    ("ctrl", "Control-click"),
    ("accel", "Cmd-click"),
    ("shift+alt", "Shift-Option-click"),
    ("accel+alt", "Cmd-Option-click"),
    ("accel+shift", "Cmd-Shift-click"),
];
const EXTERNAL: Options = &[("tab", "A new tab"), ("little_window", "A Little window")];
const AI_PROVIDER: Options = &[
    ("anthropic", "Anthropic"),
    ("gemini", "Gemini"),
    ("openRouter", "OpenRouter"),
    ("ollama", "Ollama"),
    ("openAiCompatible", "OpenAI-compatible"),
];

/// Human-readable titles for an enum key whose registry entry is plain text.
fn options_for(key: &str) -> Option<Options> {
    Some(match key {
        "bar.search_engine" => SEARCH_ENGINES,
        "bar.private_search_engine" => crate::features::privacy::web_prefs::PRIVATE_ENGINES,
        "memory.saving_level" => SAVING_LEVEL,
        "tabs.sleep_after" => SLEEP_AFTER,
        "pinned.close_behaviour" => PINNED_CLOSE,
        "theme.dark_style" => DARK_STYLE,
        "spaces.switch_modifier" => SPACE_KEY,
        "tabs.switcher.order" => SWITCHER_ORDER,
        "tabs.switcher.scope" => SWITCHER_SCOPE,
        "links.peek_activation" | "links.split_activation" | "links.little_window_activation" => {
            CLICK
        }
        "links.external_target" => EXTERNAL,
        "ai.provider" => AI_PROVIDER,
        _ => return None,
    })
}

/// The control to draw for `e`: its registered widget, with enum popups, sliders and sensible
/// number ranges filled in where the registry only says "text" or "any number".
pub fn widget_for(e: &Entry) -> Widget {
    if let Some(o) = options_for(e.key) {
        return Widget::Popup(o);
    }
    match (e.key, e.info.widget) {
        ("zoom.default", _) => Widget::Slider { min: 0.5, max: 2.0 },
        ("theme.dark_mode_bias", _) => Widget::Slider { min: 0.0, max: 1.0 },
        (key, Widget::Stepper { min, max, step }) if max >= 1e8 => {
            let (min2, max2, step2) = range_for(key, e.default.is_f64());
            let _ = (min, step);
            Widget::Stepper { min: min2, max: max2, step: step2 }
        }
        (_, w) => w,
    }
}

/// The unit a number shows after its value.
pub fn unit(key: &str) -> &'static str {
    match key {
        "tabs.switcher.card_size" | "session.quit_warn_tabs" => "tabs",
        "folders.max_depth" => "levels",
        "favorites.max" => "sites",
        "downloads.keep_records" => "items",
        "downloads.external.min_size_mb" => "MB",
        "session.backup_hours" => "h",
        "fonts.web.minimum_size" | "fonts.web.default_size" | "fonts.web.fixed_size" => "px",
        "spaces.drag_switch_padding" => "px",
        _ if key.ends_with("_ms") => "ms",
        _ if key.ends_with("_secs") => "s",
        _ if key.ends_with("_px") => "px",
        _ if key.ends_with("_percent") => "%",
        _ => "",
    }
}

/// (min, max, step) for a number the registry leaves unbounded.
pub fn range_for(key: &str, float: bool) -> (f64, f64, f64) {
    let r = match key {
        "favorites.max" => (1.0, 30.0, 1.0),
        "folders.max_depth" => (1.0, 10.0, 1.0),
        "tabs.switcher.card_size" => (3.0, 20.0, 1.0),
        "bar.wait_to_clear_secs" => (0.0, 600.0, 5.0),
        "session.max_backups" => (2.0, 50.0, 1.0),
        "session.backup_hours" => (1.0, 168.0, 1.0),
        "layout.sidebar_width" => (180.0, 480.0, 10.0),
        "boosts.invert_channel_floor" => (0.0, 100.0, 1.0),
        "tweaks.youtube.videos_per_row" => (0.0, 8.0, 1.0),
        "little.width" | "little.height" => (400.0, 2000.0, 20.0),
        "split.min_percent" => (1.0, 40.0, 1.0),
        _ if key.ends_with("_ms") => (0.0, 10_000.0, 50.0),
        _ if key.ends_with("_secs") => (0.0, 86_400.0, 1.0),
        _ if key.ends_with("_px") => (0.0, 2000.0, 5.0),
        _ if key.ends_with("_percent") => (0.0, 100.0, 1.0),
        _ => (0.0, 100_000.0, 1.0),
    };
    if float && r.2 < 1.0 { (r.0, r.1, 1.0) } else { r }
}

/// What a folder row shows: the path with `~` for the home folder, or the default's name.
pub fn folder_label(path: &str, home: Option<&std::path::Path>) -> String {
    if path.trim().is_empty() {
        return "Downloads (default)".to_string();
    }
    match home.and_then(|h| std::path::Path::new(path).strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.to_string(),
    }
}

/// A number as text: whole numbers bare, others with at most two decimals.
pub fn fmt_number(x: f64) -> String {
    if (x - x.round()).abs() < 1e-9 {
        format!("{}", x.round())
    } else {
        format!("{x:.2}").trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// The label without the unit or "(custom)" tail the UI now shows another way.
pub fn display_label(label: &str) -> &str {
    const TAILS: [&str; 7] = [
        " (custom)",
        " (ms)",
        " (px)",
        " (seconds)",
        " (milliseconds)",
        " (percent)",
        " (tabs shown)",
    ];
    for t in TAILS {
        if let Some(s) = label.strip_suffix(t) {
            return s;
        }
    }
    label
}

/// The grey line under a row's label: the registered help, else a short note for common keys.
pub fn help_for(key: &str, registered: &'static str) -> &'static str {
    if !registered.is_empty() {
        return registered;
    }
    match key {
        "bar.search_engine" => "Used when you type a search in the address bar.",
        "bar.search_suggestions" => "Shows suggestions from your search engine as you type.",
        "bar.wait_to_clear_secs" => "How long the bar keeps your text after you close it.",
        "media.controls" => "Shows play and pause controls for pages playing sound.",
        "media.auto_pip" => "Moves a playing video into picture in picture when you leave its tab.",
        "downloads.animation" => "Animates the file flying to the downloads button.",
        "memory.saving_level" => "Onyx keeps the tabs you are likely to need awake and puts the rest to sleep when websites use too much memory. Balanced uses up to about 1.5 GB (1 GB on a Mac with 8 GB or less) and keeps the most tabs awake. Aggressive keeps about 750 MB and sleeps unused tabs after 5 minutes. Maximum keeps about 500 MB and sleeps them after a minute. Onyx adapts the limit to how often you come back to a sleeping tab, and tabs in other spaces go first. Under pressure from macOS the limit drops for two minutes. The level also sets how soon a hidden tab freezes (25, 10 or 5 seconds, from next launch) unless you set that yourself. Tabs that play sound, use the camera or microphone or hold unsent typing stay awake.",
        "tabs.sleep_after" => "How long a tab can stay frozen in the background before Onyx puts it to sleep. It replaces the Memory saving level's own delay, and a space you left keeps its tabs awake for the same time. Onyx can still put tabs to sleep sooner when memory is short: the memory limit and pressure from macOS always apply, so \"Only when memory is needed\" means no timer at all.",
        "tabs.preview.delay_ms" => "How long to hover a tab before its preview appears.",
        "tabs.select_recent_on_close" => "Otherwise Onyx selects the tab next to the closed one.",
        "tabs.nest_from_links" => "A link you open appears indented under the page it came from.",
        "tabs.switcher.favourites" => "Ctrl+Tab also cycles through your favourites.",
        "tabs.switcher.card" => "Shows a card of tab previews while you hold Control.",
        "favorites.shared" => "Every space shows the same favourites.",
        "pinned.auto_name" => "Shows a short name instead of the full page title.",
        "spaces.swipe" => "Swipe left or right with two fingers on the sidebar.",
        "spaces.natural_scroll" => "Flips which way the swipe moves between spaces.",
        "spaces.switch_modifier" => "Hold this key with 1 to 9 to jump to a space.",
        "compact.enabled" => "Hides the sidebar and toolbar until you need them.",
        "adblock.enabled" => "Blocks ads and trackers on every site except those you allow.",
        "adblock.allowlist" => "Comma-separated sites, such as example.com.",
        "page.lighter_sites" => "Set from Site settings. These sites use much less memory; their scripts run slower.",
        "page.lighter_off_sites" => "Set from the padlock menu. At the Maximum memory level, articles and docs open in the lighter mode unless the site is listed here.",
        "privacy.strip_tracking_params" => "Removes utm_source and similar tags from addresses.",
        "privacy.skip_redirects" => "Goes straight to the destination of tracking redirects.",
        "zoom.default" => "The zoom a page starts at.",
        "boosts.enabled" => "Turns every Boost off or on without deleting them.",
        "boosts.disable_on_anonymous" => "New Boosts stay off in private windows.",
        "links.peek_activation" => "Opens the link in a floating preview.",
        "links.split_activation" => "Opens the link beside the current page.",
        "links.little_window_activation" => "Opens the link in a small floating window.",
        "links.external_target" => "Where links from other apps open when Onyx is your default browser.",
        "extensions.private_windows" => "Lets installed extensions run in private windows.",
        "fonts.web.minimum_size" => "0 lets pages use any size.",
        "ai.provider" => "The service Translate and Look it up use. The assistant uses Apple Intelligence on this Mac.",
        "ai.base_url" => "Leave empty to use the provider's own address.",
        "ai.about_user" => "A sentence or two about you and your work. The assistant keeps it in mind when organizing tabs.",
        "sync.enabled" => "Keeps pinned tabs and open tabs in step across windows.",
        "updates.auto_check" => "Looks for a new version of Onyx in the background.",
        _ => "",
    }
}

/// Whether the row shows its field under the label (long text, lists) instead of beside it.
pub fn stacked(widget: &Widget) -> bool {
    matches!(widget, Widget::List | Widget::Json | Widget::Custom)
}

/// The title of the card `key` sits in on `tab`.
pub fn group_title(key: &str, tab: Tab) -> &'static str {
    const BY_KEY: &[(&str, &str)] = &[
        // General
        ("bar.search_engine", "Search"),
        ("bar.search_suggestions", "Search"),
        ("bar.private_search_engine", "Private windows"),
        ("page.dark_mode", "Websites"),
        ("page.user_agents", "Websites"),
        ("page.custom_user_agent", "Websites"),
        ("search.", "Search"),
        ("general.", "New tab and home"),
        ("bar.", "Command bar"),
        ("downloads.", "Downloads"),
        ("media.", "Media"),
        // Appearance
        ("ui.appearance", "Colour mode"),
        ("theme.", "Theme"),
        ("ui.", "Window"),
        ("app_icon.", "App icon"),
        // Layout
        ("compact.enabled", "Compact mode"),
        ("compact.hide_", "Compact mode"),
        ("compact.show_on_hover", "Compact mode"),
        ("compact.animate", "Compact mode"),
        ("compact.flash", "Compact mode"),
        ("compact.background_tab_toast", "Compact mode"),
        ("compact.", "Timing and distances"),
        ("layout.sidebar", "Sidebar"),
        ("layout.", "Window"),
        // Fonts
        ("fonts.scale", "Interface"),
        ("fonts.web.", "Websites"),
        ("fonts.", "Interface"),
        // Spaces
        ("spaces.drag_", "Dragging tabs"),
        ("spaces.new_tab", "Behaviour"),
        ("spaces.", "Switching"),
        // Tabs
        ("memory.", "Sleeping tabs"),
        ("tabs.sleep.", "Sleeping tabs"),
        ("tabs.sleep_after", "Sleeping tabs"),
        ("tabs.preview.", "Previews"),
        ("tabs.switcher.", "Tab switcher (Ctrl+Tab)"),
        ("tabs.", "Opening and closing"),
        ("session.", "Startup and quitting"),
        // Pinned tabs
        ("favorites.", "Favourites"),
        ("pinned.", "Pinned tabs"),
        ("folders.", "Folders"),
        // Ad blocker, privacy
        ("adblock.allowlist", "Allowlist"),
        ("adblock.", "Ad blocker"),
        ("privacy.clear_", "When Onyx quits"),
        ("privacy.https_first", "Secure connections"),
        ("privacy.warn_http", "Secure connections"),
        ("privacy.remember_basic_auth", "Sign-in"),
        ("privacy.remember_reading", "What you read"),
        ("privacy.", "Tracking protection"),
        ("find.", "Finding in a page"),
        ("zoom.", "Pages"),
        // Tweaks
        ("tweaks.youtube.sponsorblock", "SponsorBlock"),
        ("tweaks.youtube.", "YouTube"),
        ("tweaks.sponsorblock.", "SponsorBlock"),
        ("tweaks.reddit.", "Reddit"),
        ("tweaks.facebook.", "Facebook"),
        ("tweaks.social.", "Social sites"),
        ("boosts.", "Boosts"),
        // Links
        ("links.external_target", "Links from other apps"),
        ("links.", "Click shortcuts"),
        ("extensions.", "Extensions"),
        ("shortcuts.", "Keyboard"),
        ("developer.", "Developer"),
        // Keys filed under Advanced that moved next to related settings.
        ("updates.", "Updates"),
        ("ai.", "Assistant"),
        ("translate.", "Language"),
        ("split.", "Split view"),
        ("sync.", "Window sync"),
        ("peek.", "Peek"),
        ("little.", "Little window"),
    ];
    if tab == Tab::Advanced {
        return tab_for(key).title();
    }
    BY_KEY
        .iter()
        .find(|(p, _)| key.starts_with(p))
        .map_or(tab.title(), |(_, g)| g)
}

/// The order of General's cards: what happens at startup first, then opening pages, searching and
/// downloading. A card not listed follows, in the order its first row was registered.
const GENERAL_ORDER: &[&str] = &[
    "Startup and quitting",
    "New tab and home",
    "Search",
    "Command bar",
    "Downloads",
    "Media",
];

/// One card: its title and the rows in it.
pub struct Group {
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

/// Splits a tab's rows into cards, in the order each group first appears.
pub fn groups(tab: Tab, entries: Vec<Entry>) -> Vec<Group> {
    // Rows that moved here come after the tab's own.
    let (own, moved): (Vec<_>, Vec<_>) =
        entries.into_iter().partition(|e| tab == Tab::Advanced || e.info.tab == tab);
    let entries: Vec<Entry> = own.into_iter().chain(moved).collect();
    let mut out: Vec<Group> = Vec::new();
    for e in entries {
        let title = group_title(e.key, tab);
        match out.iter_mut().find(|g| g.title == title) {
            Some(g) => g.entries.push(e),
            None => out.push(Group { title, entries: vec![e] }),
        }
    }
    if tab == Tab::General {
        out.sort_by_key(|g| GENERAL_ORDER.iter().position(|t| *t == g.title).unwrap_or(usize::MAX));
    }
    if tab == Tab::Advanced {
        // Follow the sidebar's order, so Advanced reads like the other tabs end to end.
        out.sort_by_key(|g| Tab::ALL.iter().position(|t| t.title() == g.title));
    }
    out
}

/// A popup's (value, title) pairs, owned because the Search engine popup also lists the user's
/// engines.
pub type Choices = Vec<(String, String)>;

/// The popup choices for `key`: its fixed `options`, and for the Search engine popup the usable
/// custom engines after the built-ins, as `custom:<keyword>`.
pub fn choices_for(key: &str, options: Options, custom: &serde_json::Value) -> Choices {
    let mut out: Choices = options.iter().map(|(v, t)| ((*v).to_string(), (*t).to_string())).collect();
    if key == "bar.search_engine" || key == "bar.private_search_engine" {
        for e in onyx_history::UserEngine::parse_list(custom) {
            let c = e.custom();
            out.push((c.id, c.name));
        }
    } else if key == "downloads.external.manager" {
        for p in onyx_downloads::external::PRESETS {
            out.push((p.id.to_string(), p.name.to_string()));
        }
        for c in onyx_downloads::external::parse_custom_managers(custom) {
            out.push((c.id, c.name));
        }
    }
    out
}

/// Titles for `choices` and the index to select for `current`, adding the raw value as an
/// extra item when it isn't listed.
pub fn choice_items(choices: &[(String, String)], current: &str) -> (Vec<String>, usize) {
    let mut titles: Vec<String> = choices.iter().map(|(_, t)| t.clone()).collect();
    let i = choices.iter().position(|(v, _)| v == current).unwrap_or_else(|| {
        titles.push(format!("Other ({current})"));
        titles.len() - 1
    });
    (titles, i)
}

/// The page area's width from which groups sit in two columns.
pub const TWO_COLUMNS_AT: f64 = 940.0;

/// One column, or two once the page area is wide enough for each to hold a row's label, its
/// note and a control without cramping.
pub fn columns_for(page_area_width: f64) -> usize {
    if page_area_width >= TWO_COLUMNS_AT { 2 } else { 1 }
}

/// Whether a group is short and light enough to share a line with another: a few switches,
/// numbers and short pop-ups (no fields, sliders, lists or long choices).
pub fn is_compact(entries: &[Entry]) -> bool {
    entries.len() <= 5
        && entries.iter().all(|e| match widget_for(e) {
            Widget::Switch | Widget::Stepper { .. } => true,
            Widget::Popup(items) => items.iter().all(|(_, t)| t.chars().count() <= 20),
            _ => false,
        })
}

/// A typed number, strictly: the whole text must be a number within `min..=max`. Blank is
/// `Ok(None)` when `optional`. `Err` says what to type instead.
pub fn parse_number(text: &str, min: f64, max: f64, optional: bool) -> Result<Option<f64>, String> {
    let t = text.trim();
    if t.is_empty() && optional {
        return Ok(None);
    }
    // A region with a decimal comma (de, fr, es…) types "1,5": one comma and no point is a point.
    let t = if t.matches(',').count() == 1 && !t.contains('.') { t.replace(',', ".") } else { t.to_owned() };
    match t.parse::<f64>() {
        Ok(x) if x.is_finite() && x >= min && x <= max => Ok(Some(x)),
        _ => Err(format!("Enter a number from {} to {}.", fmt_number(min), fmt_number(max))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(key: &'static str, widget: Widget, default: serde_json::Value) -> Entry {
        Entry {
            key,
            label: "x",
            keywords: &[],
            value: default.clone(),
            default,
            modified: false,
            info: onyx_settings::Info { tab: tab_for(key), widget, help: "", applied: true },
        }
    }

    #[test]
    fn a_decimal_comma_is_accepted_but_thousands_separators_are_not() {
        assert_eq!(parse_number("1,5", 0.0, 10.0, false), Ok(Some(1.5)));
        assert_eq!(parse_number(" 0,25 ", 0.0, 1.0, false), Ok(Some(0.25)));
        assert_eq!(parse_number("1.5", 0.0, 10.0, false), Ok(Some(1.5)));
        assert!(parse_number("1,000.5", 0.0, 10_000.0, false).is_err());
        assert!(parse_number("1,2,3", 0.0, 10.0, false).is_err());
        assert!(parse_number("11,5", 0.0, 10.0, false).is_err());
    }

    #[test]
    fn search_engine_options_match_the_engine_list() {
        let ids: Vec<_> = onyx_history::SearchEngine::ALL.iter().map(|e| (e.id(), e.name())).collect();
        assert_eq!(ids, SEARCH_ENGINES.to_vec());
    }

    #[test]
    fn the_search_engine_popup_lists_custom_engines_after_the_built_ins() {
        let custom = json!([
            {"name": "Wiki", "keyword": "w", "url": "https://w.test/?s=%s"},
            {"name": "Broken", "keyword": "", "url": ""}
        ]);
        let choices = choices_for("bar.search_engine", SEARCH_ENGINES, &custom);
        assert_eq!(choices.len(), SEARCH_ENGINES.len() + 1);
        assert_eq!(choices.last().unwrap(), &("custom:w".to_string(), "Wiki".to_string()));
        let (titles, i) = choice_items(&choices, "custom:w");
        assert_eq!(titles[i], "Wiki");
        // A removed engine still shows what is saved instead of silently changing it.
        let (titles, i) = choice_items(&choices, "custom:gone");
        assert_eq!(titles[i], "Other (custom:gone)");
        assert_eq!(choices_for("memory.saving_level", SAVING_LEVEL, &custom).len(), SAVING_LEVEL.len());
    }

    #[test]
    fn enum_text_keys_become_popups_with_titles() {
        let e = entry("bar.search_engine", Widget::Text, json!("google"));
        let Widget::Popup(items) = widget_for(&e) else { panic!("not a popup") };
        assert_eq!(items[0], ("google", "Google"));
        let choices = choices_for("bar.search_engine", items, &json!([]));
        let (titles, i) = choice_items(&choices, "kagi");
        assert_eq!(titles[i], "Kagi");
        let (titles, i) = choice_items(&choices, "mystery");
        assert_eq!(titles[i], "Other (mystery)");
    }

    #[test]
    fn unbounded_numbers_get_ranges_and_units() {
        let e = entry(
            "tabs.preview.delay_ms",
            Widget::Stepper { min: 0.0, max: 1e9, step: 1.0 },
            json!(350),
        );
        assert_eq!(widget_for(&e), Widget::Stepper { min: 0.0, max: 10_000.0, step: 50.0 });
        assert_eq!(unit("tabs.preview.delay_ms"), "ms");
        assert_eq!(unit("bar.wait_to_clear_secs"), "s");
        assert_eq!(unit("compact.edge_h_px"), "px");
        assert_eq!(unit("adblock.enabled"), "");
        // A float key never gets a sub-1 step: the field shows whole numbers.
        assert_eq!(range_for("spaces.drag_switch_padding", true).2, 1.0);
    }

    #[test]
    fn folder_rows_show_tilde_paths_and_the_default() {
        let home = std::path::Path::new("/Users/a");
        assert_eq!(folder_label("", Some(home)), "Downloads (default)");
        assert_eq!(folder_label("/Users/a/Desktop/Files", Some(home)), "~/Desktop/Files");
        assert_eq!(folder_label("/Volumes/Big/dl", Some(home)), "/Volumes/Big/dl");
        assert_eq!(folder_label("/Users/a", Some(home)), "~");
    }

    #[test]
    fn numbers_format_without_noise() {
        assert_eq!(fmt_number(45.0), "45");
        assert_eq!(fmt_number(0.30000000000000004), "0.3");
        assert_eq!(fmt_number(1.25), "1.25");
    }

    #[test]
    fn labels_lose_unit_and_custom_tails() {
        assert_eq!(display_label("Sleep tabs after (custom)"), "Sleep tabs after");
        assert_eq!(display_label("Split view drag delay (ms)"), "Split view drag delay");
        assert_eq!(display_label("Search engine"), "Search engine");
    }

    #[test]
    fn rows_group_in_first_seen_order() {
        let es = vec![
            entry("bar.search_engine", Widget::Text, json!("google")),
            entry("downloads.animation", Widget::Switch, json!(true)),
            entry("bar.search_suggestions", Widget::Switch, json!(true)),
            entry("bar.wait_to_clear_secs", Widget::Switch, json!(45)),
        ];
        let g = groups(Tab::General, es);
        let titles: Vec<_> = g.iter().map(|g| (g.title, g.entries.len())).collect();
        assert_eq!(titles, [("Search", 2), ("Command bar", 1), ("Downloads", 1)]);
    }

    #[test]
    fn general_cards_follow_the_fixed_order() {
        let es = vec![
            entry("downloads.ask_where", Widget::Switch, json!(false)),
            entry("bar.wait_to_clear_secs", Widget::Switch, json!(45)),
            entry("general.homepage", Widget::Text, json!("")),
            entry("search.custom_engines", Widget::Custom, json!([])),
            entry("session.startup", Widget::Text, json!("restore")),
        ];
        let titles: Vec<_> = groups(Tab::General, es).iter().map(|g| g.title).collect();
        assert_eq!(
            titles,
            ["Startup and quitting", "New tab and home", "Search", "Command bar", "Downloads"]
        );
        assert_eq!(unit("session.quit_warn_tabs"), "tabs");
    }

    #[test]
    fn advanced_groups_by_owning_tab_in_sidebar_order() {
        let es = vec![
            entry("zz.other", Widget::Text, json!("")),
            entry("privacy.https_first", Widget::Switch, json!(true)),
            entry("bar.search_engine", Widget::Text, json!("google")),
        ];
        let titles: Vec<_> = groups(Tab::Advanced, es).iter().map(|g| g.title).collect();
        assert_eq!(titles, ["General", "Privacy", "Advanced"]);
    }

    #[test]
    fn working_advanced_keys_move_next_to_related_settings() {
        assert_eq!(home_tab("updates.auto_check", Tab::Advanced), Tab::General);
        assert_eq!(home_tab("split.min_percent", Tab::Advanced), Tab::Tabs);
        assert_eq!(home_tab("little.width", Tab::Advanced), Tab::Links);
        assert_eq!(home_tab("zz.other", Tab::Advanced), Tab::Advanced);
        assert_eq!(home_tab("adblock.enabled", Tab::AdBlocker), Tab::AdBlocker);
        assert_eq!(group_title("little.width", Tab::Links), "Little window");
    }

    #[test]
    fn memory_saving_is_a_popup_in_the_sleeping_tabs_card() {
        let e = entry("memory.saving_level", Widget::Text, json!("balanced"));
        let Widget::Popup(items) = widget_for(&e) else { panic!("not a popup") };
        assert_eq!(items.len(), 3);
        assert_eq!(group_title("memory.saving_level", Tab::Tabs), "Sleeping tabs");
        assert!(!help_for("memory.saving_level", "").is_empty());
    }

    #[test]
    fn every_tab_has_a_tile_and_none_is_pink() {
        let pink = |c: u32| {
            let (r, g, b) = ((c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff);
            r > 204 && b > 102 && g < 128 && b > g
        };
        for t in Tab::ALL {
            let Tile { symbol, tint } = tile(t);
            assert!(!symbol.is_empty());
            assert!(!pink(tint), "{t:?}");
        }
    }

    #[test]
    fn typed_numbers_are_parsed_strictly() {
        assert_eq!(parse_number(" 45 ", 1.0, 100.0, false), Ok(Some(45.0)));
        assert!(parse_number("", 1.0, 100.0, false).is_err());
        assert_eq!(parse_number("  ", 1.0, 100.0, true), Ok(None));
        for bad in ["abc", "45 s", "0", "101", "NaN", "inf"] {
            assert!(parse_number(bad, 1.0, 100.0, true).is_err(), "{bad}");
        }
        assert_eq!(parse_number("x", 1.0, 100.0, false).unwrap_err(), "Enter a number from 1 to 100.");
    }

    #[test]
    fn two_columns_start_at_a_wide_page() {
        assert_eq!(columns_for(487.0), 1);
        assert_eq!(columns_for(737.0), 1);
        assert_eq!(columns_for(TWO_COLUMNS_AT), 2);
    }

    #[test]
    fn short_light_groups_are_compact() {
        let sw = |k| entry(k, Widget::Switch, json!(true));
        assert!(is_compact(&[sw("a.b"), sw("a.c")]));
        assert!(!is_compact(&[sw("a.b"), entry("a.t", Widget::Text, json!(""))]));
        assert!(!is_compact(&(0..6).map(|_| sw("a.b")).collect::<Vec<_>>()));
        // A pop-up with a long choice ("Reset, unload, then switch to another tab") is not.
        assert!(!is_compact(&[entry("pinned.close_behaviour", Widget::Text, json!("close"))]));
    }
}
