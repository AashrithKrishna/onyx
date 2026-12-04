//! Onyx's tabs and windows as WebKit's extension tabs and windows, so `chrome.tabs` and
//! `sender.tab` work. One window object per (browser window, controller): a normal window shows
//! tabs from several profiles, and each profile's controller sees only its own tabs.

use std::cell::RefCell;
use std::collections::HashMap;

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::NSRect as CGRect;
use objc2_foundation::{NSArray, NSError, NSString, NSUInteger, NSURL};
use objc2_web_kit::{
    WKWebExtensionContext, WKWebExtensionController, WKWebExtensionTab,
    WKWebExtensionTabChangedProperties, WKWebExtensionWindow, WKWebExtensionWindowState,
    WKWebExtensionWindowType, WKWebView,
};
use uuid::Uuid;

use crate::features::window::{Browser, WindowKind, find, windows};

pub struct TabIvars {
    window: u64,
    tab: Uuid,
    controller: Retained<WKWebExtensionController>,
}

pub struct WindowIvars {
    window: u64,
    controller: Retained<WKWebExtensionController>,
}

type TabKey = (u64, Uuid);

thread_local! {
    static TABS: RefCell<HashMap<TabKey, Retained<ExtTab>>> = RefCell::default();
    static WINDOWS: RefCell<HashMap<(u64, usize), Retained<ExtWindow>>> = RefCell::default();
}

fn same(a: &WKWebExtensionController, b: &WKWebExtensionController) -> bool {
    std::ptr::eq(a, b)
}

fn web_view(window: u64, tab: Uuid) -> Option<Retained<WKWebView>> {
    let b = find(window)?;
    let page = b.pages.borrow().get(tab)?;
    Some(page.web_view().retain())
}

use objc2::Message;

/// The tabs of `window` that run in `controller`, in tree order where known.
fn tabs_of(window: u64, controller: &WKWebExtensionController) -> Vec<Retained<ExtTab>> {
    TABS.with(|t| {
        let mut list: Vec<_> = t
            .borrow()
            .iter()
            .filter(|((w, _), tab)| *w == window && same(&tab.ivars().controller, controller))
            .map(|(_, tab)| tab.clone())
            .collect();
        list.sort_by_key(|t| t.ivars().tab);
        list
    })
}

fn window_object(window: u64, controller: &Retained<WKWebExtensionController>) -> Retained<ExtWindow> {
    let key = (window, Retained::as_ptr(controller) as usize);
    WINDOWS.with(|w| {
        w.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let mtm = MainThreadMarker::new().expect("main thread");
                ExtWindow::new(mtm, window, controller.clone())
            })
            .clone()
    })
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxExtensionTab"]
    #[ivars = TabIvars]
    pub struct ExtTab;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for ExtTab {}

    // SAFETY: the method signatures match WKWebExtensionTab.
    unsafe impl WKWebExtensionTab for ExtTab {
        #[unsafe(method_id(windowForWebExtensionContext:))]
        fn window_for(&self, _c: &WKWebExtensionContext) -> Option<Retained<ProtocolObject<dyn WKWebExtensionWindow>>> {
            let i = self.ivars();
            find(i.window).map(|_| ProtocolObject::from_retained(window_object(i.window, &i.controller)))
        }

        #[unsafe(method(indexInWindowForWebExtensionContext:))]
        fn index_in_window(&self, _c: &WKWebExtensionContext) -> NSUInteger {
            let i = self.ivars();
            tabs_of(i.window, &i.controller).iter().position(|t| t.ivars().tab == i.tab).unwrap_or(0)
        }

        #[unsafe(method_id(webViewForWebExtensionContext:))]
        fn web_view_for(&self, _c: &WKWebExtensionContext) -> Option<Retained<WKWebView>> {
            web_view(self.ivars().window, self.ivars().tab)
        }

        #[unsafe(method_id(titleForWebExtensionContext:))]
        fn title_for(&self, _c: &WKWebExtensionContext) -> Option<Retained<NSString>> {
            // SAFETY: getter on the main thread.
            web_view(self.ivars().window, self.ivars().tab).and_then(|v| unsafe { v.title() })
        }

        #[unsafe(method_id(urlForWebExtensionContext:))]
        fn url_for(&self, _c: &WKWebExtensionContext) -> Option<Retained<NSURL>> {
            // SAFETY: getter on the main thread.
            web_view(self.ivars().window, self.ivars().tab).and_then(|v| unsafe { v.URL() })
        }

        #[unsafe(method(isSelectedForWebExtensionContext:))]
        fn is_selected(&self, _c: &WKWebExtensionContext) -> bool {
            find(self.ivars().window).is_some_and(|b| b.shown() == Some(self.ivars().tab))
        }

        #[unsafe(method(isLoadingCompleteForWebExtensionContext:))]
        fn is_loaded(&self, _c: &WKWebExtensionContext) -> bool {
            // SAFETY: getter on the main thread.
            web_view(self.ivars().window, self.ivars().tab).is_some_and(|v| unsafe { !v.isLoading() })
        }

        #[unsafe(method(activateForWebExtensionContext:completionHandler:))]
        fn activate(&self, _c: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            if let Some(b) = find(self.ivars().window) {
                let _ = b.controller.borrow_mut().select(self.ivars().tab);
            }
            done.call((std::ptr::null_mut(),));
        }
    }
);

