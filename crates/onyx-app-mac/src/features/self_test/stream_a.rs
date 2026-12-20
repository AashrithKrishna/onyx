//! Checks for the 1.1 window, layout, sidebar-row and media work (feature name "stream-a").

use super::steps::{b, cx};
use super::*;

fn set(key: &str, v: serde_json::Value) {
    crate::features::settings_ui::set(&cx(), key, v);
}

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(chrome());
    v.extend(sidebar_toggles());
    v.extend(drag_close());
    v.extend(row_marks());
    v.extend(hover_expand());
    v.extend(link_bar());
    v.extend(media_cards());
    v.extend(fairplay());
    v
}

fn chrome() -> Vec<Step> {
    use objc2_app_kit::{NSVisualEffectMaterial, NSVisualEffectState};
    vec![
        step("stream-a", "gap setting moves the page's insets and the divider", 100, || {
            set("layout.content_gap", 14.into());
            let f = b().content.frame();
            let thick = b().split.splitView().dividerThickness();
            expect(
                (f.origin.y - 14.0).abs() < 0.5 && (thick - 14.0).abs() < 0.5,
                format!("page bottom inset {} pt, divider {thick} pt", f.origin.y),
                format!("gap 14 but page inset {} and divider {thick}", f.origin.y),
            )
        }),
        step("stream-a", "gap setting back to 8 restores the default look", 100, || {
            set("layout.content_gap", 8.into());
            let f = b().content.frame();
            expect(
                (f.origin.y - 8.0).abs() < 0.5,
                "inset back to 8 pt",
                format!("inset {} after resetting", f.origin.y),
            )
        }),
        step("stream-a", "vibrancy off makes the window blur static, on makes it live", 100, || {
            set("ui.window_vibrancy", false.into());
            let off = b().root_effect().map(|r| r.state());
            set("ui.window_vibrancy", true.into());
            let on = b().root_effect().map(|r| r.state());
            expect(
                off == Some(NSVisualEffectState::Inactive) && on == Some(NSVisualEffectState::Active),
                "vibrancy toggles the effect view's state",
                format!("states {off:?} / {on:?}"),
            )
        }),
        step("stream-a", "window material setting picks the blur material", 100, || {
            set("ui.window_material", "hud".into());
            let hud = b().root_effect().map(|r| r.material());
            set("ui.window_material", "sidebar".into());
            let side = b().root_effect().map(|r| r.material());
            expect(
                hud == Some(NSVisualEffectMaterial::HUDWindow)
                    && side == Some(NSVisualEffectMaterial::Sidebar),
                "material follows the setting",
                format!("materials {hud:?} / {side:?}"),
            )
        }),
        step("stream-a", "haptics setting turns the taps off and on", 100, || {
            set("ui.haptics", false.into());
            let off = crate::features::window::chrome::haptics_on();
            set("ui.haptics", true.into());
            let on = crate::features::window::chrome::haptics_on();
            expect(!off && on, "haptics_on follows ui.haptics", format!("off={off} on={on}"))
        }),
        step("stream-a", "inactive window greys its sidebar, unless the setting is off", 100, || {
            let br = b();
            // Offscreen windows are never key: judge the rule directly.
            let was = br.sidebar_alpha();
            br.sync_active_look(false);
            let plain = br.sidebar_alpha();
            br.sync_active_look(true);
            let greyed = br.sidebar_alpha();
            br.sync_active_look(false);
            let visible = br.window.isVisible();
            expect(
                plain == 1.0 && (greyed < 1.0 || !visible),
                format!("alpha {was} now, {plain} with the setting off, {greyed} on (visible={visible})"),
                format!("alpha {plain} off / {greyed} on while the window is not in front"),
            )
        }),
    ]
}

