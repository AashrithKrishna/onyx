//! The media-controls cards and picture-in-picture.
//!
//! A card sits in the sidebar for every awake tab that has media: tabs on known media sites,
//! any tab that is making sound, and any tab capturing the microphone or camera. Each card is
//! asked for its state every two seconds (nothing runs while no such tab exists). Picture in
//! picture is the system's: a toolbar button, a card button and a menu item (Cmd-Option-P),
//! and, if `media.auto_pip` is on, leaving a tab that is playing on an allowed site. Docking the
//! video in the sidebar is not built (see `pip_panel.rs`).

pub mod cards;
pub mod controls_card;
pub mod pip_panel;
pub mod seek_bar;
pub mod pip_policy;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2_app_kit::{NSAccessibility, NSButton, NSEventModifierFlags, NSImage, NSView};
use objc2_foundation::NSString;
use onyx_browser::Event;
use onyx_downloads::media::{MediaState, is_media_host, parse_state, scripts};
use onyx_downloads::pip::PipAction;
use onyx_engine::PageEvent;
use onyx_engine::caps::{PageMedia, PagePip};
use onyx_settings::{Key, Registry as Settings};
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::{find, for_context};
use crate::features::{Feature, MenuItem};
use cards::{Action, Cards};
use controls_card::{Button, Runner, Tracker};
use pip_policy::PipHub;

pub struct Media;

pub static FEATURE: Media = Media;

const PIP: &str = "media.pip";
const POLL: Duration = Duration::from_secs(2);
/// Most tabs asked for their state in one round.
const POLL_CAP: usize = 6;

static KEYS: OnceLock<(Key<bool>, Key<bool>)> = OnceLock::new();

fn controls_on(cx: &AppContext) -> bool {
    KEYS.get().is_none_or(|(c, _)| cx.settings.borrow().get(c))
}

fn auto_pip_on(cx: &AppContext) -> bool {
    KEYS.get().is_some_and(|(_, a)| cx.settings.borrow().get(a))
}

struct Win {
    id: u64,
    cards: Cards,
    act: Rc<dyn Fn(Uuid, Action)>,
    pip_button: Retained<NSButton>,
    _target: Retained<FnTarget>,
    tracker: RefCell<Tracker>,
    /// Tabs whose card the user closed, with the page they were on: it stays closed, playing
    /// or not, until the tab goes to another page (another video).
    dismissed: RefCell<HashMap<Uuid, Option<Url>>>,
    /// When each tab last started playing (a resume counts), and when it was last seen playing.
    started: RefCell<HashMap<Uuid, Instant>>,
    was_playing: RefCell<Vec<Uuid>>,
    last_playing: RefCell<HashMap<Uuid, Instant>>,
    hub: RefCell<PipHub>,
    shown: Cell<Option<Uuid>>,
    polling: Cell<bool>,
    generation: Cell<u64>,
}

thread_local! {
    static WINS: RefCell<HashMap<u64, Rc<Win>>> = RefCell::default();
}

fn win(id: u64) -> Option<Rc<Win>> {
    WINS.with(|w| w.borrow().get(&id).cloned())
}

fn win_for(cx: &AppContext) -> Option<Rc<Win>> {
    for_context(cx).and_then(|b| win(b.id))
}

thread_local! {
    /// The self-test's audio page is on localhost, not a media site: this makes the card follow it.
    static TEST_TAB: Cell<Option<Uuid>> = const { Cell::new(None) };
    /// Self-test: while set, the timer's polls leave the cards as the test fed them.
    static HOLD: Cell<bool> = const { Cell::new(false) };
}

/// Self-test hook: the card follows `tab` as if it were on a media site, and asks it for its state.
pub fn test_follow(tab: Uuid) {
    TEST_TAB.set(Some(tab));
    test_poll();
}

/// Self-test hook: the card goes back to following media sites only.
pub fn test_unfollow() {
    TEST_TAB.set(None);
}

/// Self-test hook: asks the followed tab for its state again, which redraws the card.
pub fn test_poll() {
    if let (Some(w), Some(tab)) = (
        crate::features::window::browser().and_then(|b| win(b.id)),
        TEST_TAB.get(),
    ) {
        w.poll_tab(tab);
    }
}

