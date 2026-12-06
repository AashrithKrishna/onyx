//! The media-controls cards: one per tab that has media, stacked in the sidebar. Each shows the
//! title, artist and site, a seek bar with the time, and buttons for previous / play / next,
//! mute, microphone and camera mute (while the page captures), picture in picture, close and
//! "Go to tab".

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityPostNotification, NSAccessibilityValueChangedNotification,
    NSBox, NSBoxType, NSButton, NSImage, NSLayoutAttribute, NSSlider, NSStackView, NSTextField,
    NSTitlePosition, NSUserInterfaceLayoutOrientation,
};
use objc2_foundation::{NSEdgeInsets, NSString};
use onyx_downloads::media::{MediaState, clock};
use uuid::Uuid;

use super::controls_card::{card_visible, mute_label, play_label};
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;

/// What a card control asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    PlayPause,
    Previous,
    Next,
    Mute,
    Mic,
    Camera,
    Pip,
    Close,
    GoToTab,
    /// A seek to this fraction of the length (0 to 1).
    Seek(f64),
}

pub fn mic_label(muted: bool) -> &'static str {
    if muted { "Unmute microphone" } else { "Mute microphone" }
}

pub fn camera_label(muted: bool) -> &'static str {
    if muted { "Turn camera on" } else { "Turn camera off" }
}

/// The second line: artist and site.
pub fn subtitle(artist: &str, host: &str) -> String {
    match (artist.is_empty(), host.is_empty()) {
        (false, false) => format!("{artist} \u{b7} {host}"),
        (false, true) => artist.to_string(),
        _ => host.to_string(),
    }
}

/// "1:05 / 4:05", or just the position when the length is unknown.
pub fn time_text(time: f64, duration: f64) -> String {
    if duration > 0.0 {
        format!("{} / {}", clock(time), clock(duration))
    } else {
        clock(time)
    }
}

pub struct Card {
    pub view: Retained<NSBox>,
    pub tab: Uuid,
    title: Retained<NSTextField>,
    sub: Retained<NSTextField>,
    seek: Retained<NSSlider>,
    seek_row: Retained<NSStackView>,
    time: Retained<NSTextField>,
    play: Retained<NSButton>,
    prev: Retained<NSButton>,
    next: Retained<NSButton>,
    mute: Retained<NSButton>,
    mic: Retained<NSButton>,
    camera: Retained<NSButton>,
    _target: Retained<FnTarget>,
    last_title: RefCell<String>,
    duration: Cell<f64>,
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
            None => {
                NSButton::buttonWithTitle_target_action(&NSString::from_str(label), None, None, mtm)
            }
        }
    };
    b.setBordered(false);
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b.setToolTip(Some(&NSString::from_str(label)));
    b.setContentTintColor(Some(&color(Tone::Ink2)));
    target.bind(&b, move |_| f());
    b
}

fn set_image(b: &NSButton, symbol: &str, label: &str) {
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b.setToolTip(Some(&NSString::from_str(label)));
    b.setImage(
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(symbol),
            Some(&NSString::from_str(label)),
        )
        .as_deref(),
    );
}

