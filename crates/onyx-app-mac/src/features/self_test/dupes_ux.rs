//! Duplicate tabs and the padlock switches: the "Already open in" note and its Switch, "Close
//! duplicate tabs" with one Undo for all, the padlock popover's two switches, and the automatic
//! lighter mode at the Maximum level.

use std::cell::Cell;

use objc2::msg_send;
use objc2::runtime::AnyObject;
use uuid::Uuid;

use super::steps::{b, ctl, open};
use super::ui;
use super::*;

const SECTION: &str = "dupes ux";

thread_local! {
    static FIRST: Cell<Uuid> = const { Cell::new(Uuid::nil()) };
    static TABS: Cell<usize> = const { Cell::new(0) };
}

fn live_tabs() -> usize {
    let c = ctl();
    let c = c.borrow();
    c.tree().items.iter().filter(|i| i.deleted_at.is_none() && !i.is_folder()).count()
}

fn toast_text() -> String {
    let bw = b();
    if bw.toast.isHidden() { String::new() } else { bw.toast.stringValue().to_string() }
}

fn switch_button() {
    // SAFETY: the window's actions implement `switchToDuplicate:`; nil sender.
    unsafe { msg_send![b().actions(), switchToDuplicate: None::<&AnyObject>] }
}

fn undo_button() {
    // SAFETY: the window's actions implement `undoClosed:`; nil sender.
    unsafe { msg_send![b().actions(), undoClosed: None::<&AnyObject>] }
}

/// Earlier sections leave duplicate pages (and a hundred tabs): close them first, with the
/// "ask before closing 5 or more" question off, so this section counts only its own copies.
fn clear_old_duplicates() {
    let warn = |on: bool| {
        let c = ctl();
        let mut p = c.borrow().prefs().clone();
        p.warn_close_many = on;
        c.borrow_mut().set_prefs(p);
    };
    warn(false);
    crate::features::dispatch_action(&crate::context::context().expect("context"), "close-duplicate-tabs");
    warn(true);
}

fn setting(key: &str) -> serde_json::Value {
    let cx = crate::context::context().expect("context");
    cx.settings.borrow().value_json(key).unwrap_or_default()
}

