//! Onyx Docs: a Google-Docs-like editor in a tab. A doc is a tab whose address is
//! `onyx-doc:<uuid>`; the page area shows a native editor (a TextKit 1 `NSTextView` on a page)
//! instead of a web view, the same "take the tab over" way as the PDF viewer, through
//! `Feature::page_content`. No web view is ever made for it, so a doc never reaches page
//! history, the full-text index, Peek, split view or the Little window.
//!
//! The text lives in `<data dir>/docs/<uuid>.rtfd` (see `store`), saved 2 s after typing stops
//! and on blur, tab switch and quit. A doc tab that is not shown saves and frees its text storage
//! and its views; showing it again reads the file. Docs are not available in private windows.
//!
//! Public API for the other docs builders: `store::{text_of, replace_with, new_doc_from,
//! current_doc}`.

pub mod comments;
pub mod export;
pub mod home;
pub mod home_view;
pub mod import;
pub mod search;
pub mod share;
pub mod sidebar;
pub mod editor;
pub mod format;
pub mod header;
pub mod outline;
pub mod store;
pub mod toolbar;
pub mod versions;
pub mod word;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::{MainThreadOnly, sel};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSView};
use onyx_browser::Event;
use onyx_core::model::SidebarSection;
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::{Browser, for_context};
use crate::features::{Feature, MenuItem};
use editor::Editor;

pub struct Docs;

pub static FEATURE: Docs = Docs;

/// The `docs.new` action: a new, empty doc in a new tab.
pub const NEW: &str = "docs.new";
/// The `docs.versions` action: the version history sheet of the shown doc.
/// The `docs.home` action: the Docs home in a tab.
pub const HOME: &str = "docs.home";
pub const VERSIONS: &str = "docs.versions";
/// Onyx Docs is on: menus, commands, shortcuts and file opening reach it.
pub const ENABLED: bool = true;

/// The `docs.export.<ext>` actions (File > Export doc as).
const EXPORTS: [(&str, &str, export::Format); 4] = [
    ("docs.export.docx", "Word (.docx)", export::Format::Docx),
    ("docs.export.pdf", "PDF", export::Format::Pdf),
    ("docs.export.md", "Markdown", export::Format::Markdown),
    ("docs.export.txt", "Plain text", export::Format::Text),
];

const SCHEME: &str = "onyx-doc";

/// One doc tab.
pub(crate) struct DocTab {
    pub window: u64,
    pub doc: Uuid,
    pub editor: RefCell<Option<Rc<Editor>>>,
}

thread_local! {
    static TABS: RefCell<HashMap<Uuid, Rc<DocTab>>> = RefCell::default();
    /// The Docs home screens that exist, by tab: (window, view).
    static HOMES: RefCell<HashMap<Uuid, (u64, Rc<home_view::Home>)>> = RefCell::default();
}

/// `onyx-doc:home`.
pub fn home_url() -> Url {
    Url::parse(&format!("{SCHEME}:home")).expect("a fixed address")
}

/// Whether an address is the Docs home's.
pub fn is_home_url(url: &Url) -> bool {
    url.scheme() == SCHEME && url.path() == "home"
}

/// The home screen shown in window `window`, if any.
pub(crate) fn home_of_window(window: u64) -> Option<Rc<home_view::Home>> {
    HOMES.with(|h| h.borrow().values().find(|(w, _)| *w == window).map(|(_, h)| h.clone()))
}

/// The home screen of tab `tab`, if it is showing.
pub fn home_of_tab(tab: Uuid) -> Option<Rc<home_view::Home>> {
    HOMES.with(|h| h.borrow().get(&tab).map(|(_, h)| h.clone()))
}

/// The Docs home: its tab if this window has one, else a new tab.
pub fn open_home(b: &Browser) {
    if private(b) {
        return b.toast("Docs aren't available in private windows.");
    }
    match tab_where(b, is_home_url) {
        Some(t) => {
            let _ = b.controller.borrow_mut().select(t);
        }
        None => {
            if let Err(e) = b.controller.borrow_mut().new_tab(home_url(), "Onyx Docs", SidebarSection::Tabs) {
                eprintln!("onyx: couldn't open the Docs home: {e}");
            }
        }
    }
}

