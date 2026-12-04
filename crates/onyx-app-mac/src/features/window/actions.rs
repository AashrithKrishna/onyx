//! `Actions`: target for buttons, the address field and menu items; also the toolbar delegate.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSMenuItem, NSToolbar, NSToolbarDelegate, NSToolbarItem, NSToolbarItemIdentifier,
};
use objc2_foundation::{NSArray, NSString};
use onyx_browser::Controller;
use onyx_engine::PageView;

use super::browser;

const TOOLBAR_ITEMS: [&str; 4] = ["back", "forward", "reload", "address"];

define_class!(
    /// Target for buttons, the address field and menu items; also the toolbar delegate.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxActions"]
    pub struct Actions;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Actions {}

    // SAFETY: the method signatures match NSToolbarDelegate.
    unsafe impl NSToolbarDelegate for Actions {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn toolbar_item(
            &self,
            _toolbar: &NSToolbar,
            id: &NSToolbarItemIdentifier,
            _flag: bool,
        ) -> Option<Retained<NSToolbarItem>> {
            let view = browser().and_then(|b| b.toolbar_view(&id.to_string()));
            view.map(|view| {
                let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(self.mtm()), id);
                item.setView(Some(&view));
                item
            })
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn default_items(&self, _toolbar: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            toolbar_ids()
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed_items(&self, _toolbar: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            toolbar_ids()
        }
    }

    impl Actions {
        #[unsafe(method(goBack:))]
        fn go_back(&self, _sender: Option<&AnyObject>) {
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                page.go_back();
            }
        }

        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                page.go_forward();
            }
        }

        #[unsafe(method(reload:))]
        fn reload(&self, _sender: Option<&AnyObject>) {
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                page.reload();
            }
        }

        #[unsafe(method(addressEntered:))]
        fn address_entered(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.submit();
            }
        }

        #[unsafe(method(tryAgain:))]
        fn try_again(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.try_again();
            }
        }

        #[unsafe(method(focusAddress:))]
        fn focus_address(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.focus_address();
            }
        }

        #[unsafe(method(newTab:))]
        fn new_tab(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.begin_new_tab();
            }
        }

        #[unsafe(method(closeTab:))]
        fn close_tab(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.close_tab();
            }
        }

        #[unsafe(method(reopenClosed:))]
        fn reopen_closed(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                let _ = b.controller.borrow_mut().reopen_last();
            }
        }

        #[unsafe(method(undoTabs:))]
        fn undo_tabs(&self, _sender: Option<&AnyObject>) {
            self.undo_or(sel!(undo:), Controller::undo);
        }

        #[unsafe(method(redoTabs:))]
        fn redo_tabs(&self, _sender: Option<&AnyObject>) {
            self.undo_or(sel!(redo:), Controller::redo);
        }

        #[unsafe(method(toggleSidebar:))]
        fn toggle_sidebar(&self, sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                // SAFETY: NSSplitViewController's own action; `sender` is the menu item or None.
                unsafe { b.split.toggleSidebar(sender) };
            }
        }

        /// A feature's menu item: its action id is the item's represented object.
        #[unsafe(method(featureAction:))]
        fn feature_action(&self, sender: Option<&AnyObject>) {
            let action = sender
                .and_then(|s| s.downcast_ref::<NSMenuItem>())
                .and_then(|item| item.representedObject())
                .and_then(|o| o.downcast::<NSString>().ok());
            if let (Some(b), Some(action)) = (browser(), action) {
                crate::features::dispatch_action(b.context(), &action.to_string());
            }
        }
    }
);

impl Actions {
    pub(super) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }

    /// Text undo while the address field is editing; tab undo otherwise.
    fn undo_or(
        &self,
        text: objc2::runtime::Sel,
        tabs: fn(&mut Controller) -> Result<(), onyx_core::model::TreeError>,
    ) {
        let Some(b) = browser() else { return };
        // The focused editor (address field or a text box in the page) has its own undo.
        let editing = b.field.currentEditor().is_some()
            || b.window
                .firstResponder()
                .and_then(|r| r.undoManager())
                .is_some_and(|m| {
                    if text == sel!(undo:) {
                        m.canUndo()
                    } else {
                        m.canRedo()
                    }
                });
        if editing {
            let app = objc2_app_kit::NSApplication::sharedApplication(self.mtm());
            // SAFETY: a nil target sends the standard action to the first responder.
            unsafe { app.sendAction_to_from(text, None, None) };
        } else {
            let _ = tabs(&mut b.controller.borrow_mut());
        }
    }
}

/// The built-in items, then each feature's.
fn toolbar_ids() -> Retained<NSArray<NSToolbarItemIdentifier>> {
    let extra: Vec<&'static str> = browser()
        .map(|b| b.extra_toolbar.borrow().iter().map(|(id, _)| *id).collect())
        .unwrap_or_default();
    let ids: Vec<Retained<NSString>> = TOOLBAR_ITEMS
        .iter()
        .chain(&extra)
        .map(|s| NSString::from_str(s))
        .collect();
    NSArray::from_retained_slice(&ids)
}

impl super::Browser {
    fn toolbar_view(&self, id: &str) -> Option<Retained<objc2_app_kit::NSView>> {
        Some(match id {
            "back" => Retained::into_super(Retained::into_super(self.back.clone())),
            "forward" => Retained::into_super(Retained::into_super(self.forward.clone())),
            "reload" => Retained::into_super(Retained::into_super(self.reload.clone())),
            "address" => Retained::into_super(Retained::into_super(Retained::into_super(
                self.field.clone(),
            ))),
            _ => {
                let extra = self.extra_toolbar.borrow();
                return extra.iter().find(|(e, _)| *e == id).map(|(_, v)| v.clone());
            }
        })
    }
}