impl ExtTab {
    fn new(mtm: MainThreadMarker, window: u64, tab: Uuid, controller: Retained<WKWebExtensionController>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TabIvars { window, tab, controller });
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxExtensionWindow"]
    #[ivars = WindowIvars]
    pub struct ExtWindow;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for ExtWindow {}

    // SAFETY: the method signatures match WKWebExtensionWindow.
    unsafe impl WKWebExtensionWindow for ExtWindow {
        #[unsafe(method_id(tabsForWebExtensionContext:))]
        fn tabs_for(&self, _c: &WKWebExtensionContext) -> Retained<NSArray<ProtocolObject<dyn WKWebExtensionTab>>> {
            let tabs: Vec<_> = tabs_of(self.ivars().window, &self.ivars().controller)
                .into_iter()
                .map(ProtocolObject::from_retained)
                .collect();
            NSArray::from_retained_slice(&tabs)
        }

        #[unsafe(method_id(activeTabForWebExtensionContext:))]
        fn active_tab(&self, _c: &WKWebExtensionContext) -> Option<Retained<ProtocolObject<dyn WKWebExtensionTab>>> {
            let i = self.ivars();
            shown_tab(i.window)
                .filter(|tab| same(&tab.ivars().controller, &i.controller))
                .map(ProtocolObject::from_retained)
        }

        #[unsafe(method(windowTypeForWebExtensionContext:))]
        fn window_type(&self, _c: &WKWebExtensionContext) -> WKWebExtensionWindowType {
            WKWebExtensionWindowType::Normal
        }

        #[unsafe(method(windowStateForWebExtensionContext:))]
        fn window_state(&self, _c: &WKWebExtensionContext) -> WKWebExtensionWindowState {
            WKWebExtensionWindowState::Normal
        }

        #[unsafe(method(isPrivateForWebExtensionContext:))]
        fn is_private(&self, _c: &WKWebExtensionContext) -> bool {
            find(self.ivars().window).is_some_and(|b| matches!(b.kind, WindowKind::Private(_)))
        }

        #[unsafe(method(frameForWebExtensionContext:))]
        fn frame(&self, _c: &WKWebExtensionContext) -> CGRect {
            find(self.ivars().window).map_or(CGRect::ZERO, |b| b.window.frame())
        }
    }
);

impl ExtWindow {
    fn new(mtm: MainThreadMarker, window: u64, controller: Retained<WKWebExtensionController>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(WindowIvars { window, controller });
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }
}

/// The tab object for window `window`'s shown tab, if it runs extensions.
fn shown_tab(window: u64) -> Option<Retained<ExtTab>> {
    let shown = find(window)?.shown()?;
    TABS.with(|t| t.borrow().get(&(window, shown)).cloned())
}

