//! The Little window: a small floating browser panel. It is not a tab and not a `Browser`:
//! no tree item, no sleeper, nothing saved. Its page is made the normal way (the web view
//! gets the profile's data store, and every feature's `configure_page` and `page_created`
//! run), in the store of the last regular window's space.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSBackingStoreType, NSEvent, NSEventModifierFlags,
    NSFloatingWindowLevel, NSPanel, NSScreen, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSNotification, NSPoint, NSRect, NSSize, ns_string};
use onyx_browser::little::PreviousApp;
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::{StoreChoice, WebKitPage};
use url::Url;
use uuid::Uuid;

use super::bar::{self, Bar};
use super::promote::PromoteTarget;
use crate::context::AppContext;
use crate::features::window::{Browser, SyncKind, windows as browser_windows};
use crate::features::{FEATURES, spaces};

/// Titled, closable, resizable, with the content under the title bar, and non-activating: it
/// takes the keyboard without bringing Onyx's other windows forward.
pub fn style_mask() -> NSWindowStyleMask {
    NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView
        | NSWindowStyleMask::NonactivatingPanel
}

/// Over full-screen apps and every Space, or only on the Space the user is in.
pub fn collection_behavior(float_over_fullscreen: bool) -> NSWindowCollectionBehavior {
    if float_over_fullscreen {
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary
    } else {
        NSWindowCollectionBehavior::MoveToActiveSpace
    }
}

fn contains(r: &NSRect, p: NSPoint) -> bool {
    p.x >= r.origin.x
        && p.x < r.origin.x + r.size.width
        && p.y >= r.origin.y
        && p.y < r.origin.y + r.size.height
}

/// A `size` frame centred on the screen holding `pointer` (else the first), shrunk to fit it.
/// `screens` are visible frames; their origins may be negative.
pub fn frame_for(screens: &[NSRect], pointer: NSPoint, size: (f64, f64)) -> NSRect {
    let screen = screens
        .iter()
        .find(|s| contains(s, pointer))
        .or(screens.first())
        .copied()
        .unwrap_or(NSRect::new(NSPoint::ZERO, NSSize::new(size.0, size.1)));
    let w = size.0.min(screen.size.width);
    let h = size.1.min(screen.size.height);
    NSRect::new(
        NSPoint::new(
            screen.origin.x + (screen.size.width - w) / 2.0,
            screen.origin.y + (screen.size.height - h) / 2.0,
        ),
        NSSize::new(w, h),
    )
}

/// One open window as a host candidate.
pub struct Candidate<T> {
    pub id: T,
    pub private: bool,
    pub key: bool,
}

/// The window whose space and profile the Little window uses: the key regular window, else
/// the newest regular one (`candidates` are oldest first). Never a private window.
pub fn pick_host<T: Copy>(candidates: &[Candidate<T>]) -> Option<T> {
    let regular = || candidates.iter().filter(|c| !c.private);
    regular()
        .find(|c| c.key)
        .or_else(|| regular().last())
        .map(|c| c.id)
}

/// Esc closes the panel only when the page did not use it (a text field, a video, a menu).
pub fn esc_closes(page_declined: bool) -> bool {
    page_declined
}

/// The regular window a Little window borrows its space and profile from.
pub(crate) fn host_browser() -> Option<Rc<Browser>> {
    let all = browser_windows();
    let candidates: Vec<Candidate<usize>> = all
        .iter()
        .enumerate()
        .filter(|(_, b)| b.sync != SyncKind::Private)
        .map(|(i, b)| Candidate {
            id: i,
            private: false,
            key: b.window.isKeyWindow(),
        })
        .collect();
    pick_host(&candidates)
        .and_then(|i| all.get(i).cloned())
        .or_else(crate::features::window::normal)
}

define_class!(
    /// A floating panel that takes the keyboard and answers its own shortcuts, so Cmd-W and
    /// friends never reach the main window's tabs.
    // SAFETY: NSPanel may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSPanel, NSWindow))]
    #[name = "OnyxLittlePanel"]
    pub struct LittlePanel;

    impl LittlePanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            true
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> Bool {
            if self.shortcut(event) {
                return Bool::YES;
            }
            // SAFETY: forwards to NSWindow's implementation with the same argument.
            unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }

        /// Esc, when the page did not take it.
        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            if esc_closes(true) {
                self.close();
            }
        }
    }
);

