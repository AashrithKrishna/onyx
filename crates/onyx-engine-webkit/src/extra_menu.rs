//! Items a host adds to a page's context menu: "Look it up" (with selected text) and
//! "Translate page". Hosts add handlers; this file only draws the items and reports every choice
//! to every handler (each ignores the choices that are not its own), so the engine knows nothing
//! about what they do.

use std::cell::RefCell;
use std::rc::Rc;

use block2::RcBlock;
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{NSMenu, NSMenuItem, NSUserInterfaceItemIdentification};
use objc2_foundation::{NSError, NSString};
use objc2_web_kit::WKWebView;
use onyx_engine::link::search_text;

use crate::menu::OnyxWebView;

/// WebKit's public `WKMenuItemIdentifierSearchWeb` value (present only with selected text).
const SEARCH_WEB: &str = "WKMenuItemIdentifierSearchWeb";
/// Past the link items' tags (1 to 5).
const TAG_LOOKUP: isize = 6;
const TAG_TRANSLATE: isize = 7;
const TAG_SOURCE: isize = 8;
const TAG_SAVE: isize = 9;
const TAG_READER: isize = 10;

/// What the person chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuChoice {
    /// Selected text, trimmed, at most 1,000 characters, never empty.
    LookUp(String),
    TranslatePage,
    ViewPageSource,
    SavePageAs,
    ReaderView,
}

type Handler = Rc<dyn Fn(MenuChoice, &WKWebView)>;

thread_local! {
    static HANDLERS: RefCell<Vec<Handler>> = const { RefCell::new(Vec::new()) };
}

/// Adds the items to every page's context menu and sends each choice to `handler`.
pub fn add_handler(handler: Handler) {
    HANDLERS.with(|h| h.borrow_mut().push(handler));
}

fn handlers() -> Vec<Handler> {
    HANDLERS.with(|h| h.borrow().clone())
}

/// One handler that calls them all.
fn announce(handlers: Vec<Handler>, choice: &MenuChoice, view: &WKWebView) {
    for h in handlers {
        h(choice.clone(), view);
    }
}

fn item(view: &OnyxWebView, title: &str, tag: isize) -> Retained<NSMenuItem> {
    let mtm = MainThreadMarker::from(view);
    // SAFETY: `onyxMenuAction:` is implemented by `OnyxWebView`; the target is this view, which
    // outlives its own context menu.
    unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(sel!(onyxMenuAction:)),
            &NSString::new(),
        );
        item.setTarget(Some(view as &AnyObject));
        item.setTag(tag);
        item
    }
}

pub(crate) fn add_items(view: &OnyxWebView, menu: &NSMenu) {
    if handlers().is_empty() {
        return;
    }
    let search = menu
        .itemArray()
        .iter()
        .find(|i| i.identifier().is_some_and(|s| s.to_string() == SEARCH_WEB));
    if let Some(search) = search {
        let at = menu.indexOfItem(&search);
        menu.insertItem_atIndex(&item(view, "Look it up", TAG_LOOKUP), at + 1);
    }
    menu.addItem(&NSMenuItem::separatorItem(MainThreadMarker::from(view)));
    menu.addItem(&item(view, "Reader view", TAG_READER));
    menu.addItem(&item(view, "Translate page", TAG_TRANSLATE));
    menu.addItem(&item(view, "Save page as…", TAG_SAVE));
    menu.addItem(&item(view, "View page source", TAG_SOURCE));
}

/// True when `tag` was one of ours (and so is handled).
pub(crate) fn handle(view: &OnyxWebView, tag: isize) -> bool {
    let handlers = handlers();
    if handlers.is_empty() {
        return false;
    }
    match tag {
        TAG_TRANSLATE => announce(handlers, &MenuChoice::TranslatePage, view),
        TAG_SOURCE => announce(handlers, &MenuChoice::ViewPageSource, view),
        TAG_SAVE => announce(handlers, &MenuChoice::SavePageAs, view),
        TAG_READER => announce(handlers, &MenuChoice::ReaderView, view),
        TAG_LOOKUP => {
            let me = view.retain();
            let block = RcBlock::new(move |result: *mut AnyObject, _err: *mut NSError| {
                // SAFETY: WebKit passes the script's result (an NSString here) or nil.
                let text = unsafe { result.as_ref() }
                    .and_then(|o| o.downcast_ref::<NSString>())
                    .map(|s| s.to_string());
                if let Some(t) = text.as_deref().and_then(search_text) {
                    announce(handlers.clone(), &MenuChoice::LookUp(t), &me);
                }
            });
            // SAFETY: the block is retained by WebKit until it runs on the main thread.
            unsafe {
                view.evaluateJavaScript_completionHandler(
                    &NSString::from_str("getSelection().toString()"),
                    Some(&block),
                )
            };
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_do_not_collide_with_the_link_items() {
        for t in [TAG_LOOKUP, TAG_TRANSLATE, TAG_SOURCE, TAG_SAVE, TAG_READER] {
            assert!(t > 5, "tags 1 to 5 belong to menu.rs");
        }
        assert_ne!(TAG_LOOKUP, TAG_TRANSLATE);
        assert_eq!(
            [TAG_SOURCE, TAG_SAVE, TAG_READER, TAG_TRANSLATE]
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );
    }
}
