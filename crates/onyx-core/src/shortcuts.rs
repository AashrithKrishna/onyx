//! Keyboard shortcut registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    FocusAddress,
    Back,
    Forward,
    Reload,
    NewTab,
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
                (NewTab, Binding::cmd('t')), // no-op in step 1
                (CloseWindow, Binding::cmd('w')),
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
    fn duplicate_binding_is_reported() {
        let mut r = Registry::defaults();
        r.bind(Action::Back, Binding::cmd('l'));
        assert!(
            r.conflicts()
                .contains(&(Action::FocusAddress, Action::Back))
        );
    }
}
