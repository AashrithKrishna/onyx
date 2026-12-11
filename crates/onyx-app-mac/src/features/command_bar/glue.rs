//! The command bar's pure glue: which commands the app handles, key mapping, row labels, the
//! settings merge and the page-text timer. Tested without drawing anything.

use std::collections::{HashMap, HashSet};

use objc2_app_kit::NSEventModifierFlags;
use onyx_browser::bar::ResultAction;
use onyx_browser::recorder::PageRecorder;
use onyx_core::library::LibraryTab;
use onyx_core::shortcuts::{Action, Mods, SpaceModifier};
use onyx_history::{GroupKind, Source, TopRow};
use url::Url;
use uuid::Uuid;

pub const KEY_K: u16 = 40;
pub const KEY_RETURN: u16 = 36;
pub const KEY_ENTER: u16 = 76;
pub const KEY_TAB: u16 = 48;
pub const KEY_ESC: u16 = 53;
pub const KEY_DOWN: u16 = 125;
pub const KEY_UP: u16 = 126;

/// Commands `commands::run` finishes on the tab model alone.
pub const MODEL_COMMANDS: [&str; 15] = [
    "new-space",
    "new-folder",
    "close-tab",
    "reopen-closed-tab",
    "duplicate-tab",
    "pin-tab",
    "unpin-tab",
    "add-to-favourites",
    "remove-from-favourites",
    "next-tab",
    "previous-tab",
    "next-space",
    "previous-space",
    "collapse-all-folders",
    "expand-all-folders",
];

/// Commands that come back as `NeedsUi` and that this feature finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiCommand {
    Reload,
    ReloadFromOrigin,
    CopyUrl,
    Settings,
    MemoryHungry,
    NewTab,
    EditAddress,
    /// `None` follows the system; otherwise an `NSAppearance` name.
    Appearance(Option<&'static str>),
    /// Another feature's action id (a menu item's), sent on with `dispatch_action`.
    Action(&'static str),
    OpenLibrary(Option<LibraryTab>),
    ResetPinned,
    SleepAll,
    UnloadOtherSpaces,
    ToggleTabsOnRight,
    ManageExtensions,
    /// A key action (`keys::perform`).
    Key(Action),
}

const UI_COMMANDS: [(&str, UiCommand); 53] = [
    ("new-profile", UiCommand::Action("spaces.new-profile")),
    ("customize", UiCommand::Action("customize.open")),
    ("new-doc", UiCommand::Action("docs.new")),
    ("passwords", UiCommand::Action("passwords.show")),
    ("import-passwords", UiCommand::Action("passwords.import")),
    ("add-bookmark", UiCommand::Key(Action::AddBookmark)),
    ("show-bookmarks", UiCommand::Key(Action::ShowBookmarks)),
    ("copy-url-as-markdown", UiCommand::Key(Action::CopyUrlMarkdown)),
    ("stop-loading", UiCommand::Key(Action::StopLoading)),
    ("go-to-space-1", UiCommand::Key(Action::GoToSpace1)),
    ("go-to-space-2", UiCommand::Key(Action::GoToSpace2)),
    ("go-to-space-3", UiCommand::Key(Action::GoToSpace3)),
    ("go-to-space-4", UiCommand::Key(Action::GoToSpace4)),
    ("go-to-space-5", UiCommand::Key(Action::GoToSpace5)),
    ("go-to-space-6", UiCommand::Key(Action::GoToSpace6)),
    ("go-to-space-7", UiCommand::Key(Action::GoToSpace7)),
    ("go-to-space-8", UiCommand::Key(Action::GoToSpace8)),
    ("go-to-space-9", UiCommand::Key(Action::GoToSpace9)),
    ("switch-profile", UiCommand::Key(Action::SwitchProfile)),
    ("close-all-unpinned", UiCommand::Key(Action::CloseAllUnpinned)),
    ("paste-and-go", UiCommand::Key(Action::PasteAndGo)),
    ("open-theme-picker", UiCommand::Action("themes.edit")),
    ("browse-themes", UiCommand::Action("themes.browse")),
    ("check-for-updates", UiCommand::Action("updates.check")),
    ("import-browser", UiCommand::Action("import.sheet")),
    ("open-library", UiCommand::OpenLibrary(None)),
    ("open-history", UiCommand::OpenLibrary(Some(LibraryTab::History))),
    (
        "open-space-routing",
        UiCommand::OpenLibrary(Some(LibraryTab::SiteRules)),
    ),
    ("open-private-window", UiCommand::Action("window.new_private")),
    ("open-new-window", UiCommand::Action("window.new")),
    ("new-blank-window", UiCommand::Action("window.new_unsynced")),
    ("new-little-window", UiCommand::Action("little.new")),
    ("new-boost", UiCommand::Action("boosts.new")),
    ("capture-screenshot", UiCommand::Action("privacy.screenshot_visible")),
    ("find-in-page", UiCommand::Action("privacy.find")),
    ("print", UiCommand::Action("privacy.print")),
    ("reset-pinned-tab", UiCommand::ResetPinned),
    ("sleep-all-tabs", UiCommand::SleepAll),
    ("sleep-this-tab", UiCommand::Key(Action::SleepTab)),
    ("sleep-other-tabs", UiCommand::Key(Action::SleepOtherTabs)),
    ("unload-other-spaces", UiCommand::UnloadOtherSpaces),
    ("toggle-tabs-on-right", UiCommand::ToggleTabsOnRight),
    ("manage-extensions", UiCommand::ManageExtensions),
    ("reload-tab", UiCommand::Reload),
    ("reload-tab-without-cache", UiCommand::ReloadFromOrigin),
    ("copy-current-url", UiCommand::CopyUrl),
    ("settings", UiCommand::Settings),
    ("show-memory-hungry-tabs", UiCommand::MemoryHungry),
    ("new-tab", UiCommand::NewTab),
    ("edit-address", UiCommand::EditAddress),
    ("switch-to-automatic-appearance", UiCommand::Appearance(None)),
    (
        "switch-to-light-mode",
        UiCommand::Appearance(Some("NSAppearanceNameAqua")),
    ),
    (
        "switch-to-dark-mode",
        UiCommand::Appearance(Some("NSAppearanceNameDarkAqua")),
    ),
];

/// Commands another feature runs: the bar sends the id on as an action (`dispatch_action`).
pub const FEATURE_COMMANDS: [&str; 7] = [
    "close-duplicate-tabs",
    "translate-page",
    "show-developer-tools",
    "show-tour",
    "toggle-compact-mode",
    "new-split-view",
    "unsplit-view",
];

pub fn ui_command(id: &str) -> Option<UiCommand> {
    UI_COMMANDS.iter().find(|(i, _)| *i == id).map(|(_, c)| *c)
}

/// Every command the bar may offer: anything else never shows.
pub fn supported() -> HashSet<&'static str> {
    MODEL_COMMANDS
        .iter()
        .copied()
        .chain(UI_COMMANDS.iter().map(|(id, _)| *id))
        .chain(FEATURE_COMMANDS)
        .collect()
}

