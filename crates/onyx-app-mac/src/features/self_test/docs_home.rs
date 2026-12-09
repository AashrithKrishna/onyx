//! Docs home: opened from the sidebar section, the address bar says "Onyx Docs", a doc made from a
//! template shows up in the sidebar and the recent grid, search filters it, and the whole window
//! is photographed in light, dark and narrow.

use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication};
use objc2_foundation::NSSize;

use super::steps::{b, cx};
use super::*;
use crate::features::docs::{self, home::{Sort, Template}, home_view, sidebar};

fn address() -> String {
    b().field.stringValue().to_string().replace("\u{203a}", ">")
}

fn app_look(dark: Option<bool>) {
    let app = NSApplication::sharedApplication(cx().mtm);
    // SAFETY: immutable extern statics.
    let name = dark.map(|d| unsafe { if d { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } });
    app.setAppearance(name.and_then(NSAppearance::appearanceNamed).as_deref());
}

fn size(w: f64, h: f64) {
    b().window.setContentSize(NSSize::new(w, h));
}

fn shown_home() -> Option<std::rc::Rc<home_view::Home>> {
    docs::home_of_tab(b().shown()?)
}

fn shot_step(name: &'static str, dark: bool, w: f64, h: f64) -> Step {
    step("docs home", name, 500, move || {
        size(w, h);
        app_look(Some(dark));
        shot(name);
        pass("took the whole window")
    })
}

