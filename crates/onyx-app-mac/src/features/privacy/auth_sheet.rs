//! The basic-auth sign-in sheet. The decision (use a saved login, ask, give up) is pure and
//! tested; the sheet is an `NSAlert` with a user name field, a secure password field and an
//! opt-in "Remember in Keychain" checkbox that private windows do not offer.
//!
//! A saved login is never typed in silently after it has failed once, and nothing is stored
//! for a private window.

use std::cell::Cell;
use std::rc::Rc;

use block2::RcBlock;
use objc2::MainThreadOnly;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSControlStateValueOff,
    NSControlStateValueOn, NSSecureTextField, NSStackView, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSWindow,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_engine::caps::{AuthAnswer, AuthChallenge, AuthHost};
use onyx_privacy::auth::{AuthKey, AuthPolicy, Credential, CredentialStore, account, should_prompt};
use uuid::Uuid;

pub const REMEMBER: &str = "Remember in Keychain";
pub const REALM_MAX: usize = 80;
pub const RETRY_TEXT: &str = "That didn't work. Try again.";

/// What the sheet shows. Holds no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub host: String,
    pub realm: Option<String>,
    pub retry: bool,
    /// False in a private window: no checkbox at all.
    pub can_remember: bool,
    pub remember_default: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Reply(AuthAnswer),
    Ask(Prompt),
}

/// What the user typed in the sheet. `Debug` leaves the password out.
#[derive(Debug)]
pub struct Submission {
    pub credential: Credential,
    pub remember: bool,
}

/// The realm as plain one-line text, at most [`REALM_MAX`] characters.
pub fn clean_realm(r: &str) -> String {
    let one: String = r.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= REALM_MAX {
        return one;
    }
    let cut: String = one.chars().take(REALM_MAX - 1).collect();
    format!("{cut}…")
}

pub fn key_for(c: &AuthChallenge, profile: Uuid) -> AuthKey {
    AuthKey {
        scheme: c.scheme.clone(),
        host: c.host.clone(),
        port: c.port,
        realm: c.realm.clone().unwrap_or_default(),
        profile,
    }
}

pub fn decide(c: &AuthChallenge, profile: Uuid, private: bool, remember_default: bool, store: &dyn CredentialStore) -> Decision {
    if !should_prompt(c.previous_failures) {
        return Decision::Reply(AuthAnswer::Cancel);
    }
    if AuthPolicy::may_read(private) {
        let account = account(&key_for(c, profile));
        if c.previous_failures == 0 {
            if let Some((user, pass)) = store.get(&account) {
                return Decision::Reply(AuthAnswer::Credentials { user, pass, persist: false });
            }
        } else {
            // The saved login was just refused: forget it and ask.
            store.delete(&account);
        }
    }
    Decision::Ask(Prompt {
        host: c.host.clone(),
        realm: c.realm.as_deref().map(clean_realm).filter(|r| !r.is_empty()),
        retry: c.previous_failures > 0,
        can_remember: !private,
        remember_default: remember_default && !private,
    })
}

/// Turns the sheet's result into the answer, saving the login only when allowed.
/// Returns the answer and whether a save was attempted and failed.
pub fn finish(c: &AuthChallenge, profile: Uuid, private: bool, store: &dyn CredentialStore, sub: Option<Submission>) -> (AuthAnswer, bool) {
    let Some(sub) = sub else { return (AuthAnswer::Cancel, false) };
    let remember = AuthPolicy::may_remember(private, sub.remember);
    let saved = !remember || store.put(&account(&key_for(c, profile)), &sub.credential.user, &sub.credential.pass);
    let Credential { user, pass } = sub.credential;
    (AuthAnswer::Credentials { user, pass, persist: remember }, !saved)
}

