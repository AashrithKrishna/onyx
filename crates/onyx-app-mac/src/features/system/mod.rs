//! Mac-system hooks: the menu-only shortcuts (Open file, Mute tab, Install extension, Space
//! settings), the Dock menu and the Services menu.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem, NSOpenPanel, NSPasteboardTypeString,
};
use objc2_foundation::{NSArray, NSString};

use crate::context::AppContext;
use crate::features::window::{Browser, for_context, normal};
use crate::features::{Feature, MenuItem};

pub const OPEN_FILE: &str = "system.open_file";
pub const MUTE_TAB: &str = "system.mute_tab";
pub const INSTALL_EXTENSION: &str = "system.install_extension";
pub const SPACE_SETTINGS: &str = "system.space_settings";
const STORE: &str = "https://chromewebstore.google.com/category/extensions";

pub struct System;
pub static FEATURE: System = System;

impl Feature for System {
    // The keys come from the shortcut registry (`settings_ui::shortcuts::after_menu`).
    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        [
            ("File", "Open file…", OPEN_FILE),
            ("File", "Install extension…", INSTALL_EXTENSION),
            ("Navigate", "Mute or unmute tab", MUTE_TAB),
            ("View", "Space settings…", SPACE_SETTINGS),
        ]
        .map(|(menu, title, action)| MenuItem {
            menu,
            title: title.to_owned(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action,
        })
        .into()
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        let Some(b) = for_context(cx) else { return false };
        match action {
            OPEN_FILE => open_file(&b),
            MUTE_TAB => mute_tab(&b),
            INSTALL_EXTENSION => {
                if let Ok(u) = url::Url::parse(STORE) {
                    b.open_tab(u);
                }
            }
            SPACE_SETTINGS => {
                crate::features::dispatch_action(cx, "settings.open:spaces.swipe");
            }
            _ => return false,
        }
        true
    }
}

/// Cmd-O: a file chooser as a sheet; each chosen file opens as a tab like one dropped on the Dock.
fn open_file(b: &Browser) {
    let panel = NSOpenPanel::openPanel(b.cx.mtm);
    panel.setAllowsMultipleSelection(true);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    let (shown, window) = (panel.clone(), b.id);
    crate::features::window::sheet::panel(&panel, b.cx.mtm, move |chosen| {
        let urls: Vec<String> = shown
            .URLs()
            .iter()
            .filter_map(|u| u.absoluteString())
            .map(|s| s.to_string())
            .collect();
        if let (true, false, Some(b)) = (chosen, urls.is_empty(), crate::features::window::find(window)) {
            b.open_urls(&urls);
        }
    });
}

fn mute_tab(b: &Browser) {
    let Some(id) = b.controller.borrow().selected() else { return };
    let page = b.pages.borrow().get(id);
    let muted = crate::features::options::toggle_tab_mute(id, page.as_ref().map(|p| p.web_view()));
    crate::features::layout::tab_status::poll();
    b.toast(if muted { "Tab muted" } else { "Tab unmuted" });
}

/// The Dock icon's right-click menu: New window and New private window.
pub fn dock_menu(mtm: MainThreadMarker) -> Option<Retained<NSMenu>> {
    let b = normal()?;
    let menu = NSMenu::new(mtm);
    for (title, action) in [("New window", "window.new"), ("New private window", "window.new_private")] {
        // SAFETY: `Actions` implements `featureAction:`, which reads the represented object back.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(sel!(featureAction:)),
                &NSString::new(),
            )
        };
        let id = NSString::from_str(action);
        // SAFETY: menu item targets are weak; `Actions` lives as long as the browser window.
        unsafe {
            item.setTarget(Some(b.actions() as &AnyObject));
            item.setRepresentedObject(Some(&id as &AnyObject));
        }
        menu.addItem(&item);
    }
    Some(menu)
}

/// Gives the app a Services submenu and tells macOS that selected text can be sent to services.
/// The web view answers `validRequestorForSendType:` for its selection.
pub fn services_menu(mtm: MainThreadMarker, app_menu: &NSMenu) {
    let app = NSApplication::sharedApplication(mtm);
    let services = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Services"));
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str("Services"));
    item.setSubmenu(Some(&services));
    app_menu.addItem(&item);
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app.setServicesMenu(Some(&services));
    // SAFETY: NSPasteboardTypeString is a constant string.
    let string = unsafe { NSPasteboardTypeString };
    let types = NSArray::from_slice(&[string]);
    app.registerServicesMenuSendTypes_returnTypes(&types, &types);
}
