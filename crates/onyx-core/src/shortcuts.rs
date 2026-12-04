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
}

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

    pub const fn cmd_opt(key: char) -> Self {
        Binding {
            opt: true,
            ..Binding::cmd(key)
        }
    }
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
        for a in [NewTab, CloseTab, ReopenClosed, Undo, Redo, ToggleSidebar] {
            assert!(bound(a), "{a:?} has no default binding");
        }
        assert!(r.conflicts().is_empty());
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
}