pub fn steps() -> Vec<Step> {
    vec![
        step("docs home", "the welcome tour is out of the way", 300, || {
            crate::features::import_tour::welcome::dismiss();
            pass("dismissed")
        }),
        step("docs home", "the sidebar's Onyx Docs section lists All docs and opens the home", 600, || {
            let id = b().id;
            let Some((hidden, titles)) = sidebar::state(id) else { return fail("no Onyx Docs section") };
            if hidden || titles.first().map(String::as_str) != Some("All docs") {
                return fail(format!("hidden {hidden}, rows {titles:?}"));
            }
            expect(sidebar::press(id, "All docs"), "pressed All docs", "no All docs row")
        }),
        step("docs home", "the section's rows line up with the tab rows (icon at x 4)", 100, || {
            let x = sidebar::row_icon_x(b().id);
            expect(x == Some(4.0), "icon at x 4", format!("icon at {x:?}"))
        }),
        step("docs home", "the home fills the page area, shows its parts inside the window and the address says Onyx Docs", 300, || {
            let Some(h) = shown_home() else { return fail("the shown tab is not the Docs home") };
            let canvas_w = h.root.frame().size.width;
            let bad: Vec<_> = h.parts().into_iter().filter(|(_, r)| r.size.width <= 0.0 || r.size.height <= 0.0 || r.origin.x < 0.0 || r.origin.x + r.size.width > canvas_w + 0.5).map(|(n, _)| n).collect();
            let addr = address();
            expect(bad.is_empty() && addr == "Onyx Docs", "all parts inside, address \"Onyx Docs\"", format!("outside or empty: {bad:?}, address {addr:?}, width {canvas_w}, parts {:?}", h.parts().iter().map(|(n, r)| (*n, r.origin.x, r.size.width)).collect::<Vec<_>>()))
        }),
        shot_step("docs-home-light", false, 1280.0, 800.0),
        shot_step("docs-home-dark", true, 1280.0, 800.0),
        shot_step("docs-home-narrow", false, 1000.0, 700.0),
        step("docs home", "a doc made from the Notes template opens with its text and the address names it", 700, || {
            size(1280.0, 800.0);
            app_look(None);
            home_view::create(&b(), Template::Notes);
            pass("asked for a Notes doc")
        }),
        step("docs home", "the doc's address reads Onyx Docs > Meeting notes, never onyx-doc:", 300, || {
            let Some(t) = b().shown() else { return fail("no tab") };
            let text = docs::store::text_of(t).map(|a| a.string().to_string()).unwrap_or_default();
            let addr = address();
            expect(addr == "Onyx Docs > Meeting notes" && text.contains("Agenda"), "address and text right", format!("address {addr:?}, text {text:?}"))
        }),
        step("docs home", "the new doc is the first recent row in the sidebar", 300, || {
            let Some((_, titles)) = sidebar::state(b().id) else { return fail("no section") };
            expect(titles.get(1).map(String::as_str) == Some("Meeting notes"), "Meeting notes is listed", format!("{titles:?}"))
        }),
        step("docs home", "the doc, whole window", 300, || {
            shot("docs-home-doc");
            pass("took the doc")
        }),
        step("docs home", "retitling the doc by its first line updates the sidebar row at once", 300, || {
            let Some(e) = b().shown().and_then(docs::editor_of_tab) else { return fail("no editor") };
            e.text.setString(&objc2_foundation::NSString::from_str("Budget review\nAgenda"));
            e.edited();
            // No save: the sidebar follows the name at once.
            let listed = sidebar::state(b().id).map(|(_, t)| t).unwrap_or_default();
            // Back to the template's title for the grid steps below.
            e.text.setString(&objc2_foundation::NSString::from_str("Meeting notes\nAgenda"));
            e.edited();
            e.save_now();
            expect(listed.iter().any(|t| t == "Budget review"), "Budget review is listed", format!("{listed:?}"))
        }),
        step("docs home", "All docs lists the new doc in the grid and search filters it", 700, || {
            docs::open_home(&b());
            pass("back to the home")
        }),
        step("docs home", "the grid has the doc; a search with no match hides it", 300, || {
            let Some(h) = shown_home() else { return fail("not on the home") };
            let all = h.shown_titles();
            shot("docs-home-grid");
            h.search_for("zzzz-no-such-doc");
            let none = h.shown_titles();
            h.search_for("meeting");
            let some = h.shown_titles();
            h.search_for("");
            expect(all.iter().any(|t| t == "Meeting notes") && none.is_empty() && some.len() == 1, "grid and search right", format!("all {all:?}, none {none:?}, meeting {some:?}"))
        }),
        step("docs home", "three more docs from templates, for the grid and list shots", 900, || {
            for t in [Template::Letter, Template::Essay, Template::Todo] {
                home_view::create(&b(), t);
            }
            pass("made three docs")
        }),
        step("docs home", "back to the home", 700, || {
            docs::open_home(&b());
            pass("home")
        }),
        step("docs home", "tiles are 144x186 and the top bar is 64 tall", 300, || {
            let Some(h) = shown_home() else { return fail("not on the home") };
            let parts = h.parts();
            let tile = parts.iter().find(|(n, _)| *n == "template row").map(|(_, r)| (r.size.width, r.size.height));
            let logo = parts.iter().find(|(n, _)| *n == "logo").map(|(_, r)| (r.size.width, r.size.height, r.origin.y));
            expect(tile == Some((144.0, 186.0)) && logo == Some((40.0, 40.0, 12.0)), "tile and logo sizes right", format!("tile {tile:?}, logo {logo:?}"))
        }),
        shot_step("docs-home-1440-light", false, 1440.0, 900.0),
        shot_step("docs-home-1440-dark", true, 1440.0, 900.0),
        shot_step("docs-home-1280-light", false, 1280.0, 800.0),
        shot_step("docs-home-1280-dark", true, 1280.0, 800.0),
        shot_step("docs-home-1000-light", false, 1000.0, 700.0),
        step("docs home", "the list view, whole window", 500, || {
            let Some(h) = shown_home() else { return fail("not on the home") };
            size(1280.0, 800.0);
            app_look(Some(false));
            h.show(true, Sort::Opened);
            shot("docs-home-list");
            h.show(false, Sort::Title);
            shot("docs-home-grid-title");
            h.show(false, Sort::Opened);
            pass("took the list and the title-sorted grid")
        }),
        step("docs home", "the sidebar section is absent in a private window", 300, || {
            let Some(w) = crate::features::window::open_window(crate::features::window::SyncKind::Private, None) else {
                return fail("no private window");
            };
            let state = sidebar::state(w.id);
            w.window.close();
            expect(matches!(&state, Some((true, rows)) if rows.is_empty()), "hidden, no rows", format!("{state:?}"))
        }),
    ]
}
