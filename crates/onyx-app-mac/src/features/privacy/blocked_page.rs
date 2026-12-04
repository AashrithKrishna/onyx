//! The page shown when the ad blocker stops a main-frame navigation. Safe Browsing warnings are
//! WebKit's own and never come here.

use std::cell::RefCell;
use std::collections::HashMap;

use url::Url;
use uuid::Uuid;

use super::error_page::{Notice, NoticeModel};
use crate::context::AppContext;

pub const GO_BACK: &str = "privacy.blocked_back";
pub const ALLOW: &str = "privacy.blocked_allow";

/// WebKit's "frame load blocked by content blocker" error.
const WEBKIT_DOMAIN: &str = "WebKitErrorDomain";
const BLOCKED_CODE: i64 = 104;

pub fn is_blocked(domain: &str, code: i64) -> bool {
    domain == WEBKIT_DOMAIN && code == BLOCKED_CODE
}

pub fn blocked_model(url: &Url) -> NoticeModel {
    let host = url.host_str().unwrap_or("this site");
    NoticeModel {
        symbol: "hand.raised",
        title: "Blocked by the ad blocker".into(),
        detail: format!("Onyx didn't open {host} because it's on a block list."),
        hint: "You can allow this site if you trust it.".into(),
        primary: "Go back".into(),
        primary_action: GO_BACK,
        secondary: Some(("Allow this site".into(), ALLOW)),
    }
}

pub struct BlockedUi {
    pub store: RefCell<HashMap<Uuid, Url>>,
    pub notice: Notice,
}

impl BlockedUi {
    pub fn new(cx: &AppContext, window: u64) -> BlockedUi {
        BlockedUi { store: RefCell::default(), notice: Notice::new(cx, window, "This page was blocked") }
    }

    pub fn refresh(&self, selected: Option<Uuid>) {
        match selected.and_then(|t| self.store.borrow().get(&t).map(blocked_model)) {
            Some(m) => self.notice.show(&m),
            None => self.notice.hide(),
        }
    }

    pub fn blocked_url(&self, tab: Option<Uuid>) -> Option<Url> {
        tab.and_then(|t| self.store.borrow().get(&t).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::security::allowlist_with;

    #[test]
    fn only_the_content_blocker_code_is_blocked() {
        assert!(is_blocked("WebKitErrorDomain", 104));
        assert!(!is_blocked("WebKitErrorDomain", 102));
        assert!(!is_blocked("NSURLErrorDomain", 104));
    }

    #[test]
    fn blocked_page_allow_adds_host_to_allowlist() {
        let list = allowlist_with(vec!["a.test".into()], "WWW.Ads.Test");
        assert_eq!(list, ["a.test", "ads.test"]);
        assert_eq!(allowlist_with(list.clone(), "ads.test"), list);
    }

    #[test]
    fn model_offers_go_back_and_allow_and_never_proceed_past_safe_browsing() {
        let m = blocked_model(&Url::parse("https://ads.test/").unwrap());
        assert!(m.detail.contains("ads.test"));
        assert_eq!(m.secondary.as_ref().map(|s| s.1), Some(ALLOW));
        assert_eq!(m.primary_action, GO_BACK);
    }
}
