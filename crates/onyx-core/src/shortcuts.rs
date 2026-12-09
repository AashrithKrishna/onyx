//! Keyboard shortcut registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    FocusAddress,
    Back,
    Forward,
    Reload,
    NewTab,
    CloseTab,
    ReopenClosed,
    Undo,
    Redo,
    ToggleSidebar,
    CloseWindow,
    /// Ctrl+Tab and Ctrl+Shift+Tab (`Binding.key` is `'\t'`).
    SwitcherNext,
    SwitcherPrevious,
    NextSpace,
    /// Ctrl-Shift-[ and Ctrl-Shift-]: move the current space one place along the space bar.
    MoveSpaceLeft,
    MoveSpaceRight,
    PreviousSpace,
    /// Ctrl+1 to Ctrl+9: the space at that place (see `GO_TO_SPACE`).
    GoToSpace1,
    GoToSpace2,
    GoToSpace3,
    GoToSpace4,
    GoToSpace5,
    GoToSpace6,
    GoToSpace7,
    GoToSpace8,
    GoToSpace9,
    /// Ctrl+P: a menu of profiles for the current space.
    SwitchProfile,
    ShowMemoryHungry,
    NewSpace,
    NewPrivateWindow,
    /// Opens or closes the Library overlay.
    ToggleLibrary,
    /// Cmd-Shift-J: opens or closes the downloads list.
    ShowDownloads,
    /// Cmd-Y: the Library's History.
    ShowHistory,
    SplitGrid,
    SplitVertical,
    SplitHorizontal,
    Unsplit,
    NewEmptySplit,
    ToggleCompact,
    /// Peek's "Open as tab"; enabled only while Peek is open.
    ExpandPeek,
    /// Cmd-N: a new window, synced or not by `sync.prefer_unsynced`.
    NewWindow,
    /// Cmd-Opt-N: the other kind of new window.
    NewUnsyncedWindow,
    /// No key here: the global hotkey (`little.hotkey`) opens it.
    NewLittleWindow,
    /// Enabled only while a Little window is key.
    PromoteLittleWindow,
    /// Cmd+1 to Cmd+8: the tab at that place in the sidebar (see `GO_TO_TAB`).
    GoToTab1,
    GoToTab2,
    GoToTab3,
    GoToTab4,
    GoToTab5,
    GoToTab6,
    GoToTab7,
    GoToTab8,
    /// Cmd+9: the last tab, as in every Mac browser.
    GoToLastTab,
    NextTab,
    PreviousTab,
    DuplicateTab,
    /// Pins the tab, or unpins it when it is pinned.
    TogglePin,
    CopyUrl,
    CopyUrlMarkdown,
    HardReload,
    StopLoading,
    ResetPinned,
    /// Puts the tab you are on to sleep (the previous tab takes the screen).
    SleepTab,
    SleepOtherTabs,
    CloseAllUnpinned,
    PasteAndGo,
    AddBookmark,
    ShowBookmarks,
    // The keys below were fixed menu key equivalents; now they are rebindable too.
    Find,
    FindNext,
    FindPrevious,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Print,
    DeveloperTools,
    PictureInPicture,
    ToggleAssistant,
    Home,
    NewBoost,
    OpenSettings,
    /// Cmd-Shift-Delete: opens the Privacy cleanup sheet.
    ClearBrowsingData,
    /// Cmd-O: a file chooser; each chosen file opens as a tab.
    OpenFile,
    /// Ctrl-M: mutes or unmutes the tab.
    ToggleMuteTab,
    // The four below are menu items with no default key; they exist so they can be given one.
    ClearCookiesAndRefresh,
    ExpandAllFolders,
    InstallExtension,
    SpaceSettings,
    /// System-wide (with `shortcuts.global_enabled`): brings Onyx to the front.
    GlobalShowOnyx,
    /// System-wide: brings Onyx forward and opens the command bar for a new tab.
    GlobalNewTab,
    /// Cmd-Opt-L: fills the focused login form from the password manager.
    FillPassword,
    /// No default key: opens the Passwords page.
    ShowPasswords,
    /// Ctrl-Cmd-N: a new doc (Cmd-Opt-N is the unsynced window).
    NewDoc,
}

/// The actions Cmd+1 to Cmd+8 run, in order.
pub const GO_TO_TAB: [Action; 8] = [
    Action::GoToTab1,
    Action::GoToTab2,
    Action::GoToTab3,
    Action::GoToTab4,
    Action::GoToTab5,
    Action::GoToTab6,
    Action::GoToTab7,
    Action::GoToTab8,
];

