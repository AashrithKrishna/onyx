//! The main menu: the built-in items, then each feature's `menu_items`.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::NSString;
use onyx_core::shortcuts::{Action, Registry};

use crate::features::FEATURES;
use crate::features::window::{Actions, Browser};

pub(super) fn main_menu(mtm: MainThreadMarker, browser: &Browser) -> Retained<NSMenu> {
    let actions = browser.actions();
    let bar = NSMenu::new(mtm);
    let app_menu = submenu(mtm, &bar, "Onyx");
    super::super::system::services_menu(mtm, &app_menu);
    add(mtm, &app_menu, "Hide Onyx", Some(sel!(hide:)), "h", None);
    add(
        mtm,
        &app_menu,
        "Quit Onyx",
        Some(sel!(terminate:)),
        "q",
        None,
    );

    let edit = submenu(mtm, &bar, "Edit");
    let navigate = submenu(mtm, &bar, "Navigate");
    let history = submenu(mtm, &bar, "History");
    for (action, binding) in Registry::defaults().bindings() {
        let (menu, title, selector, target) = match action {
            Action::FocusAddress => (
                &navigate,
                "Open location",
                sel!(focusAddress:),
                Some(actions),
            ),
            Action::Back => (&history, "Back", sel!(goBack:), Some(actions)),
            Action::Forward => (&history, "Forward", sel!(goForward:), Some(actions)),
            Action::ShowHistory => (
                &history,
                "Show all history",
                sel!(showHistory:),
                Some(actions),
            ),
            Action::Reload => (&navigate, "Reload page", sel!(reload:), Some(actions)),
            Action::NewTab => (&navigate, "New tab", sel!(newTab:), Some(actions)),
            Action::CloseTab => (&navigate, "Close tab", sel!(closeTab:), Some(actions)),
            Action::ReopenClosed => (
                &navigate,
                "Reopen closed tab",
                sel!(reopenClosed:),
                Some(actions),
            ),
            Action::Undo => (&edit, "Undo", sel!(undoTabs:), Some(actions)),
            Action::Redo => (&edit, "Redo", sel!(redoTabs:), Some(actions)),
            Action::ToggleSidebar => (
                &navigate,
                "Show or hide sidebar",
                sel!(toggleSidebar:),
                Some(actions),
            ),
            Action::CloseWindow => (&navigate, "Close window", sel!(performClose:), None),
            // Handled in `sendEvent:` (step 6 app session), not menu items.
            _ => continue,
        };
        let item = add(
            mtm,
            menu,
            title,
            Some(selector),
            &binding.key.to_string(),
            target,
        );
        let mut mask = NSEventModifierFlags::empty();
        for (on, flag) in [
            (binding.cmd, NSEventModifierFlags::Command),
            (binding.opt, NSEventModifierFlags::Option),
            (binding.ctrl, NSEventModifierFlags::Control),
            (binding.shift, NSEventModifierFlags::Shift),
        ] {
            if on {
                mask |= flag;
            }
        }
        item.setKeyEquivalentModifierMask(mask);
    }
    // Recently closed ▸ sits under Back and Forward; its items are filled in when it opens.
    let recent = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Recently closed"));
    recent.setDelegate(Some(ProtocolObject::from_ref(actions)));
    let recent_item = NSMenuItem::new(mtm);
    recent_item.setTitle(&NSString::from_str("Recently closed"));
    recent_item.setSubmenu(Some(&recent));
    history.insertItem_atIndex(&recent_item, 2);
    history.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), 3);
    for (title, action, key) in [
        ("Cut", sel!(cut:), "x"),
        ("Copy", sel!(copy:), "c"),
        ("Paste", sel!(paste:), "v"),
        ("Select all", sel!(selectAll:), "a"),
    ] {
        add(mtm, &edit, title, Some(action), key, None);
    }

    let mut menus = vec![
        ("Onyx", app_menu),
        ("Edit", edit),
        ("Navigate", navigate),
        ("History", history),
    ];
    // Feature items in the Onyx menu (About, Check for updates…) go above Hide and Quit.
    let mut onyx_items = 0;
    for f in FEATURES {
        for entry in f.menu_items(browser.context()) {
            let menu = match menus.iter().find(|(t, _)| *t == entry.menu) {
                Some((_, m)) => m.clone(),
                None => {
                    let m = submenu(mtm, &bar, entry.menu);
                    menus.push((entry.menu, m.clone()));
                    m
                }
            };
            // "Group ▸ Name" puts the item in a submenu called "Group".
            let (menu, title) = match entry.title.split_once(" ▸ ") {
                Some((group, name)) => {
                    let existing = menu
                        .itemWithTitle(&NSString::from_str(group))
                        .and_then(|i| i.submenu());
                    let sub = existing.unwrap_or_else(|| {
                        let sub =
                            NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(group));
                        sub.setAutoenablesItems(true);
                        let holder = NSMenuItem::new(mtm);
                        holder.setTitle(&NSString::from_str(group));
                        holder.setSubmenu(Some(&sub));
                        menu.addItem(&holder);
                        sub
                    });
                    (sub, name.to_owned())
                }
                None => (menu, entry.title.clone()),
            };
            let item = add(
                mtm,
                &menu,
                &title,
                Some(sel!(featureAction:)),
                &entry.key,
                Some(actions),
            );
            item.setKeyEquivalentModifierMask(entry.modifiers);
            if entry.menu == "Onyx" {
                menu.removeItem(&item);
                // "About Onyx" is always first, as in every Mac app.
                let at = if entry.title.starts_with("About") {
                    0
                } else {
                    onyx_items
                };
                menu.insertItem_atIndex(&item, at);
                onyx_items += 1;
            }
            let action = NSString::from_str(entry.action);
            // SAFETY: `featureAction:` reads the represented object back as an NSString.
            unsafe { item.setRepresentedObject(Some(&action as &AnyObject)) };
        }
    }

    if onyx_items > 0 {
        let app = &menus[0].1;
        app.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), onyx_items);
    }

    // Window and Help, last, as in every Mac app (macOS fills the window list and the Help search).
    let window = submenu(mtm, &bar, "Window");
    add(
        mtm,
        &window,
        "Minimize",
        Some(sel!(performMiniaturize:)),
        "m",
        None,
    );
    add(mtm, &window, "Zoom", Some(sel!(performZoom:)), "", None);
    add(
        mtm,
        &window,
        "Merge all windows",
        Some(sel!(mergeWindows:)),
        "",
        Some(actions),
    );
    window.addItem(&NSMenuItem::separatorItem(mtm));
    add(
        mtm,
        &window,
        "Bring all to front",
        Some(sel!(arrangeInFront:)),
        "",
        None,
    );
    let help = submenu(mtm, &bar, "Help");
    let tour = add(
        mtm,
        &help,
        "Replay the welcome tour",
        Some(sel!(featureAction:)),
        "",
        Some(actions),
    );
    let action = NSString::from_str("show-tour");
    // SAFETY: `featureAction:` reads the represented object back as an NSString.
    unsafe { tour.setRepresentedObject(Some(&action as &AnyObject)) };
    let app = NSApplication::sharedApplication(mtm);
    app.setWindowsMenu(Some(&window));
    app.setHelpMenu(Some(&help));
    bar
}

fn submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    let item = NSMenuItem::new(mtm);
    item.setSubmenu(Some(&menu));
    bar.addItem(&item);
    menu
}

/// Adds an item; a `None` target sends the action up the responder chain.
fn add(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    title: &str,
    action: Option<Sel>,
    key: &str,
    target: Option<&Actions>,
) -> Retained<NSMenuItem> {
    // SAFETY: the selectors are implemented by `Actions` or by AppKit responders.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    };
    // SAFETY: menu item targets are weak; `Actions` lives as long as the browser window.
    unsafe { item.setTarget(target.map(|t| t as &AnyObject)) };
    menu.addItem(&item);
    item
}