pub fn mods(flags: NSEventModifierFlags) -> Mods {
    Mods {
        cmd: flags.contains(NSEventModifierFlags::Command),
        opt: flags.contains(NSEventModifierFlags::Option),
        ctrl: flags.contains(NSEventModifierFlags::Control),
        shift: flags.contains(NSEventModifierFlags::Shift),
    }
}

/// The `spaces.switch_modifier` setting; any value but these two switches the keys off.
pub fn space_modifier(setting: &str) -> Option<SpaceModifier> {
    match setting {
        "option" => Some(SpaceModifier::Option),
        "control" => Some(SpaceModifier::Control),
        _ => None,
    }
}

fn verb_for(source: Source) -> &'static str {
    match source {
        Source::OpenTab | Source::Favourite | Source::Pinned => "Switch to tab",
        Source::Command => "Run",
        Source::Setting => "Toggle",
        Source::Suggestion => "Search",
        Source::History | Source::PageText => "Open",
    }
}

/// The footer's Return hint: the selected row's source, else the top row's kind.
pub fn return_label(top: Option<&TopRow>, selected: Option<Source>) -> &'static str {
    if let Some(s) = selected {
        return verb_for(s);
    }
    match top {
        Some(TopRow::Tab(c)) => verb_for(c.source),
        Some(TopRow::Search(_) | TopRow::SiteSearch { .. }) => "Search",
        Some(TopRow::Url(_) | TopRow::Autofill(_)) | None => "Open",
    }
}