impl Card {
    /// A hidden card for `tab`; `act` runs on its controls.
    pub fn new(mtm: MainThreadMarker, tab: Uuid, act: Rc<dyn Fn(Uuid, Action)>) -> Card {
        let target = FnTarget::new(mtm);
        let title = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        title.setAccessibilityLabel(Some(&NSString::from_str("Now playing")));
        title.setFont(Some(&objc2_app_kit::NSFont::systemFontOfSize_weight(13.0, unsafe {
            objc2_app_kit::NSFontWeightMedium
        })));
        title.setTextColor(Some(&color(Tone::Ink)));
        let sub = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        sub.setFont(Some(&objc2_app_kit::NSFont::systemFontOfSize(11.0)));
        sub.setTextColor(Some(&color(Tone::Ink3)));
        // Long titles truncate instead of widening the card.
        for t in [&title, &sub] {
            t.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            t.setContentCompressionResistancePriority_forOrientation(
                1.0,
                objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
            );
        }
        let mk = |sym: &str, label: &str, a: Action| {
            let act = act.clone();
            symbol_button(mtm, &target, sym, label, move || act(tab, a))
        };
        let prev = mk("backward.fill", "Previous track", Action::Previous);
        let play = mk("play.fill", "Play", Action::PlayPause);
        let next = mk("forward.fill", "Next track", Action::Next);
        let mute = mk("speaker.slash.fill", "Mute", Action::Mute);
        let mic = mk("mic.fill", "Mute microphone", Action::Mic);
        let camera = mk("video.fill", "Turn camera off", Action::Camera);
        let pip = mk("pip.enter", "Picture in picture", Action::Pip);
        let close = mk("xmark", "Close media controls", Action::Close);
        // SAFETY: a plain push button; the target is bound below.
        let goto = unsafe {
            NSButton::buttonWithTitle_target_action(&NSString::from_str("Go to tab"), None, None, mtm)
        };
        goto.setAccessibilityLabel(Some(&NSString::from_str("Go to tab")));
        goto.setControlSize(objc2_app_kit::NSControlSize::Small);
        {
            let act = act.clone();
            target.bind(&goto, move |_| act(tab, Action::GoToTab));
        }
        mic.setHidden(true);
        camera.setHidden(true);

        // SAFETY: a plain slider with no target yet; the target is bound below.
        let seek = unsafe {
            NSSlider::sliderWithValue_minValue_maxValue_target_action(0.0, 0.0, 1.0, None, None, mtm)
        };
        seek.setControlSize(objc2_app_kit::NSControlSize::Mini);
        // One seek per drag: the page's player is asked when the knob is let go.
        seek.setContinuous(false);
        seek.setAccessibilityLabel(Some(&NSString::from_str("Seek")));
        {
            let act = act.clone();
            target.bind(&seek, move |c| act(tab, Action::Seek(c.doubleValue())));
        }
        let time = NSTextField::labelWithString(&NSString::from_str("0:00"), mtm);
        time.setFont(Some(&objc2_app_kit::NSFont::monospacedDigitSystemFontOfSize_weight(10.0, unsafe {
            objc2_app_kit::NSFontWeightRegular
        })));
        time.setTextColor(Some(&color(Tone::Ink3)));
        time.setAccessibilityLabel(Some(&NSString::from_str("Playback position")));
        let seek_row = NSStackView::new(mtm);
        seek_row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        seek_row.setSpacing(6.0);
        seek_row.addArrangedSubview(&seek);
        seek_row.addArrangedSubview(&time);
        seek.setContentHuggingPriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        seek_row.setHidden(true);

        let controls = NSStackView::new(mtm);
        controls.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        controls.setSpacing(10.0);
        for b in [&prev, &play, &next, &mute, &mic, &camera, &pip, &close, &goto] {
            controls.addArrangedSubview(b);
        }
        // In a narrow sidebar the least useful buttons drop out before the card widens it.
        controls.setClippingResistancePriority_forOrientation(
            250.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        controls.setVisibilityPriority_forView(500.0, &goto);
        controls.setVisibilityPriority_forView(600.0, &pip);
        controls.setVisibilityPriority_forView(700.0, &mute);
        controls.setVisibilityPriority_forView(1000.0, &play);
        controls.setVisibilityPriority_forView(1000.0, &close);

        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(NSLayoutAttribute::Leading);
        stack.setSpacing(2.0);
        stack.setEdgeInsets(NSEdgeInsets { top: 10.0, left: 12.0, bottom: 10.0, right: 12.0 });
        stack.addArrangedSubview(&title);
        stack.addArrangedSubview(&sub);
        stack.addArrangedSubview(&seek_row);
        stack.addArrangedSubview(&controls);
        stack.setCustomSpacing_afterView(6.0, &sub);
        stack.setCustomSpacing_afterView(8.0, &seek_row);
        // The rows fill the card.
        for v in [&seek_row] {
            v.widthAnchor()
                .constraintEqualToAnchor_constant(&stack.widthAnchor(), -24.0)
                .setActive(true);
        }
        let bx = NSBox::new(mtm);
        bx.setBoxType(NSBoxType::Custom);
        bx.setTitlePosition(NSTitlePosition::NoTitle);
        bx.setCornerRadius(12.0);
        bx.setBorderWidth(0.0);
        bx.setFillColor(&color(Tone::Glass));
        bx.setContentView(Some(&stack));
        bx.setAccessibilityLabel(Some(&NSString::from_str("Media controls")));
        Card {
            view: bx,
            tab,
            title,
            sub,
            seek,
            seek_row,
            time,
            play,
            prev,
            next,
            mute,
            mic,
            camera,
            _target: target,
            last_title: RefCell::default(),
            duration: Cell::new(0.0),
        }
    }

    /// Draws `s`.
    pub fn show(&self, s: &MediaState) {
        self.title.setStringValue(&NSString::from_str(&s.title));
        self.sub.setStringValue(&NSString::from_str(&subtitle(&s.artist, &s.host)));
        set_image(
            &self.play,
            if s.playing { "pause.fill" } else { "play.fill" },
            play_label(s.playing),
        );
        set_image(
            &self.mute,
            if s.muted { "speaker.wave.2.fill" } else { "speaker.slash.fill" },
            mute_label(s.muted),
        );
        for (b, state, on, off, label) in [
            (&self.mic, s.mic, "mic.slash.fill", "mic.fill", mic_label as fn(bool) -> &'static str),
            (&self.camera, s.camera, "video.slash.fill", "video.fill", camera_label),
        ] {
            b.setHidden(state.is_none());
            if let Some(muted) = state {
                set_image(b, if muted { on } else { off }, label(muted));
            }
        }
        self.prev.setEnabled(s.can_prev);
        self.next.setEnabled(s.can_next);
        self.duration.set(s.duration);
        self.seek_row.setHidden(s.duration <= 0.0);
        // Not while the knob is held: the user is choosing the position.
        if !self.seek.isHighlighted() && s.duration > 0.0 {
            self.seek.setDoubleValue((s.time / s.duration).clamp(0.0, 1.0));
        }
        self.time.setStringValue(&NSString::from_str(&time_text(s.time, s.duration)));
        // SAFETY: a plain string as the accessibility value of a label.
        unsafe { self.title.setAccessibilityValue(Some(&NSString::from_str(&s.title))) };
        // The title is a live region: tell VoiceOver when it changes.
        if *self.last_title.borrow() != s.title {
            *self.last_title.borrow_mut() = s.title.clone();
            // SAFETY: posting an accessibility notification for a live view, on the main thread.
            unsafe {
                NSAccessibilityPostNotification(&self.title, NSAccessibilityValueChangedNotification)
            };
        }
    }

    pub fn mute_label(&self) -> String {
        self.mute.accessibilityLabel().map(|l| l.to_string()).unwrap_or_default()
    }

    /// For the self-test: what the card shows.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            title: self.title.stringValue().to_string(),
            subtitle: self.sub.stringValue().to_string(),
            seek_shown: !self.seek_row.isHidden(),
            seek_value: self.seek.doubleValue(),
            time: self.time.stringValue().to_string(),
            mic_shown: !self.mic.isHidden(),
            camera_shown: !self.camera.isHidden(),
        }
    }