/// Self-test hook: the followed tab's card's mute button label while the card shows.
pub fn test_card_mute_label() -> Option<String> {
    let w = crate::features::window::browser().and_then(|b| win(b.id))?;
    let tab = TEST_TAB.get()?;
    w.cards.with_card(tab, |c| c.mute_label())
}

/// Self-test hook: presses the followed tab's card's mute button.
pub fn test_press_mute() {
    if let (Some(b), Some(tab)) = (crate::features::window::browser(), TEST_TAB.get()) {
        press(b.id, tab, Action::Mute);
    }
}

/// Self-test hooks for the cards of window `window`.
pub mod test {
    use super::*;

    /// Stops the timer's polls from changing the cards (for steps that feed their own states).
    pub fn hold(on: bool) {
        HOLD.set(on);
    }

    pub fn tabs(window: u64) -> Vec<Uuid> {
        win(window).map(|w| w.cards.tabs()).unwrap_or_default()
    }

    pub fn snapshot(window: u64, tab: Uuid) -> Option<cards::Snapshot> {
        win(window)?.cards.with_card(tab, |c| c.snapshot())
    }

    /// Feeds `state` as a poll's answer for its tab and redraws.
    pub fn feed(window: u64, state: Option<MediaState>, tab: Uuid) {
        if let Some(w) = win(window) {
            w.tracker.borrow_mut().update(tab, state);
            w.refresh_card();
        }
    }

    pub fn card<R>(window: u64, tab: Uuid, f: impl FnOnce(&cards::Card) -> R) -> Option<R> {
        win(window)?.cards.with_card(tab, f)
    }

    pub fn dismissed(window: u64, tab: Uuid) -> bool {
        win(window).is_some_and(|w| w.dismissed.borrow().contains_key(&tab))
    }

    pub fn poll_all(window: u64) {
        if let Some(w) = win(window) {
            w.poll_once();
        }
    }

    /// Runs card action `a` of `tab` as its control would.
    pub fn act(window: u64, tab: Uuid, a: Action) {
        press(window, tab, a);
    }

    pub fn is_candidate(window: u64, tab: Uuid) -> bool {
        win(window).is_some_and(|w| candidates(w.id, &w.tracker.borrow()).contains(&tab))
    }
}

/// How long a paused tab keeps its card, so a pause pressed on the card can be undone.
const PAUSE_GRACE: Duration = Duration::from_secs(5);

/// The one tab that gets the card: the one that most recently started playing; else one
/// paused within `PAUSE_GRACE`; else a call using the microphone or camera. Paused media gets
/// no card.
fn pick(
    states: &[&MediaState],
    now: Instant,
    started: &HashMap<Uuid, Instant>,
    last_playing: &HashMap<Uuid, Instant>,
) -> Option<Uuid> {
    let latest = |ok: &dyn Fn(&MediaState) -> bool, at: &HashMap<Uuid, Instant>| {
        states
            .iter()
            .filter(|s| ok(s))
            .max_by_key(|s| at.get(&s.tab).copied())
            .map(|s| s.tab)
    };
    latest(&|s| s.playing, started)
        .or_else(|| {
            latest(
                &|s| last_playing.get(&s.tab).is_some_and(|t| now.duration_since(*t) <= PAUSE_GRACE),
                last_playing,
            )
        })
        .or_else(|| latest(&|s| s.mic.is_some() || s.camera.is_some(), last_playing))
}

/// Tabs of this window that may have a card: awake, and on a media site, making sound,
/// capturing the microphone or camera, or already known to have media.
fn candidates(id: u64, tracker: &Tracker) -> Vec<Uuid> {
    let Some(b) = find(id) else { return Vec::new() };
    let pages = b.pages.borrow();
    // The self-test follows one tab alone, so other media tabs never take a card.
    if let Some(t) = TEST_TAB.get() {
        return pages.ids().into_iter().filter(|x| *x == t).collect();
    }
    pages
        .ids()
        .into_iter()
        .filter(|t| {
            tracker.knows(*t)
                || pages
                    .page_info(*t)
                    .and_then(|(u, _)| u)
                    .is_some_and(|u| is_media_host(&u))
                || pages.get(*t).is_some_and(|p| {
                    let m = p.media();
                    m.audio || m.capture
                })
        })
        .collect()
}

fn url_of(id: u64, tab: Uuid) -> Option<Url> {
    find(id)?.pages.borrow().page_info(tab).and_then(|(u, _)| u)
}

