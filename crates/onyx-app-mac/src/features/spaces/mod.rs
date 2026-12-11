//! Step 4: spaces, profiles, icons, favourites, pinned tabs, folders, private windows.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-4.md`.
//!
//! `bar` draws the sidebar's favourites grid, space header and bottom bar and runs their
//! menus; `icons` and `picker` are the icons and their picker. Each profile's pages use its
//! own website data store ([`store_for`]); private windows get a throwaway one each.

pub mod bar;
pub(crate) mod bulk;
pub(crate) mod duplicates;
pub(crate) mod edge;
pub(crate) mod icons;
mod picker;
pub mod profiles;
mod rows;
pub(crate) mod tear;
pub(crate) mod scroll;
pub(crate) mod search;
mod tiles;

use std::cell::RefCell;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSEventModifierFlags;
use onyx_browser::prefs::{self, PrefKeys};
use onyx_core::shortcuts::{Action, Binding, Registry};
use onyx_engine_webkit::{DataStores, StoreChoice};
use onyx_settings::Registry as Settings;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::{Browser, WindowKind};
use crate::features::{Feature, MenuItem};

pub struct Spaces;

pub static FEATURE: Spaces = Spaces;

thread_local! {
    static KEYS: RefCell<Option<PrefKeys>> = const { RefCell::new(None) };
    static STORES: RefCell<Option<Rc<DataStores>>> = const { RefCell::new(None) };
}

/// The app's website data stores: one per profile, one per private window.
pub fn data_stores() -> Rc<DataStores> {
    STORES.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| {
                Rc::new(DataStores::new(MainThreadMarker::new().expect("main thread")))
            })
            .clone()
    })
}

/// The data store tab `id`'s page uses: its window's own store when private, else the store
/// of the profile its space belongs to.
pub fn store_for(
    b: &Browser,
    id: Uuid,
) -> Retained<objc2_web_kit::WKWebsiteDataStore> {
    let choice = match b.kind {
        WindowKind::Private(n) => StoreChoice::Private(n),
        WindowKind::Normal => {
            let c = b.controller.borrow();
            let tree = c.tree();
            let space = tree.space_id_of(id).unwrap_or_else(|| c.current_space());
            StoreChoice::Profile(tree.store_of(space).unwrap_or(space))
        }
    };
    data_stores().get(&choice)
}

/// A shortcut's key equivalent and modifiers for a menu item.
fn menu_key(action: Action) -> (String, NSEventModifierFlags) {
    let defaults = Registry::defaults();
    let Some((_, b)) = defaults.bindings().iter().find(|(a, _)| *a == action) else {
        return (String::new(), NSEventModifierFlags::empty());
    };
    let Binding { key, cmd, opt, ctrl, shift } = *b;
    let mut mask = NSEventModifierFlags::empty();
    for (on, flag) in [
        (cmd, NSEventModifierFlags::Command),
        (opt, NSEventModifierFlags::Option),
        (ctrl, NSEventModifierFlags::Control),
        (shift, NSEventModifierFlags::Shift),
    ] {
        if on {
            mask |= flag;
        }
    }
    (key.to_string(), mask)
}

/// The picture of an item's own icon (set with "Change icon…") at `size` points, in its
/// space's colour; `None` when it has none, so the caller draws the page's icon.
pub(crate) fn item_icon(
    c: &onyx_browser::Controller,
    item: &onyx_core::model::Item,
    size: f64,
) -> Option<Retained<objc2_app_kit::NSImage>> {
    let wire = item.custom_icon.as_deref()?;
    let colour = c.tree().space_id_of(item.id).and_then(|s| c.tree().space(s)).map(|s| s.icon_value().colour);
    let colour = colour.or_else(|| onyx_core::icon::Rgb::from_hex(onyx_core::icon::DEFAULT_HEX))?;
    let icon = onyx_core::icon::Icon { glyph: onyx_core::icon::Glyph::parse(wire), colour };
    Some(icons::image(&icon, size, &icons::icons_dir(&crate::data_dir()), false))
}