    /// For the self-test: sets the seek bar's knob and sends its action, as a release would.
    pub fn drag_seek_to(&self, frac: f64) {
        self.seek.setDoubleValue(frac);
        // SAFETY: the slider's own action, on the main thread.
        unsafe { self.seek.performClick(None) };
    }

    pub fn press_pip(&self) {
        self.press_by_label("Picture in picture");
    }

    pub fn press_close(&self) {
        self.press_by_label("Close media controls");
    }

    fn press_by_label(&self, label: &str) {
        fn walk(v: &objc2_app_kit::NSView, label: &str) {
            if let Some(b) = v.downcast_ref::<NSButton>()
                && b.accessibilityLabel().is_some_and(|l| l.to_string() == label)
            {
                // SAFETY: the button's own action, on the main thread.
                unsafe { b.performClick(None) };
            }
            for s in v.subviews().iter() {
                walk(&s, label);
            }
        }
        walk(&self.view, label);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub title: String,
    pub subtitle: String,
    pub seek_shown: bool,
    pub seek_value: f64,
    pub time: String,
    pub mic_shown: bool,
    pub camera_shown: bool,
}

/// The sidebar section that holds the cards, one per media tab.
pub struct Cards {
    pub view: Retained<NSStackView>,
    cards: RefCell<Vec<Rc<Card>>>,
}

impl Cards {
    pub fn new(mtm: MainThreadMarker) -> Cards {
        let view = NSStackView::new(mtm);
        view.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        view.setAlignment(NSLayoutAttribute::Leading);
        view.setSpacing(6.0);
        view.setHidden(true);
        Cards { view, cards: RefCell::default() }
    }

