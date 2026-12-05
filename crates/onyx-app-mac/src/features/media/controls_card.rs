//! The media-controls card: what it shows, which tab it follows, what its buttons run, and
//! the card itself. The model is pure; the view at the bottom is AppKit.

use std::collections::HashMap;

use onyx_downloads::media::{MediaState, pick_active, scripts};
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

    /// The tab the card follows, among `media_tabs` (tabs on media hosts that are still open).
    pub fn active(&self, media_tabs: &[Uuid]) -> Option<&MediaState> {
        let candidates: Vec<MediaState> = self
            .recency
            .iter()
            .filter(|t| media_tabs.contains(t))
            .filter_map(|t| self.known.get(t).cloned())
            .collect();
        let tab = pick_active(&candidates)?;
        self.known.get(&tab)
    }

    /// The one tab to ask now. Normally the active one; every third time another media tab,
    /// round-robin, so a second tab that starts playing is noticed. `None` when no media host
    /// is open: nothing to poll.
    pub fn next_to_poll(&mut self, media_tabs: &[Uuid]) -> Option<Uuid> {
        self.known.retain(|t, _| media_tabs.contains(t));
        self.recency.retain(|t| media_tabs.contains(t));
        if media_tabs.is_empty() {
            return None;
        }
        let active = self.active(media_tabs).map(|s| s.tab);
        self.polls += 1;
        let others: Vec<Uuid> = media_tabs.iter().copied().filter(|t| Some(*t) != active).collect();
        match active {
            Some(a) if !self.polls.is_multiple_of(3) || others.is_empty() => Some(a),
            Some(_) => Some(others[(self.polls / 3) % others.len()]),
            // Nothing known yet: look at each media tab in turn.
            None => media_tabs.get(self.polls % media_tabs.len()).copied(),
        }
    }
}

/// What a button press does: the script and the tab it goes to.
pub trait Runner {
    fn run(&self, tab: Uuid, script: &str);
}

/// Runs `b` against the active tab. Returns whether a tab was there.
pub fn press(tracker: &Tracker, media_tabs: &[Uuid], b: Button, runner: &dyn Runner) -> bool {
    match tracker.active(media_tabs) {
        Some(s) => {
            runner.run(s.tab, script(b));
            true
        }
        None => false,
    }
}

// MARK: - The card

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityPostNotification, NSAccessibilityValueChangedNotification,
    NSBox, NSBoxType, NSButton, NSImage, NSLayoutAttribute, NSStackView, NSTextField,
    NSTitlePosition, NSUserInterfaceLayoutOrientation,
};
use objc2_foundation::{NSEdgeInsets, NSString};

use crate::features::boosts::fn_target::FnTarget;

/// What a card button or the card itself asks of its window.
pub struct Card {
    pub view: Retained<NSBox>,
    title: Retained<NSTextField>,
    host: Retained<NSTextField>,
    play: Retained<NSButton>,
    prev: Retained<NSButton>,
    next: Retained<NSButton>,
    mute: Retained<NSButton>,
    last_title: std::cell::RefCell<String>,
}

fn symbol_button(
    mtm: MainThreadMarker,
    target: &FnTarget,
    symbol: &str,
    label: &str,
    f: impl Fn() + 'static,
) -> Retained<NSButton> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(symbol),
        Some(&NSString::from_str(label)),
    );
    // SAFETY: a plain push button; the target is bound below.
    let b = unsafe {
        match &image {
            Some(i) => NSButton::buttonWithImage_target_action(i, None, None, mtm),
            None => NSButton::buttonWithTitle_target_action(&NSString::from_str(label), None, None, mtm),
        }
    };
    b.setBordered(false);
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b.setToolTip(Some(&NSString::from_str(label)));
    target.bind(&b, move |_| f());
    b
}

