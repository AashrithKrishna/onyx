//! Settings search: finds cards, buttons and pages as well as settings rows.

use super::steps::cx;
use super::*;
use crate::features::settings_ui::{model, window};

pub fn steps() -> Vec<Step> {
    vec![
        step("settings search", "import from browser finds the import card and Show goes to it", 300, || {
            let hits = model::search(&cx().settings.borrow(), "import from browser");
            let Some(first) = hits.first() else { return fail("no results") };
            if first.label != "Import from another browser" {
                return fail(format!("first result is {:?}", first.label));
            }
            let Some(i) = first.item else { return fail("not a registered item") };
            window::debug_search("import from browser");
            let shown = window::open_item(i);
            expect(
                shown && window::current_tab() == Some(onyx_settings::Tab::General),
                "Show opened General at the Import card",
                format!("shown {shown}, tab {:?}", window::current_tab()),
            )
        }),
        step("settings search", "passwords finds the Passwords entry, which opens the page", 100, || {
            let hits = model::search(&cx().settings.borrow(), "passwords");
            let found = model::items()
                .get(hits.first().and_then(|h| h.item).unwrap_or(usize::MAX))
                .is_some_and(|it| it.action == Some("passwords.show"));
            expect(found, "the first result opens Passwords", format!("hits {:?}", hits.iter().take(3).map(|h| h.label).collect::<Vec<_>>()))
        }),
        step("settings search", "a setting is found by a word in its help text", 100, || {
            let cx = cx();
            let reg = cx.settings.borrow();
            let found = reg.entries().into_iter().find_map(|e| {
                let help = crate::features::settings_ui::present::help_for(e.key, e.info.help);
                let w = help.split(|c: char| !c.is_alphabetic()).find(|w| w.len() > 5 && !e.label.to_lowercase().contains(&w.to_lowercase()))?;
                model::search(&reg, w).iter().any(|h| h.key == e.key).then_some(e.key)
            });
            expect(found.is_some(), format!("{found:?} found by a word of its help"), "no setting is found by its help text")
        }),
        step("settings search", "a shortcut is found by its action name", 100, || {
            let hits = model::search(&cx().settings.borrow(), "reopen closed tab");
            expect(hits.iter().any(|h| h.tab == "Keyboard shortcuts" || h.tab == "Shortcuts"), "found in Shortcuts", format!("{:?}", hits.iter().map(|h| h.tab).collect::<Vec<_>>()))
        }),
        step("settings search", "results page for import", 400, || {
            window::debug_search("import");
            if let Some(v) = window::content_view() {
                let dir = with(|r| r.dir.clone());
                super::snap::view(&v, &dir.join("settings-search-import.png"));
            }
            pass("shot settings-search-import")
        }),
        step("settings search", "nonsense shows the empty state", 300, || {
            let none = model::search(&cx().settings.borrow(), "zzqxjv").is_empty();
            window::debug_search("zzqxjv");
            if let Some(v) = window::content_view() {
                let dir = with(|r| r.dir.clone());
                super::snap::view(&v, &dir.join("settings-search-empty.png"));
            }
            expect(none, "no hits, empty state built", "nonsense matched something")
        }),
    ]
}