/// The spaces "Open link in space" offers in `cx`'s window: every other space, as (id, name).
pub(crate) fn link_spaces(cx: &AppContext) -> Vec<(String, String)> {
    let c = cx.controller.borrow();
    if c.is_private() {
        return Vec::new();
    }
    let all: Vec<(Uuid, String)> = c.tree().ordered_spaces().iter().map(|s| (s.id, s.name.clone())).collect();
    crate::features::boosts::routing::space_choices(&all, c.current_space())
        .into_iter()
        .map(|(id, name)| (id.to_string(), name))
        .collect()
}

/// "Open link in space": a tab in that space, not switched to (a note says where it went).
fn open_link_in_space(cx: &AppContext, url: &url::Url, space: &str) {
    let Ok(space) = Uuid::parse_str(space) else { return };
    if !matches!(url.scheme(), "http" | "https") {
        return;
    }
    let name = cx.controller.borrow().tree().space(space).map(|s| s.name.clone());
    let opened = cx.controller.borrow_mut().open_in_space(url.clone(), space);
    if let (Ok(_), Some(name), Some(b)) = (opened, name, crate::features::window::for_context(cx)) {
        b.toast(&format!("Opened in {name}."));
    }
}

/// After the first frame: delete icon pictures no space or profile names.
fn clean_up(cx: &AppContext) {
    let tree = cx.controller.borrow().tree().clone();
    for path in icons::unused_pictures(&icons::icons_dir(&cx.data_dir), &icons::pictures_in_use(&tree)) {
        let _ = std::fs::remove_file(path);
    }
    // shortcut: unused website data stores (old profiles' logins) are never deleted on their
    // own. Listing them at launch crashed WebKit (fetchAllDataStoreIdentifiers, 2026-12-05),
    // and deleting logins silently is risky; add an explicit "Remove profile data" action later.
}

impl Feature for Spaces {
    fn register_settings(&self, settings: &mut Settings) {
        scroll::register(settings);
        let keys = prefs::register(settings);
        KEYS.with(|k| *k.borrow_mut() = Some(keys));
    }