/// The top row's title, for what Return does with the typed text.
pub fn top_title(top: &TopRow, typed: &str) -> String {
    match top {
        TopRow::Tab(c) => c.title.clone(),
        TopRow::Url(u) => u.clone(),
        TopRow::Autofill(host) => host.clone(),
        TopRow::Search(q) => format!("Search for \u{201c}{}\u{201d}", q.trim()),
        TopRow::SiteSearch { name, .. } if typed.trim().is_empty() => format!("Search {name}"),
        TopRow::SiteSearch { name, .. } => {
            format!("Search {name} for \u{201c}{}\u{201d}", typed.trim())
        }
    }
}

/// The Tab hint's label from the session's "Tab to search YouTube": "Search YouTube".
pub fn tab_label(hint: &str) -> String {
    let rest = hint.strip_prefix("Tab to ").unwrap_or(hint);
    let mut chars = rest.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

pub fn group_title(kind: GroupKind) -> &'static str {
    match kind {
        GroupKind::OpenTabs => "Open tabs",
        GroupKind::Saved => "Favourites and pinned",
        GroupKind::Commands => "Commands",
        GroupKind::Settings => "Settings",
        GroupKind::History => "History",
        GroupKind::PageText => "Words on page",
        GroupKind::Suggestions => "Suggestions",
        GroupKind::SiteSearch => "Search a site",
    }
}

/// SF Symbol for a row's icon tile.
pub fn symbol_for(source: Source) -> &'static str {
    match source {
        Source::OpenTab => "doc.text",
        Source::Favourite => "star",
        Source::Pinned => "pin",
        Source::Command => "command",
        Source::Setting => "gearshape",
        Source::History => "clock.arrow.circlepath",
        Source::PageText => "text.magnifyingglass",
        Source::Suggestion => "magnifyingglass",
    }
}

pub fn action_title(a: ResultAction) -> &'static str {
    use ResultAction::*;
    match a {
        Switch => "Switch to tab",
        Open => "Open",
        OpenInNewTab => "Open in new tab",
        OpenInNewSpace => "Open in new space",
        OpenInSplit => "Open in split view",
        CopyLink => "Copy link",
        CloseTab => "Close tab",
        Sleep => "Put tab to sleep",
        Pin => "Pin tab",
        Unpin => "Unpin tab",
        AddToFavourites => "Add to favourites",
        RemoveFromFavourites => "Remove from favourites",
        MoveToSpace => "Move to space\u{2026}",
        DeleteFromHistory => "Delete from history",
        Run => "Run",
        Toggle => "Toggle",
        Search => "Search",
    }
}

/// "Today", "Yesterday", "4 days ago" for a history row (unix seconds).
pub fn when(last_visit: i64, now: i64) -> String {
    const DAY: i64 = 86_400;
    if last_visit <= 0 {
        return String::new();
    }
    let days = (now.div_euclid(DAY) - last_visit.div_euclid(DAY)).max(0);
    crate::dates::days_ago(u32::try_from(days).unwrap_or(u32::MAX), None)
}

/// Each tab's newest page-text timer, so a navigation cancels the one before it.
#[derive(Default)]
pub struct TextTimers {
    newest: HashMap<Uuid, u64>,
    next: u64,
}

impl TextTimers {
    /// Records the visit; returns the timer to arm for its page text, or `None` when nothing
    /// was recorded (a private tab, a page that is not http(s)).
    pub fn commit(
        &mut self,
        recorder: &PageRecorder,
        tab: Uuid,
        url: &Url,
        title: &str,
        now: i64,
        private: bool,
    ) -> Option<u64> {
        self.newest.remove(&tab);
        if private || !recorder.on_commit(url, title, now, private) {
            return None;
        }
        self.next += 1;
        self.newest.insert(tab, self.next);
        Some(self.next)
    }

    /// A navigation started: the pending timer, if any, must not index the old page.
    pub fn cancel(&mut self, tab: Uuid) {
        self.newest.remove(&tab);
    }