impl LittlePanel {
    fn shortcut(&self, event: &NSEvent) -> bool {
        let flags = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
        let cmd = NSEventModifierFlags::Command;
        let plain = flags == cmd;
        let shift = flags == (cmd | NSEventModifierFlags::Shift);
        let Some(keys) = event.charactersIgnoringModifiers() else {
            return false;
        };
        let key = keys.to_string().to_lowercase();
        let Some(little) = with_window(self, |l| l) else {
            return false;
        };
        match (plain, shift, key.as_str()) {
            (true, _, "w") => self.close(),
            (true, _, "r") => little.with_page(|p| p.reload()),
            (true, _, "[") => little.with_page(|p| p.go_back()),
            (true, _, "]") => little.with_page(|p| p.go_forward()),
            (true, _, "l") => little.bar.focus_address(),
            (_, true, "p") => super::promote::to_tab(little.id, PromoteTarget::SameWindow),
            _ => return false,
        }
        true
    }
}

#[derive(Default)]
pub struct TargetIvars {
    id: Cell<Option<Uuid>>,
}

define_class!(
    /// The bar's action target and the panel's delegate.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxLittleTarget"]
    #[ivars = TargetIvars]
    pub struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    // SAFETY: the method signature matches NSWindowDelegate.
    unsafe impl NSWindowDelegate for Target {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            if let Some(id) = self.ivars().id.get() {
                finish(id);
            }
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            if let Some(l) = self.little() {
                l.was_key.set(true);
            }
        }
    }

    impl Target {
        #[unsafe(method(goBack:))]
        fn go_back(&self, _sender: Option<&AnyObject>) {
            if let Some(l) = self.little() {
                l.with_page(|p| p.go_back());
            }
        }

        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            if let Some(l) = self.little() {
                l.with_page(|p| p.go_forward());
            }
        }

        #[unsafe(method(reload:))]
        fn reload(&self, _sender: Option<&AnyObject>) {
            if let Some(l) = self.little() {
                l.with_page(|p| p.reload());
            }
        }

        #[unsafe(method(addressEntered:))]
        fn address_entered(&self, _sender: Option<&AnyObject>) {
            if let Some(l) = self.little() {
                l.submit();
            }
        }

        #[unsafe(method(promote:))]
        fn promote(&self, _sender: Option<&AnyObject>) {
            if let Some(id) = self.ivars().id.get() {
                super::promote::to_tab(id, PromoteTarget::SameWindow);
            }
        }

        /// The "Open in…" pop-up: items 1 to n are the other spaces, then "Open in new window".
        #[unsafe(method(openIn:))]
        fn open_in(&self, sender: Option<&AnyObject>) {
            let (Some(l), Some(sender)) = (self.little(), sender) else {
                return;
            };
            // SAFETY: the sender is the bar's NSPopUpButton.
            let picked: isize = unsafe { msg_send![sender, indexOfSelectedItem] };
            let spaces = l.open_in_spaces.borrow().clone();
            let target = match usize::try_from(picked) {
                Ok(0) | Err(_) => return,
                Ok(n) if n <= spaces.len() => PromoteTarget::Space(spaces[n - 1]),
                Ok(_) => PromoteTarget::NewWindow,
            };
            super::promote::to_tab(l.id, target);
        }
    }
);

impl Target {
    fn little(&self) -> Option<Rc<Little>> {
        let id = self.ivars().id.get()?;
        PANELS.with(|p| p.borrow().iter().find(|l| l.id == id).cloned())
    }
}

/// One open Little window.
pub struct Little {
    pub id: Uuid,
    pub panel: Retained<LittlePanel>,
    pub bar: Bar,
    _target: Retained<Target>,
    page: RefCell<Option<Rc<WebKitPage>>>,
    /// The regular window whose space and profile this one borrowed, and that space.
    pub host: u64,
    pub source_space: Uuid,
    /// The app that was in front when this opened (set by the hotkey and link paths).
    pub previous: RefCell<Option<PreviousApp>>,
    /// Promoted to a tab: closing must not return focus.
    pub promoted: Cell<bool>,
    pub was_key: Cell<bool>,
    /// The spaces "Open in…" offers, in menu order.
    pub open_in_spaces: RefCell<Vec<Uuid>>,
    title: RefCell<String>,
}