/// What the address bar shows for a docs address: "Onyx Docs", and the doc's title after it.
pub fn address_parts(b: &Browser, url: &Url) -> Option<(&'static str, Option<String>)> {
    if is_home_url(url) {
        return Some(("Onyx Docs", None));
    }
    let id = doc_id_of(url)?;
    let live = tab_of_doc(b, id).and_then(editor_of).map(|e| e.meta.borrow().title.clone());
    let title = live.unwrap_or_else(|| store::load_meta(&b.cx, id).title);
    Some(("Onyx Docs", Some(if title.trim().is_empty() { "Untitled doc".to_owned() } else { title })))
}

pub(crate) fn doc_tab(tab: Uuid) -> Option<Rc<DocTab>> {
    TABS.with(|t| t.borrow().get(&tab).cloned())
}

pub fn editor_of_tab(tab: Uuid) -> Option<Rc<Editor>> {
    editor_of(tab)
}

/// The doc id behind tab `tab`.
pub fn doc_of_tab(tab: Uuid) -> Option<Uuid> {
    doc_tab(tab).map(|t| t.doc)
}

pub(crate) fn editor_of(tab: Uuid) -> Option<Rc<Editor>> {
    doc_tab(tab)?.editor.borrow().clone()
}

/// Whether the front window shows a doc (the Export doc as items are enabled then).
pub fn doc_shown(b: &Browser) -> bool {
    b.shown().is_some_and(is_doc_tab)
}

/// The tab of this window already showing doc `id`, if any.
pub fn tab_of_doc(b: &Browser, id: Uuid) -> Option<Uuid> {
    tab_where(b, |u| doc_id_of(u) == Some(id))
}

/// The first tab of this window whose address satisfies `want`.
fn tab_where(b: &Browser, want: impl Fn(&Url) -> bool) -> Option<Uuid> {
    use onyx_core::model::Parent;
    fn find(tree: &onyx_core::tree::TabTree, p: &Parent, want: &dyn Fn(&Url) -> bool) -> Option<Uuid> {
        tree.children(p).into_iter().find_map(|i| {
            if i.is_folder() {
                find(tree, &Parent::Folder { item_id: i.id }, want)
            } else {
                i.url().is_some_and(want).then_some(i.id)
            }
        })
    }
    let c = b.controller.borrow();
    let tree = c.tree();
    tree.ordered_spaces().into_iter().find_map(|s| {
        [Parent::Tabs { space_id: s.id }, Parent::Pinned { space_id: s.id }, Parent::Favorites { space_id: s.id }].iter().find_map(|p| find(tree, p, &want))
    })
}

/// Opens the doc `url` names: its tab if it has one, else a new tab (the command bar's doc results).
pub fn open_url(b: &Browser, url: &Url) {
    if is_home_url(url) {
        return open_home(b);
    }
    let Some(doc) = doc_id_of(url) else { return };
    if private(b) {
        return b.toast("Docs aren't available in private windows.");
    }
    match tab_of_doc(b, doc) {
        Some(t) => {
            let _ = b.controller.borrow_mut().select(t);
        }
        None => b.open_tab(url.clone()),
    }
}

/// Whether `tab` is a doc (shown or asleep).
pub fn is_doc_tab(tab: Uuid) -> bool {
    doc_tab(tab).is_some()
}

/// `onyx-doc:<uuid>` for doc `id`.
pub fn doc_url(id: Uuid) -> Option<Url> {
    Url::parse(&format!("{SCHEME}:{id}")).ok()
}

/// The doc an address names.
pub fn doc_id_of(url: &Url) -> Option<Uuid> {
    if url.scheme() != SCHEME {
        return None;
    }
    Uuid::parse_str(url.path()).ok()
}

/// Whether an address is a doc's.
pub fn is_doc_url(url: &Url) -> bool {
    doc_id_of(url).is_some() || is_home_url(url)
}

/// Opens a new tab for doc `id` in the window `cx` belongs to.
pub(crate) fn open_doc_tab(cx: &AppContext, id: Uuid, title: &str) {
    let Some(url) = doc_url(id) else { return };
    let result = cx.controller.borrow_mut().new_tab(url, title, SidebarSection::Tabs);
    if let Err(e) = result {
        eprintln!("onyx: couldn't open a doc tab: {e}");
    }
}

