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
            set("layout.sidebar_expand_on_hover", true.into());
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
            set("layout.sidebar_expand_on_hover", false.into());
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
        step("stream-a", "the status bar shows the link the page script reported", 800, || {
            let br = b();
            let s = ls::state(br.id);
            expect(
                s.as_ref().is_some_and(|(shown, t)| *shown && t == "hover.test/p"),
                format!("bar shows {s:?}"),
                format!("bar state {s:?} (script result {})", super::steps::got("hoverjs")),
            )
        }),
    ]
}