/// `Some(muted)` while the page captures with the microphone (`mic`) or camera.
fn capture_state(page: &onyx_engine_webkit::WebKitPage, mic: bool) -> Option<bool> {
    use objc2_web_kit::WKMediaCaptureState as S;
    // SAFETY: property getters on a live web view, on the main thread.
    let s = unsafe {
        if mic {
            page.web_view().microphoneCaptureState()
        } else {
            page.web_view().cameraCaptureState()
        }
    };
    match s {
        S::Active => Some(false),
        S::Muted => Some(true),
        _ => None,
    }
}

/// Mutes or unmutes the page's microphone or camera capture.
fn toggle_capture(page: &onyx_engine_webkit::WebKitPage, mic: bool) {
    use objc2_web_kit::WKMediaCaptureState as S;
    let Some(muted) = capture_state(page, mic) else { return };
    let to = if muted { S::Active } else { S::Muted };
    let done = block2::RcBlock::new(|| {});
    // SAFETY: public WKWebView setters, on the main thread, with a completion block that
    // outlives the call.
    unsafe {
        if mic {
            page.web_view().setMicrophoneCaptureState_completionHandler(to, Some(&done));
        } else {
            page.web_view().setCameraCaptureState_completionHandler(to, Some(&done));
        }
    }
}

impl Win {
    fn refresh_card(&self) {
        let Some(b) = find(self.id) else { return };
        let tracker = self.tracker.borrow();
        let tabs = candidates(self.id, &tracker);
        let all = tracker.all(&tabs);
        let now = Instant::now();
        {
            let (mut started, mut last) = (self.started.borrow_mut(), self.last_playing.borrow_mut());
            let mut was = self.was_playing.borrow_mut();
            for s in all.iter().filter(|s| s.playing) {
                if !was.contains(&s.tab) {
                    started.insert(s.tab, now);
                }
                last.insert(s.tab, now);
            }
            *was = all.iter().filter(|s| s.playing).map(|s| s.tab).collect();
        }
        // A closed card stays closed until its tab goes to another page.
        self.dismissed
            .borrow_mut()
            .retain(|tab, url| *url == url_of(self.id, *tab) || !tabs.contains(tab));
        let dismissed = self.dismissed.borrow();
        let open: Vec<&MediaState> = all
            .into_iter()
            .filter(|s| !dismissed.contains_key(&s.tab))
            .collect();
        let shown = pick(&open, now, &self.started.borrow(), &self.last_playing.borrow());
        let states: Vec<&MediaState> = open.into_iter().filter(|s| Some(s.tab) == shown).collect();
        self.cards.sync(b.cx.mtm, controls_on(&b.cx), &states, &self.act);
    }

    /// Asks every candidate tab for its state, then redraws the cards.
    fn poll_once(self: &Rc<Self>) {
        if HOLD.get() {
            return self.refresh_card();
        }
        let tabs = {
            let tracker = self.tracker.borrow();
            candidates(self.id, &tracker)
        };
        let ask = self.tracker.borrow_mut().tabs_to_poll(&tabs, POLL_CAP);
        if ask.is_empty() {
            return self.refresh_card();
        }
        for tab in ask {
            self.poll_tab(tab);
        }
    }

    /// Asks `tab` for its state, then redraws the cards.
    fn poll_tab(self: &Rc<Self>, tab: Uuid) {
        let Some(page) = find(self.id).and_then(|b| b.pages.borrow().get(tab)) else {
            return;
        };
        let page_muted = crate::features::options::tab_muted(tab, Some(page.web_view()));
        let (mic, camera) = (capture_state(&page, true), capture_state(&page, false));
        let (me, host) = (
            self.id,
            url_of(self.id, tab)
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_default(),
        );
        let page_title = find(self.id)
            .and_then(|b| b.pages.borrow().page_info(tab).map(|(_, t)| t))
            .unwrap_or_default();
        page.run_media_script(
            scripts::STATE,
            Box::new(move |json| {
                let Some(w) = win(me) else { return };
                let mut state = json.as_deref().and_then(parse_state).map(|p| MediaState {
                    title: p.title,
                    artist: p.artist,
                    host: host.clone(),
                    playing: p.playing,
                    // The page-level mute, the same one the tab menu flips.
                    muted: page_muted,
                    can_next: p.can_next,
                    can_prev: p.can_prev,
                    time: p.time,
                    duration: p.duration,
                    mic,
                    camera,
                    tab,
                });
                // A call with no media element still gets a card for its mic and camera.
                if state.is_none() && (mic.is_some() || camera.is_some()) {
                    state = Some(MediaState {
                        title: page_title,
                        artist: String::new(),
                        host,
                        playing: false,
                        muted: page_muted,
                        can_next: false,
                        can_prev: false,
                        time: 0.0,
                        duration: 0.0,
                        mic,
                        camera,
                        tab,
                    });
                }
                w.tracker.borrow_mut().update(tab, state);
                w.refresh_card();
            }),
        );
    }