    /// True once, for the tab's newest timer.
    pub fn fire(&mut self, tab: Uuid, timer: u64) -> bool {
        if self.newest.get(&tab) == Some(&timer) {
            self.newest.remove(&tab);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    use onyx_browser::commands::{CommandRegistry, RunOutcome, run};
    use onyx_browser::recorder::HistoryService;
    use onyx_browser::Controller;
    use onyx_core::swift_codable::now;
    use onyx_store::tabs::TabStore;

    #[test]
    fn tab_hint_names_the_site() {
        assert_eq!(tab_label("Tab to search YouTube"), "Search YouTube");
        assert_eq!(tab_label(""), "");
    }

    #[test]
    fn supported_commands_contains_only_handled_ids() {
        let registry = CommandRegistry::defaults();
        for id in supported() {
            assert!(registry.get(id).is_some(), "{id} is not a registered command");
            let handlers = [
                MODEL_COMMANDS.contains(&id),
                ui_command(id).is_some(),
                FEATURE_COMMANDS.contains(&id),
            ];
            assert_eq!(
                handlers.iter().filter(|h| **h).count(),
                1,
                "{id} must have exactly one handler"
            );
        }
        for id in MODEL_COMMANDS {
            let dir = tempfile::tempdir().unwrap();
            let mut c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
            assert!(
                !matches!(run(&mut c, id), RunOutcome::NeedsUi(_)),
                "{id} needs the app"
            );
        }
    }

    #[test]
    fn every_registered_command_is_offered() {
        let hidden: Vec<_> = CommandRegistry::defaults()
            .all()
            .iter()
            .map(|c| c.id)
            .filter(|id| !supported().contains(id))
            .collect();
        assert!(hidden.is_empty(), "hidden commands: {hidden:?}");
    }

    #[test]
    fn key_event_mods_map_to_mods() {
        let f = NSEventModifierFlags::Option | NSEventModifierFlags::Shift;
        assert_eq!(
            mods(f),
            Mods {
                opt: true,
                shift: true,
                ..Mods::default()
            }
        );
        // Caps Lock and the function-key bit are not modifiers here.
        let f = NSEventModifierFlags::Control
            | NSEventModifierFlags::CapsLock
            | NSEventModifierFlags::Function;
        assert_eq!(
            mods(f),
            Mods {
                ctrl: true,
                ..Mods::default()
            }
        );
        assert_eq!(
            mods(NSEventModifierFlags::Command),
            Mods {
                cmd: true,
                ..Mods::default()
            }
        );
    }

    #[test]
    fn ctrl_tab_key_code_is_48() {
        assert_eq!(KEY_TAB, 48);
    }

    #[test]
    fn space_modifier_setting_can_switch_the_keys_off() {
        assert_eq!(space_modifier("option"), Some(SpaceModifier::Option));
        assert_eq!(space_modifier("control"), Some(SpaceModifier::Control));
        assert_eq!(space_modifier("off"), None);
    }

    #[test]
    fn return_label_follows_the_row() {
        assert_eq!(return_label(None, Some(Source::OpenTab)), "Switch to tab");
        assert_eq!(return_label(None, Some(Source::Command)), "Run");
        assert_eq!(
            return_label(Some(&TopRow::Search("cats".into())), None),
            "Search"
        );
        assert_eq!(
            return_label(Some(&TopRow::Url("example.com".into())), None),
            "Open"
        );
    }

    #[test]
    fn when_reads_in_days() {
        let now = 10 * 86_400 + 100;
        // In the Mac's own language: the same words the locale-pinned helper gives.
        use crate::dates::days_ago;
        assert_eq!(when(now - 50, now), days_ago(0, None));
        assert_eq!(when(now - 86_400, now), days_ago(1, None));
        assert_eq!(when(now - 3 * 86_400, now), days_ago(3, None));
        assert_eq!(when(0, now), "");
    }

    fn recorder() -> (Rc<HistoryService>, PageRecorder) {
        let svc = Rc::new(HistoryService::open_in_memory("default").unwrap());
        (svc.clone(), PageRecorder::new(svc))
    }

    #[test]
    fn private_tab_records_nothing() {
        let (svc, rec) = recorder();
        let mut t = TextTimers::default();
        let url = Url::parse("https://example.com/chem").unwrap();
        assert_eq!(
            t.commit(&rec, Uuid::new_v4(), &url, "Chem", 1_000, true),
            None
        );
        assert_eq!(svc.queued(), 0);
        let rows = svc.db().borrow().search_history("chem", 5).unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn a_new_navigation_cancels_pending_page_text() {
        let (_svc, rec) = recorder();
        let mut t = TextTimers::default();
        let tab = Uuid::new_v4();
        let a = Url::parse("https://a.example/").unwrap();
        let first = t.commit(&rec, tab, &a, "A", 1_000, false).unwrap();
        t.cancel(tab);
        assert!(!t.fire(tab, first));
        let second = t.commit(&rec, tab, &a, "A", 1_001, false).unwrap();
        assert!(t.fire(tab, second));
        assert!(!t.fire(tab, second), "fires once");
        let about = Url::parse("about:blank").unwrap();
        assert_eq!(t.commit(&rec, tab, &about, "", 1_002, false), None);
    }
}
