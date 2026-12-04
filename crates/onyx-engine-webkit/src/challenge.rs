//! Server-trust challenges and certificate error mapping. A host's session exception (one
//! host and port) is the only way past a refused certificate; everything else gets WebKit's
//! default handling.

use block2::DynBlock;
use objc2::encode::{Encoding, RefEncode};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_foundation::{
    NSError, NSURLAuthenticationChallenge, NSURLAuthenticationMethodServerTrust, NSURLCredential,
    NSURLErrorDomain, NSURLProtectionSpace, NSURLSessionAuthChallengeDisposition,
};
use onyx_engine::CertErrorKind;

use crate::delegate::NavigationDelegate;

/// Security.framework's opaque trust object, only passed through.
#[repr(C)]
struct SecTrust {
    _private: [u8; 0],
}

// SAFETY: matches the Objective-C type encoding of `SecTrustRef` (`^{__SecTrust=}`).
unsafe impl RefEncode for SecTrust {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__SecTrust", &[]));
}

type Handler = DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>;

pub(crate) fn handle(
    delegate: &NavigationDelegate,
    challenge: &NSURLAuthenticationChallenge,
    handler: &Handler,
) {
    // Basic, digest and proxy challenges belong to the auth capability, not server trust.
    if crate::caps::auth::handle(delegate, challenge, handler) {
        return;
    }
    match exception_credential(delegate, challenge) {
        Some(cred) => handler.call((
            NSURLSessionAuthChallengeDisposition::UseCredential,
            Retained::as_ptr(&cred).cast_mut(),
        )),
        None => handler.call((
            NSURLSessionAuthChallengeDisposition::PerformDefaultHandling,
            std::ptr::null_mut(),
        )),
    }
}

/// The challenge's protection space. WebKit hands over a `WKNSURLAuthenticationChallenge` that
/// forwards this message, so objc2's debug check (a method lookup on the class) can't find it:
/// send it raw.
pub(crate) fn protection_space(
    challenge: &NSURLAuthenticationChallenge,
) -> Option<Retained<NSURLProtectionSpace>> {
    // SAFETY: `protectionSpace` takes no arguments and returns an object owned by the
    // challenge, retained here.
    unsafe {
        let send: unsafe extern "C-unwind" fn(*const AnyObject, Sel) -> *mut NSURLProtectionSpace =
            std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn());
        Retained::retain(send(
            (challenge as *const NSURLAuthenticationChallenge).cast(),
            sel!(protectionSpace),
        ))
    }
}

/// A credential for the server's own trust, when the host has an exception for it.
fn exception_credential(
    delegate: &NavigationDelegate,
    challenge: &NSURLAuthenticationChallenge,
) -> Option<Retained<NSURLCredential>> {
    let space = protection_space(challenge)?;
    // SAFETY: NSURLAuthenticationMethodServerTrust is an immutable extern static.
    if &*space.authenticationMethod() != unsafe { NSURLAuthenticationMethodServerTrust } {
        return None;
    }
    let host = space.host().to_string();
    let port = u16::try_from(space.port()).ok()?;
    if !delegate.host()?.cert_exception(&host, port) {
        return None;
    }
    // SAFETY: `serverTrust` returns the protection space's SecTrustRef (or NULL), valid while
    // `space` lives; `credentialForTrust:` takes it and returns an autoreleased credential.
    unsafe {
        let trust: *mut SecTrust = msg_send![&*space, serverTrust];
        if trust.is_null() {
            return None;
        }
        msg_send![NSURLCredential::class(), credentialForTrust: trust]
    }
}

/// The certificate failure behind a load error, if it is one.
pub(crate) fn classify(error: &NSError) -> Option<CertErrorKind> {
    // SAFETY: NSURLErrorDomain is an immutable extern static.
    if &*error.domain() != unsafe { NSURLErrorDomain } {
        return None;
    }
    kind_for_code(error.code())
}

fn kind_for_code(code: isize) -> Option<CertErrorKind> {
    match code {
        -1202 => Some(CertErrorKind::Untrusted),
        -1203 => Some(CertErrorKind::UnknownRoot),
        -1201 => Some(CertErrorKind::Expired),
        -1204 => Some(CertErrorKind::NotYetValid),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSString, NSURLErrorTimedOut};

    fn error(domain: &NSString, code: isize) -> Retained<NSError> {
        // SAFETY: plain NSError constructor.
        unsafe { NSError::errorWithDomain_code_userInfo(domain, code, None) }
    }

    #[test]
    fn classify_maps_the_four_codes() {
        // SAFETY: immutable extern static.
        let d = unsafe { NSURLErrorDomain };
        assert_eq!(classify(&error(d, -1202)), Some(CertErrorKind::Untrusted));
        assert_eq!(classify(&error(d, -1203)), Some(CertErrorKind::UnknownRoot));
        assert_eq!(classify(&error(d, -1201)), Some(CertErrorKind::Expired));
        assert_eq!(classify(&error(d, -1204)), Some(CertErrorKind::NotYetValid));
    }

    #[test]
    fn classify_ignores_other_errors() {
        // SAFETY: immutable extern static.
        let d = unsafe { NSURLErrorDomain };
        assert_eq!(classify(&error(d, NSURLErrorTimedOut)), None);
        assert_eq!(classify(&error(&NSString::from_str("Other"), -1202)), None);
    }
}
