//! The real [`Api`](super::Api): windows are found by number, a page moves with the address
//! it was at.

use std::collections::HashMap;
use std::rc::Rc;

use onyx_browser::windows::WindowId;
use onyx_engine_webkit::WebKitPage;
use url::Url;
use uuid::Uuid;

use super::Api;
use crate::features::window::find;

/// Sync window ids to `Browser` ids.
pub struct Real(pub HashMap<WindowId, u64>);

impl Api for Real {
    type Page = (Rc<WebKitPage>, Url);

    fn live(&self, w: WindowId) -> Vec<Uuid> {
        self.0
            .get(&w)
            .and_then(|b| find(*b))
            .map(|b| b.pages.borrow().ids())
            .unwrap_or_default()
    }

    fn release(&mut self, w: WindowId, tab: Uuid) -> Option<Self::Page> {
        let b = find(*self.0.get(&w)?)?;
        let url = b.page_url(tab)?;
        Some((b.release_page(tab)?, url))
    }

    fn adopt(&mut self, w: WindowId, tab: Uuid, (page, url): Self::Page) {
        if let Some(b) = self.0.get(&w).and_then(|b| find(*b)) {
            b.adopt_moved_page(tab, page, url);
        }
    }
}