thread_local! {
    static PANELS: RefCell<Vec<Rc<Little>>> = const { RefCell::new(Vec::new()) };
}

fn with_window<R>(panel: &LittlePanel, f: impl FnOnce(Rc<Little>) -> R) -> Option<R> {
    PANELS.with(|p| {
        p.borrow()
            .iter()
            .find(|l| std::ptr::eq(&*l.panel, panel))
            .cloned()
    })
    .map(f)
}

impl Little {
    pub fn with_page(&self, f: impl FnOnce(&WebKitPage)) {
        if let Some(p) = self.page.borrow().as_ref() {
            f(p);
        }
    }

    /// The live page, for promoting it to a tab.
    pub fn page(&self) -> Option<Rc<WebKitPage>> {
        self.page.borrow().clone()
    }

    /// Takes the page out (promote): the panel keeps no page and destroys nothing.
    pub fn take_page(&self) -> Option<Rc<WebKitPage>> {
        self.page.borrow_mut().take()
    }

    /// The address the page is at.
    pub fn url(&self) -> Option<Url> {
        self.page.borrow().as_ref().and_then(|p| p.current_url())
    }

    pub fn title(&self) -> String {
        self.title.borrow().clone()
    }

    fn submit(&self) {
        let text = self.bar.field.stringValue().to_string();
        use onyx_core::url_input::Navigation;
        match crate::features::window::interpret_typed(&text) {
            Navigation::Go(u) | Navigation::Search(u) => {
                self.with_page(|p| p.load(&u));
                if let Some(page) = self.page() {
                    self.panel.makeFirstResponder(Some(&page.ns_view()));
                }
            }
            Navigation::Refused(r) => eprintln!("onyx: little window refused {text:?}: {r:?}"),
        }
    }

    fn on_event(&self, event: PageEvent) {
        match event {
            PageEvent::UrlChanged(u) => self.bar.set_address(u.as_str()),
            PageEvent::TitleChanged(t) => *self.title.borrow_mut() = t,
            PageEvent::CanGoBackChanged(b) => self.bar.back.setEnabled(b),
            PageEvent::CanGoForwardChanged(b) => self.bar.forward.setEnabled(b),
            // Links that ask for a new window open in this one; only web addresses.
            PageEvent::OpenRequested { url } if matches!(url.scheme(), "http" | "https") => {
                self.with_page(|p| p.load(&url));
            }
            PageEvent::OpenExternal { url, clicked } => {
                if let Some(mtm) = objc2::MainThreadMarker::new() {
                    crate::features::page_area::external::open(mtm, &url, clicked);
                }
            }
            _ => {}
        }
    }
}

/// The ids of the open Little windows, oldest first.
pub fn windows_open() -> Vec<Uuid> {
    PANELS.with(|p| p.borrow().iter().map(|l| l.id).collect())
}

pub fn get(id: Uuid) -> Option<Rc<Little>> {
    PANELS.with(|p| p.borrow().iter().find(|l| l.id == id).cloned())
}

/// The Little window that is key now, if any.
pub fn key_window() -> Option<Rc<Little>> {
    PANELS.with(|p| p.borrow().iter().find(|l| l.panel.isKeyWindow()).cloned())
}