    fn install(&self, cx: &AppContext) {
        bulk::init(cx);
        // One handler for every window: it acts on the window the link came from.
        thread_local!(static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        if !REGISTERED.with(|r| r.replace(true)) {
            crate::features::split_view::link_router::register_context(Rc::new(|cx, action, _tab| {
                if let onyx_engine::link::ContextAction::OpenInSpace(url, space) = action {
                    open_link_in_space(cx, url, space);
                    return true;
                }
                false
            }));
        }
        let prefs = KEYS.with(|k| k.borrow().as_ref().map(|k| k.read(&cx.settings.borrow())));
        let mut c = cx.controller.borrow_mut();
        if let Some(p) = prefs {
            c.set_prefs(p);
        }
        if c.is_private() {
            return;
        }
        c.restore_pinned_on_launch();
        drop(c);
        // On the next runloop turn, after the first frame.
        dispatch2::DispatchQueue::main().exec_async(|| {
            if let Some(cx) = crate::context::context() {
                clean_up(&cx);
            }
        });
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        let folders = [("Expand all folders", "spaces.expand_all"), ("Collapse all folders", "spaces.collapse_all")]
            .map(|(title, action)| MenuItem {
                menu: "View",
                title: title.to_string(),
                key: String::new(),
                modifiers: NSEventModifierFlags::empty(),
                action,
            });
        let close_duplicates = MenuItem {
            menu: "File",
            title: "Close duplicate tabs".to_string(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action: "close-duplicate-tabs",
        };
        [
            ("File", "New private window", Action::NewPrivateWindow, "window.new_private"),
            ("File", "New space", Action::NewSpace, "spaces.new"),
            ("Navigate", "Next space", Action::NextSpace, "spaces.next"),
            ("Navigate", "Previous space", Action::PreviousSpace, "spaces.previous"),
            ("Navigate", "Move space left", Action::MoveSpaceLeft, "spaces.move_left"),
            ("Navigate", "Move space right", Action::MoveSpaceRight, "spaces.move_right"),
        ]
        .into_iter()
        .map(|(menu, title, action, id)| {
            let (key, modifiers) = menu_key(action);
            MenuItem { menu, title: title.to_string(), key, modifiers, action: id }
        })
        .chain(folders)
        .chain([close_duplicates])
        .collect()
    }

    fn on_event(&self, cx: &AppContext, event: &objc2_app_kit::NSEvent) -> bool {
        search::on_event(event);
        scroll::on_event(cx, event) || rows::on_event(event)
    }

    fn on_controller_event(&self, _cx: &AppContext, event: &onyx_browser::Event) {
        if matches!(event, onyx_browser::Event::TreeChanged) {
            bulk::on_tree_changed(_cx);
        }
        if matches!(event, onyx_browser::Event::SpaceChanged(_)) {
            dispatch2::DispatchQueue::main().exec_async(search::close);
            // The new space's page takes the keyboard (YouTube's keys work right after a switch),
            // once its page is in place.
            dispatch2::DispatchQueue::main().exec_async(|| {
                if let Some(b) = crate::features::window::browser() {
                    b.focus_page();
                }
            });
        }
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        let cmd = match action {
            "window.new_private" => {
                crate::features::shell::open_private_window(cx.mtm);
                return true;
            }
            "spaces.new" => "new-space",
            // Step 10's Settings window opens the profiles sheet with this action.
            "spaces.profiles" => "profiles",
            "spaces.new-profile" => "new-profile",
            "spaces.next" => "next",
            "spaces.previous" => "prev",
            "spaces.move_left" | "spaces.move_right" => {
                if !cx.controller.borrow().is_private() {
                    let verb = if action == "spaces.move_left" { "space-left" } else { "space-right" };
                    let id = cx.controller.borrow().current_space();
                    bar::run(&format!("{verb}:{id}"));
                }
                return true;
            }
            "close-duplicate-tabs" => {
                if let Some(b) = crate::features::window::for_context(cx) {
                    duplicates::close_duplicates(&b);
                }
                return true;
            }
            "spaces.expand_all" => "expand-all",
            "spaces.collapse_all" => "collapse-all",
            _ => return false,
        };
        if cx.controller.borrow().is_private() {
            return true;
        }
        bar::run(cmd);
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::features::window::{WindowKind, persists};

    #[test]
    fn private_window_writes_nothing() {
        assert!(persists(WindowKind::Normal));
        assert!(!persists(WindowKind::Private(1)));
        // A private window's snapshot cache keeps everything in RAM, and its favicons never
        // fetch or store an icon: the data dir stays empty.
        let dir = tempfile::tempdir().unwrap();
        let cache = onyx_store::pages::PageCache::in_memory();
        let id = uuid::Uuid::new_v4();
        cache.put_snapshot(id, b"jpeg").unwrap();
        cache.put_state(id, b"state").unwrap();
        assert_eq!(cache.snapshot(id).as_deref(), Some(&b"jpeg"[..]));
        let favicons = crate::features::favicons::Favicons::private(dir.path().join("Favicons"));
        let page = url::Url::parse("https://private-marker.invalid/").unwrap();
        favicons.refresh(&page, r#"[{"href":"/favicon.ico","rel":"icon"}]"#, || {});
        favicons.warm(&page, || {});
        let files: Vec<_> = walk(dir.path());
        assert!(files.is_empty(), "private window wrote {files:?}");
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        entries
            .flatten()
            .flat_map(|e| {
                let p = e.path();
                if p.is_dir() { walk(&p) } else { vec![p] }
            })
            .collect()
    }
}
