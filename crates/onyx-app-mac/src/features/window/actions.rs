//! `Actions`: target for buttons, the address field and menu items.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSMenu, NSMenuDelegate, NSMenuItem, NSWindowDelegate,
};
use objc2_foundation::{NSNotification, NSString};
use onyx_browser::Controller;
use onyx_engine::PageView;

use super::browser;

define_class!(
    /// Target for buttons, the address field and menu items.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxActions"]
    pub struct Actions;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Actions {}

    // SAFETY: the method signature matches NSMenuDelegate.
    unsafe impl NSMenuDelegate for Actions {
        /// Fills "Recently closed" with the last ten closed tabs and windows.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            let mtm = self.mtm();
            menu.removeAllItems();
            let list = browser()
                .map(|b| crate::features::shell::recent::recent(&b))
                .unwrap_or_default();
            if list.is_empty() {
                let none = NSMenuItem::new(mtm);
                none.setTitle(&NSString::from_str("Nothing closed yet"));
                none.setEnabled(false);
                menu.addItem(&none);
            }
            for (i, r) in list.iter().enumerate() {
                use crate::features::shell::recent::Recent;
                let title = match r {
                    Recent::Tab(_, t) => t.clone(),
                    Recent::Window(_, t) => format!("Window: {t}"),
                };
                // SAFETY: `reopenRecent:` is implemented above; menu item targets are weak.
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str(&title),
                        Some(sel!(reopenRecent:)),
                        &NSString::from_str(""),
                    )
                };
                item.setTag(i as isize);
                // SAFETY: as above.
                unsafe { item.setTarget(Some(self as &AnyObject)) };
                menu.addItem(&item);
            }
        }
    }

    // SAFETY: the method signature matches NSWindowDelegate.
    unsafe impl NSWindowDelegate for Actions {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &NSNotification) {
            let window = notification.object();
            let closing = super::windows().into_iter().find(|b| {
                window.as_deref().is_some_and(|w| std::ptr::eq(w, &*b.window as &AnyObject))
            });
            if let Some(b) = closing {
                b.closed();
            }
        }
    }

    impl Actions {
        // The window forwards dragging to its delegate: `.theme` files go to the theme editor.
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(
            &self,
            info: &objc2::runtime::ProtocolObject<dyn objc2_app_kit::NSDraggingInfo>,
        ) -> objc2_app_kit::NSDragOperation {
            crate::features::themes::drag_entered(info)
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(
            &self,
            info: &objc2::runtime::ProtocolObject<dyn objc2_app_kit::NSDraggingInfo>,
        ) -> bool {
            crate::features::themes::perform_drop(MainThreadMarker::from(self), info)
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, notification: &NSNotification) {
            let window = notification.object();
            let key = super::windows().into_iter().find(|b| {
                window.as_deref().is_some_and(|w| std::ptr::eq(w, &*b.window as &AnyObject))
            });
            if let Some(b) = key {
                b.send_window_event(crate::features::WindowEvent::BecameKey);
            }
        }

        #[unsafe(method(goBack:))]
        fn go_back(&self, _sender: Option<&AnyObject>) {
            let Some(b) = browser() else { return };
            if crate::features::pdf::back(&b) {
                return;
            }
            let Some(page) = b.shown_page() else { return };
            // SAFETY: property getter on the main thread.
            if unsafe { page.web_view().canGoBack() } {
                page.go_back();
            } else if let Some(id) = b.shown() {
                // A link-opened tab with no history closes back to its opener.
                b.controller.borrow_mut().back_without_history(id);
            }
        }

        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            if browser().is_some_and(|b| crate::features::pdf::forward(&b)) {
                return;
            }
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                page.go_forward();
            }
        }

        #[unsafe(method(reload:))]
        fn reload(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.reload_or_stop();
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

        /// Cmd-L: the toolbar's address field (the user's decision; the field stays typeable).
        #[unsafe(method(focusAddress:))]
        fn focus_address(&self, _sender: Option<&AnyObject>) {
            crate::features::command_bar::focus_toolbar_field();
        }

        /// Cmd-T: the command bar for a new tab.
        #[unsafe(method(newTab:))]
        fn new_tab(&self, _sender: Option<&AnyObject>) {
            if browser().is_some_and(|b| crate::features::new_tab_intent(b.context())) {
                return;
            }
            crate::features::command_bar::open_bar();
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
                crate::features::shell::recent::reopen_last(&b);
                b.hide_toast();
            }
        }

        /// The closed-tabs toast's Undo: brings back every tab of the close it names.
        #[unsafe(method(undoClosed:))]
        fn undo_closed(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                for _ in 0..crate::features::spaces::bulk::take_burst(&b) {
                    crate::features::shell::recent::reopen_last(&b);
                }
                b.hide_toast();
            }
        }

        /// The "Already open" toast's Switch.
        #[unsafe(method(switchToDuplicate:))]
        fn switch_to_duplicate(&self, _sender: Option<&AnyObject>) {
            if let (Some(b), Some(tab)) = (browser(), crate::features::toasts::take_switch()) {
                let _ = b.controller.borrow_mut().select(tab);
                b.hide_toast();
            }
        }

        /// A "Recently closed" menu item: its tag is its place in the list.
        #[unsafe(method(reopenRecent:))]
        fn reopen_recent(&self, sender: Option<&AnyObject>) {
            let tag = sender
                .and_then(|s| s.downcast_ref::<NSMenuItem>())
                .map(|i| i.tag());
            if let (Some(b), Some(tag)) = (browser(), tag) {
                let list = crate::features::shell::recent::recent(&b);
                if let Some(r) = usize::try_from(tag).ok().and_then(|i| list.get(i)) {
                    crate::features::shell::recent::reopen(&b, r);
                }
            }
        }

        /// Cmd-Y: the Library's History (never for a private window, which keeps none).
        #[unsafe(method(showHistory:))]
        fn show_history(&self, _sender: Option<&AnyObject>) {
            if browser().is_some_and(|b| !b.controller.borrow().is_private()) {
                crate::features::library::open(Some(onyx_core::library::LibraryTab::History));
            }
        }

        #[unsafe(method(mergeWindows:))]
        fn merge_windows(&self, _sender: Option<&AnyObject>) {
            let Some(b) = browser() else { return };
            if crate::features::shell::recent::can_merge(&b) {
                crate::features::shell::recent::merge_all(&b);
            } else {
                b.toast("There are no other windows to merge.");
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
        fn toggle_sidebar(&self, _sender: Option<&AnyObject>) {
            // The sidebar is a plain split item (no material), so collapse it by hand.
            if let Some(b) = browser() {
                b.side.animator().setCollapsed(!b.side.isCollapsed());
                b.update_insets();
            }
        }

        /// "Export doc as" items are on only while a doc is shown; everything else always.
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            let docs_export = item
                .representedObject()
                .and_then(|o| o.downcast::<NSString>().ok())
                .is_some_and(|a| a.to_string().starts_with("docs.export."));
            !docs_export || browser().is_some_and(|b| crate::features::docs::doc_shown(&b))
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
