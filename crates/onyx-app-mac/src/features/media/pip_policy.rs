//! Picture-in-picture bookkeeping for a window: which tabs are in PiP, and what to do when the
//! user switches tabs or a tab closes, navigates or sleeps. The decisions are `onyx-downloads`'
//! `PipPolicy`; this adds knowing the state, so the app can ask for exits without guessing.

use std::collections::HashSet;

use onyx_downloads::pip::{PipAction, PipPolicy, PipState};
use url::Url;
use uuid::Uuid;

#[derive(Default)]
pub struct PipHub {
    policy: PipPolicy,
    in_pip: HashSet<Uuid>,
}

impl PipHub {
    pub fn state(&self, tab: Uuid) -> PipState {
        if self.in_pip.contains(&tab) {
            PipState::Floating
        } else {
            PipState::Inline
        }
    }

    /// The window's page for `tab` is now in PiP (or not).
    pub fn set_in_pip(&mut self, tab: Uuid, on: bool) {
        if on {
            self.in_pip.insert(tab);
        } else {
            self.in_pip.remove(&tab);
        }
    }

    pub fn hidden(&mut self, tab: Uuid, auto: bool, playing: bool, url: &Url) -> PipAction {
        let state = self.state(tab);
        self.policy.on_tab_hidden(tab, state, auto, playing, url)
    }

    pub fn shown(&mut self, tab: Uuid) -> PipAction {
        let state = self.state(tab);
        self.policy.on_tab_shown(tab, state)
    }

    #[allow(dead_code, reason = "no tab-close hook yet: closing the web view ends its PiP")]
    pub fn closed(&mut self, tab: Uuid) -> PipAction {
        let state = self.state(tab);
        let a = self.policy.on_tab_closed(tab, state);
        self.in_pip.remove(&tab);
        a
    }

    pub fn navigated(&mut self, tab: Uuid) -> PipAction {
        let state = self.state(tab);
        let a = self.policy.on_navigation(tab, state);
        self.in_pip.remove(&tab);
        a
    }

    #[allow(dead_code, reason = "a sleeping tab drops its web view, which ends its PiP")]
    pub fn slept(&mut self, tab: Uuid) -> PipAction {
        let state = self.state(tab);
        let a = self.policy.on_sleep(tab, state);
        self.in_pip.remove(&tab);
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yt() -> Url {
        Url::parse("https://www.youtube.com/watch?v=abc").unwrap()
    }

    #[test]
    fn auto_pip_enters_only_when_enabled_playing_and_allowed() {
        let mut h = PipHub::default();
        let t = Uuid::new_v4();
        assert_eq!(h.hidden(t, true, true, &yt()), PipAction::Enter);
        assert_eq!(h.hidden(t, false, true, &yt()), PipAction::None);
        assert_eq!(h.hidden(t, true, false, &yt()), PipAction::None);
        let bank = Url::parse("https://www.chase.com/").unwrap();
        assert_eq!(h.hidden(t, true, true, &bank), PipAction::None);
    }

    #[test]
    fn auto_pip_exits_on_return() {
        let mut h = PipHub::default();
        let t = Uuid::new_v4();
        assert_eq!(h.hidden(t, true, true, &yt()), PipAction::Enter);
        h.set_in_pip(t, true);
        assert_eq!(h.shown(t), PipAction::Exit);
        h.set_in_pip(t, false);
        assert_eq!(h.shown(t), PipAction::None);
    }

    #[test]
    fn a_pip_the_user_started_stays_when_they_return() {
        let mut h = PipHub::default();
        let t = Uuid::new_v4();
        h.set_in_pip(t, true);
        assert_eq!(h.shown(t), PipAction::None);
    }

    #[test]
    fn pip_exits_on_close_sleep_and_navigation() {
        for f in [PipHub::closed, PipHub::slept, PipHub::navigated] {
            let mut h = PipHub::default();
            let t = Uuid::new_v4();
            assert_eq!(f(&mut h, t), PipAction::None, "not in PiP: nothing to do");
            h.set_in_pip(t, true);
            assert_eq!(f(&mut h, t), PipAction::Exit);
            assert_eq!(h.state(t), PipState::Inline);
        }
    }
}
