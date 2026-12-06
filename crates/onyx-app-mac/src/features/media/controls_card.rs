//! The media-controls cards' model: what each shows, which tabs have one, and what the
//! buttons run. Pure; the views are in `cards.rs`.

use std::collections::HashMap;

use onyx_downloads::media::{MediaState, scripts};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    PlayPause,
    Previous,
    Next,
    Mute,
}

/// The page script a button runs.
pub fn script(b: Button) -> &'static str {
    match b {
        Button::PlayPause => scripts::PLAY_PAUSE,
        Button::Previous => scripts::PREVIOUS,
        Button::Next => scripts::NEXT,
        Button::Mute => scripts::TOGGLE_MUTE,
    }
}

pub fn play_label(playing: bool) -> &'static str {
    if playing { "Pause" } else { "Play" }
}

pub fn mute_label(muted: bool) -> &'static str {
    if muted { "Unmute" } else { "Mute" }
}

/// The card shows only with the setting on and a tab that has media.
pub fn card_visible(controls_on: bool, active: Option<&MediaState>) -> bool {
    controls_on && active.is_some()
}

/// What the card knows: the last state of each media tab, and which to ask next.
#[derive(Default)]
pub struct Tracker {
    known: HashMap<Uuid, MediaState>,
    /// Least to most recently active.
    recency: Vec<Uuid>,
    polls: usize,
}

impl Tracker {
    /// A poll's answer for `tab`: `None` means the tab has no media (any more).
    pub fn update(&mut self, tab: Uuid, state: Option<MediaState>) {
        self.recency.retain(|t| *t != tab);
        match state {
            Some(s) => {
                // The newest activity goes last; a tab that is playing counts as the freshest.
                self.recency.push(tab);
                self.known.insert(tab, s);
            }
            None => {
                self.known.remove(&tab);
            }
        }
    }

    /// Every tab with a card now, most recently active first (a playing tab leads).
    pub fn all(&self, media_tabs: &[Uuid]) -> Vec<&MediaState> {
        let mut v: Vec<&MediaState> = self
            .recency
            .iter()
            .rev()
            .filter(|t| media_tabs.contains(t))
            .filter_map(|t| self.known.get(t))
            .collect();
        v.sort_by_key(|s| !s.playing);
        v
    }

    /// Whether `tab` has a known state (it showed media at the last look).
    pub fn knows(&self, tab: Uuid) -> bool {
        self.known.contains_key(&tab)
    }

    /// The tab's last state.
    pub fn state(&self, tab: Uuid) -> Option<&MediaState> {
        self.known.get(&tab)
    }

    /// The tabs to ask now: all `media_tabs`, at most `cap` of them, the ones asked longest ago
    /// first. Forgets tabs that left `media_tabs`.
    pub fn tabs_to_poll(&mut self, media_tabs: &[Uuid], cap: usize) -> Vec<Uuid> {
        self.known.retain(|t, _| media_tabs.contains(t));
        self.recency.retain(|t| media_tabs.contains(t));
        self.polls += 1;
        let n = media_tabs.len();
        (0..n.min(cap))
            .map(|i| media_tabs[(self.polls + i) % n])
            .collect()
    }
}

/// What a button press runs against a tab's page.
pub trait Runner {
    fn run(&self, tab: Uuid, script: &str);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(tab: Uuid, playing: bool) -> MediaState {
        MediaState {
            artist: String::new(),
            time: 0.0,
            duration: 0.0,
            mic: None,
            camera: None,
            title: "Song".into(),
            host: "youtube.com".into(),
            playing,
            muted: false,
            can_next: true,
            can_prev: true,
            tab,
        }
    }

    #[test]
    fn card_hidden_when_no_media_tab() {
        assert!(!card_visible(true, None));
        assert!(card_visible(true, Some(&st(Uuid::new_v4(), false))));
    }

    #[test]
    fn card_hidden_when_setting_off() {
        assert!(!card_visible(false, Some(&st(Uuid::new_v4(), true))));
    }

    #[test]
    fn every_media_tab_gets_polled_and_closed_tabs_are_forgotten() {
        let mut t = Tracker::default();
        assert!(t.tabs_to_poll(&[], 6).is_empty());
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        t.update(a, Some(st(a, true)));
        t.update(b, Some(st(b, false)));
        let mut polled = t.tabs_to_poll(&[a, b, c], 6);
        polled.sort();
        let mut want = vec![a, b, c];
        want.sort();
        assert_eq!(polled, want, "each candidate once");
        // The cap keeps a crowd of tabs from costing a poll each.
        assert_eq!(t.tabs_to_poll(&[a, b, c], 2).len(), 2);
        // A tab that closed is dropped from what is known.
        t.tabs_to_poll(&[b], 6);
        assert!(!t.knows(a) && t.knows(b));
    }

    #[test]
    fn one_card_per_media_tab_playing_first() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut t = Tracker::default();
        t.update(a, Some(st(a, false)));
        t.update(b, Some(st(b, true)));
        t.update(c, Some(st(c, false)));
        let order: Vec<Uuid> = t.all(&[a, b, c]).iter().map(|s| s.tab).collect();
        assert_eq!(order, vec![b, c, a], "playing first, then newest");
        assert_eq!(t.all(&[a]).len(), 1, "tabs no longer open have no card");
    }

    #[test]
    fn card_labels_toggle_with_state() {
        assert_eq!(play_label(true), "Pause");
        assert_eq!(play_label(false), "Play");
        assert_eq!(mute_label(true), "Unmute");
        assert_eq!(mute_label(false), "Mute");
    }

    #[test]
    fn a_tab_with_no_media_leaves_the_card() {
        let a = Uuid::new_v4();
        let mut t = Tracker::default();
        t.update(a, Some(st(a, true)));
        t.update(a, None);
        assert!(t.all(&[a]).is_empty());
    }
}