impl Card {
    /// A hidden card. `press` and `go` run on the buttons.
    pub fn new(
        mtm: MainThreadMarker,
        target: &FnTarget,
        press: impl Fn(Button) + Clone + 'static,
        go: impl Fn() + 'static,
    ) -> Card {
        let title = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        title.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
        title.setAccessibilityLabel(Some(&NSString::from_str("Now playing")));
        let host = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        // Looks like the sidebar's other surfaces: ink tones, a glass fill, 12 pt corners.
        let ink = |t| crate::features::window::look::color(t);
        use crate::features::window::theme_look::Tone;
        title.setFont(Some(&objc2_app_kit::NSFont::systemFontOfSize_weight(13.0, unsafe {
            objc2_app_kit::NSFontWeightMedium
        })));
        title.setTextColor(Some(&ink(Tone::Ink)));
        host.setFont(Some(&objc2_app_kit::NSFont::systemFontOfSize(11.0)));
        host.setTextColor(Some(&ink(Tone::Ink3)));
        // Long titles truncate instead of widening the card.
        for t in [&title, &host] {
            t.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            t.setContentCompressionResistancePriority_forOrientation(
                1.0,
                objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
            );
        }
        let mk = |sym: &str, label: &str, b: Button| {
            let press = press.clone();
            symbol_button(mtm, target, sym, label, move || press(b))
        };
        let prev = mk("backward.fill", "Previous track", Button::Previous);
        let play = mk("play.fill", "Play", Button::PlayPause);
        let next = mk("forward.fill", "Next track", Button::Next);
        let mute = mk("speaker.slash.fill", "Mute", Button::Mute);
        // SAFETY: a plain push button; the target is bound below.
        let goto = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Go to tab"), None, None, mtm) };
        goto.setAccessibilityLabel(Some(&NSString::from_str("Go to tab")));
        goto.setControlSize(objc2_app_kit::NSControlSize::Small);
        target.bind(&goto, move |_| go());
        for b in [&prev, &play, &next, &mute] {
            b.setContentTintColor(Some(&crate::features::window::look::color(
                crate::features::window::theme_look::Tone::Ink2,
            )));
        }
        let controls = NSStackView::new(mtm);
        controls.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        controls.setSpacing(12.0);
        for b in [&prev, &play, &next, &mute, &goto] {
            controls.addArrangedSubview(b);
        }
        // In a narrow sidebar "Go to tab" drops out before the card widens the sidebar.
        controls.setClippingResistancePriority_forOrientation(
            250.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        controls.setVisibilityPriority_forView(500.0, &goto);
        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(NSLayoutAttribute::Leading);
        stack.setSpacing(2.0);
        stack.setEdgeInsets(NSEdgeInsets { top: 10.0, left: 12.0, bottom: 10.0, right: 12.0 });
        stack.addArrangedSubview(&title);
        stack.addArrangedSubview(&host);
        stack.addArrangedSubview(&controls);
        stack.setCustomSpacing_afterView(8.0, &host);
        let bx = NSBox::new(mtm);
        bx.setBoxType(NSBoxType::Custom);
        bx.setTitlePosition(NSTitlePosition::NoTitle);
        bx.setCornerRadius(12.0);
        bx.setBorderWidth(0.0);
        bx.setFillColor(&ink(Tone::Glass));
        bx.setContentView(Some(&stack));
        bx.setAccessibilityLabel(Some(&NSString::from_str("Media controls")));
        bx.setHidden(true);
        Card {
            view: bx,
            title,
            host,
            play,
            prev,
            next,
            mute,
            last_title: Default::default(),
        }
    }

    /// The mute button's label while the card is showing ("Mute" or "Unmute"), for the self-test.
    pub fn shown_mute_label(&self) -> Option<String> {
        (!self.view.isHidden()).then(|| self.mute.accessibilityLabel().map(|l| l.to_string()).unwrap_or_default())
    }

    /// Shows `state` (or hides the card when there is none or the setting is off).
    pub fn show(&self, controls_on: bool, state: Option<&MediaState>) {
        let visible = card_visible(controls_on, state);
        self.view.setHidden(!visible);
        let Some(s) = state.filter(|_| visible) else { return };
        self.title.setStringValue(&NSString::from_str(&s.title));
        self.host.setStringValue(&NSString::from_str(&s.host));
        let (pl, mu) = (play_label(s.playing), mute_label(s.muted));
        for (b, label, sym) in [
            (&self.play, pl, if s.playing { "pause.fill" } else { "play.fill" }),
            (&self.mute, mu, if s.muted { "speaker.wave.2.fill" } else { "speaker.slash.fill" }),
        ] {
            b.setAccessibilityLabel(Some(&NSString::from_str(label)));
            b.setToolTip(Some(&NSString::from_str(label)));
            b.setImage(
                NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &NSString::from_str(sym),
                    Some(&NSString::from_str(label)),
                )
                .as_deref(),
            );
        }
        self.prev.setEnabled(s.can_prev);
        self.next.setEnabled(s.can_next);
        // SAFETY: a plain string as the accessibility value of a label.
        unsafe { self.title.setAccessibilityValue(Some(&NSString::from_str(&s.title))) };
        // The title is a live region: tell VoiceOver when it changes.
        if *self.last_title.borrow() != s.title {
            *self.last_title.borrow_mut() = s.title.clone();
            // SAFETY: posting an accessibility notification for a live view, on the main thread.
            unsafe { NSAccessibilityPostNotification(&self.title, NSAccessibilityValueChangedNotification) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn st(tab: Uuid, playing: bool) -> MediaState {
        MediaState {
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

    struct Fake(RefCell<Vec<(Uuid, String)>>);
    impl Runner for Fake {
        fn run(&self, tab: Uuid, script: &str) {
            self.0.borrow_mut().push((tab, script.to_string()));
        }
    }

    #[test]
    fn card_buttons_run_the_right_scripts_on_the_active_tab() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut t = Tracker::default();
        t.update(a, Some(st(a, false)));
        t.update(b, Some(st(b, true)));
        let f = Fake(RefCell::default());
        for (button, want) in [
            (Button::PlayPause, scripts::PLAY_PAUSE),
            (Button::Previous, scripts::PREVIOUS),
            (Button::Next, scripts::NEXT),
            (Button::Mute, scripts::TOGGLE_MUTE),
        ] {
            assert!(press(&t, &[a, b], button, &f));
            let (tab, script) = f.0.borrow().last().cloned().unwrap();
            assert_eq!(tab, b, "the playing tab");
            assert_eq!(script, want);
        }
        assert!(!press(&Tracker::default(), &[a], Button::Next, &f));
    }

    #[test]
    fn polling_runs_only_while_card_visible_and_only_on_active_candidate() {
        let mut t = Tracker::default();
        // No media host open: nothing is polled.
        assert_eq!(t.next_to_poll(&[]), None);
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        t.update(a, Some(st(a, true)));
        t.update(b, Some(st(b, false)));
        let polled: Vec<Uuid> = (0..6).filter_map(|_| t.next_to_poll(&[a, b])).collect();
        assert_eq!(polled.len(), 6, "exactly one tab per poll");
        // Mostly the active one; the other is checked now and then.
        assert_eq!(polled.iter().filter(|x| **x == a).count(), 4);
        assert_eq!(polled.iter().filter(|x| **x == b).count(), 2);
        // A tab that closed is dropped from what is known.
        assert_eq!(t.next_to_poll(&[b]), Some(b));
        assert!(t.active(&[b]).is_some_and(|s| s.tab == b));
    }

    #[test]
    fn nothing_known_yet_asks_each_media_tab_in_turn() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut t = Tracker::default();
        let first: Vec<Uuid> = (0..4).filter_map(|_| t.next_to_poll(&[a, b])).collect();
        assert!(first.contains(&a) && first.contains(&b));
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
        assert!(t.active(&[a]).is_none());
    }
}
