//! The media-controls cards: one per tab that has media, stacked in the sidebar. Each shows the
//! title and artist or site (a click goes to the tab), a slim seek bar with elapsed and
//! remaining time, and hover-box buttons: previous or back 10 s, play, next or forward 10 s, mute,
//! microphone and camera mute (while the page captures), picture in picture; close in the corner.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityPostNotification, NSAccessibilityValueChangedNotification,
    NSBox, NSBoxType, NSButton, NSImage, NSImageView, NSLayoutAttribute, NSStackView, NSStackViewDistribution, NSTextField, NSView,
    NSTitlePosition, NSUserInterfaceLayoutOrientation,
};
use objc2_foundation::{NSEdgeInsets, NSString};
use onyx_downloads::media::{MediaState, clock};
use uuid::Uuid;

use super::seek_bar::SeekBar;
use crate::features::sidebar::hover_box::HoverBox;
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
    icon: Retained<NSImageView>,
    seek: Retained<SeekBar>,
    seek_row: Retained<NSStackView>,
    elapsed: Retained<NSTextField>,
    remaining: Retained<NSTextField>,
    play: Retained<NSButton>,
    prev: Retained<NSButton>,
    next: Retained<NSButton>,
    mute: Retained<NSButton>,
    mic: Retained<NSButton>,
    camera: Retained<NSButton>,
    mic_box: Retained<HoverBox>,
    camera_box: Retained<HoverBox>,
    _target: Retained<FnTarget>,
    last_title: RefCell<String>,
    /// The time text "1:05 / 4:05" (also the seek bar's accessibility value).
    time: RefCell<String>,
    live: Rc<Live>,
}

/// What the buttons need to know when pressed.
#[derive(Default)]
struct Live {
    time: Cell<f64>,
    duration: Cell<f64>,
    can_prev: Cell<bool>,
    can_next: Cell<bool>,
}

