//! `OnyxWebView`: a WKWebView that holds the page's link router and adds Onyx's items to the
//! page's context menu ("Open link in Peek", "Open link in split view", "Open link in Little
//! window", "Search in Peek").
//!
//! A link item marks what it wants as pending and performs WebKit's own "Open Link in New
//! Window" item, so WebKit hands the link to `createWebView…`, where `take_pending` turns it
//! into a `ContextAction` and no web view is made. WebKit's own item, chosen directly, becomes
//! `ContextAction::OpenInNewWindow`. Only public API: the identifiers are WebKit's public
//! `WKMenuItemIdentifier…` string constants.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSEvent, NSMenu, NSMenuItem, NSResponder, NSUserInterfaceItemIdentification,
    NSView,
};
use objc2_foundation::{NSError, NSRect, NSString, ns_string};
use objc2_web_kit::{WKNavigationAction, WKWebView, WKWebViewConfiguration};
use onyx_engine::link::{ContextAction, LinkRouter, search_text};

use crate::delegate::to_url;

/// WebKit's public `WKMenuItemIdentifierOpenLinkInNewWindow` value.
const OPEN_IN_NEW_WINDOW: &str = "WKMenuItemIdentifierOpenLinkInNewWindow";
/// WebKit's public `WKMenuItemIdentifierSearchWeb` value.
const SEARCH_WEB: &str = "WKMenuItemIdentifierSearchWeb";

/// What a chosen menu item wants done with the link WebKit hands over next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pending {
    Peek = 1,
    Split = 2,
    LittleWindow = 3,
    NewWindow = 4,
    Background = 11,
    SplitLeft = 12,
    /// A space of the router's `space_choices`, by position (`SPACE_TAG` + index).
    Space = 6,
}

/// A "Open link in space" item's tag is this plus its position in `space_choices`.
const SPACE_TAG: isize = 100;

const TAG_SEARCH: isize = 5;

impl Pending {
    fn from_tag(tag: isize) -> Option<Pending> {
        [
            Pending::Peek,
            Pending::Split,
            Pending::SplitLeft,
            Pending::LittleWindow,
            Pending::NewWindow,
            Pending::Background,
            Pending::Space,
        ]
        .into_iter()
        .find(|p| *p as isize == tag)
    }

    pub(crate) fn action(self, url: url::Url) -> ContextAction {
        match self {
            Pending::Peek => ContextAction::OpenInPeek(url),
            Pending::Split => ContextAction::OpenInSplit(url),
            Pending::SplitLeft => ContextAction::OpenInSplitLeft(url),
            Pending::LittleWindow => ContextAction::OpenInLittleWindow(url),
            Pending::NewWindow => ContextAction::OpenInNewWindow(url),
            Pending::Background => ContextAction::OpenInBackground(url),
            // `take_pending` names the space; with none, the link opens as a new window would.
            Pending::Space => ContextAction::OpenInNewWindow(url),
        }
    }
}

/// WebKit's "Open Link in New Window" item in the open menu, with its own action and target.
type Original = (Retained<NSMenuItem>, Sel, Option<Retained<AnyObject>>);

#[derive(Default)]
pub(crate) struct ViewIvars {
    router: RefCell<Option<Rc<dyn LinkRouter>>>,
    pending: Cell<Option<Pending>>,
    /// Which of the router's spaces a pending `Pending::Space` wants.
    space: Cell<usize>,
    original: RefCell<Option<Original>>,
}

define_class!(
    // SAFETY: WKWebView may be subclassed; this class adds methods and ivars only and does not
    // implement Drop.
    #[unsafe(super(WKWebView, NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxWebView"]
    #[ivars = ViewIvars]
    pub(crate) struct OnyxWebView;

    impl OnyxWebView {
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open_menu(&self, menu: &NSMenu, event: &NSEvent) {
            // SAFETY: forwards to WKWebView's own implementation with the same arguments.
            let _: () = unsafe { msg_send![super(self), willOpenMenu: menu, withEvent: event] };
            self.add_items(menu);
        }

        #[unsafe(method(onyxMenuAction:))]
        fn menu_action(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            if tag == TAG_SEARCH {
                return self.search_selection();
            }
            if crate::extra_menu::handle(self, tag) {
                return;
            }
            let Some((item, action, target)) = self.ivars().original.borrow().clone() else {
                return;
            };
            // WebKit reads its own item's tag, so that item keeps it; it is known by identity.
            let kind = if std::ptr::eq(sender, &*item) {
                Pending::NewWindow
            } else if tag >= SPACE_TAG {
                self.ivars().space.set((tag - SPACE_TAG) as usize);
                Pending::Space
            } else {
                match Pending::from_tag(tag) {
                    Some(k) => k,
                    None => return,
                }
            };
            self.ivars().pending.set(Some(kind));
            let app = NSApplication::sharedApplication(MainThreadMarker::from(self));
            // SAFETY: WebKit's own action and target for its own item, sent from that item, as
            // AppKit would have sent them.
            let sent = unsafe {
                app.sendAction_to_from(action, target.as_deref(), Some(&item as &AnyObject))
            };
            if !sent {
                self.ivars().pending.set(None);
            }
        }
    }
);

