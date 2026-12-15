//! Page tools that are mostly switches on the web view: swipe back and forward, pinch to zoom,
//! spell checking, the pop-up choice, find as you type and find with the selection (Cmd-E).
//!
//! Swiping and pinching belong to the page: the space swipe in `pager/` only takes a gesture that
//! starts over the sidebar, so a trackpad swipe over the page reaches the web view first.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use objc2_app_kit::NSEventModifierFlags;
use onyx_engine::PageView;
use onyx_engine_webkit::{ScriptWorld, TweakScripts, UserScriptSpec, WebKitPage};
use onyx_security::permissions::site_key;
use onyx_settings::{Info, Key, Registry as Settings, Tab, Widget};
use url::Url;
use uuid::Uuid;

use super::{browser_for, find_bar, ui_for};
use crate::context::AppContext;
use crate::features::MenuItem;

pub const FIND_SELECTION: &str = "privacy.find_selection";
const TYPEAHEAD_HANDLER: &str = "onyxTypeahead";
const TYPEAHEAD_WORLD: &str = "onyx-typeahead";

/// Reports a plain printable key pressed on the page itself (not in a field), so the find bar
/// can open with it. Space is left to scroll the page. It does nothing, and cancels nothing,
/// unless `__onyxTypeahead` is set (the setting is on). A field inside a shadow tree shows up
/// here as its host element, so only keys with nothing but the page, a link or a button focused
/// count as "not in a field".
const TYPEAHEAD_SCRIPT: &str = r#"(() => {
  addEventListener("keydown", (e) => {
    if (!window.__onyxTypeahead) return;
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.isComposing) return;
    if (e.key.length !== 1 || e.key === " ") return;
    const t = e.composedPath()[0] || e.target, a = document.activeElement;
    if (document.designMode === "on" || (t && t.isContentEditable)) return;
    if (a && a !== document.body && a !== document.documentElement && !/^(A|BUTTON)$/.test(a.tagName)) return;
    window.webkit.messageHandlers.onyxTypeahead.postMessage(e.key);
    e.preventDefault();
  }, true);
})();"#;

/// What sets whether the script acts, in its own world.
fn typeahead_switch(on: bool) -> String {
    format!("window.__onyxTypeahead = {on};")
}

fn typeahead_spec(on: bool) -> UserScriptSpec {
    UserScriptSpec {
        id: "typeahead".into(),
        source: typeahead_switch(on) + TYPEAHEAD_SCRIPT,
        world: ScriptWorld::Isolated(TYPEAHEAD_WORLD.into()),
        at_start: true,
        main_frame_only: true,
    }
}

pub struct ToolKeys {
    pub swipe: Key<bool>,
    pub pinch: Key<bool>,
    pub spell: Key<bool>,
    pub typeahead: Key<bool>,
    pub block_popups: Key<bool>,
    pub popup_sites: Key<Vec<String>>,
}

static KEYS: OnceLock<ToolKeys> = OnceLock::new();

fn keys() -> &'static ToolKeys {
    KEYS.get().expect("page tool settings are registered before install")
}

pub fn register(r: &mut Settings) {
    let k = ToolKeys {
        swipe: r.register(
            "page.swipe_navigation",
            true,
            "Swipe back and forward in pages",
            &["swipe", "gesture", "trackpad", "back", "forward"],
        ),
        pinch: r.register(
            "page.pinch_zoom",
            true,
            "Pinch to zoom pages",
            &["pinch", "zoom", "trackpad", "magnify"],
        ),
        spell: r.register(
            "page.spell_check",
            true,
            "Check spelling while typing",
            &["spelling", "spell check", "typos", "dictionary"],
        ),
        typeahead: r.register(
            "page.find_as_you_type",
            false,
            "Start finding when you type on a page",
            &["find", "type ahead", "search page", "quick find"],
        ),
        block_popups: r.register(
            "page.block_popups",
            true,
            "Block pop-ups that open without a click",
            &["pop-up", "popup", "windows", "block"],
        ),
        popup_sites: r.register(
            "page.popup_sites",
            Vec::<String>::new(),
            "Sites that may open pop-ups",
            &["pop-up", "popup", "allow", "exceptions"],
        ),
    };
    let switch = |tab, help| Info { tab, widget: Widget::Switch, help, applied: true };
    r.describe("page.swipe_navigation", switch(Tab::General, "Two fingers sideways over a page go back or forward. On a tab opened from a link with nothing to go back to, a swipe back returns to the tab that opened it."));
    r.describe("page.pinch_zoom", switch(Tab::General, "Pinching on the trackpad zooms the page. Actual size (Cmd-0) puts it back."));
    r.describe("page.spell_check", switch(Tab::General, "Underlines misspelled words in text fields on pages."));
    r.describe("page.find_as_you_type", switch(Tab::General, "Typing on a page, outside a text field, opens Find with what you typed."));
    r.describe("page.block_popups", switch(Tab::Privacy, "Pop-ups a page opens without a click are blocked. Links and buttons you click still open new tabs. Allow a site in its Site settings."));
    r.describe("page.popup_sites", Info { tab: Tab::Advanced, widget: Widget::List, help: "Set from Site settings.", applied: true });
    let _ = KEYS.set(k);
}

