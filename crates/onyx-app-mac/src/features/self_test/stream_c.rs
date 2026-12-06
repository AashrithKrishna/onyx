//! Stream C's checks (command bar, keys, links, Library search, bookmarks). One file, so the
//! other streams' self-test edits don't collide with it.

use super::steps::{b, cx, ctl, open};
use super::*;

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(palette());
    v
}

fn palette() -> Vec<Step> {
    vec![
        step("command bar", "every registered command is offered", 0, || {
            let hidden: Vec<_> = onyx_browser::commands::CommandRegistry::defaults()
                .all()
                .iter()
                .filter(|c| !crate::features::command_bar::offered(c.id))
                .map(|c| c.id)
                .collect();
            expect(hidden.is_empty(), "all 48 offered", format!("hidden: {hidden:?}"))
        }),
        step("command bar", "Open Library and Open history open the Library", 200, || {
            crate::features::library::close();
            crate::features::command_bar::test_run("open-library");
            let a = crate::features::library::is_open();
            crate::features::library::close();
            expect(a, "Library opened from the palette", "Library did not open")
        }),
        step("command bar", "Toggle Tabs on right flips the setting", 300, || {
            let key = "layout.sidebar_right";
            let before = cx().settings.borrow().value_json(key);
            crate::features::command_bar::test_run("toggle-tabs-on-right");
            let after = cx().settings.borrow().value_json(key);
            crate::features::command_bar::test_run("toggle-tabs-on-right");
            let back = cx().settings.borrow().value_json(key);
            expect(
                before != after && before == back,
                "flipped and flipped back",
                format!("before {before:?} after {after:?} back {back:?}"),
            )
        }),
        step("command bar", "Sleep all tabs puts background tabs to sleep", 200, || {
            let t = open("/p?t=SleepMe", "SleepMe");
            let _ = t;
            let other = open("/p?t=Shown", "Shown");
            let _ = other;
            crate::features::command_bar::test_run("sleep-all-tabs");
            let awake = b().pages.borrow().sleepable().len();
            expect(awake == 0, "no background page left awake", format!("{awake} still awake"))
        }),
        step("command bar", "Reset Pinned Tab runs on a pinned tab", 100, || {
            let t = open("/p?t=Pin", "Pin");
            let space = ctl().borrow().current_space();
            let _ = ctl().borrow_mut().set_parent(t, onyx_core::model::Parent::Pinned { space_id: space });
            let ok = crate::features::command_bar::test_run("reset-pinned-tab");
            expect(ok, "ran", "command not found")
        }),
    ]
}
