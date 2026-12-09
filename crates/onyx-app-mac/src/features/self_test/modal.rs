//! Menus and dialogs that run their own event loop must open with nothing borrowed (feature "modal").

use super::steps::b;
use super::*;
use crate::features::window::{is_unborrowed, modal_counts, set_modal_probe};

const F: &str = "modal";

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "the borrow check sees a held controller and a free one", 100, || {
            let win = b();
            let free = is_unborrowed(&win);
            let held = {
                let _guard = win.controller.borrow();
                is_unborrowed(&win)
            };
            expect(free && !held, "free when idle, held while borrowed", format!("free {free}, held-check {held}"))
        }),
        step(F, "the profile, spaces and favourites menus open with nothing borrowed", 300, || {
            set_modal_probe(true);
            let (before, _) = modal_counts();
            for cmd in ["profile-switcher", "spaces-menu", "more-favorites"] {
                crate::features::spaces::bar::run(cmd);
            }
            set_modal_probe(false);
            let (probed, bad) = modal_counts();
            expect(
                probed - before >= 2 && bad == 0,
                format!("{} menus checked, none opened with the controller borrowed", probed - before),
                format!("{} menus checked, {bad} opened while borrowed", probed - before),
            )
        }),
    ]
}