/// Opens a Little window, blank with the address field focused when `url` is `None`. `None`
/// back if there is no regular window to borrow a profile from.
pub fn open(cx: &AppContext, url: Option<Url>) -> Option<Uuid> {
    let mtm = cx.mtm;
    // Before anything is shown: who was in front.
    let previous = super::focus::capture();
    let host = host_browser()?;
    let (space, store) = {
        let c = host.controller.borrow();
        let space = c.current_space();
        (space, c.tree().store_of(space).unwrap_or(space))
    };
    let (width, height) = super::size(cx);
    let float = super::float_over_fullscreen(cx);
    let id = Uuid::new_v4();

    let target = Target::alloc(mtm).set_ivars(TargetIvars {
        id: Cell::new(Some(id)),
    });
    // SAFETY: NSObject's designated initialiser.
    let target: Retained<Target> = unsafe { msg_send![super(target), init] };
    let as_any: &AnyObject = &target;

    let screens: Vec<NSRect> = NSScreen::screens(mtm)
        .iter()
        .map(|s| s.visibleFrame())
        .collect();
    let frame = frame_for(&screens, NSEvent::mouseLocation(), (width, height));
    // SAFETY: NSPanel's initialiser on the main thread.
    let panel: Retained<LittlePanel> = unsafe {
        msg_send![
            LittlePanel::alloc(mtm),
            initWithContentRect: frame,
            styleMask: style_mask(),
            backing: NSBackingStoreType::Buffered,
            defer: true,
        ]
    };
    // SAFETY: the registry keeps the panel; AppKit must not release it on close.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setTitle(ns_string!("Little window"));
    panel.setAccessibilityLabel(Some(ns_string!("Little window")));
    panel.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    panel.setTitlebarAppearsTransparent(true);
    panel.setFloatingPanel(true);
    panel.setLevel(NSFloatingWindowLevel);
    panel.setCollectionBehavior(collection_behavior(float));
    panel.setHidesOnDeactivate(false);
    // Reduce Motion: it appears at once, with no fade or scale.
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setDelegate(Some(ProtocolObject::from_ref(&*target)));

    let bar = Bar::new(mtm, as_any);
    let spaces_list = {
        let c = host.controller.borrow();
        let all: Vec<(Uuid, String)> = c
            .tree()
            .ordered_spaces()
            .iter()
            .map(|s| (s.id, s.name.clone()))
            .collect();
        super::promote::other_spaces(&all, space)
    };
    bar.set_open_in(&spaces_list);

    let content = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::ZERO, frame.size),
    );
    panel.setContentView(Some(&content));
    // The title bar area and the bar sit on the window's own background, drawn by a view (not
    // left to the window), so no unpainted strip shows above the address field.
    let backing = objc2_app_kit::NSBox::new(mtm);
    backing.setBoxType(objc2_app_kit::NSBoxType::Custom);
    backing.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    backing.setBorderWidth(0.0);
    backing.setCornerRadius(0.0);
    backing.setFillColor(&objc2_app_kit::NSColor::windowBackgroundColor());
    backing.setFrame(NSRect::new(NSPoint::ZERO, frame.size));
    backing.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview(&backing);
    // Under the title bar, as tall as this macOS makes it (the window buttons sit in it).
    let top = (frame.size.height - panel.contentLayoutRect().size.height).max(30.0);
    let bar_frame = NSRect::new(
        NSPoint::new(0.0, frame.size.height - top - bar::HEIGHT),
        NSSize::new(frame.size.width, bar::HEIGHT),
    );
    bar.view.setFrame(bar_frame);
    bar.view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
    );
    content.addSubview(&bar.view);

    // The normal creation path: the profile's store, then every feature's hooks.
    let store = spaces::data_stores().get(&StoreChoice::Profile(store));
    let page = Rc::new(WebKitPage::with_store_configured(mtm, &store, |config| {
        for f in FEATURES {
            f.configure_page(&host, id, config);
        }
    }));
    page.set_event_sink(Box::new(move |event| {
        if let Some(l) = get(id) {
            l.on_event(event);
        }
    }));
    for f in FEATURES.iter().filter(|f| !crate::features::passwords::skip_in_overlay(**f)) {
        f.page_created(&host.cx, id, &page);
    }
    let view = page.ns_view();
    view.setFrame(NSRect::new(
        NSPoint::ZERO,
        NSSize::new(
            frame.size.width,
            frame.size.height - top - bar::HEIGHT,
        ),
    ));
    view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview(&view);

    let little = Rc::new(Little {
        id,
        panel: panel.clone(),
        bar,
        _target: target,
        page: RefCell::new(Some(page.clone())),
        host: host.id,
        source_space: space,
        previous: RefCell::new(previous),
        promoted: Cell::new(false),
        was_key: Cell::new(false),
        open_in_spaces: RefCell::new(spaces_list.iter().map(|(id, _)| *id).collect()),
        title: RefCell::new(String::new()),
    });
    little.bar.promote.setEnabled(true);
    little.bar.open_in.setEnabled(true);
    PANELS.with(|p| p.borrow_mut().push(little.clone()));
    super::on_opened(&little);
    if let Some(u) = &url {
        little.bar.set_address(u.as_str());
        page.load(u);
    }
    // Never `NSApp.activate`: the panel is non-activating and Onyx's windows stay where they are.
    panel.makeKeyAndOrderFront(None);
    if url.is_none() {
        little.bar.focus_address();
    }
    Some(id)
}

