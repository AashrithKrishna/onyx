//! Pages a site opened with `window.open(url, name, "width=…,height=…")`: a small window over
//! the browser window, with the host and a padlock in its title bar, for sign-in and payment
//! pop-ups. The page keeps `window.opener`, so it can talk back and close itself.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSImage, NSImageView, NSLayoutAttribute, NSScreen,
    NSTitlebarAccessoryViewController, NSWindow, NSWindowDelegate, NSWindowOrderingMode,
    NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::{Popup, WebKitPage};
use uuid::Uuid;

use super::Browser;

struct Open {
    id: u64,
    window: Retained<NSWindow>,
    /// The page the window shows; dropping it ends the page.
    _page: Rc<WebKitPage>,
    lock: Retained<NSImageView>,
    _target: Retained<Target>,
}

thread_local! {
    static OPEN: RefCell<Vec<Rc<Open>>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

#[derive(Default)]
struct TargetIvars {
    id: Cell<u64>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPopupTarget"]
    #[ivars = TargetIvars]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    // SAFETY: the method signature matches NSWindowDelegate.
    unsafe impl NSWindowDelegate for Target {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _n: &NSNotification) {
            let id = self.ivars().id.get();
            // After AppKit is done with the window: the page goes with it.
            crate::later(0, move || {
                OPEN.with(|o| o.borrow_mut().retain(|p| p.id != id));
            });
        }
    }
);

/// Where a `size` window goes: centred on `parent`, kept inside `screen`.
fn frame_over(parent: NSRect, screen: NSRect, size: (f64, f64)) -> NSRect {
    let w = size.0.min(screen.size.width);
    let h = size.1.min(screen.size.height);
    let x = (parent.origin.x + (parent.size.width - w) / 2.0)
        .clamp(screen.origin.x, screen.origin.x + screen.size.width - w);
    let y = (parent.origin.y + (parent.size.height - h) / 2.0)
        .clamp(screen.origin.y, screen.origin.y + screen.size.height - h);
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// Shows `popup` as a window over browser window `b`. Its own links and pop-ups go to `opener`.
pub(crate) fn open(b: &Browser, opener: Uuid, popup: Popup) {
    let mtm = b.window.mtm();
    let Some(size) = popup.size else { return };
    let page = popup.page;
    let id = NEXT.with(|n| n.replace(n.get() + 1));
    let screen = b
        .window
        .screen()
        .map(|s| s.visibleFrame())
        .or_else(|| {
            NSScreen::screens(mtm)
                .iter()
                .next()
                .map(|s| s.visibleFrame())
        })
        .unwrap_or(NSRect::new(NSPoint::ZERO, NSSize::new(1440.0, 900.0)));
    let frame = frame_over(b.window.frame(), screen, size);
    // SAFETY: NSWindow's designated initialiser on the main thread.
    let window: Retained<NSWindow> = unsafe {
        msg_send![
            NSWindow::alloc(mtm),
            initWithContentRect: NSRect::new(NSPoint::ZERO, frame.size),
            styleMask: NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Resizable
                | NSWindowStyleMask::Miniaturizable,
            backing: NSBackingStoreType::Buffered,
            defer: true,
        ]
    };
    // SAFETY: the registry keeps the window; AppKit must not release it on close.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setFrameOrigin(frame.origin);
    window.setTitle(ns_string!(""));

    let lock = NSImageView::new(mtm);
    lock.setImage(
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("lock.fill"),
            Some(ns_string!("Secure connection")),
        )
        .as_deref(),
    );
    lock.setFrameSize(NSSize::new(22.0, 22.0));
    lock.setHidden(true);
    let accessory = NSTitlebarAccessoryViewController::new(mtm);
    accessory.setView(&lock);
    accessory.setLayoutAttribute(NSLayoutAttribute::Left);
    window.addTitlebarAccessoryViewController(&accessory);

    let target = Target::alloc(mtm).set_ivars(TargetIvars { id: Cell::new(id) });
    // SAFETY: NSObject's designated initialiser.
    let target: Retained<Target> = unsafe { msg_send![super(target), init] };
    window.setDelegate(Some(ProtocolObject::from_ref(&*target)));

    let view = page.ns_view();
    view.setFrame(NSRect::new(NSPoint::ZERO, frame.size));
    window.setContentView(Some(&view));

    let me = b.id;
    page.set_event_sink(Box::new(move |event| on_event(id, me, opener, event)));
    OPEN.with(|o| {
        o.borrow_mut().push(Rc::new(Open {
            id,
            window: window.clone(),
            _page: page,
            lock,
            _target: target,
        }))
    });
    // SAFETY: both are live windows on the main thread; the child belongs to the registry.
    unsafe {
        b.window
            .addChildWindow_ordered(&window, NSWindowOrderingMode::Above)
    };
    window.makeKeyAndOrderFront(None);
}

fn on_event(id: u64, browser: u64, opener: Uuid, event: PageEvent) {
    let Some(open) = OPEN.with(|o| o.borrow().iter().find(|p| p.id == id).cloned()) else {
        return;
    };
    match event {
        PageEvent::UrlChanged(url) => {
            open.window
                .setTitle(&NSString::from_str(url.host_str().unwrap_or("")));
            open.lock.setHidden(url.scheme() != "https");
        }
        PageEvent::CloseRequested => open.window.close(),
        // Links and pop-ups from a pop-up open beside the page that opened it.
        PageEvent::OpenRequested { .. }
        | PageEvent::OpenExternal { .. }
        | PageEvent::PopupOpened { .. } => {
            if let Some(b) = crate::features::window::find(browser) {
                b.handle(opener, event);
            }
        }
        _ => {}
    }
}

/// The popup windows open now with their pages (for the self-test).
pub(crate) fn windows() -> Vec<(Retained<NSWindow>, Rc<WebKitPage>)> {
    OPEN.with(|o| {
        o.borrow()
            .iter()
            .map(|p| (p.window.clone(), p._page.clone()))
            .collect()
    })
}
