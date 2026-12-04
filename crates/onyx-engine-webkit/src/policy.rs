//! Navigation policy: the host's decision, rule lists on or off per navigation, and the cosmetic
//! script. Filled by Task 8.

use std::ptr::NonNull;

use block2::DynBlock;
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationResponse, WKNavigationResponsePolicy,
    WKWebView, WKWebpagePreferences,
};

use crate::delegate::NavigationDelegate;

pub(crate) fn action(
    _delegate: &NavigationDelegate,
    _web_view: &WKWebView,
    _action: &WKNavigationAction,
    prefs: &WKWebpagePreferences,
    handler: &DynBlock<dyn Fn(WKNavigationActionPolicy, NonNull<WKWebpagePreferences>)>,
) {
    handler.call((WKNavigationActionPolicy::Allow, NonNull::from(prefs)));
}

pub(crate) fn response(
    _delegate: &NavigationDelegate,
    _response: &WKNavigationResponse,
    handler: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
) {
    handler.call((WKNavigationResponsePolicy::Allow,));
}
