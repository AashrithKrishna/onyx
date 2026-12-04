//! The back/forward list of a `WKWebView`.

use objc2_web_kit::WKBackForwardListItem;
use onyx_engine::caps::{BackForwardEntry, PageHistory};

use crate::WebKitPage;
use crate::delegate::to_url;

fn entry(item: &WKBackForwardListItem) -> Option<BackForwardEntry> {
    // SAFETY: property getters on a list item, on the main thread.
    let (url, title) = unsafe { (item.URL(), item.title()) };
    Some(BackForwardEntry {
        url: to_url(&url)?,
        title: title.map(|t| t.to_string()).filter(|t| !t.is_empty()),
    })
}

impl PageHistory for WebKitPage {
    fn back_list(&self) -> Vec<BackForwardEntry> {
        // SAFETY: property getters on the main thread. WebKit lists the back items oldest
        // first, so reverse them to get the nearest first.
        let list = unsafe { self.web_view().backForwardList().backList() };
        let mut v: Vec<_> = list.iter().filter_map(|i| entry(&i)).collect();
        v.reverse();
        v
    }

    fn forward_list(&self) -> Vec<BackForwardEntry> {
        // SAFETY: property getters on the main thread; WebKit lists forward items nearest first.
        let list = unsafe { self.web_view().backForwardList().forwardList() };
        list.iter().filter_map(|i| entry(&i)).collect()
    }

    fn go_to(&self, offset: i32) -> bool {
        // SAFETY: list lookups and navigation on the main thread; `itemAtIndex` is relative to
        // the current item and nil when out of range.
        unsafe {
            let list = self.web_view().backForwardList();
            match (offset != 0)
                .then(|| list.itemAtIndex(offset as isize))
                .flatten()
            {
                Some(item) => self.web_view().goToBackForwardListItem(&item).is_some(),
                None => false,
            }
        }
    }
}