/// The actions Ctrl+1 to Ctrl+9 run, in order.
pub const GO_TO_SPACE: [Action; 9] = [
    Action::GoToSpace1,
    Action::GoToSpace2,
    Action::GoToSpace3,
    Action::GoToSpace4,
    Action::GoToSpace5,
    Action::GoToSpace6,
    Action::GoToSpace7,
    Action::GoToSpace8,
    Action::GoToSpace9,
];

/// AppKit's key-equivalent character for the Delete (backspace) key.
pub const DELETE_KEY: char = '\u{8}';

/// AppKit's key-equivalent characters for the arrow keys.
pub const LEFT_ARROW: char = '\u{F702}';
pub const RIGHT_ARROW: char = '\u{F703}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub key: char,
    pub cmd: bool,
    pub opt: bool,
    pub ctrl: bool,
    pub shift: bool,
}

impl Binding {
    pub const fn cmd(key: char) -> Self {
        Binding {
            key,
            cmd: true,
            opt: false,
            ctrl: false,
            shift: false,
        }
    }

    pub const fn cmd_shift(key: char) -> Self {
        Binding {
            shift: true,
            ..Binding::cmd(key)
        }
    }

    pub const fn ctrl(key: char) -> Self {
        Binding {
            key,
            cmd: false,
            opt: false,
            ctrl: true,
            shift: false,
        }
    }

    pub const fn ctrl_shift(key: char) -> Self {
        Binding {
            shift: true,
            ..Binding::ctrl(key)
        }
    }

    pub const fn cmd_opt(key: char) -> Self {
        Binding {
            opt: true,
            ..Binding::cmd(key)
        }
    }
}

/// No key: an action that is only a menu item until the user gives it one.
pub const NO_KEY: Binding = Binding {
    key: '\0',
    cmd: false,
    opt: false,
    ctrl: false,
    shift: false,
};

/// The modifier that, with a digit key, switches space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceModifier {
    Option,
    Control,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub cmd: bool,
    pub opt: bool,
    pub ctrl: bool,
    pub shift: bool,
}

/// ANSI key codes of the digits 1 to 9 (spike 4); matching by code ignores what a layout types.
const DIGIT_KEY_CODES: [u16; 9] = [18, 19, 20, 21, 23, 22, 26, 28, 25];

/// 1 to 9 for the digit-row key codes, `None` for anything else (including the 0 key).
pub fn digit_for_key_code(code: u16) -> Option<u8> {
    DIGIT_KEY_CODES
        .iter()
        .position(|&c| c == code)
        .map(|i| i as u8 + 1)
}

/// The space index for a key press: the digit must exist as a space and exactly the wanted
/// modifier must be down. `None` means the key passes through untouched.
pub fn space_index(
    code: u16,
    mods: Mods,
    want: SpaceModifier,
    space_count: usize,
) -> Option<usize> {
    let exact = match want {
        SpaceModifier::Option => Mods {
            opt: true,
            ..Mods::default()
        },
        SpaceModifier::Control => Mods {
            ctrl: true,
            ..Mods::default()
        },
    };
    let digit = usize::from(digit_for_key_code(code)?);
    (mods == exact && digit <= space_count).then_some(digit - 1)
}

/// Whether a key press is `b`: exactly `b`'s modifiers, and its key. `base` is what the key types
/// with no modifier but Shift undone (`charactersByApplyingModifiers(0)`). A digit matches by key
/// code, so a layout that types something else on the digit row still works.
pub fn matches(b: &Binding, code: u16, base: &str, mods: Mods) -> bool {
    let want = Mods {
        cmd: b.cmd,
        opt: b.opt,
        ctrl: b.ctrl,
        shift: b.shift,
    };
    if b.key == '\0' || mods != want {
        return false;
    }
    if let Some(d) = b.key.to_digit(10).filter(|d| (1..=9).contains(d)) {
        return digit_for_key_code(code) == Some(d as u8);
    }
    base.chars()
        .next()
        .is_some_and(|c| c.to_lowercase().eq(b.key.to_lowercase()))
}

pub struct Registry {
    bindings: Vec<(Action, Binding)>,
}

