//! Step 13c: the media-controls card and picture-in-picture.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-13.md` (Tasks 13 to 15).
//!
//! The card sits in the sidebar while a tab on a media site has media, following the tab that
//! is playing; it asks that one tab every two seconds, and nothing at all when no media site is
//! open. Picture-in-picture is the system's: a toolbar button and a menu item (Cmd-Option-P),
//! and, if `media.auto_pip` is on, leaving a tab that is playing on an allowed site. Docking
//! the video in the sidebar is not built (see `pip_panel.rs`).

pub mod controls_card;
pub mod pip_panel;
pub mod pip_policy;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2_app_kit::{NSAccessibility, NSButton, NSEventModifierFlags, NSImage, NSView};
use objc2_foundation::NSString;
use onyx_browser::Event;
use onyx_downloads::media::{MediaState, is_media_host, parse_state, scripts};
use onyx_downloads::pip::PipAction;
use onyx_engine::caps::{PageMedia, PagePip};
use onyx_engine::PageEvent;
use onyx_settings::{Key, Registry as Settings};
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::{find, for_context};
use crate::features::{Feature, MenuItem};
use controls_card::{Button, Card, Runner, Tracker};
use pip_policy::PipHub;

pub struct Media;

pub static FEATURE: Media = Media;

const PIP: &str = "media.pip";
const POLL: Duration = Duration::from_secs(2);

static KEYS: OnceLock<(Key<bool>, Key<bool>)> = OnceLock::new();

fn controls_on(cx: &AppContext) -> bool {
    KEYS.get().is_none_or(|(c, _)| cx.settings.borrow().get(c))
}

fn auto_pip_on(cx: &AppContext) -> bool {
    KEYS.get().is_some_and(|(_, a)| cx.settings.borrow().get(a))
}

struct Win {
    id: u64,
    card: Card,
    pip_button: Retained<NSButton>,
    _target: Retained<FnTarget>,
    tracker: RefCell<Tracker>,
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
    if let (Some(w), Some(tab)) = (crate::features::window::browser().and_then(|b| win(b.id)), TEST_TAB.get()) {
        w.poll_tab(tab);
    }
}

/// Self-test hook: the card's mute button label while the card shows.
pub fn test_card_mute_label() -> Option<String> {
    crate::features::window::browser().and_then(|b| win(b.id)).and_then(|w| w.card.shown_mute_label())
}

/// Self-test hook: presses the card's mute button.
pub fn test_press_mute() {
    if let Some(b) = crate::features::window::browser() {
        press(b.id, Button::Mute);
    }
}

/// Tabs of this window, awake and on a media site.
fn media_tabs(id: u64) -> Vec<Uuid> {
    let Some(b) = find(id) else { return Vec::new() };
    let pages = b.pages.borrow();
    // The self-test follows one tab alone, so other media tabs never take the card.
    if let Some(t) = TEST_TAB.get() {
        return pages.ids().into_iter().filter(|x| *x == t).collect();
    }
    pages
        .ids()
        .into_iter()
        .filter(|t| pages.page_info(*t).and_then(|(u, _)| u).is_some_and(|u| is_media_host(&u)))
        .collect()
}

fn url_of(id: u64, tab: Uuid) -> Option<Url> {
    find(id)?.pages.borrow().page_info(tab).and_then(|(u, _)| u)
}

impl Win {
    fn refresh_card(&self) {
        let Some(b) = find(self.id) else { return };
        let tabs = media_tabs(self.id);
        let tracker = self.tracker.borrow();
        self.card.show(controls_on(&b.cx), tracker.active(&tabs));
    }

    /// Asks one media tab for its state, then redraws the card.
    fn poll_once(self: &Rc<Self>) {
        let tabs = media_tabs(self.id);
        let Some(tab) = self.tracker.borrow_mut().next_to_poll(&tabs) else {
            return self.refresh_card();
        };
        self.poll_tab(tab);
    }

    /// Asks `tab` for its state, then redraws the card.
    fn poll_tab(self: &Rc<Self>, tab: Uuid) {
        let Some(page) = find(self.id).and_then(|b| b.pages.borrow().get(tab)) else {
            return;
        };
        let page_muted = crate::features::options::tab_muted(tab, Some(page.web_view()));
        let (me, host) = (
            self.id,
            url_of(self.id, tab)
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_default(),
        );
        page.run_media_script(
            scripts::STATE,
            Box::new(move |json| {
                let Some(w) = win(me) else { return };
                let state = json.as_deref().and_then(parse_state).map(|p| MediaState {
                    title: p.title,
                    host,
                    playing: p.playing,
                    // The page-level mute, the same one the tab menu flips.
                    muted: page_muted,
                    can_next: p.can_next,
                    can_prev: p.can_prev,
                    tab,
                });
                w.tracker.borrow_mut().update(tab, state);
                w.refresh_card();
            }),
        );
    }

    /// Starts the two-second poll if it is not running and a media site is open.
    fn ensure_polling(self: &Rc<Self>) {
        let on = find(self.id).is_some_and(|b| controls_on(&b.cx));
        if self.polling.get() || !on || media_tabs(self.id).is_empty() {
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
            if !on || media_tabs(window).is_empty() {
                // Nothing to watch: stop, and take the card away.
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
            // Not now: the caller still holds the tracker, and a poll borrows it to write.
            dispatch2::DispatchQueue::main().exec_async(move || {
                if let Some(w) = win(me) {
                    w.poll_once();
                }
            });
            return;
        }
        page.run_media_script(
            script,
            Box::new(move |_| {
                if let Some(w) = win(me) {
                    w.poll_once();
                }
            }),
        );
    }
}

fn press(window: u64, b: Button) {
    let Some(w) = win(window) else { return };
    let tabs = media_tabs(window);
    controls_card::press(&w.tracker.borrow(), &tabs, b, &PageRunner(window));
}

fn go_to_tab(window: u64) {
    let (Some(w), Some(b)) = (win(window), find(window)) else {
        return;
    };
    let tabs = media_tabs(window);
    let tab = w.tracker.borrow().active(&tabs).map(|s| s.tab);
    if let Some(tab) = tab
        && let Err(e) = b.controller.borrow_mut().select(tab)
    {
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
        let card = Card::new(cx.mtm, &target, move |btn| press(id, btn), move || go_to_tab(id));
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
                    card,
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
            .map(|w| vec![Retained::into_super(w.card.view.clone())])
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
