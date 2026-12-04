//! When picture-in-picture starts and stops by itself. Pure policy: the app does the entering
//! and leaving.
//!
//! The host lists below were written for Onyx. Nook's `SidebarPiPController.allowsAutomatic`
//! source was not in this checkout, so they are the same kind of list (video sites welcome,
//! calls, banking and sign-in never), not a copy.

use std::collections::HashSet;

use url::Url;
use uuid::Uuid;

/// Video sites where picture-in-picture on tab switch is welcome.
const ALLOWED: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "twitch.tv",
    "vimeo.com",
    "netflix.com",
    "primevideo.com",
    "disneyplus.com",
    "hulu.com",
    "dailymotion.com",
    "max.com",
    "peacocktv.com",
    "tv.apple.com",
];

/// Never automatic: calls, banking and payments, sign-in pages.
const DENIED: &[&str] = &[
    "meet.google.com",
    "zoom.us",
    "teams.microsoft.com",
    "teams.live.com",
    "whereby.com",
    "webex.com",
    "discord.com",
    "chase.com",
    "bankofamerica.com",
    "wellsfargo.com",
    "citi.com",
    "paypal.com",
    "accounts.google.com",
    "login.microsoftonline.com",
    "appleid.apple.com",
    "login.live.com",
];

fn on(host: &str, list: &[&str]) -> bool {
    list.iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// Whether a video on `url` may enter picture-in-picture without being asked.
pub fn allows_automatic(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    on(&host, ALLOWED)
        && !on(&host, DENIED)
        && !url.path().contains("/login")
        && !url.path().contains("/signin")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipState {
    Inline,
    Floating,
    Docked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipAction {
    None,
    Enter,
    Exit,
}

/// Remembers which tabs entered by themselves, so returning to them leaves again.
#[derive(Debug, Default)]
pub struct PipPolicy {
    auto: HashSet<Uuid>,
}

impl PipPolicy {
    /// The user switched away from `tab`. Enter only when the setting is on, a video is
    /// playing inline, and the site allows it.
    pub fn on_tab_hidden(
        &mut self,
        tab: Uuid,
        state: PipState,
        auto_enabled: bool,
        playing: bool,
        url: &Url,
    ) -> PipAction {
        if auto_enabled && playing && state == PipState::Inline && allows_automatic(url) {
            self.auto.insert(tab);
            PipAction::Enter
        } else {
            PipAction::None
        }
    }

    /// The user came back to `tab`: leave PiP if it was entered automatically.
    pub fn on_tab_shown(&mut self, tab: Uuid, state: PipState) -> PipAction {
        if self.auto.remove(&tab) && state != PipState::Inline {
            PipAction::Exit
        } else {
            PipAction::None
        }
    }

    pub fn on_tab_closed(&mut self, tab: Uuid, state: PipState) -> PipAction {
        self.leave(tab, state)
    }

    /// The tab went to another page.
    pub fn on_navigation(&mut self, tab: Uuid, state: PipState) -> PipAction {
        self.leave(tab, state)
    }

    /// The tab is being put to sleep.
    pub fn on_sleep(&mut self, tab: Uuid, state: PipState) -> PipAction {
        self.leave(tab, state)
    }

    fn leave(&mut self, tab: Uuid, state: PipState) -> PipAction {
        self.auto.remove(&tab);
        if state == PipState::Inline {
            PipAction::None
        } else {
            PipAction::Exit
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn pip_policy_exits_on_close_navigation_and_sleep() {
        for f in [
            PipPolicy::on_tab_closed,
            PipPolicy::on_navigation,
            PipPolicy::on_sleep,
        ] {
            let mut p = PipPolicy::default();
            let t = Uuid::new_v4();
            assert_eq!(f(&mut p, t, PipState::Floating), PipAction::Exit);
            assert_eq!(f(&mut p, t, PipState::Docked), PipAction::Exit);
            assert_eq!(f(&mut p, t, PipState::Inline), PipAction::None);
        }
    }

    #[test]
    fn pip_never_automatic_on_denied_hosts() {
        for s in [
            "https://meet.google.com/abc",
            "https://zoom.us/j/1",
            "https://www.chase.com/",
            "https://accounts.google.com/signin",
            "https://login.microsoftonline.com/",
            "file:///movie.mp4",
            "https://example.com/video",
        ] {
            assert!(!allows_automatic(&u(s)), "{s}");
        }
        assert!(!allows_automatic(&u("https://www.youtube.com/login")));
    }

    #[test]
    fn pip_enter_only_when_auto_enabled_and_allowed_host() {
        let yt = u("https://www.youtube.com/watch?v=abc");
        let t = Uuid::new_v4();
        let mut p = PipPolicy::default();
        assert_eq!(
            p.on_tab_hidden(t, PipState::Inline, true, true, &yt),
            PipAction::Enter
        );
        assert_eq!(
            p.on_tab_hidden(t, PipState::Inline, false, true, &yt),
            PipAction::None
        );
        assert_eq!(
            p.on_tab_hidden(t, PipState::Inline, true, false, &yt),
            PipAction::None
        );
        assert_eq!(
            p.on_tab_hidden(t, PipState::Floating, true, true, &yt),
            PipAction::None
        );
        assert_eq!(
            p.on_tab_hidden(
                t,
                PipState::Inline,
                true,
                true,
                &u("https://meet.google.com/x")
            ),
            PipAction::None
        );
    }

    #[test]
    fn auto_pip_exits_on_return_only_when_automatic() {
        let yt = u("https://www.youtube.com/watch?v=abc");
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut p = PipPolicy::default();
        p.on_tab_hidden(a, PipState::Inline, true, true, &yt);
        assert_eq!(p.on_tab_shown(a, PipState::Floating), PipAction::Exit);
        assert_eq!(p.on_tab_shown(a, PipState::Floating), PipAction::None);
        // A PiP the user started is theirs: coming back does not close it.
        assert_eq!(p.on_tab_shown(b, PipState::Floating), PipAction::None);
    }
}