/// A small icon button; `size` is the symbol's point size.
fn symbol_button(
    mtm: MainThreadMarker,
    target: &FnTarget,
    symbol: &str,
    label: &str,
    size: f64,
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
    // SAFETY: an immutable extern static.
    let weight = unsafe { objc2_app_kit::NSFontWeightRegular };
    b.setSymbolConfiguration(Some(&objc2_app_kit::NSImageSymbolConfiguration::configurationWithPointSize_weight(size, weight)));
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

/// The seek fraction `secs` seconds from now.
fn seek_by(live: &Live, secs: f64) -> Option<f64> {
    let d = live.duration.get();
    (d > 0.0).then(|| ((live.time.get() + secs) / d).clamp(0.0, 1.0))
}

fn label_font(text: onyx_core::fonts::Text, weight: onyx_core::fonts::Weight) -> Retained<objc2_app_kit::NSFont> {
    crate::context::Typography.font(text, weight)
}

impl Card {
    /// A hidden card for `tab`; `act` runs on its controls.
    pub fn new(mtm: MainThreadMarker, tab: Uuid, act: Rc<dyn Fn(Uuid, Action)>) -> Card {
        use onyx_core::fonts::{Text, Weight};
        let target = FnTarget::new(mtm);
        let live = Rc::new(Live::default());
        let title = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        title.setAccessibilityLabel(Some(&NSString::from_str("Now playing")));
        title.setFont(Some(&label_font(Text::Body, Weight::Bold)));
        title.setTextColor(Some(&color(Tone::Ink)));
        let sub = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        sub.setFont(Some(&label_font(Text::Caption, Weight::Regular)));
        sub.setTextColor(Some(&color(Tone::Ink3)));
        // Long titles truncate instead of widening the card.
        for t in [&title, &sub] {
            t.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
            t.setUsesSingleLineMode(true);
            t.setContentCompressionResistancePriority_forOrientation(
                1.0,
                objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
            );
        }
        let mk = |sym: &str, label: &str, size: f64, a: Action| {
            let act = act.clone();
            symbol_button(mtm, &target, sym, label, size, move || act(tab, a))
        };
        let seek_act = |live: Rc<Live>, secs: f64, fallback: Action| {
            let act = act.clone();
            move || match seek_by(&live, secs) {
                Some(f) if (secs < 0.0 && !live.can_prev.get()) || (secs > 0.0 && !live.can_next.get()) => {
                    act(tab, Action::Seek(f))
                }
                _ => act(tab, fallback),
            }
        };
        // Previous track (or back 10 s when the page has none); next (or forward 10 s).
        let prev = symbol_button(mtm, &target, "gobackward.10", "Back 10 seconds", 14.0, seek_act(live.clone(), -10.0, Action::Previous));
        let next = symbol_button(mtm, &target, "goforward.10", "Forward 10 seconds", 14.0, seek_act(live.clone(), 10.0, Action::Next));
        let play = mk("play.fill", "Play", 20.0, Action::PlayPause);
        let mute = mk("speaker.slash.fill", "Mute", 14.0, Action::Mute);
        let mic = mk("mic.fill", "Mute microphone", 14.0, Action::Mic);
        let camera = mk("video.fill", "Turn camera off", 14.0, Action::Camera);
        let pip = mk("pip.enter", "Picture in picture", 14.0, Action::Pip);
        let close = mk("xmark", "Close media controls", 11.0, Action::Close);
        let small = |b: &NSButton| HoverBox::wrap_sized(mtm, b, 28.0);
        let mic_box = small(&mic);
        let camera_box = small(&camera);
        mic_box.setHidden(true);
        camera_box.setHidden(true);

        let seek = {
            let act = act.clone();
            SeekBar::new(mtm, move |f| act(tab, Action::Seek(f)))
        };
        seek.setAccessibilityElement(true);
        seek.setAccessibilityRole(Some(objc2_foundation::ns_string!("AXSlider")));
        seek.setAccessibilityLabel(Some(&NSString::from_str("Seek")));
        let time_label = |text: &str, name: &str, align| {
            let t = NSTextField::labelWithString(&NSString::from_str(text), mtm);
            t.setFont(Some(&crate::context::Typography.digits(Text::Micro, Weight::Regular)));
            t.setTextColor(Some(&color(Tone::Ink3)));
            t.setAlignment(align);
            t.setAccessibilityLabel(Some(&NSString::from_str(name)));
            t
        };
        let elapsed = time_label("0:00", "Playback position", objc2_app_kit::NSTextAlignment::Left);
        let remaining = time_label("-0:00", "Time remaining", objc2_app_kit::NSTextAlignment::Right);
        let seek_row = NSStackView::new(mtm);
        seek_row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        seek_row.setSpacing(6.0);
        seek_row.setDistribution(NSStackViewDistribution::Fill);
        seek_row.addArrangedSubview(&elapsed);
        seek_row.addArrangedSubview(&seek);
        seek_row.addArrangedSubview(&remaining);
        seek.setContentHuggingPriority_forOrientation(1.0, objc2_app_kit::NSLayoutConstraintOrientation::Horizontal);
        seek_row.setHidden(true);

        let controls = NSStackView::new(mtm);
        controls.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        controls.setSpacing(2.0);
        controls.setAlignment(NSLayoutAttribute::CenterY);
        let play_box = HoverBox::wrap_sized(mtm, &play, 36.0);
        for v in [&small(&prev) as &NSView, &play_box, &small(&next), &small(&mute), &mic_box, &camera_box, &small(&pip)] {
            controls.addArrangedSubview(v);
        }
        // In a narrow sidebar the least useful buttons drop out before the card widens it.
        controls.setClippingResistancePriority_forOrientation(
            250.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        controls.setVisibilityPriority_forView(600.0, &controls.arrangedSubviews().objectAtIndex(6));
        controls.setVisibilityPriority_forView(700.0, &controls.arrangedSubviews().objectAtIndex(3));
        controls.setVisibilityPriority_forView(1000.0, &play_box);

        // The whole title area goes to the tab: artwork or favicon, title, artist and site.
        let icon = NSImageView::new(mtm);
        icon.setTranslatesAutoresizingMaskIntoConstraints(false);
        icon.setWantsLayer(true);
        if let Some(l) = icon.layer() {
            l.setCornerRadius(7.0);
            l.setMasksToBounds(true);
        }
        for a in [icon.widthAnchor(), icon.heightAnchor()] {
            a.constraintEqualToConstant(36.0).setActive(true);
        }
        let texts = NSStackView::new(mtm);
        texts.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        texts.setAlignment(NSLayoutAttribute::Leading);
        texts.setSpacing(1.0);
        texts.addArrangedSubview(&title);
        texts.addArrangedSubview(&sub);
        let head = NSStackView::new(mtm);
        head.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        head.setSpacing(10.0);
        head.setTranslatesAutoresizingMaskIntoConstraints(false);
        head.addArrangedSubview(&icon);
        head.addArrangedSubview(&texts);
        // SAFETY: a plain push button; the target is bound below.
        let goto = unsafe { NSButton::buttonWithTitle_target_action(&NSString::new(), None, None, mtm) };
        goto.setBordered(false);
        goto.setAccessibilityLabel(Some(&NSString::from_str("Go to tab")));
        goto.setToolTip(Some(&NSString::from_str("Go to tab")));
        goto.setContentHuggingPriority_forOrientation(1.0, objc2_app_kit::NSLayoutConstraintOrientation::Horizontal);
        goto.setContentCompressionResistancePriority_forOrientation(1.0, objc2_app_kit::NSLayoutConstraintOrientation::Horizontal);
        goto.addSubview(&head);
        for (x, y) in [
            (head.leadingAnchor(), goto.leadingAnchor()),
            (head.trailingAnchor(), goto.trailingAnchor()),
        ] {
            x.constraintEqualToAnchor(&y).setActive(true);
        }
        for (x, y) in [(head.topAnchor(), goto.topAnchor()), (head.bottomAnchor(), goto.bottomAnchor())] {
            x.constraintEqualToAnchor(&y).setActive(true);
        }
        {
            let act = act.clone();
            target.bind(&goto, move |_| act(tab, Action::GoToTab));
        }
        let top = NSStackView::new(mtm);
        top.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        top.setAlignment(NSLayoutAttribute::Top);
        top.setSpacing(6.0);
        top.setDistribution(NSStackViewDistribution::Fill);
        top.addArrangedSubview(&goto);
        top.addArrangedSubview(&HoverBox::wrap_sized(mtm, &close, 24.0));

        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(NSLayoutAttribute::CenterX);
        stack.setSpacing(6.0);
        stack.setEdgeInsets(NSEdgeInsets { top: 10.0, left: 12.0, bottom: 8.0, right: 8.0 });
        stack.addArrangedSubview(&top);
        stack.addArrangedSubview(&seek_row);
        stack.addArrangedSubview(&controls);
        // The rows fill the card.
        for v in [&top as &NSView, &seek_row] {
            v.widthAnchor()
                .constraintEqualToAnchor_constant(&stack.widthAnchor(), -20.0)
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
            icon,
            seek,
            seek_row,
            elapsed,
            remaining,
            play,
            prev,
            next,
            mute,
            mic,
            camera,
            mic_box,
            camera_box,
            _target: target,
            last_title: RefCell::default(),
            time: RefCell::default(),
            live,
        }
    }

    /// Draws `s`.
    pub fn show(&self, s: &MediaState) {
        self.title.setStringValue(&NSString::from_str(&s.title));
        self.sub.setStringValue(&NSString::from_str(&subtitle(&s.artist, &s.host)));
        // The site's icon (the page's media session gives no artwork).
        if let (Some(b), Ok(u)) = (crate::features::window::browser(), url::Url::parse(&format!("https://{}/", s.host))) {
            self.icon.setImage(Some(&b.favicons().row_icon(&u, 36.0)));
        }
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
        for (b, bx, state, on, off, label) in [
            (&self.mic, &self.mic_box, s.mic, "mic.slash.fill", "mic.fill", mic_label as fn(bool) -> &'static str),
            (&self.camera, &self.camera_box, s.camera, "video.slash.fill", "video.fill", camera_label),
        ] {
            bx.setHidden(state.is_none());
            b.setHidden(state.is_none());
            if let Some(muted) = state {
                set_image(b, if muted { on } else { off }, label(muted));
            }
        }
        self.live.time.set(s.time);
        self.live.duration.set(s.duration);
        self.live.can_prev.set(s.can_prev);
        self.live.can_next.set(s.can_next);
        if s.can_prev {
            set_image(&self.prev, "backward.fill", "Previous track");
        } else {
            set_image(&self.prev, "gobackward.10", "Back 10 seconds");
        }
        if s.can_next {
            set_image(&self.next, "forward.fill", "Next track");
        } else {
            set_image(&self.next, "goforward.10", "Forward 10 seconds");
        }
        self.prev.setEnabled(s.can_prev || s.duration > 0.0);
        self.next.setEnabled(s.can_next || s.duration > 0.0);
        self.seek_row.setHidden(s.duration <= 0.0);
        if s.duration > 0.0 {
            self.seek.set_value(s.time / s.duration);
            self.elapsed.setStringValue(&NSString::from_str(&clock(s.time)));
            self.remaining.setStringValue(&NSString::from_str(&format!("-{}", clock((s.duration - s.time).max(0.0)))));
        }
        *self.time.borrow_mut() = time_text(s.time, s.duration);
        // SAFETY: a plain string as the accessibility value of a view.
        unsafe { self.seek.setAccessibilityValue(Some(&NSString::from_str(&self.time.borrow()))) };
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
            seek_value: self.seek.value(),
            time: self.time.borrow().clone(),
            mic_shown: !self.mic_box.isHidden(),
            camera_shown: !self.camera_box.isHidden(),
        }
    }

    /// For the self-test: sets the seek bar's knob and sends its action, as a release would.
    pub fn drag_seek_to(&self, frac: f64) {
        self.seek.drag_to(frac);
    }

    pub fn press_pip(&self) {
        self.press_by_label("Picture in picture");
    }

    pub fn press_close(&self) {
        self.press_by_label("Close media controls");
    }

    /// For the self-test: how many of the card's buttons sit in a hover box, and how many do not.
    pub fn hover_boxes(&self) -> (usize, usize) {
        fn walk(v: &NSView, inside: bool, out: &mut (usize, usize)) {
            let inside = inside || v.downcast_ref::<HoverBox>().is_some();
            // The title area is one big button (go to the tab), not an icon button.
            if let Some(b) = v.downcast_ref::<NSButton>()
                && b.accessibilityLabel().is_none_or(|l| l.to_string() != "Go to tab")
            {
                if inside { out.0 += 1 } else { out.1 += 1 }
            }
            for s in v.subviews().iter() {
                walk(&s, inside, out);
            }
        }
        let mut out = (0, 0);
        walk(&self.view, false, &mut out);
        out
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
