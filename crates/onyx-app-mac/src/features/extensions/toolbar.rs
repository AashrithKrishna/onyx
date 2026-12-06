//! The extension buttons in the window's top row, and their popups.
//!
//! One button per loaded extension; clicking it runs the extension's action for the shown tab.
//! A popup opens in a transient popover under the button: it closes on an outside click or
//! Escape, like Chrome's.
// shortcut: Nook's borderless child window (ExtensionPopupWindow) is replaced by NSPopover,
// which already anchors, closes on outside clicks and Escape; revisit if a popup needs to
// resize itself after opening.

use std::cell::RefCell;

use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility,
    NSButton, NSImage, NSMenu, NSMenuItem, NSPopover, NSPopoverBehavior, NSPopoverDelegate, NSStackView, NSStackViewGravity,
    NSUserInterfaceItemIdentification, NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};

use objc2_foundation::{NSNotification, NSPoint, NSRectEdge, NSSize, NSString};
use objc2_web_kit::WKWebExtensionAction;

use super::{controller_for_window, existing, install, runs_extensions, tabs};
use crate::context::AppContext;

const POPUP_SIZE: NSSize = NSSize::new(380.0, 600.0);

thread_local! {
    static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) };
    static STACKS: RefCell<Vec<Weak<NSStackView>>> = const { RefCell::new(Vec::new()) };
    /// The button last clicked, where its popup anchors.
    static ANCHOR: RefCell<Option<Weak<NSButton>>> = const { RefCell::new(None) };
    /// The open popup's action, to close it with the popover.
    static OPEN: RefCell<Option<(Retained<NSPopover>, Retained<WKWebExtensionAction>)>> =
        const { RefCell::new(None) };
}

define_class!(
    /// Target of the extension buttons and the popups' popover delegate.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxExtensionToolbarTarget"]
    pub struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    // SAFETY: the method signature matches NSPopoverDelegate.
    unsafe impl NSPopoverDelegate for Target {
        #[unsafe(method(popoverDidClose:))]
        fn popover_did_close(&self, _n: &NSNotification) {
            if let Some((_, action)) = OPEN.with(|o| o.borrow_mut().take()) {
                // SAFETY: main-thread call on a live action.
                unsafe { action.closePopup() };
            }
        }
    }

    impl Target {
        #[unsafe(method(extensionClicked:))]
        fn extension_clicked(&self, sender: Option<&AnyObject>) {
            let Some(button) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            let Some(id) = button.identifier().map(|i| i.to_string()) else { return };
            ANCHOR.with(|a| *a.borrow_mut() = Some(Weak::from(button)));
            perform(&id);
        }

        #[unsafe(method(overflowClicked:))]
        fn overflow_clicked(&self, sender: Option<&AnyObject>) {
            let Some(button) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            ANCHOR.with(|a| *a.borrow_mut() = Some(Weak::from(button)));
            if let Some(menu) = overflow_menu(button.mtm()) {
                menu.popUpMenuPositioningItem_atLocation_inView(
                    None,
                    NSPoint::new(0.0, button.bounds().size.height),
                    Some(button),
                );
            }
        }

        #[unsafe(method(overflowPick:))]
        fn overflow_pick(&self, sender: Option<&AnyObject>) {
            let id = sender
                .and_then(|s| s.downcast_ref::<NSMenuItem>())
                .and_then(|i| i.representedObject())
                .and_then(|o| o.downcast::<NSString>().ok())
                .map(|s| s.to_string());
            if let Some(id) = id {
                perform(&id);
            }
        }

        #[unsafe(method(addToOnyx:))]
        fn add_to_onyx(&self, _sender: Option<&AnyObject>) {
            install::start();
        }
    }
);

pub(super) fn target(mtm: MainThreadMarker) -> Retained<Target> {
    TARGET.with(|t| {
        t.borrow_mut()
            .get_or_insert_with(|| {
                // SAFETY: NSObject's designated initialiser.
                unsafe { msg_send![Target::alloc(mtm), init] }
            })
            .clone()
    })
}

/// Runs extension `id`'s action for the front window's shown tab.
fn perform(id: &str) {
    let (Some(c), Some(b)) = (existing(), crate::features::window::browser()) else { return };
    if !runs_extensions(&b) {
        return;
    }
    let tab = tabs::front_tab();
    let controller = match &tab {
        Some(t) => t.controller().retain(),
        None => match controller_for_window(&b) {
            Some(c) => c,
            None => return,
        },
    };
    if let Some(context) = c.context(&controller, id) {
        // SAFETY: main-thread call on a loaded context, with our own tab object.
        unsafe { context.performActionForTab(tab.as_deref().map(ProtocolObject::from_ref)) };
    }
}

use objc2::Message;

/// This window's row of extension buttons (and the "Add to Onyx" button).
pub(super) fn make(cx: &AppContext) -> Retained<NSView> {
    let stack = NSStackView::new(cx.mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    stack.setSpacing(4.0);
    STACKS.with(|s| s.borrow_mut().push(Weak::from_retained(&stack)));
    fill(cx.mtm, &stack);
    Retained::into_super(stack)
}

/// Rebuilds every window's buttons (an extension loaded or went away).
pub(super) fn refresh() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let stacks: Vec<_> = STACKS.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|w| w.load().is_some());
        s.iter().filter_map(Weak::load).collect()
    });
    for stack in stacks {
        fill(mtm, &stack);
    }
}

