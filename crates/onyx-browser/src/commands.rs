//! The command registry behind the bar's Commands group, including Zen's palette actions, and
//! the runner for the ones that only change the tab model.
use std::collections::HashSet;

use onyx_core::model::{Parent, SidebarSection, TreeError};
use onyx_core::shortcuts::Action;
use onyx_history::{Candidate, Source};
use uuid::Uuid;

use crate::controller::Controller;

/// What must be true of the selection for a command to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    Tab,
    PinnedTab,
    UnpinnedTab,
    FavouriteTab,
    NotFavouriteTab,
    Folders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub id: &'static str,
    pub title: &'static str,
    /// Extra words the bar's UI may match; not shown.
    pub keywords: &'static [&'static str],
    /// A bound shortcut to show beside the row.
    pub shortcut: Option<Action>,
    pub needs: Needs,
}

pub struct CommandContext {
    pub selected: Option<Uuid>,
    /// The selected tab's section.
    pub section: Option<Parent>,
    pub has_folders: bool,
}

impl CommandContext {
    pub fn from(c: &Controller) -> Self {
        let tree = c.tree();
        let selected = c.selected().filter(|&i| tree.item(i).is_some());
        let space = c.current_space();
        let sections = [SidebarSection::Pinned, SidebarSection::Tabs];
        let has_folders = sections.iter().any(|s| {
            tree.children(&s.parent(space))
                .iter()
                .any(|i| i.is_folder())
        });
        Self {
            selected,
            section: selected.and_then(|i| tree.section_of(i)),
            has_folders,
        }
    }

    fn satisfies(&self, needs: Needs) -> bool {
        let section = self.section.as_ref();
        match needs {
            Needs::Nothing => true,
            Needs::Tab => self.selected.is_some(),
            Needs::PinnedTab => matches!(section, Some(Parent::Pinned { .. })),
            Needs::UnpinnedTab => matches!(section, Some(Parent::Tabs { .. })),
            Needs::FavouriteTab => matches!(section, Some(Parent::Favorites { .. })),
            Needs::NotFavouriteTab => {
                section.is_some_and(|s| !matches!(s, Parent::Favorites { .. }))
            }
            Needs::Folders => self.has_folders,
        }
    }
}

const fn cmd(
    id: &'static str,
    title: &'static str,
    keywords: &'static [&'static str],
    shortcut: Option<Action>,
    needs: Needs,
) -> Command {
    Command {
        id,
        title,
        keywords,
        shortcut,
        needs,
    }
}

/// Zen 1.25b's 39 static palette actions: (our id, Zen's English title). "Essentials" reads
/// "Favourites" here.
pub const ZEN_ACTIONS: [(&str, &str); 39] = [
    ("toggle-compact-mode", "Toggle Compact Mode"),
    ("open-theme-picker", "Open Theme Picker"),
    ("open-library", "Open Library"),
    ("new-split-view", "New Split View"),
    ("unsplit-view", "Expand current view"),
    ("new-space", "New Space"),
    ("new-folder", "New Folder"),
    ("collapse-all-folders", "Collapse All Folders"),
    ("expand-all-folders", "Expand All Folders"),
    ("copy-current-url", "Copy Current URL"),
    ("settings", "Settings"),
    ("open-private-window", "Open Private Window"),
    ("open-new-window", "Open New Window"),
    ("new-blank-window", "New Blank Window"),
    ("new-little-window", "New Little Window"),
    ("pin-tab", "Pin Tab"),
    ("unpin-tab", "Unpin Tab"),
    ("open-space-routing", "Open Space Routing"),
    ("new-boost", "New Boost"),
    ("next-space", "Next Space"),
    ("previous-space", "Previous Space"),
    ("close-tab", "Close Tab"),
    ("reopen-closed-tab", "Reopen Closed Tab"),
    ("duplicate-tab", "Duplicate Current Tab"),
    ("reset-pinned-tab", "Reset Pinned Tab"),
    ("reload-tab", "Reload Tab"),
    ("reload-tab-without-cache", "Reload Tab Without Cache"),
    ("next-tab", "Next Tab"),
    ("previous-tab", "Previous Tab"),
    ("capture-screenshot", "Capture Screenshot"),
    ("toggle-tabs-on-right", "Toggle Tabs on right"),
    ("add-to-favourites", "Add to Favourites"),
    ("remove-from-favourites", "Remove from Favourites"),
    ("find-in-page", "Find in Page"),
    ("manage-extensions", "Manage Extensions"),
    (
        "switch-to-automatic-appearance",
        "Switch to Automatic Appearance",
    ),
    ("switch-to-light-mode", "Switch to Light Mode"),
    ("switch-to-dark-mode", "Switch to Dark Mode"),
    ("print", "Print"),
];

