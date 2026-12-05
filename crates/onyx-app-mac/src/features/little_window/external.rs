//! Links from other apps. `onyx_browser::little::decide_external` says what may open (only
//! `http` and `https`); this sends each one to the user's chosen place: a new tab in the
//! newest regular window, or the Little window. A private window never receives one, and
//! links that arrive before any window exists wait and open once, in order.

use std::cell::RefCell;

use onyx_browser::little::{ExternalDecision, ExternalTarget, decide_external};
use url::Url;

use crate::context::AppContext;
use crate::features::window::{SyncKind, windows};

/// The windows a link can land in. The app's implementation is [`AppWindows`].
pub trait LinkWindows {
    /// Is there a window that is not private?
    fn has_regular(&self) -> bool;
    /// Opens a regular window; false if none could be opened.
    fn open_regular(&mut self) -> bool;
    /// A new tab in the front regular window, brought forward.
    fn open_tab(&mut self, url: &Url);
    fn open_little(&mut self, url: &Url);
}

pub type Queue = Vec<(ExternalTarget, Url)>;

fn deliver(ws: &mut impl LinkWindows, target: ExternalTarget, url: &Url) {
    match target {
        ExternalTarget::Tab => ws.open_tab(url),
        ExternalTarget::LittleWindow => ws.open_little(url),
    }
}

/// Handles links from outside; true because every one is taken (a refused one is dropped
/// with no UI).
pub fn handle(
    ws: &mut impl LinkWindows,
    queue: &mut Queue,
    target: ExternalTarget,
    urls: &[Url],
) -> bool {
    for url in urls {
        let ExternalDecision::Open(target, url) = decide_external(url, target) else {
            continue;
        };
        if ws.has_regular() || ws.open_regular() {
            deliver(ws, target, &url);
        } else {
            queue.push((target, url));
        }
    }
    true
}

/// Opens what waited for the first window, once and in order.
pub fn drain(ws: &mut impl LinkWindows, queue: &mut Queue) {
    if !ws.has_regular() {
        return;
    }
    for (target, url) in std::mem::take(queue) {
        deliver(ws, target, &url);
    }
}

thread_local! {
    static QUEUE: RefCell<Queue> = const { RefCell::new(Vec::new()) };
}

pub struct AppWindows<'a>(pub &'a AppContext);

impl LinkWindows for AppWindows<'_> {
    fn has_regular(&self) -> bool {
        windows().iter().any(|b| b.sync != SyncKind::Private)
    }

    fn open_regular(&mut self) -> bool {
        crate::features::window::open_window(SyncKind::Synced, None).is_some()
    }

    fn open_tab(&mut self, url: &Url) {
        if let Some(b) = super::panel::host_browser() {
            // The same site-to-space rules as a typed or clicked link.
            if !crate::features::new_tab_request(&b.cx, url) {
                b.open_tab(url.clone());
            }
            b.window.makeKeyAndOrderFront(None);
        }
    }

    fn open_little(&mut self, url: &Url) {
        super::open(self.0, Some(url.clone()));
    }
}

/// `Feature::on_external_urls`.
pub fn on_external_urls(cx: &AppContext, urls: &[Url]) -> bool {
    let Some(target) = super::external_target(cx) else {
        return false;
    };
    QUEUE.with(|q| handle(&mut AppWindows(cx), &mut q.borrow_mut(), target, urls))
}

/// A window opened: anything that waited for one goes now.
pub fn on_window_opened(cx: &AppContext) {
    QUEUE.with(|q| drain(&mut AppWindows(cx), &mut q.borrow_mut()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        /// Windows by privacy; `true` is private. The last one is the front window.
        windows: Vec<bool>,
        opened_regular: u32,
        tabs: Vec<(usize, Url)>,
        little: Vec<Url>,
        can_open: bool,
    }

    impl LinkWindows for Fake {
        fn has_regular(&self) -> bool {
            self.windows.iter().any(|p| !p)
        }
        fn open_regular(&mut self) -> bool {
            if !self.can_open {
                return false;
            }
            self.opened_regular += 1;
            self.windows.push(false);
            true
        }
        fn open_tab(&mut self, url: &Url) {
            // The newest regular window, never a private one.
            let at = self.windows.iter().rposition(|p| !p).unwrap();
            self.tabs.push((at, url.clone()));
        }
        fn open_little(&mut self, url: &Url) {
            self.little.push(url.clone());
        }
    }

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn tab_target_opens_in_newest_regular_window() {
        let mut ws = Fake {
            windows: vec![false, false],
            ..Fake::default()
        };
        let mut q = Queue::new();
        handle(&mut ws, &mut q, ExternalTarget::Tab, &[u("https://a.example/")]);
        assert_eq!(ws.tabs, vec![(1, u("https://a.example/"))]);
        assert!(ws.little.is_empty());
    }

    #[test]
    fn little_target_calls_open() {
        let mut ws = Fake {
            windows: vec![false],
            ..Fake::default()
        };
        let mut q = Queue::new();
        handle(
            &mut ws,
            &mut q,
            ExternalTarget::LittleWindow,
            &[u("https://a.example/")],
        );
        assert_eq!(ws.little, vec![u("https://a.example/")]);
        assert!(ws.tabs.is_empty());
    }

    #[test]
    fn private_windows_never_receive_links() {
        // The front window is private; the regular one behind it gets the link.
        let mut ws = Fake {
            windows: vec![false, true],
            ..Fake::default()
        };
        let mut q = Queue::new();
        handle(&mut ws, &mut q, ExternalTarget::Tab, &[u("https://a.example/")]);
        assert_eq!(ws.tabs[0].0, 0);
        // Only private windows: a regular one opens first.
        let mut ws = Fake {
            windows: vec![true],
            can_open: true,
            ..Fake::default()
        };
        handle(&mut ws, &mut q, ExternalTarget::Tab, &[u("https://b.example/")]);
        assert_eq!((ws.opened_regular, ws.tabs[0].0), (1, 1));
    }

    #[test]
    fn refused_schemes_do_nothing() {
        let mut ws = Fake {
            windows: vec![false],
            ..Fake::default()
        };
        let mut q = Queue::new();
        let urls = [
            u("javascript:alert(1)"),
            u("file:///etc/passwd"),
            u("data:text/html,x"),
            u("onyx://x"),
        ];
        for t in [ExternalTarget::Tab, ExternalTarget::LittleWindow] {
            handle(&mut ws, &mut q, t, &urls);
        }
        assert!(ws.tabs.is_empty() && ws.little.is_empty() && q.is_empty());
        assert_eq!(ws.opened_regular, 0);
    }

    #[test]
    fn links_before_first_window_are_queued_then_drained_once_in_order() {
        let mut ws = Fake::default();
        let mut q = Queue::new();
        handle(
            &mut ws,
            &mut q,
            ExternalTarget::Tab,
            &[u("https://1.example/"), u("https://2.example/")],
        );
        assert_eq!(q.len(), 2);
        drain(&mut ws, &mut q);
        assert!(ws.tabs.is_empty(), "still no window");
        ws.windows.push(false);
        drain(&mut ws, &mut q);
        let urls: Vec<_> = ws.tabs.iter().map(|(_, u)| u.as_str()).collect();
        assert_eq!(urls, ["https://1.example/", "https://2.example/"]);
        drain(&mut ws, &mut q);
        assert_eq!(ws.tabs.len(), 2, "once");
    }
}