/// Whether pop-ups opened without a click may open on `host`.
pub fn popups_allowed(block: bool, sites: &[String], host: &str) -> bool {
    !block || sites.iter().any(|s| site_key(s) == site_key(host))
}

fn allowed_for(cx: &AppContext, host: Option<&str>) -> bool {
    let s = cx.settings.borrow();
    let block = s.get(&keys().block_popups);
    !block || host.is_some_and(|h| popups_allowed(block, &s.get(&keys().popup_sites), h))
}

/// Whether `host` may open pop-ups, for the Site settings sheet.
pub(crate) fn site_allows_popups(cx: &AppContext, host: &str) -> bool {
    let s = cx.settings.borrow();
    s.get(&keys().popup_sites).iter().any(|x| site_key(x) == site_key(host))
}

/// The Site settings sheet's choice: lets `host` open pop-ups, or stops it.
pub(crate) fn set_site_popups(cx: &AppContext, host: &str, allow: bool) {
    {
        let mut s = cx.settings.borrow_mut();
        let mut list = s.get(&keys().popup_sites);
        list.retain(|x| site_key(x) != site_key(host));
        if allow {
            list.push(site_key(host));
        }
        s.set(&keys().popup_sites, list);
    }
    if !cx.controller.borrow().is_private() {
        crate::features::settings_ui::commit(cx, &["page.popup_sites"], &[]);
    }
    apply_everywhere(cx);
}

thread_local! {
    /// Each page's script table, so a page that is gone takes its entry with it.
    static SCRIPTS: RefCell<HashMap<Uuid, TweakScripts>> = RefCell::default();
}

/// A new page: the switches, the opener swipe and the type-ahead script.
pub fn page_created(cx: &AppContext, tab: Uuid, page: &WebKitPage) {
    let Some(b) = browser_for(cx) else { return };
    let window = b.id;
    page.set_opener_swipe(
        Box::new(move || {
            crate::features::window::find(window)
                .is_some_and(|b| b.controller.borrow().opener_of(tab).is_some())
        }),
        Box::new(move || {
            if let Some(b) = crate::features::window::find(window) {
                b.controller.borrow_mut().back_without_history(tab);
            }
        }),
    );
    let scripts = page.tweak_scripts();
    scripts.set(&[typeahead_spec(cx.settings.borrow().get(&keys().typeahead))]);
    SCRIPTS.with(|s| {
        let mut s = s.borrow_mut();
        s.insert(tab, scripts);
    });
    page.install_message_handler(
        TYPEAHEAD_HANDLER,
        TYPEAHEAD_WORLD,
        Rc::new(|_| true),
        Rc::new(move |key| typed_on_page(window, tab, &key)),
    );
    apply_page(cx, page);
}

/// Puts the current settings on one page.
pub fn apply_page(cx: &AppContext, page: &WebKitPage) {
    let (swipe, pinch, spell) = {
        let s = cx.settings.borrow();
        let k = keys();
        (s.get(&k.swipe), s.get(&k.pinch), s.get(&k.spell))
    };
    page.set_swipe_navigation(swipe);
    page.set_pinch_zoom(pinch);
    page.set_spell_checking(spell);
    let host = page.current_url().and_then(|u| u.host_str().map(str::to_owned));
    page.set_automatic_popups(allowed_for(cx, host.as_deref()));
}

/// A settings change: every page of every window.
pub fn apply_everywhere(cx: &AppContext) {
    for b in crate::features::window::windows() {
        let pages = b.pages.borrow();
        for id in pages.ids() {
            if let Some(p) = pages.get(id) {
                apply_page(&b.cx, &p);
                // Now for the page that is loaded, and for what the tab loads next.
                let on = cx.settings.borrow().get(&keys().typeahead);
                p.eval_in_world(&typeahead_switch(on), Some(TYPEAHEAD_WORLD), Box::new(|_| {}));
                SCRIPTS.with(|s| {
                    if let Some(table) = s.borrow().get(&id) {
                        table.set(&[typeahead_spec(on)]);
                    }
                });
            }
        }
    }
    let _ = cx;
}

/// The page committed a new address: the pop-up choice follows the site.
pub fn on_url(cx: &AppContext, page: &WebKitPage, url: &Url) {
    page.set_automatic_popups(allowed_for(cx, url.host_str()));
}

/// Actual size also puts a pinch back.
pub fn reset_pinch(page: &WebKitPage) {
    page.reset_pinch();
}

