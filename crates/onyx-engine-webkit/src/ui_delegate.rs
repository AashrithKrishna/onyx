//! Camera and microphone requests. Filled by Task 11.

use block2::DynBlock;
use objc2_web_kit::{
    WKFrameInfo, WKMediaCaptureType, WKPermissionDecision, WKSecurityOrigin, WKWebView,
};

use crate::delegate::NavigationDelegate;

pub(crate) fn media_capture(
    _delegate: &NavigationDelegate,
    _web_view: &WKWebView,
    _origin: &WKSecurityOrigin,
    _frame: &WKFrameInfo,
    _kind: WKMediaCaptureType,
    handler: &DynBlock<dyn Fn(WKPermissionDecision)>,
) {
    handler.call((WKPermissionDecision::Deny,));
}
