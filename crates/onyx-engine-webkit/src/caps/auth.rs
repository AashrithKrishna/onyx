//! HTTP basic and digest challenges, and per-page fingerprinting protection.
//!
//! Server-trust challenges stay in `challenge.rs`; this file answers only basic and digest
//! (server or proxy). With no host set the challenge gets WebKit's default handling.

use std::cell::Cell;
use std::rc::Rc;

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{ClassType, sel};
use objc2_foundation::{
    NSString, NSURLAuthenticationChallenge, NSURLAuthenticationMethodHTTPBasic,
    NSURLAuthenticationMethodHTTPDigest, NSURLCredential, NSURLCredentialPersistence,
    NSURLSessionAuthChallengeDisposition,
};
use objc2_web_kit::WKWebpagePreferences;
use onyx_engine::caps::{AuthAnswer, AuthChallenge, AuthHost};

use crate::WebKitPage;
use crate::challenge::protection_space;
use crate::delegate::NavigationDelegate;
use crate::private;
use crate::reply::Reply;

type Handler = DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>;

/// Whether `method` is one this capability answers.
fn is_basic_or_digest(method: &str, basic: &str, digest: &str) -> bool {
    method == basic || method == digest
}

/// The neutral challenge for a protection space's facts. A port outside `u16` or a missing
/// scheme falls back to 0 and "http".
pub(crate) fn to_challenge(
    protocol: Option<&str>,
    host: &str,
    port: isize,
    realm: Option<&str>,
    proxy: bool,
    previous_failures: isize,
) -> AuthChallenge {
    AuthChallenge {
        scheme: protocol.unwrap_or("http").to_ascii_lowercase(),
        host: host.to_owned(),
        port: u16::try_from(port).unwrap_or(0),
        realm: realm.filter(|r| !r.is_empty()).map(str::to_owned),
        proxy,
        previous_failures: u32::try_from(previous_failures).unwrap_or(0),
    }
}

fn previous_failure_count(challenge: &NSURLAuthenticationChallenge) -> isize {
    // SAFETY: `previousFailureCount` takes no arguments and returns an NSInteger. Sent raw for
    // the same reason as `protectionSpace`: WebKit's challenge forwards the message.
    unsafe {
        let send: unsafe extern "C-unwind" fn(*const AnyObject, Sel) -> isize =
            std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn());
        send(
            (challenge as *const NSURLAuthenticationChallenge).cast(),
            sel!(previousFailureCount),
        )
    }
}

/// Answers the challenge if it is basic or digest. Returns whether it did (or took it over).
pub(crate) fn handle(
    delegate: &NavigationDelegate,
    challenge: &NSURLAuthenticationChallenge,
    handler: &Handler,
) -> bool {
    let Some(space) = protection_space(challenge) else {
        return false;
    };
    let method = space.authenticationMethod().to_string();
    // SAFETY: immutable extern statics.
    let (basic, digest) = unsafe {
        (
            NSURLAuthenticationMethodHTTPBasic.to_string(),
            NSURLAuthenticationMethodHTTPDigest.to_string(),
        )
    };
    if !is_basic_or_digest(&method, &basic, &digest) {
        return false;
    }
    let default = |h: &Handler| {
        h.call((
            NSURLSessionAuthChallengeDisposition::PerformDefaultHandling,
            std::ptr::null_mut(),
        ))
    };
    let Some(host) = delegate.auth_host() else {
        default(handler);
        return true;
    };
    let c = to_challenge(
        space.protocol().map(|p| p.to_string()).as_deref(),
        &space.host().to_string(),
        space.port(),
        space.realm().map(|r| r.to_string()).as_deref(),
        space.isProxy(),
        previous_failure_count(challenge),
    );
    let handler = handler.copy();
    // Dropped unanswered means WebKit's default handling.
    let reply = Reply::new(AuthAnswer::Default, move |answer| match answer {
        AuthAnswer::Credentials { user, pass, .. } => {
            // The credential lives for this session only; keeping it longer is the app's
            // (Keychain) business.
            let cred = NSURLCredential::credentialWithUser_password_persistence(
                &NSString::from_str(&user),
                &NSString::from_str(&pass),
                NSURLCredentialPersistence::ForSession,
            );
            handler.call((
                NSURLSessionAuthChallengeDisposition::UseCredential,
                Retained::as_ptr(&cred).cast_mut(),
            ));
        }
        AuthAnswer::Cancel => handler.call((
            NSURLSessionAuthChallengeDisposition::CancelAuthenticationChallenge,
            std::ptr::null_mut(),
        )),
        AuthAnswer::Default => default(&handler),
    });
    host.challenge(c, Box::new(move |answer| reply.answer(answer)));
    true
}

/// Applies the page's protection setting to one navigation's policies (called by the policy
/// code for every main-frame navigation the host allows).
pub(crate) fn apply_fingerprint(delegate: &NavigationDelegate, prefs: &WKWebpagePreferences) {
    let skip = delegate.fingerprint_skip_once().take();
    private::set_network_integrity(prefs, delegate.fingerprint().get() && !skip);
}

impl WebKitPage {
    /// Gives the page the one that answers basic-auth challenges.
    pub fn set_auth_host(&self, host: Rc<dyn AuthHost>) {
        self.delegate.set_auth_host(host);
    }

    /// Turns the page's fingerprinting protection on or off for its next navigations. False
    /// when this macOS cannot do it (the setting then has no effect).
    pub fn set_fingerprint_protection(&self, on: bool) -> bool {
        self.delegate.fingerprint().set(on);
        fingerprint_protection_available()
    }

    /// Reloads once without the protection; the page goes back to the setting afterwards.
    pub fn reload_without_fingerprint_protection(&self) {
        if fingerprint_protection_available() {
            self.delegate.fingerprint_skip_once().set(true);
        }
        use onyx_engine::PageView;
        self.reload();
    }
}

/// Whether the protection can work on this macOS.
pub fn fingerprint_protection_available() -> bool {
    thread_local! { static CACHE: Cell<Option<bool>> = const { Cell::new(None) }; }
    CACHE.with(|c| {
        c.get().unwrap_or_else(|| {
            // SAFETY: WKWebpagePreferences' class is looked up and its own selector table asked.
            let on = unsafe { objc2::msg_send![WKWebpagePreferences::class(), instancesRespondToSelector: sel!(_setNetworkConnectionIntegrityEnabled:)] };
            c.set(Some(on));
            on
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_flag_is_set_for_proxy_challenge() {
        let c = to_challenge(Some("HTTPS"), "proxy.test", 3128, Some("corp"), true, 2);
        assert!(c.proxy);
        assert_eq!(
            (
                c.scheme.as_str(),
                c.port,
                c.realm.as_deref(),
                c.previous_failures
            ),
            ("https", 3128, Some("corp"), 2)
        );
        let c = to_challenge(None, "a.test", 99_999, Some(""), false, -1);
        assert!(!c.proxy);
        assert_eq!(
            (c.scheme.as_str(), c.port, c.realm, c.previous_failures),
            ("http", 0, None, 0)
        );
    }

    #[test]
    fn only_basic_and_digest_are_answered() {
        assert!(is_basic_or_digest("b", "b", "d") && is_basic_or_digest("d", "b", "d"));
        assert!(!is_basic_or_digest(
            "NSURLAuthenticationMethodServerTrust",
            "b",
            "d"
        ));
    }
}
