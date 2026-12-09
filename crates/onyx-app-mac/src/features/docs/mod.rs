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

#![allow(dead_code, reason = "the public API is used by the docs import, export and share code")]

pub mod comments;
pub mod export;
pub mod import;
pub mod search;
pub mod share;
pub mod editor;
pub mod format;
pub mod outline;
pub mod store;
pub mod toolbar;
pub mod versions;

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
pub const VERSIONS: &str = "docs.versions";

const SCHEME: &str = "onyx-doc";

/// One doc tab.
pub(crate) struct DocTab {
    pub window: u64,
    pub doc: Uuid,
    pub editor: RefCell<Option<Rc<Editor>>>,
}

thread_local! {
    static TABS: RefCell<HashMap<Uuid, Rc<DocTab>>> = RefCell::default();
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
    doc_id_of(url).is_some()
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
    if r.is_err() {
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
    store::save_meta(cx, id, &store::Meta { title: "Untitled doc".into(), space, created: now, edited: now, comments: Vec::new() });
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
    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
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
        vec![
            MenuItem { menu: "File", title: "New doc".into(), key, modifiers, action: NEW },
            MenuItem { menu: "File", title: "Version history…".into(), key: String::new(), modifiers: NSEventModifierFlags::empty(), action: VERSIONS },
        ]
    }

    fn space_menu(&self, cx: &AppContext, space: Uuid, menu: &NSMenu) {
        if cx.controller.try_borrow().is_ok_and(|c| c.is_private()) {
            return;
        }
        menu_target_item(cx.mtm, menu, "New doc", space);
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        use crate::features::privacy::{capture, find_bar};
        let Some(b) = for_context(cx) else { return false };
        if action == NEW {
            new_doc(&b);
            return true;
        }
        let Some(ed) = shown_editor(cx) else { return false };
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
        let t = register(&b, tab)?;
        if t.editor.borrow().is_none() {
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
            }
            _ => {}
        }
    }

    fn on_window_event(&self, cx: &AppContext, event: crate::features::WindowEvent) {
        if event != crate::features::WindowEvent::WillClose {
            return;
        }
        let Some(b) = for_context(cx) else { return };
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