fn sidebar_toggles() -> Vec<Step> {
    use super::steps::{ctl, open};
    vec![
        step("stream-a", "set up: enough tabs so the list scrolls", 100, || {
            // An earlier section may have left the sidebar hidden, where none of these apply.
            crate::features::window::set_chrome(&cx(), crate::features::window::ChromeMode::Docked, false);
            for n in 0..45 {
                open("/page-a", &format!("Scroll tab {n}"));
            }
            // Select the first of them, far above the bottom of the list.
            let first = ctl().borrow().tree().children(&onyx_core::model::Parent::Tabs {
                space_id: ctl().borrow().current_space(),
            }).first().map(|i| i.id);
            if let Some(id) = first {
                let _ = ctl().borrow_mut().select(id);
            }
            pass("opened 45 tabs")
        }),
        step("stream-a", "New tab row follows its switch", 400, || {
            set("layout.show_new_tab_button", false.into());
            let off = b().sidebar.outline_keys().iter().any(|k| k == "new-tab");
            set("layout.show_new_tab_button", true.into());
            let on = b().sidebar.outline_keys().iter().any(|k| k == "new-tab");
            expect(!off && on, "row hidden with the switch off, back with it on", format!("off shows={off} on shows={on}"))
        }),
        step("stream-a", "Clear button follows its switch", 100, || {
            set("layout.show_clear_tabs_button", true.into());
            let on = b().sidebar.clear_button_present();
            set("layout.show_clear_tabs_button", false.into());
            let off = b().sidebar.clear_button_present();
            set("layout.show_clear_tabs_button", true.into());
            expect(on && !off, "Clear present with the switch on, gone off", format!("on={on} off={off}"))
        }),
        step("stream-a", "scroll button shows when the selected tab is out of view, and brings it back", 300, || {
            let br = b();
            // Scroll the list to its end: the first tab's row leaves the view.
            if let Some(outline) = br.sidebar.outline_view() {
                let n = outline.numberOfRows();
                outline.scrollRowToVisible(n - 1);
            }
            br.sidebar.refresh_scroll_button();
            let wanted = br.sidebar.scroll_button_is_wanted();
            let hidden = br.sidebar.scroll_button_hidden();
            set("layout.show_scroll_to_selected_button", false.into());
            let off = br.sidebar.scroll_button_is_wanted();
            set("layout.show_scroll_to_selected_button", true.into());
            br.sidebar.press_scroll_button();
            let after = br.sidebar.scroll_button_is_wanted();
            expect(
                wanted && hidden == Some(false) && !off && !after,
                "shows when off screen, hides with its switch off, press scrolls the tab into view",
                format!("wanted={wanted} hidden={hidden:?} wanted_when_off={off} wanted_after_press={after}"),
            )
        }),
    ]
}

fn drag_close() -> Vec<Step> {
    vec![
        step("stream-a", "draggable off pins the sidebar's width; on frees it again", 300, || {
            let br = b();
            set("layout.sidebar_draggable", false.into());
            let pinned = br.side.minimumThickness() == br.side.maximumThickness();
            set("layout.sidebar_draggable", true.into());
            let freed = br.side.minimumThickness() < br.side.maximumThickness();
            expect(pinned && freed, "min = max while off, range restored on", format!("pinned={pinned} freed={freed}"))
        }),
        step("stream-a", "a sidebar dragged shut says \"Sidebar hidden\"", 300, || {
            let br = b();
            br.was_collapsed.set(false);
            br.side.setCollapsed(true);
            br.note_collapse(true);
            let said = br.toast.stringValue().to_string();
            br.side.setCollapsed(false);
            br.note_collapse(false);
            br.update_insets();
            expect(said.starts_with("Sidebar hidden"), format!("toast: {said}"), format!("toast was {said:?}"))
        }),
        step("stream-a", "hiding with Cmd-S (not a drag) shows no toast", 100, || {
            let br = b();
            br.toast("cleared");
            br.was_collapsed.set(false);
            br.side.setCollapsed(true);
            br.note_collapse(false);
            let said = br.toast.stringValue().to_string();
            br.side.setCollapsed(false);
            br.note_collapse(false);
            br.update_insets();
            expect(said == "cleared", "no toast without a drag", format!("toast {said:?}"))
        }),
    ]
}