fn typed_on_page(window: u64, tab: Uuid, key: &str) {
    let Some(b) = crate::features::window::find(window) else { return };
    let cx = &b.cx;
    if !cx.settings.borrow().get(&keys().typeahead) || cx.controller.borrow().selected() != Some(tab) {
        return;
    }
    let Some(ui) = ui_for(cx) else { return };
    if !ui.find.is_open() {
        ui.find.open_with(tab, key);
    }
}

/// Cmd-E: Find with what is selected on the page.
pub fn find_selection(cx: &AppContext) {
    let (Some(page), Some(tab), Some(b)) = (super::shown_page(cx), cx.controller.borrow().selected(), browser_for(cx)) else {
        return;
    };
    let window = b.id;
    page.selected_text(Box::new(move |text| {
        let Some(b) = crate::features::window::find(window) else { return };
        let text = text.trim();
        if text.is_empty() {
            return b.toast("Select some text first.");
        }
        // One line, and not a whole paragraph.
        let line: String = text.lines().next().unwrap_or("").chars().take(200).collect();
        if let Some(ui) = ui_for(&b.cx) {
            ui.find.open_with(tab, &line);
        }
    }));
}

pub fn menu_items() -> Vec<MenuItem> {
    let cmd = NSEventModifierFlags::Command;
    let item = |menu, title: &str, key: &str, modifiers, action| MenuItem {
        menu,
        title: title.to_owned(),
        key: key.to_owned(),
        modifiers,
        action,
    };
    vec![
        item("Edit", "Use selection for find", "e", cmd, FIND_SELECTION),
        item("File", "Save page as…", "s", cmd, super::page_files::SAVE_PAGE),
        item("File", "Capture region or element…", "", NSEventModifierFlags::empty(), super::region::REGION),
        item("View", "Show reader view", "r", cmd | NSEventModifierFlags::Option, super::reader::READER),
        item("View", "View page source", "u", cmd | NSEventModifierFlags::Option, super::page_files::VIEW_SOURCE),
    ]
}

/// The page context menu's "View page source", "Save page as…" and "Reader view" (once per app).
pub fn install_menu_handler() {
    use onyx_engine_webkit::extra_menu::{self, MenuChoice};
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    extra_menu::add_handler(Rc::new(|choice, view| {
        let action = match choice {
            MenuChoice::ViewPageSource => super::page_files::VIEW_SOURCE,
            MenuChoice::SavePageAs => super::page_files::SAVE_PAGE,
            MenuChoice::ReaderView => super::reader::READER,
            _ => return,
        };
        let owner = crate::features::window::windows()
            .into_iter()
            .find(|b| b.shown_page().is_some_and(|p| std::ptr::eq(p.web_view(), view)));
        if let Some(b) = owner {
            crate::features::dispatch_action(&b.cx, action);
        }
    }));
}

pub fn on_tab_closed(tab: Uuid) {
    SCRIPTS.with(|s| s.borrow_mut().remove(&tab));
}

#[allow(dead_code, reason = "keeps the find bar module's action names next to the tools that use them")]
const _: &str = find_bar::FIND;

#[cfg(test)]
mod tests {
    use super::*;

    /// Cmd-S once ran both Save page as and compact mode: a menu key no default shortcut uses.
    #[test]
    fn menu_keys_are_not_default_shortcuts() {
        let reg = onyx_core::shortcuts::Registry::defaults();
        for m in menu_items().iter().filter(|m| !m.key.is_empty()) {
            let f = m.modifiers;
            let clash = reg.bindings().iter().find(|(_, b)| {
                b.key.to_string() == m.key
                    && b.cmd == f.contains(NSEventModifierFlags::Command)
                    && b.opt == f.contains(NSEventModifierFlags::Option)
                    && b.ctrl == f.contains(NSEventModifierFlags::Control)
                    && b.shift == f.contains(NSEventModifierFlags::Shift)
            });
            assert!(clash.is_none(), "{} clashes with {:?}", m.title, clash);
        }
    }

    #[test]
    fn popups_follow_the_choice_and_the_site_list() {
        let sites = vec!["www.example.com".to_owned()];
        assert!(!popups_allowed(true, &sites, "other.org"));
        assert!(popups_allowed(true, &sites, "example.com"));
        assert!(popups_allowed(true, &sites, "WWW.Example.com"));
        assert!(popups_allowed(false, &[], "other.org"));
    }

    #[test]
    fn keys_register_with_defaults_and_apply() {
        let mut r = Settings::default();
        register(&mut r);
        let k = keys();
        assert!(r.get(&k.swipe) && r.get(&k.pinch) && r.get(&k.spell) && r.get(&k.block_popups));
        assert!(!r.get(&k.typeahead));
        for key in ["page.swipe_navigation", "page.pinch_zoom", "page.spell_check", "page.find_as_you_type", "page.block_popups", "page.popup_sites"] {
            assert!(r.info(key).applied, "{key}");
        }
    }
}