use Needs::*;

const COMMANDS: &[Command] = &[
    cmd(
        "toggle-compact-mode",
        "Toggle Compact Mode",
        &["hide sidebar", "focus"],
        None,
        Nothing,
    ),
    cmd(
        "open-theme-picker",
        "Open Theme Picker",
        &["colour", "color", "appearance"],
        None,
        Nothing,
    ),
    cmd(
        "browse-themes",
        "Browse themes",
        &["store", "download", "install", "colour", "color"],
        None,
        Nothing,
    ),
    cmd(
        "open-library",
        "Open Library",
        &["downloads", "history"],
        None,
        Nothing,
    ),
    cmd(
        "new-split-view",
        "New Split View",
        &["split", "side by side"],
        None,
        Tab,
    ),
    cmd(
        "unsplit-view",
        "Expand current view",
        &["unsplit", "close split"],
        None,
        Nothing,
    ),
    cmd(
        "new-space",
        "New Space",
        &["workspace", "profile"],
        None,
        Nothing,
    ),
    cmd("new-folder", "New Folder", &["group tabs"], None, Nothing),
    cmd(
        "collapse-all-folders",
        "Collapse All Folders",
        &["fold"],
        None,
        Folders,
    ),
    cmd(
        "expand-all-folders",
        "Expand All Folders",
        &["unfold"],
        None,
        Folders,
    ),
    cmd(
        "copy-current-url",
        "Copy Current URL",
        &["copy link", "address"],
        Some(Action::CopyUrl),
        Tab,
    ),
    cmd(
        "settings",
        "Settings",
        &["preferences", "options"],
        Some(Action::OpenSettings),
        Nothing,
    ),
    cmd(
        "open-private-window",
        "Open Private Window",
        &["incognito"],
        None,
        Nothing,
    ),
    cmd("open-new-window", "Open New Window", &[], None, Nothing),
    cmd("new-blank-window", "New Blank Window", &[], None, Nothing),
    cmd(
        "new-little-window",
        "New Little Window",
        &["small", "popup"],
        None,
        Nothing,
    ),
    cmd(
        "new-doc",
        "New doc",
        &["document", "write", "text"],
        Some(Action::NewDoc),
        Nothing,
    ),
    cmd(
        "pin-tab",
        "Pin Tab",
        &[],
        Some(Action::TogglePin),
        UnpinnedTab,
    ),
    cmd(
        "unpin-tab",
        "Unpin Tab",
        &[],
        Some(Action::TogglePin),
        PinnedTab,
    ),
    cmd(
        "open-space-routing",
        "Open Space Routing",
        &["rules", "route"],
        None,
        Nothing,
    ),
    cmd(
        "new-boost",
        "New Boost",
        &["site style", "customise"],
        Some(Action::NewBoost),
        Tab,
    ),
    cmd("next-space", "Next Space", &[], None, Nothing),
    cmd("previous-space", "Previous Space", &[], None, Nothing),
    cmd(
        "go-to-space-1",
        "Go to space 1",
        &["switch space"],
        Some(Action::GoToSpace1),
        Nothing,
    ),
    cmd(
        "go-to-space-2",
        "Go to space 2",
        &["switch space"],
        Some(Action::GoToSpace2),
        Nothing,
    ),
    cmd(
        "go-to-space-3",
        "Go to space 3",
        &["switch space"],
        Some(Action::GoToSpace3),
        Nothing,
    ),
    cmd(
        "go-to-space-4",
        "Go to space 4",
        &["switch space"],
        Some(Action::GoToSpace4),
        Nothing,
    ),
    cmd(
        "go-to-space-5",
        "Go to space 5",
        &["switch space"],
        Some(Action::GoToSpace5),
        Nothing,
    ),
    cmd(
        "go-to-space-6",
        "Go to space 6",
        &["switch space"],
        Some(Action::GoToSpace6),
        Nothing,
    ),
    cmd(
        "go-to-space-7",
        "Go to space 7",
        &["switch space"],
        Some(Action::GoToSpace7),
        Nothing,
    ),
    cmd(
        "go-to-space-8",
        "Go to space 8",
        &["switch space"],
        Some(Action::GoToSpace8),
        Nothing,
    ),
    cmd(
        "go-to-space-9",
        "Go to space 9",
        &["switch space"],
        Some(Action::GoToSpace9),
        Nothing,
    ),
    cmd(
        "switch-profile",
        "Switch profile…",
        &["profile", "logins"],
        Some(Action::SwitchProfile),
        Nothing,
    ),
    cmd(
        "new-profile",
        "New profile…",
        &["profile", "logins", "separate", "account"],
        None,
        Nothing,
    ),
    cmd("close-tab", "Close Tab", &[], Some(Action::CloseTab), Tab),
    cmd(
        "reopen-closed-tab",
        "Reopen Closed Tab",
        &["undo close"],
        Some(Action::ReopenClosed),
        Nothing,
    ),
    cmd(
        "duplicate-tab",
        "Duplicate Current Tab",
        &["copy tab", "clone"],
        Some(Action::DuplicateTab),
        Tab,
    ),
    cmd(
        "reset-pinned-tab",
        "Reset Pinned Tab",
        &["home"],
        Some(Action::ResetPinned),
        PinnedTab,
    ),
    cmd(
        "reload-tab",
        "Reload Tab",
        &["refresh"],
        Some(Action::Reload),
        Tab,
    ),
    cmd(
        "reload-tab-without-cache",
        "Reload Tab Without Cache",
        &["hard refresh"],
        Some(Action::HardReload),
        Tab,
    ),
    cmd("next-tab", "Next Tab", &[], Some(Action::NextTab), Nothing),
    cmd(
        "previous-tab",
        "Previous Tab",
        &[],
        Some(Action::PreviousTab),
        Nothing,
    ),
    cmd(
        "capture-screenshot",
        "Capture Screenshot",
        &["screen shot", "snapshot"],
        None,
        Tab,
    ),
    cmd(
        "toggle-tabs-on-right",
        "Toggle Tabs on right",
        &["sidebar side"],
        None,
        Nothing,
    ),
    cmd(
        "add-to-favourites",
        "Add to Favourites",
        &["favorites", "essentials"],
        None,
        NotFavouriteTab,
    ),
    cmd(
        "remove-from-favourites",
        "Remove from Favourites",
        &["favorites", "essentials"],
        None,
        FavouriteTab,
    ),
    cmd(
        "find-in-page",
        "Find in Page",
        &["search page"],
        Some(Action::Find),
        Tab,
    ),
    cmd(
        "manage-extensions",
        "Manage Extensions",
        &["add-ons", "plugins"],
        None,
        Nothing,
    ),
    cmd(
        "switch-to-automatic-appearance",
        "Switch to Automatic Appearance",
        &["system theme"],
        None,
        Nothing,
    ),
    cmd(
        "switch-to-light-mode",
        "Switch to Light Mode",
        &["theme"],
        None,
        Nothing,
    ),
    cmd(
        "switch-to-dark-mode",
        "Switch to Dark Mode",
        &["theme"],
        None,
        Nothing,
    ),
    cmd("print", "Print", &["pdf"], Some(Action::Print), Tab),
    // Onyx's own.
    cmd(
        "sleep-all-tabs",
        "Sleep all tabs",
        &["unload", "memory"],
        None,
        Nothing,
    ),
    cmd(
        "sleep-this-tab",
        "Sleep this tab",
        &["unload", "memory"],
        Some(Action::SleepTab),
        Tab,
    ),
    cmd(
        "sleep-other-tabs",
        "Sleep other tabs",
        &["unload", "memory"],
        Some(Action::SleepOtherTabs),
        Nothing,
    ),
    cmd(
        "close-duplicate-tabs",
        "Close duplicate tabs",
        &["copies", "same page", "twice", "tidy"],
        None,
        Nothing,
    ),
    cmd(
        "unload-other-spaces",
        "Unload other spaces",
        &["memory", "sleep"],
        None,
        Nothing,
    ),
    cmd(
        "show-memory-hungry-tabs",
        "Show memory-hungry tabs",
        &["ram", "memory", "heavy"],
        None,
        Nothing,
    ),
    cmd(
        "customize",
        "Customize Onyx",
        &["accent", "density", "toolbar", "sidebar", "theme", "tabs"],
        None,
        Nothing,
    ),
    cmd("open-history", "Open history", &["visited"], None, Nothing),
    cmd(
        "passwords",
        "Passwords",
        &["logins", "credentials", "autofill", "keychain"],
        None,
        Nothing,
    ),
    cmd(
        "show-tour",
        "Show welcome tour",
        &["welcome", "help"],
        None,
        Nothing,
    ),
    cmd("new-tab", "New tab", &[], Some(Action::NewTab), Nothing),
    cmd(
        "import-passwords",
        "Import passwords",
        &["passwords", "logins", "csv", "chrome", "safari", "export"],
        None,
        Nothing,
    ),
    cmd(
        "import-browser",
        "Import from another browser…",
        &[
            "import",
            "chrome",
            "safari",
            "arc",
            "firefox",
            "bookmarks",
            "history",
        ],
        None,
        Nothing,
    ),
    cmd(
        "check-for-updates",
        "Check for updates…",
        &["update", "upgrade", "new version", "sparkle"],
        None,
        Nothing,
    ),
    cmd(
        "edit-address",
        "Edit address",
        &["url", "location"],
        Some(Action::FocusAddress),
        Nothing,
    ),
    cmd(
        "copy-url-as-markdown",
        "Copy URL as Markdown",
        &["link", "markdown", "share"],
        Some(Action::CopyUrlMarkdown),
        Tab,
    ),
    cmd(
        "stop-loading",
        "Stop loading",
        &["cancel", "halt"],
        Some(Action::StopLoading),
        Tab,
    ),
    cmd(
        "close-all-unpinned",
        "Close all unpinned tabs",
        &["clear tabs", "close others"],
        Some(Action::CloseAllUnpinned),
        Tab,
    ),
    cmd(
        "add-bookmark",
        "Bookmark this page",
        &["save page", "star"],
        Some(Action::AddBookmark),
        Tab,
    ),
    cmd(
        "show-bookmarks",
        "Show bookmarks",
        &["saved pages", "bookmark manager"],
        Some(Action::ShowBookmarks),
        Nothing,
    ),
    cmd(
        "paste-and-go",
        "Paste and go",
        &["paste and search", "clipboard"],
        Some(Action::PasteAndGo),
        Nothing,
    ),
    cmd(
        "translate-page",
        "Translate page",
        &["language", "translation"],
        None,
        Tab,
    ),
    cmd(
        "show-developer-tools",
        "Show developer tools",
        &["inspector", "devtools", "web inspector"],
        Some(Action::DeveloperTools),
        Tab,
    ),
];

