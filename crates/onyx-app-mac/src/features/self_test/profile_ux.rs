//! Making a profile is easy to find: menu items, the sheet's button, the command, and creating one.

use objc2::MainThreadOnly;
use objc2_app_kit::{NSAppearanceCustomization, NSView};

use super::steps::{b, ctl};
use super::stream_b::titles;
use super::*;
use crate::features::spaces::{bar, profiles};

const F: &str = "profile ux";

fn has_label(v: &NSView, label: &str) -> bool {
    use objc2_app_kit::NSAccessibility;
    v.accessibilityLabel().is_some_and(|l| l.to_string() == label)
        || v.subviews().iter().any(|s| has_label(&s, label))
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "the space, blank-area and profile menus offer a new profile", 200, || {
            let mtm = b().window.mtm();
            let space = ctl().borrow().current_space();
            let sm = titles(&bar::space_menu_for_test(mtm, space));
            let bm = titles(&bar::blank_menu(mtm));
            let pm = titles(&bar::profile_menu_for_test(mtm));
            let ok = sm.iter().any(|t| t == "Profile > New profile with separate logins…")
                && bm.iter().any(|t| t == "Set profile > New profile with separate logins…")
                && pm.iter().any(|t| t == "New profile…");
            expect(ok, "all three menus have it", format!("space {sm:?}, blank {bm:?}, profile {pm:?}"))
        }),
        step(F, "the command bar has New profile", 100, || {
            let c = onyx_browser::commands::CommandRegistry.get("new-profile").is_some();
            expect(c, "registered", "no new-profile command")
        }),
        step(F, "the profiles sheet has a New profile button", 400, || {
            profiles::show(&b());
            let Some(v) = profiles::sheet_view_for_test() else { return fail("no sheet") };
            let found = has_label(&v, "New profile");
            let dir = with(|r| r.dir.clone());
            // Offscreen views draw in the dark look; ask for the light one so the picture reads.
            v.setAppearance(objc2_app_kit::NSAppearance::appearanceNamed(unsafe { objc2_app_kit::NSAppearanceNameAqua }).as_deref());
            snap::view(&v, &dir.join("profile-ux-sheet.png"));
            expect(found, "button labelled New profile", "no New profile button")
        }),
        step(F, "creating a profile from the sheet adds a profile and a space using it", 400, || {
            profiles::end_for_test();
            let (p0, s0) = {
                let c = ctl();
                let c = c.borrow();
                (c.tree().profiles().len(), c.tree().ordered_spaces().len())
            };
            bar::answer_new_profile("UX Work", true);
            bar::run("new-profile");
            let c = ctl();
            let c = c.borrow();
            let made = c.tree().profiles().into_iter().find(|p| p.name == "UX Work");
            let uses = made.as_ref().is_some_and(|p| p.space_ids.contains(&c.current_space()) && p.space_ids.len() == 1);
            expect(
                made.is_some() && uses && c.tree().profiles().len() == p0 + 1 && c.tree().ordered_spaces().len() == s0 + 1,
                "one more profile and one more space, the new space uses it",
                format!("profiles {p0}->{}, spaces {s0}->{}, made {}", c.tree().profiles().len(), c.tree().ordered_spaces().len(), made.is_some()),
            )
        }),
        step(F, "creating a profile for the current space adds no space", 400, || {
            let s0 = ctl().borrow().tree().ordered_spaces().len();
            bar::answer_new_profile("UX Home", false);
            bar::run("new-profile");
            let c = ctl();
            let c = c.borrow();
            let made = c.tree().profiles().into_iter().find(|p| p.name == "UX Home");
            expect(
                made.as_ref().is_some_and(|p| p.space_ids == vec![c.current_space()]) && c.tree().ordered_spaces().len() == s0,
                "the current space moved to the new profile",
                format!("made {made:?}"),
            )
        }),
    ]
}
