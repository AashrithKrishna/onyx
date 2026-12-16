//! The tab hover card: it closes when the space changes or the Library opens, and fits its text.

use std::cell::Cell;

use objc2_app_kit::NSOutlineView;
use objc2_foundation::NSRect;

use super::steps::{b, ctl, open, space};
use super::*;

thread_local! {
    static BASE: Cell<u64> = const { Cell::new(0) };
}

/// Hovers a row of the sidebar's tab outline, by the path the sidebar's mouse handler calls.
fn hover(tab: Uuid) -> bool {
    let Some(outline) = super::swipe::outline() else {
        return false;
    };
    let rect = outline
        .downcast_ref::<NSOutlineView>()
        .map_or(NSRect::ZERO, |o| o.rectOfRow(0));
    b().hover_row(Some(tab), &outline, rect);
    true
}

fn shown() -> u64 {
    b().preview.shown_count()
}

fn tab() -> Uuid {
    id("hover tab").unwrap_or_default()
}

/// The status badges drawn in the tab outline: (symbol, VoiceOver label).
fn badges() -> Vec<(String, String)> {
    use objc2_app_kit::NSAccessibility as _;
    use objc2_app_kit::NSUserInterfaceItemIdentification as _;
    fn walk(v: &objc2_app_kit::NSView, out: &mut Vec<(String, String)>) {
        if let Some(id) = v.identifier().map(|i| i.to_string())
            && let Some(sym) = id.strip_prefix("tab-status-badge:")
        {
            let label = v.accessibilityLabel().map(|l| l.to_string()).unwrap_or_default();
            out.push((sym.to_string(), label));
        }
        for s in v.subviews().iter() {
            walk(&s, out);
        }
    }
    let mut out = Vec::new();
    if let Some(o) = super::swipe::outline() {
        walk(&o, &mut out);
    }
    out
}

fn badge_tabs() -> (Uuid, Uuid) {
    (id("badge asleep").unwrap_or_default(), id("badge frozen").unwrap_or_default())
}

pub fn steps() -> Vec<Step> {
    let mut v = vec![
        step("hover card", "a tab to hover", 100, || {
            set_id("hover tab", open("/p?t=Hover", "Hover"));
            pass("opened")
        }),
        step("hover card", "hover a row", 0, || {
            b().hover_end();
            BASE.set(shown());
            expect(hover(tab()), "hovered", "no outline")
        }),
        step("hover card", "the card shows and fits its text", 700, || {
            let n = shown() - BASE.get();
            // The tab may have a stored picture: put the card up again with none.
            let no_picture = crate::features::hover_preview::Memory::Asleep;
            b().preview.show("A page title", "example.com", None, &no_picture);
            let h = b().preview.content_height();
            b().hover_end();
            expect(
                n == 1 && h > 30.0 && h < 120.0,
                format!("one card, {h} points high with no preview"),
                format!("{n} cards, height {h} (no preview: a few lines, not a big box)"),
            )
        }),
        step("hover card", "hover, then switch space", 0, || {
            BASE.set(shown());
            let home = space();
            set_id("hover home", home);
            let other = ctl().borrow().tree().ordered_spaces().iter().map(|s| s.id).find(|s| *s != home);
            let (Some(other), true) = (other, hover(tab())) else {
                return fail("no other space or no outline");
            };
            let _ = ctl().borrow_mut().switch_space(other);
            pass("hovered and switched")
        }),
        step("hover card", "no card after a space switch", 700, || {
            let n = shown() - BASE.get();
            let open = b().preview.is_open();
            if let Some(home) = id("hover home") {
                let _ = ctl().borrow_mut().switch_space(home);
            }
            expect(
                n == 0 && !open,
                "no card now or after the delay",
                format!("{n} card(s) shown, open {open}"),
            )
        }),
        step("hover card", "hover with the Library open", 300, || {
            use onyx_core::library::LibraryTab::Spaces;
            crate::features::library::open(Some(Spaces));
            BASE.set(shown());
            expect(hover(tab()), "hovered", "no outline")
        }),
        step("hover card", "no card over the Library", 700, || {
            let n = shown() - BASE.get();
            crate::features::library::close();
            BASE.set(shown());
            hover(tab());
            expect(n == 0, "no card over the Library", format!("{n} card(s) shown"))
        }),
        step("hover card", "the card works again once the Library is closed", 700, || {
            let n = shown() - BASE.get();
            b().hover_end();
            expect(n == 1, "card shown again", format!("{n} card(s) shown"))
        }),
    ];
    v.extend(badge_steps());
    v
}