/// Closes a Little window and destroys its page.
#[allow(dead_code, reason = "the plan's public interface; the panel closes itself today")]
pub fn close(_cx: &AppContext, id: Uuid) {
    if let Some(l) = get(id) {
        l.panel.close();
    }
}

#[allow(dead_code, reason = "the plan's public interface")]
pub fn windows(_cx: &AppContext) -> Vec<Uuid> {
    windows_open()
}

/// The window is closing: it leaves the list, its page goes (unless it was promoted), and the
/// previous app gets focus back when the rules say so.
fn finish(id: Uuid) {
    let key_at_close = get(id).is_some_and(|l| l.panel.isKeyWindow());
    let Some(l) = PANELS.with(|p| {
        let mut p = p.borrow_mut();
        let at = p.iter().position(|l| l.id == id)?;
        Some(p.remove(at))
    }) else {
        return;
    };
    if let Some(page) = l.take_page() {
        page.ns_view().removeFromSuperview();
    }
    super::on_closed(&l, key_at_close);
}

/// Whether any Onyx browser window (not a Little window) is key.
pub fn another_onyx_window_key() -> bool {
    browser_windows().iter().any(|b| b.window.isKeyWindow())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_style_mask_is_nonactivating_titled() {
        let m = style_mask();
        assert!(m.contains(NSWindowStyleMask::NonactivatingPanel));
        assert!(m.contains(NSWindowStyleMask::Titled));
        assert!(m.contains(NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable));
    }

    #[test]
    fn collection_behavior_follows_setting() {
        let on = collection_behavior(true);
        assert!(on.contains(NSWindowCollectionBehavior::FullScreenAuxiliary));
        assert!(on.contains(NSWindowCollectionBehavior::CanJoinAllSpaces));
        assert_eq!(
            collection_behavior(false),
            NSWindowCollectionBehavior::MoveToActiveSpace
        );
    }

    fn r(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    #[test]
    fn frame_centres_on_pointer_screen_and_clamps() {
        let screens = [r(0.0, 0.0, 1440.0, 900.0), r(-1920.0, 100.0, 1920.0, 1080.0)];
        // Pointer on the second screen (negative origin).
        let f = frame_for(&screens, NSPoint::new(-500.0, 500.0), (860.0, 620.0));
        assert_eq!(f.origin.x, -1920.0 + (1920.0 - 860.0) / 2.0);
        assert_eq!(f.origin.y, 100.0 + (1080.0 - 620.0) / 2.0);
        // Pointer outside every screen: the first.
        let f = frame_for(&screens, NSPoint::new(9999.0, 0.0), (860.0, 620.0));
        assert_eq!(f.origin.x, 290.0);
        // Larger than the screen: shrunk to it.
        let f = frame_for(&screens[..1], NSPoint::new(1.0, 1.0), (3000.0, 2000.0));
        assert_eq!((f.size.width, f.size.height), (1440.0, 900.0));
        assert_eq!((f.origin.x, f.origin.y), (0.0, 0.0));
    }

    #[test]
    fn store_choice_skips_private_windows() {
        let c = |id: u8, private: bool, key: bool| Candidate { id, private, key };
        // A private window is key; the regular one behind it is chosen.
        assert_eq!(pick_host(&[c(1, false, false), c(2, true, true)]), Some(1));
        // The key regular window wins over a newer one.
        assert_eq!(pick_host(&[c(1, false, true), c(2, false, false)]), Some(1));
        // No key window: the newest regular one.
        assert_eq!(pick_host(&[c(1, false, false), c(2, false, false)]), Some(2));
        assert_eq!(pick_host(&[c(1, true, true)]), None);
        assert_eq!(pick_host::<u8>(&[]), None);
    }

    #[test]
    fn esc_closes_only_when_page_declines() {
        assert!(esc_closes(true));
        assert!(!esc_closes(false));
    }
}
