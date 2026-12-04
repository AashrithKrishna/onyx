//! Page zoom on `WKWebView`.

use onyx_engine::caps::PageZoom;

use crate::WebKitPage;

impl PageZoom for WebKitPage {
    fn zoom(&self) -> f64 {
        // SAFETY: property getter on the main thread.
        unsafe { self.web_view().pageZoom() }
    }

    fn set_zoom(&self, level: f64) {
        // SAFETY: property setter on the main thread. WebKit does not keep the level in the
        // interaction state, so the app sets it again after a wake.
        unsafe { self.web_view().setPageZoom(level.clamp(0.5, 2.0)) };
    }
}
