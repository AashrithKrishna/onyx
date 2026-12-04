//! The only place private WebKit selectors are called. Each call is guarded
//! by `respondsToSelector:` and is a no-op when the selector is missing.

use objc2::runtime::NSObjectProtocol;
use objc2::{msg_send, sel};
use objc2_web_kit::WKWebView;

/// Starts the first web content process early so the first load is faster.
pub fn warm_initial_process(view: &WKWebView) {
    // The plan targets the process pool; its deprecation only means multiple pools no longer differ.
    #[allow(deprecated)]
    // SAFETY: property getters on a live WKWebView.
    let pool = unsafe { view.configuration().processPool() };
    if pool.respondsToSelector(sel!(_warmInitialProcess)) {
        // SAFETY: guarded by respondsToSelector above; `_warmInitialProcess`
        // takes no arguments and returns void.
        let () = unsafe { msg_send![&*pool, _warmInitialProcess] };
    }
}