pub fn steps() -> Vec<Step> {
    vec![
        step(SECTION, "duplicates left by earlier sections are closed first", 1200, || {
            clear_old_duplicates();
            pass("cleared")
        }),
        step(SECTION, "opening an open page again says where it already is", 600, || {
            crate::features::import_tour::welcome::dismiss();
            let first = open("/p?t=DupOne", "DupOne");
            let _other = open("/p?t=DupTwo", "DupTwo");
            FIRST.set(first);
            TABS.set(live_tabs());
            b().open_tab(url("/p?t=DupOne&utm_source=again"));
            let text = toast_text();
            shot("dupes-already-open");
            expect(
                text.starts_with("Already open in ") && live_tabs() == TABS.get() + 1,
                format!("toast: {text}"),
                format!("no 'Already open in' note: {text:?}"),
            )
        }),
        step(SECTION, "Switch selects the tab that was already open", 300, || {
            switch_button();
            let now = ctl().borrow().selected();
            expect(now == Some(FIRST.get()), "switched", format!("selected {now:?}, wanted {:?}", FIRST.get()))
        }),
        step(SECTION, "a page that is not open gets no note", 300, || {
            b().toast("x");
            b().open_tab(url("/p?t=DupThree"));
            let text = toast_text();
            expect(text == "x", "no note", format!("unexpected note {text:?}"))
        }),
        step(SECTION, "Close duplicate tabs closes the copy and keeps the one on screen", 500, || {
            // One copy exists (opened above); the original is selected.
            let before = live_tabs();
            crate::features::dispatch_action(&crate::context::context().expect("context"), "close-duplicate-tabs");
            let text = toast_text();
            shot("dupes-closed");
            let kept = ctl().borrow().tree().item(FIRST.get()).is_some_and(|i| i.deleted_at.is_none());
            expect(
                kept && live_tabs() == before - 1 && text == "1 duplicate tab closed",
                format!("closed one copy: {text}"),
                format!("kept={kept} tabs {before}->{} toast {text:?}", live_tabs()),
            )
        }),
        step(SECTION, "an older closed tab exists that Undo must leave alone", 800, || {
            let old = open("/p?t=DupOlder", "DupOlder");
            let _ = ctl().borrow_mut().close(old);
            pass("closed")
        }),
        step(SECTION, "Undo brings every closed copy back at once, and no older tab", 400, || {
            for _ in 0..2 {
                b().open_tab(url("/p?t=DupOne"));
            }
            let _ = ctl().borrow_mut().select(FIRST.get());
            TABS.set(live_tabs());
            crate::features::dispatch_action(&crate::context::context().expect("context"), "close-duplicate-tabs");
            let closed = TABS.get() - live_tabs();
            undo_button();
            expect(
                closed == 2 && live_tabs() == TABS.get(),
                format!("closed {closed}, undo restored {}", live_tabs()),
                format!("closed {closed}; after Undo {} of {} tabs", live_tabs(), TABS.get()),
            )
        }),
        step(SECTION, "the padlock popover has the two switches", 600, || {
            let _ = ctl().borrow_mut().select(FIRST.get());
            if !crate::features::command_bar::site_info::open_popover(b().id) {
                return fail("no padlock popover");
            }
            let Some(v) = crate::features::command_bar::site_info::popover_view() else { return fail("no popover view") };
            let both = ui::find(&v, "Ad blocker on this site").is_some() && ui::find(&v, "Lighter mode").is_some();
            // The popover's own backdrop is not part of the view: draw it in the light look.
            use objc2_app_kit::NSAppearanceCustomization as _;
            // SAFETY: an immutable extern static naming the light appearance.
            let aqua = objc2_app_kit::NSAppearance::appearanceNamed(unsafe { objc2_app_kit::NSAppearanceNameAqua });
            v.setAppearance(aqua.as_deref());
            let dir = with(|r| r.dir.clone());
            super::snap::view(&v, &dir.join("dupes-padlock.png"));
            expect(both, "switches shown (shot dupes-padlock)", "the popover lacks the Ad blocker or Lighter mode switch")
        }),
        step(SECTION, "the Lighter mode switch saves the site and the ad blocker switch allowlists it", 500, || {
            let Some(v) = crate::features::command_bar::site_info::popover_view() else { return fail("no popover view") };
            if let Some(c) = ui::find(&v, "Lighter mode") {
                ui::press(&c);
            }
            if let Some(c) = ui::find(&v, "Ad blocker on this site") {
                ui::press(&c);
            }
            let lighter = setting("page.lighter_sites");
            let allow = setting("adblock.allowlist");
            let host_in = |v: &serde_json::Value| v.as_array().is_some_and(|a| a.iter().any(|h| h == "127.0.0.1"));
            expect(
                host_in(&lighter) && host_in(&allow),
                "both saved",
                format!("lighter {lighter}, allowlist {allow}"),
            )
        }),
        step(SECTION, "turning both switches off again clears the lists", 500, || {
            // The popover was left open: its checkboxes now read On; press them to switch off.
            let Some(v) = crate::features::command_bar::site_info::popover_view() else { return fail("no popover view") };
            for label in ["Lighter mode", "Ad blocker on this site"] {
                if let Some(c) = ui::find(&v, label) {
                    ui::press(&c);
                }
            }
            crate::features::command_bar::site_info::close_popover();
            let lighter = setting("page.lighter_sites");
            let allow = setting("adblock.allowlist");
            expect(
                lighter == serde_json::json!([]) && allow == serde_json::json!([]),
                "lists empty",
                format!("lighter {lighter}, allowlist {allow}"),
            )
        }),
        step(SECTION, "at Maximum, reading sites open lighter and web apps do not", 400, || {
            crate::features::settings_ui::set(&crate::context::context().expect("context"), "memory.saving_level", serde_json::json!("maximum"));
            let l = |s: &str| crate::features::security::lighter_for(&url::Url::parse(s).unwrap());
            let on = l("https://en.wikipedia.org/wiki/Rust") && l("https://docs.rs/url");
            let off = !l("https://mail.google.com/") && !l("https://github.com/") && !l("https://docs.google.com/document/d/1");
            crate::features::settings_ui::set(&crate::context::context().expect("context"), "memory.saving_level", serde_json::json!("balanced"));
            let back = !l("https://en.wikipedia.org/wiki/Rust");
            expect(on && off && back, "reading sites only, and only at Maximum", format!("reading {on}, apps off {off}, balanced off {back}"))
        }),
    ]
}
