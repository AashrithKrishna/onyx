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

pub fn steps() -> Vec<Step> {
    vec![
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
    ]
}