/// Tab `tab` of `b` now runs in `controller` (its page was just made). Tells the controller
/// once the web view exists.
pub fn opened(b: &Browser, tab: Uuid, controller: &Retained<WKWebExtensionController>) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let key = (b.id, tab);
    let old = TABS.with(|t| t.borrow_mut().remove(&key));
    if let Some(old) = old {
        // SAFETY: main-thread notification about a tab object we made.
        unsafe { old.ivars().controller.didCloseTab_windowIsClosing(ProtocolObject::from_ref(&*old), false) };
    }
    let fresh = ExtTab::new(mtm, b.id, tab, controller.clone());
    let ptr = Retained::as_ptr(&fresh) as usize;
    TABS.with(|t| t.borrow_mut().insert(key, fresh));
    // The web view is made right after the configuration hook returns.
    dispatch2::DispatchQueue::main().exec_async(move || {
        let current = TABS.with(|t| t.borrow().get(&key).cloned());
        if let Some(tab) = current.filter(|t| Retained::as_ptr(t) as usize == ptr) {
            // SAFETY: main-thread notification about a tab object we made.
            unsafe { tab.ivars().controller.didOpenTab(ProtocolObject::from_ref(&*tab)) };
            activated(key.0);
        }
    });
}

/// Window `window`'s shown tab changed.
pub fn activated(window: u64) {
    let Some(tab) = shown_tab(window) else { return };
    // SAFETY: main-thread notification about a tab object we made.
    unsafe {
        tab.ivars()
            .controller
            .didActivateTab_previousActiveTab(ProtocolObject::from_ref(&*tab), None)
    };
}

/// Tab `tab`'s URL, title or loading state changed.
pub fn changed(tab: Uuid, properties: WKWebExtensionTabChangedProperties) {
    let found: Vec<_> = TABS.with(|t| t.borrow().iter().filter(|((_, id), _)| *id == tab).map(|(_, x)| x.clone()).collect());
    for t in found {
        // SAFETY: main-thread notification about a tab object we made.
        unsafe { t.ivars().controller.didChangeTabProperties_forTab(properties, ProtocolObject::from_ref(&*t)) };
    }
}

/// Forgets tabs whose page is gone (closed, slept or discarded) and windows that closed.
pub fn prune() {
    let gone: Vec<(TabKey, Retained<ExtTab>)> = TABS.with(|t| {
        t.borrow()
            .iter()
            .filter(|((w, id), _)| web_view(*w, *id).is_none())
            .map(|(k, v)| (*k, v.clone()))
            .collect()
    });
    for (key, tab) in gone {
        TABS.with(|t| t.borrow_mut().remove(&key));
        let closing = find(key.0).is_none();
        // SAFETY: main-thread notification about a tab object we made.
        unsafe { tab.ivars().controller.didCloseTab_windowIsClosing(ProtocolObject::from_ref(&*tab), closing) };
    }
    WINDOWS.with(|w| w.borrow_mut().retain(|(id, _), _| find(*id).is_some()));
}

/// The windows `controller`'s extensions see, front window first.
pub fn windows_for(controller: &WKWebExtensionController) -> Vec<Retained<ProtocolObject<dyn WKWebExtensionWindow>>> {
    let front = crate::features::window::browser().map(|b| b.id);
    let mut list: Vec<_> = windows().into_iter().map(|b| b.id).collect();
    list.sort_by_key(|id| Some(*id) != front);
    let owned = controller.retain();
    list.into_iter()
        .filter(|id| !tabs_of(*id, controller).is_empty())
        .map(|id| ProtocolObject::from_retained(window_object(id, &owned)))
        .collect()
}

/// The extension tab object for the front window's shown tab, if it runs extensions.
pub fn front_tab() -> Option<Retained<ExtTab>> {
    shown_tab(crate::features::window::browser()?.id)
}

impl ExtTab {
    pub fn controller(&self) -> &WKWebExtensionController {
        &self.ivars().controller
    }
}