fn fill(mtm: MainThreadMarker, stack: &NSStackView) {
    for view in stack.views().iter() {
        stack.removeView(&view);
    }
    let target = target(mtm);
    let controllers = existing();
    for (id, extension) in controllers.as_ref().map(|c| c.extensions()).unwrap_or_default() {
        if controllers.as_ref().is_some_and(|c| c.is_hidden(&id)) {
            continue;
        }
        // SAFETY: getters on the main thread.
        let (name, image) = unsafe {
            let size = NSSize::new(16.0, 16.0);
            (
                extension.displayName().map_or_else(|| id.clone(), |n| n.to_string()),
                extension.actionIconForSize(size).or_else(|| extension.iconForSize(size)),
            )
        };
        // SAFETY: `Target` implements `extensionClicked:` and lives for the app's lifetime.
        let button = unsafe {
            match &image {
                Some(image) => NSButton::buttonWithImage_target_action(
                    image,
                    Some(&target),
                    Some(sel!(extensionClicked:)),
                    mtm,
                ),
                None => NSButton::buttonWithTitle_target_action(
                    &NSString::from_str(&name.chars().take(1).collect::<String>()),
                    Some(&target),
                    Some(sel!(extensionClicked:)),
                    mtm,
                ),
            }
        };
        button.setBordered(false);
        button.setIdentifier(Some(&NSString::from_str(&id)));
        button.setToolTip(Some(&NSString::from_str(&name)));
        button.setAccessibilityLabel(Some(&NSString::from_str(&format!("{name} extension"))));
        stack.addView_inGravity(&button, NSStackViewGravity::Trailing);
    }
    if !hidden_extensions().is_empty() {
        // SAFETY: `Target` implements `overflowClicked:` and lives for the app's lifetime.
        let more = unsafe {
            NSButton::buttonWithImage_target_action(
                &NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &NSString::from_str("ellipsis.circle"),
                    None,
                )
                .expect("SF Symbol exists"),
                Some(&target),
                Some(sel!(overflowClicked:)),
                mtm,
            )
        };
        more.setBordered(false);
        more.setToolTip(Some(&NSString::from_str("Hidden extensions")));
        more.setAccessibilityLabel(Some(&NSString::from_str("Hidden extensions")));
        stack.addView_inGravity(&more, NSStackViewGravity::Trailing);
    }
    stack.addView_inGravity(&install::button(mtm, &target), NSStackViewGravity::Trailing);
}

/// The extensions kept off the toolbar, as (id, name), by name.
pub(crate) fn hidden_extensions() -> Vec<(String, String)> {
    let Some(c) = existing() else { return Vec::new() };
    c.installed()
        .into_iter()
        .filter(|i| i.hidden)
        .map(|i| (i.id, i.name))
        .collect()
}

/// The overflow button's menu: one item per hidden extension; choosing one runs its action
/// like its toolbar button would. `None` when nothing is hidden.
pub(crate) fn overflow_menu(mtm: MainThreadMarker) -> Option<Retained<NSMenu>> {
    let hidden = hidden_extensions();
    if hidden.is_empty() {
        return None;
    }
    let target = target(mtm);
    let menu = NSMenu::new(mtm);
    for (id, name) in hidden {
        // SAFETY: `Target` implements `overflowPick:`; the represented id is read back as an NSString.
        let item = unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(&name),
                Some(sel!(overflowPick:)),
                &NSString::from_str(""),
            );
            item.setTarget(Some(&*target as &AnyObject));
            item.setRepresentedObject(Some(&*NSString::from_str(&id) as &AnyObject));
            item
        };
        menu.addItem(&item);
    }
    Some(menu)
}

/// Shows `action`'s popup under its button (or the front window's extension row).
pub(super) fn present_popup(action: &WKWebExtensionAction) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    // SAFETY: getter on the main thread.
    let Some(web_view) = (unsafe { action.popupWebView() }) else { return false };
    let front = crate::features::window::browser();
    let anchor: Option<Retained<NSView>> = ANCHOR
        .with(|a| a.borrow().as_ref().and_then(Weak::load))
        .filter(|b| b.window().is_some_and(|w| front.as_ref().is_some_and(|f| *w == *f.window)))
        .map(|b| Retained::into_super(Retained::into_super(b)))
        .or_else(|| {
            STACKS.with(|s| {
                s.borrow().iter().filter_map(Weak::load).find(|v| {
                    v.window().is_some_and(|w| front.as_ref().is_some_and(|f| *w == *f.window))
                })
            })
            .map(Retained::into_super)
        });
    let Some(anchor) = anchor else { return false };
    if let Some((popover, _)) = OPEN.with(|o| o.borrow_mut().take()) {
        popover.close();
    }
    let frame = web_view.frame().size;
    let size = if frame.width > 50.0 && frame.height > 50.0 { frame } else { POPUP_SIZE };
    let vc = NSViewController::new(mtm);
    vc.setView(&web_view);
    let popover = NSPopover::new(mtm);
    popover.setBehavior(NSPopoverBehavior::Transient);
    popover.setContentViewController(Some(&vc));
    popover.setContentSize(size);
    popover.setDelegate(Some(ProtocolObject::from_ref(&*target(mtm))));
    OPEN.with(|o| *o.borrow_mut() = Some((popover.clone(), action.retain())));
    popover.showRelativeToRect_ofView_preferredEdge(anchor.bounds(), &anchor, NSRectEdge::MinY);
    true
}