/// Tab `tab`'s title follows the doc's first line.
pub(crate) fn set_tab_title(cx: &AppContext, tab: Uuid, title: &str) {
    let url = cx.controller.try_borrow().ok().and_then(|c| c.tree().item(tab).and_then(|i| i.url().cloned()));
    let Some(url) = url else { return };
    // The controller may be busy (a tree event is being handled): try again in a moment.
    let r = cx.controller.try_borrow_mut().map(|mut c| c.set_page(tab, url, title));
    if r.is_ok() {
        // The address bar names the doc.
        if let Some(b) = for_context(cx).filter(|b| b.shown() == Some(tab)) {
            b.show_display();
        }
    } else {
        let title = title.to_owned();
        crate::later(50, move || {
            if let Some(cx) = crate::context::context() {
                set_tab_title(&cx, tab, &title);
            }
        });
    }
}

/// Docs need a normal window: nothing of one is written from a private window.
fn private(b: &Browser) -> bool {
    b.controller.borrow().is_private()
}

/// Makes a new empty doc in window `b`'s space.
pub fn new_doc(b: &Browser) {
    if private(b) {
        b.toast("Docs aren't available in private windows.");
        return;
    }
    let cx = &b.cx;
    let id = Uuid::new_v4();
    let space = cx.controller.borrow().current_space().to_string();
    let now = store::now_ms();
    store::save_meta(cx, id, &store::Meta { title: "Untitled doc".into(), space, created: now, edited: now, comments: Vec::new(), starred: false });
    open_doc_tab(cx, id, "Untitled doc");
}

fn shown_editor(cx: &AppContext) -> Option<Rc<Editor>> {
    let b = for_context(cx)?;
    editor_of(b.shown()?)
}

/// The doc (if any) behind `tab`, registered for window `b`.
fn register(b: &Browser, tab: Uuid) -> Option<Rc<DocTab>> {
    let url = b.controller.borrow().tree().item(tab).and_then(|i| i.url().cloned())?;
    let doc = doc_id_of(&url)?;
    let t = TABS.with(|m| {
        let mut m = m.borrow_mut();
        match m.get(&tab) {
            Some(t) if t.window == b.id => t.clone(),
            _ => {
                if let Some(old) = m.remove(&tab) {
                    drop_editor(&old);
                }
                let t = Rc::new(DocTab { window: b.id, doc, editor: RefCell::new(None) });
                m.insert(tab, t.clone());
                t
            }
        }
    });
    Some(t)
}

fn drop_editor(t: &DocTab) {
    if let Some(e) = t.editor.borrow_mut().take() {
        e.teardown();
    }
}

fn menu_target_item(mtm: objc2::MainThreadMarker, menu: &NSMenu, title: &str, space: Uuid) {
    let target = new_target(mtm);
    let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &objc2_foundation::NSString::from_str(title), Some(sel!(newDoc:)), ns_empty()) };
    // SAFETY: the target outlives the menu (it is kept in a thread local).
    unsafe { item.setTarget(Some(&target)) };
    let _ = space;
    menu.addItem(&item);
}

fn ns_empty() -> &'static objc2_foundation::NSString {
    objc2_foundation::ns_string!("")
}

fn new_target(mtm: objc2::MainThreadMarker) -> Retained<menu_target::MenuTarget> {
    menu_target::shared(mtm)
}

mod menu_target {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};

    define_class!(
        /// Target of the space menu's "New doc".
        // SAFETY: NSObject may be subclassed; no ivars, no Drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "OnyxDocMenuTarget"]
        pub struct MenuTarget;

        // SAFETY: NSObjectProtocol has no extra requirements.
        unsafe impl NSObjectProtocol for MenuTarget {}

        impl MenuTarget {
            #[unsafe(method(newDoc:))]
            fn new_doc(&self, _sender: Option<&AnyObject>) {
                if let Some(b) = crate::features::window::browser() {
                    super::new_doc(&b);
                }
            }
        }
    );

    thread_local! {
        static TARGET: RefCell<Option<Retained<MenuTarget>>> = const { RefCell::new(None) };
    }

    pub fn shared(mtm: MainThreadMarker) -> Retained<MenuTarget> {
        TARGET.with(|t| {
            t.borrow_mut()
                .get_or_insert_with(|| {
                    // SAFETY: NSObject's designated initialiser.
                    unsafe { msg_send![MenuTarget::alloc(mtm), init] }
                })
                .clone()
        })
    }
}

impl Feature for Docs {
    fn register_settings(&self, settings: &mut onyx_settings::Registry) {
        word::register_settings(settings);
        header::gmenus::register_settings(settings);
    }