    /// Starts the two-second poll if it is not running and the cards are on.
    fn ensure_polling(self: &Rc<Self>) {
        let on = find(self.id).is_some_and(|b| controls_on(&b.cx));
        if self.polling.get() || !on {
            return;
        }
        self.polling.set(true);
        let g = self.generation.get() + 1;
        self.generation.set(g);
        self.poll_once();
        schedule(self.id, g);
    }
}

/// The poll timer: carries only numbers, so it can cross to the main queue.
fn schedule(window: u64, generation: u64) {
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(POLL).expect("a short delay"),
        move || {
            let Some(w) = win(window) else { return };
            if w.generation.get() != generation || !w.polling.get() {
                return;
            }
            let on = find(window).is_some_and(|b| controls_on(&b.cx));
            if !on {
                // Cards off: stop, and take them away.
                w.polling.set(false);
                w.refresh_card();
                return;
            }
            w.poll_once();
            schedule(window, generation);
        },
    );
}

struct PageRunner(u64);

impl Runner for PageRunner {
    fn run(&self, tab: Uuid, script: &str) {
        let Some(page) = find(self.0).and_then(|b| b.pages.borrow().get(tab)) else {
            return;
        };
        let me = self.0;
        // The mute button is the tab menu's page-level mute, so the two always agree.
        if script == scripts::TOGGLE_MUTE {
            crate::features::options::toggle_tab_mute(tab, Some(page.web_view()));
            // Not now: the caller may still hold the tracker, and a poll borrows it to write.
            dispatch2::DispatchQueue::main().exec_async(move || {
                if let Some(w) = win(me) {
                    w.poll_tab(tab);
                }
            });
            return;
        }
        page.run_media_script(
            script,
            Box::new(move |_| {
                if let Some(w) = win(me) {
                    w.poll_tab(tab);
                }
            }),
        );
    }
}

/// Runs a card control against `tab`'s page.
fn press(window: u64, tab: Uuid, a: Action) {
    let Some(w) = win(window) else { return };
    let runner = PageRunner(window);
    match a {
        Action::PlayPause => runner.run(tab, controls_card::script(Button::PlayPause)),
        Action::Previous => runner.run(tab, controls_card::script(Button::Previous)),
        Action::Next => runner.run(tab, controls_card::script(Button::Next)),
        Action::Mute => runner.run(tab, controls_card::script(Button::Mute)),
        Action::Mic | Action::Camera => {
            if let Some(page) = find(window).and_then(|b| b.pages.borrow().get(tab)) {
                toggle_capture(&page, a == Action::Mic);
                dispatch2::DispatchQueue::main().exec_async(move || {
                    if let Some(w) = win(window) {
                        w.poll_tab(tab);
                    }
                });
            }
        }
        Action::Pip => set_pip(window, tab, None, false),
        Action::Close => {
            // Hides the card and leaves the page playing; it stays hidden for this page.
            w.dismissed.borrow_mut().insert(tab, url_of(window, tab));
            w.refresh_card();
        }
        Action::GoToTab => go_to_tab(window, tab),
        Action::Seek(frac) => {
            let duration = w.tracker.borrow().state(tab).map_or(0.0, |s| s.duration);
            if duration > 0.0 {
                runner.run(tab, &scripts::seek(frac.clamp(0.0, 1.0) * duration));
            }
        }
    }
}

fn go_to_tab(window: u64, tab: Uuid) {
    let Some(b) = find(window) else { return };
    if let Err(e) = b.controller.borrow_mut().select(tab) {
        eprintln!("onyx: couldn't go to the tab: {e}");
    }
}