/// Shows the sheet on `window`; `reply(None)` for Cancel.
pub fn present(window: &NSWindow, p: &Prompt, reply: Box<dyn FnOnce(Option<Submission>)>) {
    let mtm = window.mtm();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&format!("Sign in to {}", p.host)));
    let mut info = String::new();
    if p.retry {
        info.push_str(RETRY_TEXT);
    }
    if let Some(r) = &p.realm {
        if !info.is_empty() {
            info.push('\n');
        }
        info.push_str(&format!("The site says: {r}"));
    }
    alert.setInformativeText(&NSString::from_str(&info));
    // The first button is the default (Return).
    alert.addButtonWithTitle(&NSString::from_str("Sign in"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));

    let user = NSTextField::textFieldWithString(&NSString::from_str(""), mtm);
    user.setPlaceholderString(Some(&NSString::from_str("User name")));
    user.setAccessibilityLabel(Some(&NSString::from_str("User name")));
    let pass = NSSecureTextField::new(mtm);
    pass.setPlaceholderString(Some(&NSString::from_str("Password")));
    pass.setAccessibilityLabel(Some(&NSString::from_str("Password")));
    // SAFETY: a checkbox with no target or action.
    let remember =
        unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(REMEMBER), None, None, mtm) };
    remember.setAccessibilityLabel(Some(&NSString::from_str(REMEMBER)));
    remember.setState(if p.remember_default { NSControlStateValueOn } else { NSControlStateValueOff });
    remember.setHidden(!p.can_remember);

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setSpacing(8.0);
    for v in [&*user as &NSView, &pass] {
        stack.addArrangedSubview(v);
    }
    if p.can_remember {
        stack.addArrangedSubview(&remember);
    }
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(280.0, if p.can_remember { 86.0 } else { 56.0 })));
    alert.setAccessoryView(Some(&stack));
    alert.window().setInitialFirstResponder(Some(&user));

    let reply = Cell::new(Some(reply));
    let (user, pass, remember_box) = (user.clone(), pass.clone(), remember.clone());
    let handler = RcBlock::new(move |response: isize| {
        let sub = (response == NSAlertFirstButtonReturn).then(|| Submission {
            credential: Credential { user: user.stringValue().to_string(), pass: pass.stringValue().to_string() },
            remember: remember_box.state() == NSControlStateValueOn,
        });
        // Clear the field so the password does not outlive the sheet.
        pass.setStringValue(&NSString::from_str(""));
        if let Some(r) = reply.take() {
            r(sub);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(window, Some(&handler));
}

/// Answers a window's basic-auth challenges.
pub struct SheetAuth {
    pub window: u64,
    pub private: bool,
    pub profile: Box<dyn Fn() -> Uuid>,
    pub remember_default: Box<dyn Fn() -> bool>,
    pub store: Rc<dyn CredentialStore>,
    /// Says "Couldn't save to Keychain." (once).
    pub warn: Rc<dyn Fn()>,
}

impl AuthHost for SheetAuth {
    fn challenge(&self, c: AuthChallenge, reply: Box<dyn FnOnce(AuthAnswer)>) {
        let profile = (self.profile)();
        let prompt = match decide(&c, profile, self.private, (self.remember_default)(), &*self.store) {
            Decision::Reply(a) => return reply(a),
            Decision::Ask(p) => p,
        };
        let Some(b) = crate::features::window::find(self.window) else { return reply(AuthAnswer::Cancel) };
        let (private, store) = (self.private, self.store.clone());
        let warn = self.warn.clone();
        present(
            &b.window,
            &prompt,
            Box::new(move |sub| {
                let (answer, failed) = finish(&c, profile, private, &*store, sub);
                if failed {
                    warn();
                }
                reply(answer);
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_privacy::auth::MemoryStore;
    use std::cell::RefCell;

    fn chal(failures: u32) -> AuthChallenge {
        AuthChallenge {
            scheme: "http".into(),
            host: "intranet.test".into(),
            port: 80,
            realm: Some("Admin".into()),
            proxy: false,
            previous_failures: failures,
        }
    }

    fn saved(profile: Uuid) -> MemoryStore {
        let s = MemoryStore::default();
        s.put(&account(&key_for(&chal(0), profile)), "ann", "secret");
        s
    }

    #[test]
    fn auth_uses_saved_credential_without_prompt_once() {
        let p = Uuid::new_v4();
        let s = saved(p);
        assert_eq!(
            decide(&chal(0), p, false, false, &s),
            Decision::Reply(AuthAnswer::Credentials { user: "ann".into(), pass: "secret".into(), persist: false })
        );
        // Another profile has no such login.
        assert!(matches!(decide(&chal(0), Uuid::new_v4(), false, false, &s), Decision::Ask(_)));
    }

    #[test]
    fn second_challenge_deletes_stale_credential_and_prompts() {
        let p = Uuid::new_v4();
        let s = saved(p);
        let Decision::Ask(prompt) = decide(&chal(1), p, false, false, &s) else { panic!("should ask") };
        assert!(prompt.retry);
        assert_eq!(s.get(&account(&key_for(&chal(1), p))), None);
    }

    #[derive(Default)]
    struct Spy(RefCell<Vec<&'static str>>);
    impl CredentialStore for Spy {
        fn get(&self, _: &str) -> Option<(String, String)> {
            self.0.borrow_mut().push("get");
            Some(("x".into(), "y".into()))
        }
        fn put(&self, _: &str, _: &str, _: &str) -> bool {
            self.0.borrow_mut().push("put");
            true
        }
        fn delete(&self, _: &str) -> bool {
            self.0.borrow_mut().push("delete");
            true
        }
    }

    #[test]
    fn private_window_never_offers_remember_or_reads_store() {
        let spy = Spy::default();
        let p = Uuid::new_v4();
        for failures in [0, 1, 2] {
            let Decision::Ask(prompt) = decide(&chal(failures), p, true, true, &spy) else { panic!() };
            assert!(!prompt.can_remember && !prompt.remember_default);
        }
        let (a, failed) = finish(
            &chal(0),
            p,
            true,
            &spy,
            Some(Submission { credential: Credential { user: "u".into(), pass: "p".into() }, remember: true }),
        );
        assert!(matches!(a, AuthAnswer::Credentials { persist: false, .. }) && !failed);
        assert!(spy.0.borrow().is_empty(), "a private window never touches the store");
    }

    #[test]
    fn third_failure_cancels() {
        let s = MemoryStore::default();
        assert_eq!(decide(&chal(3), Uuid::new_v4(), false, false, &s), Decision::Reply(AuthAnswer::Cancel));
    }

    #[test]
    fn remember_is_opt_in_and_saves_after_the_sheet() {
        let (p, s) = (Uuid::new_v4(), MemoryStore::default());
        let sub = |remember| Submission { credential: Credential { user: "u".into(), pass: "p".into() }, remember };
        finish(&chal(0), p, false, &s, Some(sub(false)));
        assert!(s.get(&account(&key_for(&chal(0), p))).is_none());
        finish(&chal(0), p, false, &s, Some(sub(true)));
        assert_eq!(s.get(&account(&key_for(&chal(0), p))), Some(("u".into(), "p".into())));
        assert_eq!(finish(&chal(0), p, false, &s, None).0, AuthAnswer::Cancel);
    }

    #[test]
    fn realm_text_is_escaped_and_capped() {
        let nasty = format!("Line one\nLine two\u{7}\t{}", "x".repeat(500));
        let c = clean_realm(&nasty);
        assert!(!c.contains('\n') && !c.contains('\u{7}') && !c.contains('\t'));
        assert_eq!(c.chars().count(), REALM_MAX);
        assert!(c.ends_with('…') && c.starts_with("Line one Line two"));
        assert_eq!(clean_realm("  Admin  area "), "Admin area");
    }

    #[test]
    fn keychain_account_includes_profile() {
        let p = Uuid::new_v4();
        assert!(account(&key_for(&chal(0), p)).contains(&p.to_string()));
    }

    #[test]
    fn no_secret_in_debug_output() {
        let sub = Submission { credential: Credential { user: "ann".into(), pass: "hunter2".into() }, remember: true };
        assert!(!format!("{sub:?}").contains("hunter2"));
        let a = AuthAnswer::Credentials { user: "ann".into(), pass: "hunter2".into(), persist: true };
        assert!(!format!("{a:?} {:?}", decide(&chal(0), Uuid::new_v4(), false, false, &MemoryStore::default())).contains("hunter2"));
    }
}