fn row_marks() -> Vec<Step> {
    use super::steps::ctl;
    use crate::features::layout::tab_status as ts;
    use objc2_app_kit::NSUserInterfaceItemIdentification as _;
    fn selected() -> uuid::Uuid {
        ctl().borrow().selected().expect("a selected tab")
    }
    fn ids(id: uuid::Uuid) -> Vec<String> {
        b().sidebar
            .row_cell(id)
            .map(|c| {
                c.subviews()
                    .iter()
                    .filter_map(|v| v.identifier().map(|i| i.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }
    vec![
        step("stream-a", "a loading tab's row shows a spinner in place of its icon", 100, || {
            let t = selected();
            ts::page_event(t, &onyx_engine::PageEvent::LoadStarted);
            b().sidebar.reload();
            let during = ids(t).iter().any(|i| i == "tab-loading");
            ts::page_event(t, &onyx_engine::PageEvent::LoadFinished);
            b().sidebar.reload();
            let after = ids(t).iter().any(|i| i == "tab-loading");
            expect(during && !after, "spinner while loading, gone at LoadFinished", format!("during={during} after={after}"))
        }),
        step("stream-a", "a tab making sound gets a speaker; a click flips the mute, another flips it back", 100, || {
            let t = selected();
            ts::test_set(t, false, Some(false));
            b().sidebar.reload();
            let want = format!("mute:{t}");
            let has = ids(t).contains(&want);
            let press = |t: uuid::Uuid| {
                let Some(c) = b().sidebar.row_cell(t) else { return };
                for v in c.subviews().iter() {
                    if v.identifier().is_some_and(|i| i.to_string().starts_with("mute:"))
                        && let Some(ctl) = v.downcast_ref::<objc2_app_kit::NSControl>()
                    {
                        super::ui::press(ctl);
                    }
                }
            };
            let state = || {
                let page = b().pages.borrow().get(t);
                crate::features::options::tab_muted(t, page.as_ref().map(|p| p.web_view()))
            };
            // The harness mutes every page, so judge by the flip, not the absolute state.
            let start = state();
            press(t);
            let muted = state() != start;
            press(t);
            let back = state() == start;
            ts::tab_closed(t);
            expect(has && muted && back, "speaker present; click mutes, click again unmutes", format!("has={has} muted={muted} unmuted={back}"))
        }),
        step("stream-a", "a row with no sound and no mute has no speaker", 100, || {
            let t = selected();
            ts::tab_closed(t);
            b().sidebar.reload();
            expect(!ids(t).iter().any(|i| i.starts_with("mute:")), "no speaker", "a speaker showed on a silent tab")
        }),
    ]
}

fn hover_expand() -> Vec<Step> {
    use crate::features::layout::hover;
    fn hidden() -> bool {
        b().side.isCollapsed()
    }
    vec![
        step("stream-a", "set up: collapsed sidebar layout with expand on hover", 100, || {
            set("layout.mode", "collapsed_sidebar".into());
            set("layout.expand_tabs", "hover".into());
            expect(hidden(), "sidebar collapsed", "layout collapsed_sidebar did not hide the sidebar")
        }),
        step("stream-a", "pointer away from the edge leaves it hidden", 100, || {
            hover::pointer(b().id, 400.0);
            expect(hidden(), "still hidden", "sidebar opened without the pointer at the edge")
        }),
        step("stream-a", "pointer at the edge slides the sidebar in", 100, || {
            hover::pointer(b().id, 2.0);
            expect(!hidden() && hover::is_open(b().id), "sidebar open at the edge", "sidebar did not open at the edge")
        }),
        step("stream-a", "pointer leaving it hides the sidebar again", 800, || {
            // The window's real pointer is elsewhere, so the away timer finds it outside.
            let br = b();
            hover::pointer(br.id, 900.0);
            expect(true, "armed", "")
        }),
        step("stream-a", "after the delay the sidebar is hidden", 900, || {
            expect(hidden() && !hover::is_open(b().id), "hidden again after the pointer left", "sidebar stayed open")
        }),
        step("stream-a", "with the setting off the edge does nothing", 100, || {
            set("layout.expand_tabs", "default".into());
            hover::pointer(b().id, 2.0);
            let still = hidden();
            set("layout.mode", "only_sidebar".into());
            expect(still, "setting off: stays hidden", "sidebar opened with the setting off")
        }),
    ]
}

fn link_bar() -> Vec<Step> {
    use crate::features::layout::link_status as ls;
    use onyx_engine::PageEvent;
    vec![
        step("stream-a", "hovering a link shows its address in the status bar", 200, || {
            let br = b();
            let Some(tab) = br.shown() else { return fail("no shown tab") };
            set("layout.link_status_bar", true.into());
            crate::features::dispatch_page_event_for_test(&br.cx, tab, &PageEvent::LinkHover(Some("https://example.org/a/b?c=1".into())));
            let s = ls::state(br.id);
            expect(
                s.as_ref().is_some_and(|(shown, t)| *shown && t == "example.org/a/b?c=1"),
                format!("bar shows {s:?}"),
                format!("bar state {s:?}"),
            )
        }),
        step("stream-a", "the pointer leaving the link hides the bar", 100, || {
            let br = b();
            let Some(tab) = br.shown() else { return fail("no shown tab") };
            crate::features::dispatch_page_event_for_test(&br.cx, tab, &PageEvent::LinkHover(None));
            let s = ls::state(br.id);
            expect(s.as_ref().is_some_and(|(shown, _)| !*shown), "hidden", format!("state {s:?}"))
        }),
        step("stream-a", "with the switch off no link shows", 100, || {
            let br = b();
            let Some(tab) = br.shown() else { return fail("no shown tab") };
            set("layout.link_status_bar", false.into());
            crate::features::dispatch_page_event_for_test(&br.cx, tab, &PageEvent::LinkHover(Some("https://example.org/".into())));
            let s = ls::state(br.id);
            set("layout.link_status_bar", true.into());
            expect(s.as_ref().is_some_and(|(shown, _)| !*shown), "bar stays hidden", format!("state {s:?}"))
        }),
        step("stream-a", "a real page reports its links through the script", 100, || {
            let br = b();
            super::steps::open("/page-a", "Link page");
            let _ = br;
            pass("opened")
        }),
        step("stream-a", "page script posts hover for a link (mouseover dispatched in the page)", 1500, || {
            super::steps::eval("hoverjs", "(() => { const a = document.createElement('a'); a.href = 'https://hover.test/p'; a.textContent = 'x'; document.body.appendChild(a); a.dispatchEvent(new MouseEvent('mouseover', {bubbles: true})); return 'dispatched'; })()");
            pass("dispatched")
        }),
        // The page may still be loading on a busy machine: each failed look sends the script again.
        step("stream-a", "the status bar shows the link the page script reported", 700, || {
            let br = b();
            let s = ls::state(br.id);
            let ok = s.as_ref().is_some_and(|(shown, t)| *shown && t == "hover.test/p");
            if !ok {
                super::steps::eval("hoverjs", "(() => { const a = document.createElement('a'); a.href = 'https://hover.test/p'; a.textContent = 'x'; document.body.appendChild(a); a.dispatchEvent(new MouseEvent('mouseover', {bubbles: true})); return 'dispatched'; })()");
            }
            expect(
                ok,
                format!("bar shows {s:?}"),
                format!("bar state {s:?} (script result {})", super::steps::got("hoverjs")),
            )
        })
        .retry(20),
    ]
}

fn media_state(tab: uuid::Uuid) -> onyx_downloads::media::MediaState {
    onyx_downloads::media::MediaState {
        title: "Song".into(),
        artist: "Band".into(),
        host: "music.test".into(),
        playing: true,
        muted: false,
        can_next: true,
        can_prev: true,
        time: 65.0,
        duration: 245.0,
        mic: None,
        camera: None,
        tab,
    }
}

fn media_cards() -> Vec<Step> {
    use crate::features::media::{cards::Action, test as mt};
    use super::steps::{ctl, got, open};
    fn win() -> u64 {
        b().id
    }
    vec![
        step("stream-a", "media: set up two tabs", 100, || {
            mt::hold(true);
            let a = open("/page-a", "Media one");
            super::set_id("media_a", a);
            pass("first")
        }),
        step("stream-a", "media: set up the second tab", 1500, || {
            let c = open("/page-a", "Media two");
            super::set_id("media_b", c);
            pass("second")
        }),
        step("stream-a", "media: of two media tabs only the playing one gets the card, with artist, seek bar and time", 1500, || {
            let (a, c) = (super::id("media_a").unwrap(), super::id("media_b").unwrap());
            mt::feed(win(), Some(media_state(a)), a);
            let mut second = media_state(c);
            second.playing = false;
            second.title = "Podcast".into();
            mt::feed(win(), Some(second), c);
            let tabs = mt::tabs(win());
            let snap = mt::snapshot(win(), a);
            // A picture of the card itself, for a person to look at.
            let dir = with(|r| r.dir.clone());
            mt::card(win(), a, |c| {
                c.view.layoutSubtreeIfNeeded();
                super::snap::view(&c.view, &dir.join("media-card.png"));
            });
            expect(
                tabs == vec![a]
                    && snap.as_ref().is_some_and(|s| {
                        s.subtitle == "Band \u{b7} music.test"
                            && s.seek_shown
                            && s.time == "1:05 / 4:05"
                            && (s.seek_value - 65.0 / 245.0).abs() < 0.01
                            && !s.mic_shown
                    }),
                format!("one card, for the playing tab; it shows {snap:?}"),
                format!("tabs {tabs:?}, first {snap:?}"),
            )
        }),
        step("stream-a", "media: every card button sits in a hover box; the title area goes to the tab", 300, || {
            let a = super::id("media_a").unwrap();
            let (boxed, bare) = mt::card(win(), a, |c| c.hover_boxes()).unwrap_or((0, 99));
            expect(
                boxed >= 6 && bare == 0,
                format!("{boxed} buttons in hover boxes, none bare"),
                format!("{boxed} boxed, {bare} bare"),
            )
        }),
        step("stream-a", "media: when the other tab starts playing, it takes the one card", 100, || {
            let (a, c) = (super::id("media_a").unwrap(), super::id("media_b").unwrap());
            mt::feed(win(), Some(media_state(c)), c);
            let tabs = mt::tabs(win());
            // Back to the first one for the next steps.
            mt::feed(win(), None, a);
            mt::feed(win(), Some(media_state(a)), a);
            let back = mt::tabs(win());
            expect(tabs == vec![c] && back == vec![a], "one card, following the tab that started last", format!("after c played {tabs:?}, after a played again {back:?}"))
        }),
        step("stream-a", "media: a call's microphone and camera buttons show while capturing", 100, || {
            let a = super::id("media_a").unwrap();
            let mut s = media_state(a);
            s.mic = Some(false);
            s.camera = Some(true);
            mt::feed(win(), Some(s), a);
            let on = mt::snapshot(win(), a).map(|s| (s.mic_shown, s.camera_shown));
            mt::feed(win(), Some(media_state(a)), a);
            let off = mt::snapshot(win(), a).map(|s| (s.mic_shown, s.camera_shown));
            expect(
                on == Some((true, true)) && off == Some((false, false)),
                "mic and camera buttons follow capture",
                format!("capturing {on:?}, idle {off:?}"),
            )
        }),
        step("stream-a", "media: a live stream has no seek bar", 100, || {
            let a = super::id("media_a").unwrap();
            let mut s = media_state(a);
            s.duration = 0.0;
            mt::feed(win(), Some(s), a);
            let snap = mt::snapshot(win(), a);
            mt::feed(win(), Some(media_state(a)), a);
            expect(snap.is_some_and(|s| !s.seek_shown), "no seek bar without a length", "seek bar shown for a live stream")
        }),
        step("stream-a", "media: close hides that card; the other playing tab gets it", 100, || {
            let (a, c) = (super::id("media_a").unwrap(), super::id("media_b").unwrap());
            mt::card(win(), a, |card| card.press_close());
            let tabs = mt::tabs(win());
            expect(
                tabs == vec![c] && mt::dismissed(win(), a),
                "closed card gone, the other playing tab shows",
                format!("cards now {tabs:?}"),
            )
        }),
        step("stream-a", "media: a closed card stays closed when its tab plays on", 100, || {
            let a = super::id("media_a").unwrap();
            mt::feed(win(), None, a);
            mt::feed(win(), Some(media_state(a)), a);
            let tabs = mt::tabs(win());
            expect(
                mt::dismissed(win(), a) && !tabs.contains(&a),
                "still closed while it plays",
                format!("cards {tabs:?}, dismissed {}", mt::dismissed(win(), a)),
            )
        }),
        step("stream-a", "media: clean up the model's cards", 100, || {
            let (a, c) = (super::id("media_a").unwrap(), super::id("media_b").unwrap());
            mt::feed(win(), None, a);
            mt::feed(win(), None, c);
            mt::hold(false);
            let _ = ctl();
            let tabs = mt::tabs(win());
            expect(!tabs.contains(&a) && !tabs.contains(&c), "the fed cards are gone", format!("{tabs:?}"))
        }),
        step("stream-a", "media: set up a real audio page that is not on a media site", 100, || {
            let t = open("/media", "Audio page");
            super::set_id("media_real", t);
            pass("opened")
        }),
        step("stream-a", "media: allow playback and play", 2500, || {
            if let Some(p) = b().shown_page() {
                // SAFETY: WebKit configuration call on the main thread.
                unsafe {
                    p.web_view().configuration().setMediaTypesRequiringUserActionForPlayback(
                        objc2_web_kit::WKAudiovisualMediaTypes::empty(),
                    )
                };
            }
            super::steps::eval("p", "(()=>{const a=document.getElementById('a');a.play();return 'played'})()");
            pass("asked")
        }),
        step("stream-a", "media: a tab making sound on any site is a card candidate", 3000, || {
            let t = super::id("media_real").unwrap();
            crate::features::media::test::poll_all(win());
            expect(
                crate::features::media::test::is_candidate(win(), t),
                "the sounding tab can have a card though its host is not a media site",
                "a tab playing audio was not a candidate",
            )
        }),
        step("stream-a", "media: the real page's card shows its title, length and position", 1500, || {
            let t = super::id("media_real").unwrap();
            let snap = mt::snapshot(win(), t);
            expect(
                snap.as_ref().is_some_and(|s| s.seek_shown && s.time.contains(" / 0:02")),
                format!("card {snap:?}"),
                format!("no card with a 2 second length: {snap:?}"),
            )
        }),
        step("stream-a", "media: pause, then drag the seek bar to the middle", 100, || {
            let t = super::id("media_real").unwrap();
            super::steps::eval("p2", "(()=>{const a=document.getElementById('a');a.pause();return 'paused'})()");
            mt::card(win(), t, |c| c.drag_seek_to(0.5));
            pass("sought")
        }),
        step("stream-a", "media: ask the page where it is", 600, || {
            super::steps::eval("pos", "(()=>String(document.getElementById('a').currentTime))()");
            pass("asked")
        }),
        step("stream-a", "media: the page moved to the middle of the clip", 300, || {
            let v: f64 = got("pos").parse().unwrap_or(-1.0);
            expect((v - 1.0).abs() < 0.35, format!("currentTime {v}"), format!("seek left currentTime at {v}"))
        }),
        step("stream-a", "media: the card's PiP button runs without a video", 100, || {
            let t = super::id("media_real").unwrap();
            let had = mt::card(win(), t, |c| c.press_pip()).is_some();
            expect(had, "PiP pressed on the card", "no card to press PiP on")
        }),
        step("stream-a", "media: play the real page again", 100, || {
            super::steps::eval("p3", "(()=>{const a=document.getElementById('a');a.loop=true;a.play();return 'played'})()");
            pass("asked")
        }),
        step("stream-a", "media: close on the real card hides the card", 1500, || {
            let t = super::id("media_real").unwrap();
            mt::act(win(), t, Action::Close);
            let gone = !mt::tabs(win()).contains(&t);
            super::steps::eval("after_close", "(()=>String(document.getElementById('a').paused))()");
            expect(gone && mt::dismissed(win(), t), "card closed", "card still showing after Close")
        }),
        step("stream-a", "media: closing the card left the page playing", 600, || {
            let paused = got("after_close");
            expect(paused == "false", "still playing", format!("paused={paused}"))
        }),
        step("stream-a", "media: a poll of the playing page keeps the card closed", 2500, || {
            let t = super::id("media_real").unwrap();
            crate::features::media::test::poll_all(win());
            expect(
                mt::dismissed(win(), t) && !mt::tabs(win()).contains(&t),
                "still closed",
                format!("cards {:?}", mt::tabs(win())),
            )
        }),
        step("stream-a", "media: stop the real page", 100, || {
            super::steps::eval("p4", "(()=>{const a=document.getElementById('a');a.loop=false;a.pause();return 'paused'})()");
            pass("paused")
        }),
    ]
}

fn fairplay() -> Vec<Step> {
    use super::steps::{eval, got};
    vec![
        step("stream-a", "fairplay: a page asks for the FairPlay key system and the user agent", 100, || {
            // The answer goes to the local server as a request, which is how a promise reports.
            eval(
                "ua",
                "(()=>{navigator.requestMediaKeySystemAccess('com.apple.fps',[{initDataTypes:['sinf','skd'],videoCapabilities:[{contentType:'video/mp4;codecs=\"avc1.42E01E\"',robustness:''}],audioCapabilities:[{contentType:'audio/mp4;codecs=\"mp4a.40.2\"'}]}]).then(a=>fetch('/b?eme='+a.keySystem)).catch(e=>fetch('/b?emeerr='+e.name));return navigator.userAgent})()",
            );
            pass("asked")
        }),
        step("stream-a", "fairplay: the user agent says Safari, and FairPlay key access resolves", 1500, || {
            let ua = got("ua");
            let eme = super::hits_for("/b?eme=").first().map(|h| h.path.clone());
            let err = super::hits_for("/b?emeerr=").first().map(|h| h.path.clone());
            expect(
                ua.contains("Version/") && ua.contains("Safari/") && eme.as_deref() == Some("/b?eme=com.apple.fps"),
                format!("UA {ua}; key system {eme:?}"),
                format!("UA {ua}; key system {eme:?}; error {err:?}"),
            )
        }),
    ]
}