impl Registry {
    pub fn defaults() -> Registry {
        use Action::*;
        Registry {
            bindings: vec![
                (FocusAddress, Binding::cmd('l')),
                (Back, Binding::cmd('[')),
                (Forward, Binding::cmd(']')),
                (Reload, Binding::cmd('r')),
                (NewTab, Binding::cmd('t')),
                (CloseTab, Binding::cmd('w')),
                (ReopenClosed, Binding::cmd_shift('t')),
                (Undo, Binding::cmd('z')),
                (Redo, Binding::cmd_shift('z')),
                (ToggleSidebar, Binding::cmd_opt('s')),
                (CloseWindow, Binding::cmd_shift('w')),
                (SwitcherNext, Binding::ctrl('\t')),
                (SwitcherPrevious, Binding::ctrl_shift('\t')),
                (NextSpace, Binding::cmd_opt(RIGHT_ARROW)),
                (MoveSpaceLeft, Binding::ctrl_shift('[')),
                (MoveSpaceRight, Binding::ctrl_shift(']')),
                (PreviousSpace, Binding::cmd_opt(LEFT_ARROW)),
                (GoToSpace1, Binding::ctrl('1')),
                (GoToSpace2, Binding::ctrl('2')),
                (GoToSpace3, Binding::ctrl('3')),
                (GoToSpace4, Binding::ctrl('4')),
                (GoToSpace5, Binding::ctrl('5')),
                (GoToSpace6, Binding::ctrl('6')),
                (GoToSpace7, Binding::ctrl('7')),
                (GoToSpace8, Binding::ctrl('8')),
                (GoToSpace9, Binding::ctrl('9')),
                (SwitchProfile, Binding::ctrl('p')),
                (
                    NewSpace,
                    Binding {
                        shift: true,
                        ..Binding::cmd_opt('n')
                    },
                ),
                (NewPrivateWindow, Binding::cmd_shift('n')),
                (ToggleLibrary, Binding::cmd_shift('l')),
                // Cmd-\ is 1Password's and Cmd-Shift-L is the Library, so fill is Cmd-Opt-L.
                (FillPassword, Binding::cmd_opt('l')),
                (ShowPasswords, NO_KEY),
                (
                    NewDoc,
                    Binding {
                        ctrl: true,
                        ..Binding::cmd('n')
                    },
                ),
                (ShowDownloads, Binding::cmd_shift('j')),
                (ShowHistory, Binding::cmd('y')),
                (SplitGrid, Binding::cmd_opt('g')),
                (SplitVertical, Binding::cmd_opt('v')),
                // Cmd-Opt-H is macOS "Hide others".
                (
                    SplitHorizontal,
                    Binding {
                        shift: true,
                        ..Binding::cmd_opt('h')
                    },
                ),
                // Cmd-Opt-U is View page source (View menu), as in Safari.
                (
                    Unsplit,
                    Binding {
                        ctrl: true,
                        ..Binding::cmd('u')
                    },
                ),
                (NewEmptySplit, Binding::cmd_shift('8')),
                // Cmd-S is Save page as (File menu), as in Safari and Chrome.
                (
                    ToggleCompact,
                    Binding {
                        ctrl: true,
                        ..Binding::cmd('s')
                    },
                ),
                // Cmd-O is Open file.
                (ExpandPeek, Binding::cmd_shift('o')),
                (ClearBrowsingData, Binding::cmd_shift(DELETE_KEY)),
                (OpenFile, Binding::cmd('o')),
                (ToggleMuteTab, Binding::ctrl('m')),
                (ClearCookiesAndRefresh, NO_KEY),
                (ExpandAllFolders, NO_KEY),
                (InstallExtension, NO_KEY),
                (SpaceSettings, NO_KEY),
                (NewWindow, Binding::cmd('n')),
                (NewUnsyncedWindow, Binding::cmd_opt('n')),
                (PromoteLittleWindow, Binding::cmd_shift('p')),
                (GoToTab1, Binding::cmd('1')),
                (GoToTab2, Binding::cmd('2')),
                (GoToTab3, Binding::cmd('3')),
                (GoToTab4, Binding::cmd('4')),
                (GoToTab5, Binding::cmd('5')),
                (GoToTab6, Binding::cmd('6')),
                (GoToTab7, Binding::cmd('7')),
                (GoToTab8, Binding::cmd('8')),
                (GoToLastTab, Binding::cmd('9')),
                (NextTab, Binding::cmd_shift(']')),
                (PreviousTab, Binding::cmd_shift('[')),
                (DuplicateTab, Binding::cmd_shift('d')),
                (
                    TogglePin,
                    Binding {
                        ctrl: true,
                        ..Binding::cmd('p')
                    },
                ),
                (CopyUrl, Binding::cmd_shift('c')),
                (
                    CopyUrlMarkdown,
                    Binding {
                        opt: true,
                        ..Binding::cmd_shift('c')
                    },
                ),
                (HardReload, Binding::cmd_shift('r')),
                (StopLoading, Binding::cmd('.')),
                // Cmd-Opt-R is Show reader view (View menu).
                (
                    ResetPinned,
                    Binding {
                        ctrl: true,
                        ..Binding::cmd('r')
                    },
                ),
                (
                    CloseAllUnpinned,
                    Binding {
                        opt: true,
                        ..Binding::cmd_shift('w')
                    },
                ),
                (SleepTab, NO_KEY),
                (SleepOtherTabs, NO_KEY),
                (PasteAndGo, Binding::cmd_shift('v')),
                (AddBookmark, Binding::cmd('d')),
                (ShowBookmarks, Binding::cmd_shift('b')),
                (Find, Binding::cmd('f')),
                (FindNext, Binding::cmd('g')),
                (FindPrevious, Binding::cmd_shift('g')),
                (ZoomIn, Binding::cmd('+')),
                (ZoomOut, Binding::cmd('-')),
                (ZoomReset, Binding::cmd('0')),
                (Print, Binding::cmd('p')),
                (DeveloperTools, Binding::cmd_opt('i')),
                (PictureInPicture, Binding::cmd_opt('p')),
                (ToggleAssistant, Binding::cmd_shift('a')),
                (Home, Binding::cmd_shift('h')),
                (NewBoost, Binding::cmd_opt('b')),
                (OpenSettings, Binding::cmd(',')),
                (
                    GlobalShowOnyx,
                    Binding {
                        ctrl: true,
                        ..Binding::cmd('o')
                    },
                ),
                (
                    GlobalNewTab,
                    Binding {
                        ctrl: true,
                        ..Binding::cmd('t')
                    },
                ),
            ],
        }
    }