    /// Shows one card per state, in order (and none with the setting off).
    pub fn sync(
        &self,
        mtm: MainThreadMarker,
        controls_on: bool,
        states: &[&MediaState],
        act: &Rc<dyn Fn(Uuid, Action)>,
    ) {
        let states: Vec<&MediaState> = states
            .iter()
            .copied()
            .filter(|s| card_visible(controls_on, Some(s)))
            .collect();
        let mut cards = self.cards.borrow_mut();
        cards.retain(|c| {
            let keep = states.iter().any(|s| s.tab == c.tab);
            if !keep {
                self.view.removeView(&c.view);
            }
            keep
        });
        for s in &states {
            if !cards.iter().any(|c| c.tab == s.tab) {
                let c = Card::new(mtm, s.tab, act.clone());
                self.view.addArrangedSubview(&c.view);
                // A card fills the sidebar's width.
                c.view
                    .widthAnchor()
                    .constraintEqualToAnchor(&self.view.widthAnchor())
                    .setActive(true);
                cards.push(Rc::new(c));
            }
        }
        for s in &states {
            if let Some(c) = cards.iter().find(|c| c.tab == s.tab) {
                c.show(s);
            }
        }
        self.view.setHidden(cards.is_empty());
    }

    /// Runs `f` on `tab`'s card. The list is not borrowed meanwhile: a button pressed inside
    /// `f` may redraw the cards.
    pub fn with_card<R>(&self, tab: Uuid, f: impl FnOnce(&Card) -> R) -> Option<R> {
        let card = self.cards.borrow().iter().find(|c| c.tab == tab).cloned();
        card.map(|c| f(&c))
    }

    /// The tabs that have a card, top to bottom.
    pub fn tabs(&self) -> Vec<Uuid> {
        self.cards.borrow().iter().map(|c| c.tab).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitle_and_time_text() {
        assert_eq!(subtitle("Band", "youtube.com"), "Band \u{b7} youtube.com");
        assert_eq!(subtitle("", "youtube.com"), "youtube.com");
        assert_eq!(subtitle("Band", ""), "Band");
        assert_eq!(time_text(65.0, 245.0), "1:05 / 4:05");
        assert_eq!(time_text(65.0, 0.0), "1:05", "live: position only");
    }

    #[test]
    fn capture_labels_flip() {
        assert_eq!(mic_label(false), "Mute microphone");
        assert_eq!(mic_label(true), "Unmute microphone");
        assert_eq!(camera_label(false), "Turn camera off");
        assert_eq!(camera_label(true), "Turn camera on");
    }
}