impl OnyxWebView {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        config: &WKWebViewConfiguration,
    ) -> Retained<OnyxWebView> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars::default());
        // SAFETY: WKWebView's designated initialiser, on the main thread.
        unsafe { msg_send![super(this), initWithFrame: frame, configuration: config] }
    }

    pub(crate) fn set_router(&self, router: Rc<dyn LinkRouter>) {
        *self.ivars().router.borrow_mut() = Some(router);
    }

    pub(crate) fn router(&self) -> Option<Rc<dyn LinkRouter>> {
        self.ivars().router.borrow().clone()
    }

    fn item(&self, title: &str, tag: isize) -> Retained<NSMenuItem> {
        let mtm = MainThreadMarker::from(self);
        // SAFETY: `onyxMenuAction:` is implemented above; the target is this view, which
        // outlives its own context menu.
        unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(sel!(onyxMenuAction:)),
                &NSString::new(),
            );
            item.setTarget(Some(self as &AnyObject));
            item.setTag(tag);
            item
        }
    }

    fn add_items(&self, menu: &NSMenu) {
        self.ivars().pending.set(None);
        *self.ivars().original.borrow_mut() = None;
        crate::extra_menu::add_items(self, menu);
        let Some(router) = self.router() else {
            return;
        };
        let id_of = |i: &NSMenuItem| i.identifier().map(|s| s.to_string());
        let items = menu.itemArray();
        if let Some(open) = items
            .iter()
            .find(|i| id_of(i).as_deref() == Some(OPEN_IN_NEW_WINDOW))
            && let Some(action) = open.action()
        {
            *self.ivars().original.borrow_mut() = Some((open.clone(), action, open.target()));
            // WebKit's own item comes through us too, so it can become `OpenInNewWindow`.
            // SAFETY: as in `item`.
            unsafe {
                open.setTarget(Some(self as &AnyObject));
                open.setAction(Some(sel!(onyxMenuAction:)));
            }
            let at = menu.indexOfItem(&open);
            // The item opens a tab, so it says so.
            open.setTitle(ns_string!("Open Link in New Tab"));
            let mut ours = vec![
                self.item("Open link in background tab", Pending::Background as isize),
                self.item("Open link in Peek", Pending::Peek as isize),
                self.item(
                    "Open link in split view on the left",
                    Pending::SplitLeft as isize,
                ),
                self.item(
                    "Open link in split view on the right",
                    Pending::Split as isize,
                ),
            ];
            if router.offers_little_window() {
                ours.push(self.item("Open link in Little window", Pending::LittleWindow as isize));
            }
            let spaces = router.space_choices();
            if !spaces.is_empty() {
                let mtm = MainThreadMarker::from(self);
                let sub =
                    NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Open link in space"));
                for (n, (_, name)) in spaces.iter().enumerate() {
                    sub.addItem(&self.item(name, SPACE_TAG + n as isize));
                }
                let parent = NSMenuItem::new(mtm);
                parent.setTitle(ns_string!("Open link in space"));
                parent.setSubmenu(Some(&sub));
                ours.push(parent);
            }
            for (n, item) in ours.iter().enumerate() {
                menu.insertItem_atIndex(item, at + 1 + n as isize);
            }
        }
        if router.offers_search_in_peek()
            && let Some(search) = menu
                .itemArray()
                .iter()
                .find(|i| id_of(i).as_deref() == Some(SEARCH_WEB))
        {
            let at = menu.indexOfItem(&search);
            menu.insertItem_atIndex(&self.item("Search in Peek", TAG_SEARCH), at + 1);
        }
    }

    fn search_selection(&self) {
        let Some(router) = self.router() else {
            return;
        };
        let block = RcBlock::new(move |result: *mut AnyObject, _err: *mut NSError| {
            // SAFETY: WebKit passes the script's result (an NSString here) or nil.
            let text = unsafe { result.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string());
            if let Some(t) = text.as_deref().and_then(search_text) {
                router.context(ContextAction::SearchInPeek(t));
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.evaluateJavaScript_completionHandler(
                &NSString::from_str("getSelection().toString()"),
                Some(&block),
            )
        };
    }
}

/// Called from `createWebView…`: a pending menu choice turns the request into a context action
/// for the router. True when it did (the delegate then returns nil).
pub(crate) fn take_pending(web_view: &WKWebView, action: &WKNavigationAction) -> bool {
    let Some(view) = web_view.downcast_ref::<OnyxWebView>() else {
        return false;
    };
    let Some(kind) = view.ivars().pending.take() else {
        return false;
    };
    let Some(router) = view.router() else {
        return false;
    };
    // SAFETY: property getters on a live navigation action, on the main thread.
    if let Some(url) = unsafe { action.request().URL() }.and_then(|u| to_url(&u)) {
        let act = match kind {
            Pending::Space => match router
                .space_choices()
                .into_iter()
                .nth(view.ivars().space.get())
            {
                Some((id, _)) => ContextAction::OpenInSpace(url, id),
                None => kind.action(url),
            },
            _ => kind.action(url),
        };
        router.context(act);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_round_trip_and_map_to_actions() {
        let u = url::Url::parse("https://example.com/a").unwrap();
        for (p, want) in [
            (Pending::Peek, ContextAction::OpenInPeek(u.clone())),
            (Pending::Split, ContextAction::OpenInSplit(u.clone())),
            (
                Pending::SplitLeft,
                ContextAction::OpenInSplitLeft(u.clone()),
            ),
            (
                Pending::LittleWindow,
                ContextAction::OpenInLittleWindow(u.clone()),
            ),
            (
                Pending::NewWindow,
                ContextAction::OpenInNewWindow(u.clone()),
            ),
            (
                Pending::Background,
                ContextAction::OpenInBackground(u.clone()),
            ),
        ] {
            assert_eq!(Pending::from_tag(p as isize), Some(p));
            assert_eq!(p.action(u.clone()), want);
        }
        assert_eq!(Pending::from_tag(TAG_SEARCH), None);
        assert_eq!(Pending::from_tag(0), None);
    }
}