/// Sets `tab`'s PiP (`None` flips it) and keeps the hub's idea of it right.
fn set_pip(window: u64, tab: Uuid, on: Option<bool>, screened: bool) {
    let Some(page) = find(window).and_then(|b| b.pages.borrow().get(tab)) else {
        return;
    };
    page.set_pip(
        on,
        screened,
        Box::new(move |now| {
            if let Some(w) = win(window) {
                w.hub.borrow_mut().set_in_pip(tab, now);
            }
        }),
    );
}

/// Shows the toolbar PiP button only when the shown page has a video.
fn probe_video(window: u64) {
    let (Some(w), Some(b)) = (win(window), find(window)) else {
        return;
    };
    let Some(page) = b.shown_page() else {
        return w.pip_button.setHidden(true);
    };
    page.video_rect(Box::new(move |r| {
        if let Some(w) = win(window) {
            w.pip_button.setHidden(r.is_none());
        }
    }));
}

fn apply(window: u64, tab: Uuid, action: PipAction, screened: bool) {
    match action {
        PipAction::None => {}
        PipAction::Enter => set_pip(window, tab, Some(true), screened),
        PipAction::Exit => set_pip(window, tab, Some(false), false),
    }
}

impl Feature for Media {
    fn register_settings(&self, settings: &mut Settings) {
        let controls = settings.register(
            "media.controls",
            true,
            "Media controls",
            &["now playing", "play", "pause", "music", "video"],
        );
        let auto = settings.register(
            "media.auto_pip",
            false,
            "Auto picture in picture",
            &["pip", "floating video", "picture in picture"],
        );
        let _ = KEYS.set((controls, auto));
    }

    fn install(&self, cx: &AppContext) {
        let Some(b) = for_context(cx) else { return };
        let id = b.id;
        let target = FnTarget::new(cx.mtm);
        let act: Rc<dyn Fn(Uuid, Action)> = Rc::new(move |tab, a| press(id, tab, a));
        let cards = Cards::new(cx.mtm);
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("pip.enter"),
            Some(&NSString::from_str("Picture in picture")),
        );
        // SAFETY: a plain push button; the target is bound below.
        let pip_button = unsafe {
            match &image {
                Some(i) => NSButton::buttonWithImage_target_action(i, None, None, cx.mtm),
                None => NSButton::buttonWithTitle_target_action(&NSString::from_str("PiP"), None, None, cx.mtm),
            }
        };
        pip_button.setBordered(false);
        pip_button.setAccessibilityLabel(Some(&NSString::from_str("Picture in picture")));
        pip_button.setToolTip(Some(&NSString::from_str("Picture in picture")));
        pip_button.setHidden(true);
        target.bind(&pip_button, move |_| toggle(id));
        WINS.with(|w| {
            w.borrow_mut().insert(
                id,
                Rc::new(Win {
                    id,
                    cards,
                    act,
                    dismissed: RefCell::default(),
                    started: RefCell::default(),
                    was_playing: RefCell::default(),
                    last_playing: RefCell::default(),
                    pip_button,
                    _target: target,
                    tracker: RefCell::default(),
                    hub: RefCell::default(),
                    shown: Cell::new(None),
                    polling: Cell::new(false),
                    generation: Cell::new(0),
                }),
            );
        });
    }

    fn sidebar_sections(&self, cx: &AppContext) -> Vec<Retained<NSView>> {
        win_for(cx)
            .map(|w| vec![Retained::into_super(w.cards.view.clone())])
            .unwrap_or_default()
    }

    fn toolbar_items(&self, cx: &AppContext) -> Vec<(&'static str, Retained<NSView>)> {
        win_for(cx)
            .map(|w| vec![("media.pip", Retained::into_super(Retained::into_super(w.pip_button.clone())))])
            .unwrap_or_default()
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        menu()
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action.starts_with("settings.changed:media.") {
            if let Some(w) = win_for(cx) {
                w.refresh_card();
                w.ensure_polling();
            }
            return false;
        }
        if action != PIP {
            return false;
        }
        if let Some(b) = for_context(cx) {
            toggle(b.id);
        }
        true
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        let (Some(b), Some(w)) = (for_context(cx), win_for(cx)) else {
            return;
        };
        match event {
            PageEvent::UrlChanged(url) => {
                let action = w.hub.borrow_mut().navigated(tab);
                apply(b.id, tab, action, false);
                if is_media_host(url) {
                    // The tab's page has not stored the URL yet; start on the next turn.
                    let id = b.id;
                    DispatchQueue::main().exec_async(move || {
                        if let Some(w) = win(id) {
                            w.ensure_polling();
                        }
                    });
                }
            }
            PageEvent::LoadFinished => {
                if b.shown() == Some(tab) {
                    probe_video(b.id);
                }
                w.ensure_polling();
            }
            _ => {}
        }
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        let (Some(b), Some(w)) = (for_context(cx), win_for(cx)) else {
            return;
        };
        let Event::SelectionChanged(now) = event else {
            return;
        };
        let before = w.shown.replace(*now);
        if let Some(prev) = before.filter(|p| Some(*p) != *now) {
            leave(&b, &w, prev, auto_pip_on(cx));
        }
        if let Some(tab) = *now {
            let action = w.hub.borrow_mut().shown(tab);
            apply(b.id, tab, action, false);
        }
        probe_video(b.id);
        w.refresh_card();
        w.ensure_polling();
    }
}

