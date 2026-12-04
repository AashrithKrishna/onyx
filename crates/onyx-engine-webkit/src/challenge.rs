//! Server-trust challenges and certificate error mapping. Filled by Task 9.

use block2::DynBlock;
use objc2_foundation::{
    NSError, NSURLAuthenticationChallenge, NSURLCredential, NSURLSessionAuthChallengeDisposition,
};
use onyx_engine::CertErrorKind;

use crate::delegate::NavigationDelegate;

pub(crate) fn handle(
    _delegate: &NavigationDelegate,
    _challenge: &NSURLAuthenticationChallenge,
    handler: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>,
) {
    handler.call((
        NSURLSessionAuthChallengeDisposition::PerformDefaultHandling,
        std::ptr::null_mut(),
    ));
}

pub(crate) fn classify(_error: &NSError) -> Option<CertErrorKind> {
    None
}