    fn page_created(&self, _cx: &AppContext, _tab: Uuid, page: &onyx_engine_webkit::WebKitPage) {
        page.set_word_handoff(true);
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &onyx_engine::PageEvent) {
        if let onyx_engine::PageEvent::OpenWord { url } = event {
            word::open_web(cx, tab, url);
        }
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        if !ENABLED {
            return Vec::new();
        }
        let defaults = onyx_core::shortcuts::Registry::defaults();
        let (key, modifiers) = defaults
            .bindings()
            .iter()
            .find(|(a, _)| *a == onyx_core::shortcuts::Action::NewDoc)
            .map_or((String::new(), NSEventModifierFlags::empty()), |(_, b)| {
                let mut m = NSEventModifierFlags::empty();
                for (on, f) in [
                    (b.cmd, NSEventModifierFlags::Command),
                    (b.opt, NSEventModifierFlags::Option),
                    (b.ctrl, NSEventModifierFlags::Control),
                    (b.shift, NSEventModifierFlags::Shift),
                ] {
                    if on {
                        m |= f;
                    }
                }
                (b.key.to_string(), m)
            });
        let mut items = vec![
            MenuItem { menu: "File", title: "New doc".into(), key, modifiers, action: NEW },
            MenuItem { menu: "File", title: "Onyx Docs home".into(), key: String::new(), modifiers: NSEventModifierFlags::empty(), action: HOME },
            MenuItem { menu: "File", title: "Version history…".into(), key: String::new(), modifiers: NSEventModifierFlags::empty(), action: VERSIONS },
        ];
        // " ▸ " makes the item part of a submenu (see `shell::menu`).
        items.extend(EXPORTS.iter().map(|(action, name, _)| MenuItem {
            menu: "File",
            title: format!("Export doc as ▸ {name}"),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action,
        }));
        items
    }

    fn space_menu(&self, cx: &AppContext, space: Uuid, menu: &NSMenu) {
        if !ENABLED {
            return;
        }
        if cx.controller.try_borrow().is_ok_and(|c| c.is_private()) {
            return;
        }
        menu_target_item(cx.mtm, menu, "New doc", space);
    }

    fn sidebar_sections(&self, cx: &AppContext) -> Vec<Retained<NSView>> {
        if !ENABLED {
            return Vec::new();
        }
        sidebar::section(cx).into_iter().collect()
    }

    fn install(&self, _cx: &AppContext) {
        import::set_new_doc_handler(|cx, attr, title| {
            store::new_doc_from(cx, &format::from_import(&attr), title);
        });
        share::set_doc_provider(|cx| {
            let ed = shown_editor(cx)?;
            let title = ed.meta.borrow().title.clone();
            Some((ed.export_copy(), title, Some(ed.share_anchor())))
        });
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        use crate::features::privacy::{capture, find_bar};
        let Some(b) = for_context(cx) else { return false };
        if action == NEW && !ENABLED && !crate::features::self_test::instant() {
            return true;
        }
        if action == NEW {
            new_doc(&b);
            return true;
        }
        if action == HOME {
            open_home(&b);
            return true;
        }
        let Some(ed) = shown_editor(cx) else { return false };
        if let Some((_, _, format)) = EXPORTS.iter().find(|(a, _, _)| *a == action) {
            let title = ed.meta.borrow().title.clone();
            export::export_doc(cx, &ed.export_copy(), &title, *format);
            return true;
        }
        match action {
            VERSIONS => versions::show(&ed),
            capture::PRINT => ed.print(),
            find_bar::FIND => {
                ed.focus();
                ed.finder(1);
            }
            find_bar::FIND_NEXT => ed.finder(2),
            find_bar::FIND_PREVIOUS => ed.finder(3),
            _ => return false,
        }
        true
    }