/// The user switched away from `prev`: if it is playing on an allowed site, PiP it.
fn leave(b: &crate::features::window::Browser, w: &Rc<Win>, prev: Uuid, auto: bool) {
    if !auto {
        return;
    }
    let (Some(page), Some(url)) = (b.pages.borrow().get(prev), url_of(b.id, prev)) else {
        return;
    };
    let id = b.id;
    page.run_media_script(
        scripts::STATE,
        Box::new(move |json| {
            let playing = json.as_deref().and_then(parse_state).is_some_and(|s| s.playing);
            let Some(w) = win(id) else { return };
            let action = w.hub.borrow_mut().hidden(prev, true, playing, &url);
            apply(id, prev, action, true);
        }),
    );
    let _ = w;
}

fn toggle(window: u64) {
    let Some(b) = find(window) else { return };
    if let Some(tab) = b.shown() {
        set_pip(window, tab, None, false);
    }
}

fn menu() -> Vec<MenuItem> {
    vec![MenuItem {
        menu: "View",
        title: "Picture in picture".into(),
        key: "p".into(),
        modifiers: NSEventModifierFlags::Command | NSEventModifierFlags::Option,
        action: PIP,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(playing: bool, call: bool) -> MediaState {
        MediaState {
            title: "t".into(),
            artist: String::new(),
            host: "x.test".into(),
            playing,
            muted: false,
            can_next: false,
            can_prev: false,
            time: 0.0,
            duration: 10.0,
            mic: call.then_some(false),
            camera: None,
            tab: Uuid::new_v4(),
        }
    }

    #[test]
    fn one_card_for_the_latest_player_and_none_for_paused_media() {
        let now = Instant::now();
        let (a, b, idle, call) = (state(true, false), state(true, false), state(false, false), state(false, true));
        let started = HashMap::from([(a.tab, now - Duration::from_secs(9)), (b.tab, now - Duration::from_secs(1))]);
        let last = HashMap::from([(a.tab, now), (b.tab, now)]);
        assert_eq!(pick(&[&a, &b, &idle], now, &started, &last), Some(b.tab), "the newest player wins");
        assert_eq!(pick(&[&idle], now, &started, &last), None, "paused media gets no card");
        assert_eq!(pick(&[&idle, &call], now, &started, &last), Some(call.tab), "a call keeps its card");
        // Just paused: the card stays a moment, then goes.
        let mut paused = a.clone();
        paused.playing = false;
        let recent = HashMap::from([(a.tab, now - Duration::from_secs(2))]);
        assert_eq!(pick(&[&paused], now, &started, &recent), Some(a.tab));
        let old = HashMap::from([(a.tab, now - Duration::from_secs(6))]);
        assert_eq!(pick(&[&paused], now, &started, &old), None);
    }

    #[test]
    fn the_pip_menu_item_has_the_plan_shortcut() {
        let items = menu();
        assert_eq!(items[0].key, "p");
        assert_eq!(items[0].action, "media.pip");
        assert_eq!(
            items[0].modifiers,
            NSEventModifierFlags::Command | NSEventModifierFlags::Option
        );
    }
}
