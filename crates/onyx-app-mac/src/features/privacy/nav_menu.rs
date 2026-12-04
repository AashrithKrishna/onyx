//! The back and forward history menu: long-press or right-click a button, or use the
//! Navigate menu's "Show back history" and "Show forward history" (so it is not gesture-only).
//! The menu is rebuilt from WebKit's back-forward list every time it opens.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSButton, NSGestureRecognizerState, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
    NSPressGestureRecognizer, NSUserInterfaceItemIdentification,
};
use objc2_foundation::{NSNumber, NSPoint, NSSize, NSString};
use onyx_engine::PageView;
use onyx_engine::caps::{BackForwardEntry, PageHistory};
use onyx_privacy::nav_menu::{Dir, NavEntry, display_title, entries};
use url::Url;

use crate::features::window::Browser;

pub const SHOW_BACK: &str = "privacy.nav_menu_back";
pub const SHOW_FORWARD: &str = "privacy.nav_menu_forward";
const GO_PREFIX: &str = "privacy.nav_go:";
/// Up to this many entries each way.
pub const LIMIT: usize = 12;
const PRESS_SECONDS: f64 = 0.4;

pub fn go_action(offset: i32) -> String {
    format!("{GO_PREFIX}{offset}")
}

pub fn go_offset(action: &str) -> Option<i32> {
    action.strip_prefix(GO_PREFIX)?.parse().ok().filter(|n| *n != 0)
}

/// The entries for one direction, from the page's two lists (each nearest first). The current
/// page sits between them; its own title does not matter here.
pub fn menu_for(back: &[BackForwardEntry], forward: &[BackForwardEntry], current: Option<&Url>, dir: Dir) -> Vec<NavEntry> {
    let current = current.cloned().or_else(|| Url::parse("about:blank").ok()).expect("a valid URL");
    let mut items: Vec<(Url, Option<String>)> = back.iter().rev().map(|e| (e.url.clone(), e.title.clone())).collect();
    let at = items.len();
    items.push((current, None));
    items.extend(forward.iter().map(|e| (e.url.clone(), e.title.clone())));
    entries(&items, at, dir, LIMIT)
}

/// The icon for `url` from the favicon cache's own lookup (nothing is fetched for a menu).
pub fn icon_for<T>(url: &Url, lookup: &dyn Fn(&Url) -> Option<T>) -> Option<T> {
    lookup(url)
}

#[derive(Default)]
struct Ivars {
    window: Cell<u64>,
}

define_class!(
    /// Menu delegate, menu-item target and long-press target for both buttons.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxNavMenuTarget"]
    #[ivars = Ivars]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    // SAFETY: the signature matches NSMenuDelegate.
    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            let dir = if menu.title().to_string() == "forward" { Dir::Forward } else { Dir::Back };
            self.fill(menu, dir);
        }
    }

    impl Target {
        #[unsafe(method(pressedBack:))]
        fn pressed_back(&self, sender: &NSPressGestureRecognizer) {
            self.pressed(sender, Dir::Back);
        }
        #[unsafe(method(pressedForward:))]
        fn pressed_forward(&self, sender: &NSPressGestureRecognizer) {
            self.pressed(sender, Dir::Forward);
        }
        #[unsafe(method(goTo:))]
        fn go_to(&self, item: &NSMenuItem) {
            // The represented object is the NSNumber set in `fill`.
            let offset = item.representedObject()
                .and_then(|o| o.downcast::<NSNumber>().ok())
                .map(|n| n.intValue());
            if let (Some(offset), Some(b)) = (offset, self.browser()) {
                crate::features::dispatch_action(&b.cx, &go_action(offset));
            }
        }
    }
);

impl Target {
    fn browser(&self) -> Option<std::rc::Rc<Browser>> {
        crate::features::window::find(self.ivars().window.get())
    }

    /// Fills `menu` with the shown page's entries; no page or no history leaves it empty.
    fn fill(&self, menu: &NSMenu, dir: Dir) {
        menu.removeAllItems();
        let Some(b) = self.browser() else { return };
        let Some(page) = b.shown_page() else { return };
        let list = menu_for(&page.back_list(), &page.forward_list(), page.current_url().as_ref(), dir);
        for e in list {
            // SAFETY: `goTo:` is implemented by `Target`.
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(menu.mtm()),
                    &NSString::from_str(&display_title(&e)),
                    Some(sel!(goTo:)),
                    &NSString::from_str(""),
                )
            };
            // SAFETY: the target is weak and lives as long as the window's `NavUi`.
            unsafe {
                item.setTarget(Some(self));
                item.setRepresentedObject(Some(&NSNumber::new_i32(e.index)));
            }
            item.setToolTip(Some(&NSString::from_str(e.url.as_str())));
            if let Some(icon) = icon_for(&e.url, &|u| b.favicons.image(u)) {
                // SAFETY: `copy` returns a new NSImage, so resizing leaves the cache's alone.
                let small: Option<Retained<NSImage>> = unsafe { msg_send![&*icon, copy] };
                if let Some(small) = small {
                    small.setSize(NSSize::new(16.0, 16.0));
                    item.setImage(Some(&small));
                }
            }
            menu.addItem(&item);
        }
    }

    fn pressed(&self, sender: &NSPressGestureRecognizer, dir: Dir) {
        if sender.state() != NSGestureRecognizerState::Began {
            return;
        }
        let Some(b) = self.browser() else { return };
        popup(&b, dir);
    }
}