    fn on_event(&self, cx: &AppContext, event: &NSEvent) -> bool {
        if event.r#type() != NSEventType::KeyDown {
            return false;
        }
        let Some(ed) = shown_editor(cx) else { return false };
        format::key(&ed, event)
    }

    fn page_content(&self, cx: &AppContext, tab: Uuid) -> Option<Retained<NSView>> {
        let b = for_context(cx)?;
        let is_home = b.controller.borrow().tree().item(tab).and_then(|i| i.url().map(is_home_url)) == Some(true);
        if is_home {
            let existing = home_of_tab(tab);
            let h = existing.clone().unwrap_or_else(|| home_view::Home::build(&b.cx, b.id));
            if existing.is_some() {
                h.reload();
            }
            HOMES.with(|m| m.borrow_mut().insert(tab, (b.id, h.clone())));
            if b.shown() == Some(tab) || b.controller.borrow().selected() == Some(tab) {
                b.back.setEnabled(false);
                b.forward.setEnabled(false);
                b.window.setTitle(&objc2_foundation::NSString::from_str("Onyx Docs"));
            }
            return Some(h.root.clone().into_super());
        }
        let t = register(&b, tab)?;
        if t.editor.borrow().is_none() {
            home::touch_opened(&b.cx, t.doc);
            sidebar::refresh_for(&b.cx);
            let e = Editor::build(&b.cx, b.id, tab, t.doc);
            *t.editor.borrow_mut() = Some(e);
        }
        let e = t.editor.borrow().clone()?;
        let view = e.container.clone();
        // A doc has no history to go back or forward in.
        if b.shown() == Some(tab) || b.controller.borrow().selected() == Some(tab) {
            b.back.setEnabled(false);
            b.forward.setEnabled(false);
            b.window.setTitle(&objc2_foundation::NSString::from_str(&e.meta.borrow().title));
        }
        // After the host has put it in the window.
        crate::later(0, move || {
            if let Some(e) = editor_of(tab) {
                e.relayout();
                e.focus();
            }
        });
        Some(view)
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        let Some(b) = for_context(cx) else { return };
        match event {
            Event::SelectionChanged(selected) => {
                // Every doc that is no longer shown saves and gives its text back.
                let asleep: Vec<Rc<DocTab>> = TABS.with(|t| {
                    t.borrow()
                        .iter()
                        .filter(|(id, t)| t.window == b.id && Some(**id) != *selected && t.editor.borrow().is_some())
                        .map(|(_, t)| t.clone())
                        .collect()
                });
                for t in asleep {
                    drop_editor(&t);
                }
                HOMES.with(|h| h.borrow_mut().retain(|id, (w, _)| *w != b.id || Some(*id) == *selected));
                sidebar::refresh_for(cx);
            }
            Event::TreeChanged => {
                let gone: Vec<Uuid> = TABS.with(|t| {
                    t.borrow()
                        .iter()
                        .filter(|(id, t)| t.window == b.id && cx.controller.try_borrow().is_ok_and(|c| c.tree().item(**id).is_none()))
                        .map(|(id, _)| *id)
                        .collect()
                });
                for id in gone {
                    if let Some(t) = TABS.with(|m| m.borrow_mut().remove(&id)) {
                        drop_editor(&t);
                    }
                }
                HOMES.with(|h| h.borrow_mut().retain(|id, (w, _)| *w != b.id || cx.controller.try_borrow().is_ok_and(|c| c.tree().item(*id).is_some())));
                sidebar::refresh_for(cx);
            }
            _ => {}
        }
    }

    fn on_window_event(&self, cx: &AppContext, event: crate::features::WindowEvent) {
        if event != crate::features::WindowEvent::WillClose {
            return;
        }
        let Some(b) = for_context(cx) else { return };
        // The last normal window stays in the list when closed and shows again, with its docs.
        use crate::features::window::{persists, windows};
        if persists(b.kind) && !windows().iter().any(|w| persists(w.kind) && !std::ptr::eq(&**w, &*b)) {
            return;
        }
        HOMES.with(|h| h.borrow_mut().retain(|_, (w, _)| *w != b.id));
        sidebar::forget_window(b.id);
        let mine: Vec<Uuid> = TABS.with(|t| t.borrow().iter().filter(|(_, t)| t.window == b.id).map(|(id, _)| *id).collect());
        for id in mine {
            if let Some(t) = TABS.with(|m| m.borrow_mut().remove(&id)) {
                drop_editor(&t);
            }
        }
    }

    fn on_memory_pressure(&self, _cx: &AppContext) {}

    fn on_quit(&self, _cx: &AppContext) {
        let all: Vec<Rc<DocTab>> = TABS.with(|t| t.borrow().values().cloned().collect());
        for t in all {
            if let Some(e) = t.editor.borrow().clone() {
                e.save_now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_addresses_round_trip() {
        let id = Uuid::new_v4();
        let u = doc_url(id).unwrap();
        assert_eq!(u.scheme(), "onyx-doc");
        assert_eq!(doc_id_of(&u), Some(id));
        assert!(!is_doc_url(&Url::parse("https://example.com/").unwrap()));
        assert!(!is_doc_url(&Url::parse("onyx-doc:not-a-uuid").unwrap()));
    }
}