pub struct CommandRegistry;

impl CommandRegistry {
    pub fn defaults() -> Self {
        Self
    }

    pub fn all(&self) -> &'static [Command] {
        COMMANDS
    }

    pub fn get(&self, id: &str) -> Option<&'static Command> {
        COMMANDS.iter().find(|c| c.id == id)
    }

    /// Commands the app handles (`supported`) whose needs hold now, as ranker candidates
    /// (`cmd:<id>`).
    pub fn candidates(
        &self,
        ctx: &CommandContext,
        supported: &HashSet<&'static str>,
    ) -> Vec<Candidate> {
        COMMANDS
            .iter()
            .filter(|c| supported.contains(c.id) && ctx.satisfies(c.needs))
            .map(|c| Candidate::new(&format!("cmd:{}", c.id), Source::Command, c.title, None))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Done,
    /// The app must do this one (windows, appearance, find, print, ...).
    NeedsUi(&'static str),
    Failed(TreeError),
}

/// Runs a command that only changes the tab model; anything else comes back as `NeedsUi`.
pub fn run(c: &mut Controller, id: &str) -> RunOutcome {
    let Some(command) = CommandRegistry.get(id) else {
        return RunOutcome::Failed(TreeError::MissingItem);
    };
    let space = c.current_space();
    let selected = c.selected().ok_or(TreeError::MissingItem);
    let tabs = Parent::Tabs { space_id: space };
    let r = match id {
        "new-space" => c
            .new_space("New space", "circle", "#7C7C7C", false)
            .map(|_| ()),
        "new-folder" => c.new_folder("New folder", SidebarSection::Tabs),
        "close-tab" => selected.and_then(|i| c.close(i)),
        "reopen-closed-tab" => c.reopen_last(),
        "duplicate-tab" => selected.and_then(|i| c.duplicate(i).map(|_| ())),
        "pin-tab" => selected.and_then(|i| c.set_parent(i, Parent::Pinned { space_id: space })),
        "unpin-tab" | "remove-from-favourites" => selected.and_then(|i| c.set_parent(i, tabs)),
        "add-to-favourites" => {
            selected.and_then(|i| c.set_parent(i, Parent::Favorites { space_id: space }))
        }
        "next-tab" => c.step_tab(1),
        "previous-tab" => c.step_tab(-1),
        "next-space" => c.step_space(1),
        "previous-space" => c.step_space(-1),
        "collapse-all-folders" | "expand-all-folders" => {
            c.set_all_folders_open(id == "expand-all-folders");
            Ok(())
        }
        _ => return RunOutcome::NeedsUi(command.id),
    };
    r.map_or_else(RunOutcome::Failed, |()| RunOutcome::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::shortcuts::Registry as Shortcuts;
    use onyx_core::swift_codable::now;
    use onyx_store::tabs::TabStore;
    use url::Url;

    fn controller() -> (tempfile::TempDir, Controller) {
        let dir = tempfile::tempdir().unwrap();
        let c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        (dir, c)
    }

    fn ctx(selected: bool, section: Option<Parent>, has_folders: bool) -> CommandContext {
        CommandContext {
            selected: selected.then(Uuid::new_v4),
            section,
            has_folders,
        }
    }

    fn all_ids() -> HashSet<&'static str> {
        COMMANDS.iter().map(|c| c.id).collect()
    }

    fn titles(ctx: &CommandContext) -> Vec<String> {
        CommandRegistry
            .candidates(ctx, &all_ids())
            .into_iter()
            .map(|c| c.title)
            .collect()
    }

    #[test]
    fn every_zen_action_is_registered() {
        assert_eq!(ZEN_ACTIONS.len(), 39);
        for (id, zen_title) in ZEN_ACTIONS {
            let c = CommandRegistry
                .get(id)
                .unwrap_or_else(|| panic!("{id} missing"));
            assert_eq!(
                c.title,
                zen_title.replace("Essentials", "Favourites"),
                "{id}"
            );
        }
    }

    #[test]
    fn ids_are_unique_and_kebab_case() {
        let mut seen = HashSet::new();
        for c in CommandRegistry.all() {
            assert!(seen.insert(c.id), "duplicate {}", c.id);
            assert!(
                c.id.split('-').all(|w| !w.is_empty()
                    && w.chars()
                        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())),
                "{} is not kebab-case",
                c.id
            );
        }
    }

    #[test]
    fn every_shortcut_hint_is_a_bound_action() {
        let bound: Vec<Action> = Shortcuts::defaults()
            .bindings()
            .iter()
            .map(|b| b.0)
            .collect();
        for c in CommandRegistry.all() {
            if let Some(a) = c.shortcut {
                assert!(bound.contains(&a), "{} hints an unbound {a:?}", c.id);
            }
        }
    }

    #[test]
    fn unsupported_commands_are_hidden() {
        let none = HashSet::new();
        let c = ctx(
            true,
            Some(Parent::Tabs {
                space_id: Uuid::nil(),
            }),
            true,
        );
        assert!(CommandRegistry.candidates(&c, &none).is_empty());
        let only = HashSet::from(["new-space"]);
        let got = CommandRegistry.candidates(&c, &only);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].title, "New Space");
    }

    #[test]
    fn needs_filter_commands() {
        let tabs = Parent::Tabs {
            space_id: Uuid::nil(),
        };
        let favs = Parent::Favorites {
            space_id: Uuid::nil(),
        };
        assert!(!titles(&ctx(false, None, true)).contains(&"Duplicate Current Tab".into()));
        assert!(
            titles(&ctx(true, Some(tabs.clone()), true)).contains(&"Duplicate Current Tab".into())
        );
        let fav = titles(&ctx(true, Some(favs), true));
        assert!(!fav.contains(&"Add to Favourites".into()));
        assert!(fav.contains(&"Remove from Favourites".into()));
        let plain = titles(&ctx(true, Some(tabs.clone()), false));
        assert!(plain.contains(&"Add to Favourites".into()));
        assert!(plain.contains(&"Pin Tab".into()) && !plain.contains(&"Unpin Tab".into()));
        assert!(!plain.contains(&"Collapse All Folders".into()));
    }

    #[test]
    fn candidate_ids_are_stable() {
        let got =
            CommandRegistry.candidates(&ctx(false, None, false), &HashSet::from(["new-space"]));
        assert_eq!(got[0].id, "cmd:new-space");
        assert_eq!(got[0].source, Source::Command);
    }

    fn url(n: usize) -> Url {
        Url::parse(&format!("https://example.com/{n}")).unwrap()
    }

    #[test]
    fn run_new_space_creates_it() {
        let (_d, mut c) = controller();
        let n = c.tree().ordered_spaces().len();
        assert_eq!(run(&mut c, "new-space"), RunOutcome::Done);
        assert_eq!(c.tree().ordered_spaces().len(), n + 1);
    }

    #[test]
    fn run_pin_moves_the_selected_tab() {
        let (_d, mut c) = controller();
        c.new_tab(url(1), "One", SidebarSection::Tabs).unwrap();
        let id = c.selected().unwrap();
        assert_eq!(run(&mut c, "pin-tab"), RunOutcome::Done);
        assert!(matches!(
            c.tree().section_of(id),
            Some(Parent::Pinned { .. })
        ));
    }

    #[test]
    fn run_returns_needs_ui_for_screenshot() {
        let (_d, mut c) = controller();
        assert_eq!(
            run(&mut c, "capture-screenshot"),
            RunOutcome::NeedsUi("capture-screenshot")
        );
    }

    #[test]
    fn run_unknown_id_is_failed_not_panic() {
        let (_d, mut c) = controller();
        assert!(matches!(run(&mut c, "no-such"), RunOutcome::Failed(_)));
        assert!(matches!(run(&mut c, ""), RunOutcome::Failed(_)));
    }
}