fn badge_steps() -> Vec<Step> {
    use crate::features::sleeper;
    use onyx_browser::coordinator::Rung;
    vec![
        step("tab badges", "force one tab asleep and another frozen", 600, || {
            let (a, f) = (open("/p?t=Asleep", "Asleep"), open("/p?t=Frozen", "Frozen"));
            set_id("badge asleep", a);
            set_id("badge frozen", f);
            open("/p?t=Current", "Current");
            b().page_for(f); // frozen means a live page the coordinator froze
            b().sleep(vec![a]);
            sleeper::coord(|c| c.track(f, 50.0, Rung::Frozen, sleeper::now()));
            sleeper::rung_changed(f);
            pass("forced")
        }),
        step("tab badges", "the rows show a moon and a snowflake with VoiceOver labels", 400, || {
            let all = badges();
            let has = |s: &str, l: &str| all.iter().any(|(a, b)| a == s && b == l);
            super::shot("tab-badges");
            // The whole window may sit behind the welcome tour in a filtered run: also the sidebar.
            let dir = super::with(|r| r.dir.clone());
            super::snap::view(&b().sidebar.view(), &dir.join("tab-badges-sidebar.png"));
            expect(
                has("moon.zzz", "Asleep, using no memory")
                    && has("snowflake", "Frozen, paused to save memory"),
                "both badges with labels",
                format!("badges: {all:?}"),
            )
        }),
        step("tab badges", "the close button stays under the pointer through redraws, apart from the badge", 300, || {
            let s = &b().sidebar;
            let mut said = Vec::new();
            for t in [badge_tabs().0, badge_tabs().1] {
                let hovered = s.hover_tab(t);
                let first = s.row_icons(t);
                s.reload_row(t);
                let redrawn = s.row_icons(t);
                s.reload();
                let reloaded = s.row_icons(t);
                // (close button's x range, badge's x range), both visible and not touching.
                let apart = |i: Option<((f64, f64), (f64, f64))>| i.is_some_and(|(close, badge)| badge.1 <= close.0);
                if !(hovered && apart(first) && apart(redrawn) && apart(reloaded)) {
                    said.push(format!("{first:?}, row redrawn {redrawn:?}, all redrawn {reloaded:?}"));
                }
            }
            let dir = super::with(|r| r.dir.clone());
            super::snap::view(&s.view(), &dir.join("tab-badges-hover.png"));
            s.unhover();
            expect(said.is_empty(), "shown all along, badge beside it", format!("close, badge: {said:?}"))
        }),
        step("tab badges", "hovering a frozen row explains it first", 0, || {
            b().hover_end();
            expect(hover(badge_tabs().1), "hovered", "no outline")
        }),
        step("tab badges", "the card explains while the frozen tab is already waking", 800, || {
            let note = b().preview.note_text();
            let frozen = sleeper::status(badge_tabs().1, true) == Some(sleeper::Status::Frozen);
            expect(
                note.as_deref() == Some("Frozen: paused to save memory. Waking it\u{2026}") && !frozen,
                "frozen note, woken at once",
                format!("note {note:?}, frozen {frozen}"),
            )
        }),
        step("tab badges", "the frozen tab wakes and its badge goes", 1500, || {
            let f = badge_tabs().1;
            let status = sleeper::status(f, true);
            b().hover_end();
            expect(status.is_none(), "unfrozen", format!("status {status:?}"))
        }),
        step("tab badges", "hover a sleeping row", 0, || {
            BASE.set(badges().iter().filter(|(s, _)| s == "moon.zzz").count() as u64);
            expect(hover(badge_tabs().0), "hovered", "no outline")
        }),
        step("tab badges", "the card says asleep", 800, || {
            let note = b().preview.note_text();
            expect(
                note.as_deref() == Some("Asleep: using no memory. Waking it\u{2026}"),
                "asleep note",
                format!("note {note:?}"),
            )
        }),
        step("tab badges", "the sleeping tab wakes after the delay, badge gone", 1500, || {
            let a = badge_tabs().0;
            let awake = b().is_awake(a);
            b().hover_end();
            let moon = badges().iter().filter(|(s, _)| s == "moon.zzz").count() as u64;
            expect(
                awake && moon + 1 == BASE.get(),
                "awake, one moon badge fewer",
                format!("awake {awake}, moon badges {} before, {moon} after", BASE.get()),
            )
        }),
    ]
}
