//! WKDownload: the host picks the destination. Filled by Task 10.

use objc2_web_kit::WKDownload;

use crate::delegate::NavigationDelegate;

pub(crate) fn attach(_delegate: &NavigationDelegate, download: &WKDownload, _clicked: bool) {
    // SAFETY: cancelling a live download on the main thread; no resume data is wanted.
    unsafe { download.cancel(None) };
}
