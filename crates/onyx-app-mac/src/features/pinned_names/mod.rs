//! Short names for pinned tabs and favourites the user hasn't renamed, with no AI: the site's
//! own name (`og:site_name`, else `application-name`), else the cleaned page title, else the
//! domain (`onyx_core::site_name`). Display only: the item's stored titles are never changed, so
//! a rename always wins and turning `pinned.auto_name` off brings the page titles back.
//!
//! The site name is read from the page after each load of a pinned tab or favourite and kept
//! in memory by host; nothing is written to disk.

use std::cell::RefCell;
use std::collections::HashMap;

use onyx_browser::Controller;
use onyx_core::model::{Item, Parent};
use onyx_core::site_name::{auto_name, strip_www};
use onyx_engine::{PageEvent, PageView};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::Feature;
use crate::features::window::for_context;

pub struct PinnedNames;

pub static FEATURE: PinnedNames = PinnedNames;

thread_local! {
    /// Site names by host without `www`.
    static SITES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// The short name to show for `item`, or `None` to show its usual title (not pinned or a
/// favourite, renamed by the user, the setting is off, or nothing better exists).
pub fn display_name(c: &Controller, item: &Item) -> Option<String> {
    if !c.prefs().pinned_auto_name || item.is_folder() {
        return None;
    }
    let pinned = matches!(
        c.tree().section_of(item.id),
        Some(Parent::Pinned { .. } | Parent::Favorites { .. })
    );
    let url = item.url().filter(|_| pinned)?;
    let site = url
        .host_str()
        .and_then(|h| SITES.with(|s| s.borrow().get(strip_www(h)).cloned()));
    auto_name(
        item.custom_title.as_deref(),
        item.page_title().unwrap_or(""),
        url,
        site.as_deref(),
    )
}

impl Feature for PinnedNames {
    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        if !matches!(event, PageEvent::LoadFinished) {
            return;
        }
        let Some(b) = for_context(cx) else { return };
        let host = {
            let c = b.controller.borrow();
            let Some(item) = c.tree().item(tab) else { return };
            // Only an unrenamed pinned tab or favourite is worth a script call.
            if !c.prefs().pinned_auto_name || item.custom_title.as_deref().is_some_and(|t| !t.is_empty()) {
                return;
            }
            let pinned = matches!(
                c.tree().section_of(tab),
                Some(Parent::Pinned { .. } | Parent::Favorites { .. })
            );
            match item.url().and_then(|u| u.host_str()) {
                Some(h) if pinned => strip_www(h).to_owned(),
                _ => return,
            }
        };
        let Some(page) = b.pages.borrow().get(tab) else { return };
        let sink = std::rc::Rc::downgrade(&b);
        page.site_name(
            Box::new(move |name| {
                let Some(name) = name.and_then(|n| onyx_core::site_name::clean_site_name(&n)) else {
                    return;
                };
                let changed = SITES.with(|s| s.borrow_mut().insert(host, name.clone()) != Some(name));
                if changed && let Some(b) = sink.upgrade() {
                    b.sidebar.reload();
                }
            }),
        );
    }
}
