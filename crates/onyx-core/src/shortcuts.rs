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
    PreviousSpace,
    ShowMemoryHungry,
    NewSpace,
    NewPrivateWindow,
    /// Opens or closes the Library overlay.
    ToggleLibrary,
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
}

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
                (PreviousSpace, Binding::cmd_opt(LEFT_ARROW)),
                (
                    NewSpace,
                    Binding {
                        shift: true,
                        ..Binding::cmd_opt('n')
                    },
                ),
                (NewPrivateWindow, Binding::cmd_shift('n')),
                (ToggleLibrary, Binding::cmd_shift('l')),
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
                (Unsplit, Binding::cmd_opt('u')),
                (NewEmptySplit, Binding::cmd_shift('8')),
                (ToggleCompact, Binding::cmd('s')),
                (ExpandPeek, Binding::cmd('o')),
                (NewWindow, Binding::cmd('n')),
                (NewUnsyncedWindow, Binding::cmd_opt('n')),
                (PromoteLittleWindow, Binding::cmd_shift('p')),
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
                if ba == bb {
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
            NewSpace,
            NewPrivateWindow,
            ToggleLibrary,
            SplitGrid,
            SplitVertical,
            SplitHorizontal,
            Unsplit,
            NewEmptySplit,
            ToggleCompact,
            ExpandPeek,
            NewWindow,
            NewUnsyncedWindow,
            PromoteLittleWindow,
        ] {
            assert!(bound(a), "{a:?} has no default binding");
        }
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