    pub fn bindings(&self) -> &[(Action, Binding)] {
        &self.bindings
    }

    /// Rebinds `action`, replacing its current binding.
    pub fn bind(&mut self, action: Action, b: Binding) {
        match self.bindings.iter_mut().find(|(a, _)| *a == action) {
            Some(slot) => slot.1 = b,
            None => self.bindings.push((action, b)),
        }
    }

    /// Pairs of actions sharing one binding, in registry order.
    pub fn conflicts(&self) -> Vec<(Action, Action)> {
        let mut out = Vec::new();
        for (i, (a, ba)) in self.bindings.iter().enumerate() {
            for (b, bb) in &self.bindings[i + 1..] {
                if ba == bb && ba.key != '\0' {
                    out.push((*a, *b));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_no_conflicts() {
        assert!(Registry::defaults().conflicts().is_empty());
    }

    #[test]
    fn defaults_cover_tab_actions() {
        use Action::*;
        let r = Registry::defaults();
        let bound = |a| r.bindings().iter().any(|(b, _)| *b == a);
        for a in [
            NewTab,
            CloseTab,
            ReopenClosed,
            Undo,
            Redo,
            ToggleSidebar,
            SwitcherNext,
            SwitcherPrevious,
            NextSpace,
            PreviousSpace,
            MoveSpaceLeft,
            MoveSpaceRight,
            NewSpace,
            NewPrivateWindow,
            ToggleLibrary,
            ShowDownloads,
            ShowHistory,
            SplitGrid,
            SplitVertical,
            SplitHorizontal,
            Unsplit,
            NewEmptySplit,
            ToggleCompact,
            ExpandPeek,
            ClearBrowsingData,
            OpenFile,
            ToggleMuteTab,
            NewWindow,
            NewUnsyncedWindow,
            PromoteLittleWindow,
        ] {
            assert!(bound(a), "{a:?} has no default binding");
        }
        assert!(r.conflicts().is_empty());
    }

    #[test]
    fn new_keys_are_free_and_unbound_actions_do_not_conflict() {
        let r = Registry::defaults();
        let key = |a| r.bindings().iter().find(|(x, _)| *x == a).unwrap().1;
        assert_eq!(key(Action::OpenFile), Binding::cmd('o'));
        assert_ne!(key(Action::ExpandPeek), key(Action::OpenFile));
        assert_eq!(key(Action::ToggleMuteTab), Binding::ctrl('m'));
        assert_eq!(
            key(Action::ClearBrowsingData),
            Binding::cmd_shift(DELETE_KEY)
        );
        assert_eq!(key(Action::SpaceSettings), NO_KEY);
        assert!(r.conflicts().is_empty());
    }

    #[test]
    fn split_horizontal_avoids_hide_others() {
        let hide_others = Binding::cmd_opt('h');
        assert!(
            Registry::defaults()
                .bindings()
                .iter()
                .all(|(_, b)| *b != hide_others)
        );
    }

    #[test]
    fn little_window_has_no_default_key() {
        let r = Registry::defaults();
        assert!(
            !r.bindings()
                .iter()
                .any(|(a, _)| *a == Action::NewLittleWindow)
        );
    }

    #[test]
    fn duplicate_binding_is_reported() {
        let mut r = Registry::defaults();
        r.bind(Action::Back, Binding::cmd('l'));
        assert!(
            r.conflicts()
                .contains(&(Action::FocusAddress, Action::Back))
        );
    }

    const OPT: Mods = Mods {
        cmd: false,
        opt: true,
        ctrl: false,
        shift: false,
    };

    #[test]
    fn digit_key_codes_match_spike() {
        assert_eq!(digit_for_key_code(18), Some(1));
        assert_eq!(digit_for_key_code(25), Some(9));
        assert_eq!(digit_for_key_code(29), None);
        assert_eq!(digit_for_key_code(0), None);
    }

    #[test]
    fn option_digit_selects_space_by_key_code() {
        assert_eq!(space_index(19, OPT, SpaceModifier::Option, 3), Some(1));
    }

    #[test]
    fn out_of_range_digit_passes_through() {
        assert_eq!(space_index(25, OPT, SpaceModifier::Option, 3), None);
    }

    #[test]
    fn extra_modifiers_do_not_match() {
        for m in [
            Mods { shift: true, ..OPT },
            Mods { cmd: true, ..OPT },
            Mods { ctrl: true, ..OPT },
        ] {
            assert_eq!(space_index(18, m, SpaceModifier::Option, 3), None);
        }
    }

    #[test]
    fn control_mode_ignores_option() {
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(space_index(19, OPT, SpaceModifier::Control, 3), None);
        assert_eq!(space_index(19, ctrl, SpaceModifier::Control, 3), Some(1));
    }

    #[test]
    fn tab_keys_have_defaults_and_do_not_conflict() {
        let r = Registry::defaults();
        assert!(r.conflicts().is_empty(), "{:?}", r.conflicts());
        let key = |a| r.bindings().iter().find(|(x, _)| *x == a).unwrap().1;
        assert_eq!(key(Action::GoToTab1), Binding::cmd('1'));
        assert_eq!(key(Action::GoToLastTab), Binding::cmd('9'));
        assert_eq!(key(Action::StopLoading), Binding::cmd('.'));
        assert_eq!(GO_TO_TAB.len(), 8);
    }

    #[test]
    fn a_key_press_matches_only_its_binding() {
        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };
        // Cmd+2 by key code, whatever the layout types.
        assert!(matches(&Binding::cmd('2'), 19, "\u{e9}", cmd));
        assert!(!matches(&Binding::cmd('2'), 18, "1", cmd));
        // A letter by its character; extra or missing modifiers never match.
        assert!(matches(&Binding::cmd('d'), 2, "D", cmd));
        assert!(!matches(&Binding::cmd('d'), 2, "d", Mods::default()));
        let shifted = Mods { shift: true, ..cmd };
        assert!(!matches(&Binding::cmd('d'), 2, "d", shifted));
        assert!(matches(&Binding::cmd_shift(']'), 30, "]", shifted));
        assert!(!matches(
            &Binding {
                key: '\0',
                ..Binding::cmd('x')
            },
            0,
            "",
            cmd
        ));
    }

    #[test]
    fn space_and_profile_keys_have_defaults_and_do_not_conflict() {
        let r = Registry::defaults();
        assert!(r.conflicts().is_empty(), "{:?}", r.conflicts());
        let key = |a| r.bindings().iter().find(|(x, _)| *x == a).unwrap().1;
        for (i, a) in GO_TO_SPACE.iter().enumerate() {
            let k = char::from_digit(i as u32 + 1, 10).unwrap();
            assert_eq!(key(*a), Binding::ctrl(k));
        }
        assert_eq!(key(Action::SwitchProfile), Binding::ctrl('p'));
        // Ctrl+3 is the third space by key code, whatever the layout types.
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert!(matches(&key(Action::GoToSpace3), 20, "\u{e9}", ctrl));
        assert!(!matches(
            &key(Action::GoToSpace3),
            20,
            "3",
            Mods { cmd: true, ..ctrl }
        ));
        // Next and previous space keep their existing keys.
        assert_eq!(key(Action::NextSpace), Binding::cmd_opt(RIGHT_ARROW));
        assert_eq!(key(Action::PreviousSpace), Binding::cmd_opt(LEFT_ARROW));
    }

    #[test]
    fn switcher_defaults_do_not_conflict() {
        let r = Registry::defaults();
        assert!(r.conflicts().is_empty());
        assert!(
            r.bindings()
                .iter()
                .any(|(a, b)| *a == Action::SwitcherPrevious && b.ctrl && b.shift && b.key == '\t')
        );
    }
}
