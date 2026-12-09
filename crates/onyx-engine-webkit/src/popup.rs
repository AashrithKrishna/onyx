//! New pages WebKit asked for (`window.open`, `target=_blank`), waiting for the host to take
//! them after `PageEvent::PopupOpened`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::WebKitPage;

/// A real new page, made from the configuration WebKit passed (so `window.opener` works).
pub struct Popup {
    pub page: Rc<WebKitPage>,
    /// The size the page asked for: `Some` means a small window, `None` a tab.
    pub size: Option<(f64, f64)>,
}

thread_local! {
    static WAITING: RefCell<HashMap<u64, Popup>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

pub(crate) fn stash(page: Rc<WebKitPage>, size: Option<(f64, f64)>) -> u64 {
    let token = NEXT.with(|n| n.replace(n.get() + 1));
    WAITING.with(|w| w.borrow_mut().insert(token, Popup { page, size }));
    token
}

/// The page behind a `PageEvent::PopupOpened` token, once.
pub fn take_popup(token: u64) -> Option<Popup> {
    WAITING.with(|w| w.borrow_mut().remove(&token))
}