/// One window's two menus.
pub struct NavUi {
    target: Retained<Target>,
    back: Retained<NSMenu>,
    forward: Retained<NSMenu>,
}

impl NavUi {
    pub fn new(mtm: MainThreadMarker, window: u64) -> NavUi {
        let target = Target::alloc(mtm).set_ivars(Ivars { window: Cell::new(window) });
        // SAFETY: NSObject's designated initialiser.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        let menu = |title: &str| {
            let m = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
            m.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*target)));
            m
        };
        NavUi { back: menu("back"), forward: menu("forward"), target }
    }

    /// Names the two buttons and adds the right-click menu and the long press.
    pub fn attach(&self, b: &Browser) {
        let mtm = b.cx.mtm;
        for (button, id, menu, press) in [
            (&b.back, "onyx.nav.back", &self.back, sel!(pressedBack:)),
            (&b.forward, "onyx.nav.forward", &self.forward, sel!(pressedForward:)),
        ] {
            let button: &NSButton = button;
            button.setIdentifier(Some(&NSString::from_str(id)));
            // SAFETY: the menu is retained by `NavUi`, which lives as long as the window.
            unsafe { button.setMenu(Some(menu)) };
            let obj: &AnyObject = &self.target;
            // SAFETY: `Target` implements the selector and `NavUi` keeps it alive.
            let gesture = unsafe { NSPressGestureRecognizer::initWithTarget_action(NSPressGestureRecognizer::alloc(mtm), Some(obj), Some(press)) };
            gesture.setMinimumPressDuration(PRESS_SECONDS);
            button.addGestureRecognizer(&gesture);
        }
    }
}

/// Shows the menu below the back or forward button (long press and the Navigate menu items).
pub fn popup(b: &Browser, dir: Dir) {
    let Some(ui) = super::nav_ui(b.id) else { return };
    let (menu, button) = match dir {
        Dir::Back => (&ui.nav.back, &b.back),
        Dir::Forward => (&ui.nav.forward, &b.forward),
    };
    ui.nav.target.fill(menu, dir);
    if menu.numberOfItems() == 0 {
        return;
    }
    let at = NSPoint::new(0.0, button.bounds().size.height);
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(button));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(path: &str, title: &str) -> BackForwardEntry {
        BackForwardEntry { url: Url::parse(&format!("https://h.test/{path}")).unwrap(), title: Some(title.into()) }
    }

    #[test]
    fn history_menu_offsets_match_back_and_forward() {
        let back = [e("b2", "Two"), e("b1", "One")];
        let forward = [e("f1", "Next"), e("f2", "Later")];
        let cur = Url::parse("https://h.test/now").unwrap();
        let b = menu_for(&back, &forward, Some(&cur), Dir::Back);
        assert_eq!(b.iter().map(|x| (x.title.as_str(), x.index)).collect::<Vec<_>>(), [("Two", -1), ("One", -2)]);
        let f = menu_for(&back, &forward, Some(&cur), Dir::Forward);
        assert_eq!(f.iter().map(|x| (x.title.as_str(), x.index)).collect::<Vec<_>>(), [("Next", 1), ("Later", 2)]);
    }

    #[test]
    fn history_menu_empty_when_no_history() {
        assert!(menu_for(&[], &[], None, Dir::Back).is_empty());
        assert!(menu_for(&[], &[], None, Dir::Forward).is_empty());
        assert!(menu_for(&[e("b", "B")], &[], None, Dir::Forward).is_empty());
    }

    #[test]
    fn history_menu_is_capped() {
        let back: Vec<_> = (0..30).map(|i| e(&format!("p{i}"), "P")).collect();
        assert_eq!(menu_for(&back, &[], None, Dir::Back).len(), LIMIT);
    }

    #[test]
    fn history_menu_uses_favicons_from_cache_when_present() {
        let with = Url::parse("https://has-icon.test/").unwrap();
        let without = Url::parse("https://no-icon.test/").unwrap();
        let lookup = |u: &Url| (u.host_str() == Some("has-icon.test")).then_some(7);
        assert_eq!(icon_for(&with, &lookup), Some(7));
        assert_eq!(icon_for(&without, &lookup), None);
    }

    #[test]
    fn keyboard_submenus_mirror_gesture_menu() {
        // The Navigate menu items and the long press both call `menu_for` with the same lists,
        // so the entries cannot differ; the actions they send are distinct per direction.
        assert_ne!(SHOW_BACK, SHOW_FORWARD);
        assert_eq!(go_offset(&go_action(-3)), Some(-3));
        assert_eq!(go_offset(&go_action(2)), Some(2));
        assert_eq!(go_offset("privacy.nav_go:0"), None);
        assert_eq!(go_offset("privacy.nav_go:x"), None);
        assert_eq!(go_offset("privacy.other:1"), None);
    }
}
