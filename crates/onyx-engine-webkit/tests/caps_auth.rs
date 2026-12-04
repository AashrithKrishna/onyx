//! Basic-auth challenges against a local 401 server, and the fingerprinting switch. Main
//! thread, no libtest harness.
#![cfg(target_os = "macos")]

mod support;

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::rc::Rc;

use onyx_engine::caps::{AuthAnswer, AuthChallenge, AuthHost};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::WebKitPage;
use onyx_engine_webkit::caps::auth::fingerprint_protection_available;
use support::*;

/// "ann:secret" in base64.
const GOOD: &str = "Basic YW5uOnNlY3JldA==";

/// A 401 server for realm "Test Realm"; 200 "welcome" only for the right header.
fn server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let ok = head
                    .lines()
                    .any(|l| l.eq_ignore_ascii_case(&format!("authorization: {GOOD}")));
                let reply = if ok {
                    http("200 OK", &[("Content-Type", "text/html")], b"welcome")
                } else {
                    http(
                        "401 Unauthorized",
                        &[
                            ("Content-Type", "text/html"),
                            ("WWW-Authenticate", "Basic realm=\"Test Realm\""),
                        ],
                        b"denied",
                    )
                };
                let _ = stream.write_all(&reply);
            });
        }
    });
    port
}

struct Script {
    answers: RefCell<Vec<AuthAnswer>>,
    seen: RefCell<Vec<AuthChallenge>>,
}

impl AuthHost for Script {
    fn challenge(&self, c: AuthChallenge, reply: Box<dyn FnOnce(AuthAnswer)>) {
        self.seen.borrow_mut().push(c);
        let a = {
            let mut q = self.answers.borrow_mut();
            if q.is_empty() {
                AuthAnswer::Cancel
            } else {
                q.remove(0)
            }
        };
        reply(a);
    }
}

fn creds(user: &str, pass: &str) -> AuthAnswer {
    AuthAnswer::Credentials {
        user: user.into(),
        pass: pass.into(),
        persist: false,
    }
}

fn setup(
    answers: Vec<AuthAnswer>,
) -> (
    WebKitPage,
    Rc<Script>,
    Rc<RefCell<Vec<PageEvent>>>,
    url::Url,
) {
    let port = server();
    // SAFETY: class getter on the main thread.
    let store = unsafe { objc2_web_kit::WKWebsiteDataStore::nonPersistentDataStore(main_thread()) };
    let page = WebKitPage::with_store(main_thread(), &store);
    let script = Rc::new(Script {
        answers: RefCell::new(answers),
        seen: RefCell::default(),
    });
    page.set_auth_host(script.clone());
    let events = record(&page);
    (
        page,
        script,
        events,
        url::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
    )
}

fn body(p: &WebKitPage) -> String {
    eval(p, "document.body.innerText").unwrap_or_default()
}

fn challenge_reaches_host_with_realm_and_port() {
    let (p, s, e, url) = setup(vec![creds("ann", "secret")]);
    assert!(load_and_wait(&p, &e, &url));
    let c = s.seen.borrow()[0].clone();
    assert_eq!(
        (
            c.scheme.as_str(),
            c.host.as_str(),
            Some(c.port),
            c.realm.as_deref()
        ),
        ("http", "127.0.0.1", url.port(), Some("Test Realm"))
    );
    assert!(!c.proxy && c.previous_failures == 0);
}

fn credentials_reply_loads_page() {
    let (p, _s, e, url) = setup(vec![creds("ann", "secret")]);
    assert!(load_and_wait(&p, &e, &url));
    assert_eq!(body(&p).trim(), "welcome");
}

fn cancel_reply_shows_failure_not_loop() {
    let (p, s, e, url) = setup(vec![AuthAnswer::Cancel]);
    p.load(&url);
    pump_for(1500);
    assert_eq!(s.seen.borrow().len(), 1, "a cancel must not ask again");
    println!("note: events after cancel: {:?}", e.borrow());
}

fn previous_failures_counts_up() {
    let (p, s, e, url) = setup(vec![
        creds("ann", "wrong"),
        creds("ann", "wrong"),
        AuthAnswer::Cancel,
    ]);
    p.load(&url);
    assert!(pump_until(15, || s.seen.borrow().len() >= 3));
    let counts: Vec<u32> = s
        .seen
        .borrow()
        .iter()
        .map(|c| c.previous_failures)
        .collect();
    assert_eq!(counts[..3], [0, 1, 2]);
    let _ = e;
}

fn no_host_uses_default_handling() {
    let port = server();
    // SAFETY: class getter on the main thread.
    let store = unsafe { objc2_web_kit::WKWebsiteDataStore::nonPersistentDataStore(main_thread()) };
    let page = WebKitPage::with_store(main_thread(), &store);
    let events = record(&page);
    let url = url::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    assert!(load_and_wait(&page, &events, &url));
    assert_eq!(body(&page).trim(), "denied");
}

struct Drops;
impl AuthHost for Drops {
    fn challenge(&self, _c: AuthChallenge, _reply: Box<dyn FnOnce(AuthAnswer)>) {}
}

fn dropped_auth_reply_still_answers_webkit() {
    let port = server();
    // SAFETY: class getter on the main thread.
    let store = unsafe { objc2_web_kit::WKWebsiteDataStore::nonPersistentDataStore(main_thread()) };
    let page = WebKitPage::with_store(main_thread(), &store);
    page.set_auth_host(Rc::new(Drops));
    let events = record(&page);
    let url = url::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    // Before the guard WebKit aborted here ("completion handler was not called").
    assert!(load_and_wait(&page, &events, &url));
    assert_eq!(body(&page).trim(), "denied");
}

fn fingerprint_setter_reports_availability() {
    let (p, _s, _e, _u) = setup(vec![]);
    assert_eq!(
        p.set_fingerprint_protection(true),
        fingerprint_protection_available()
    );
    assert_eq!(
        p.set_fingerprint_protection(false),
        fingerprint_protection_available()
    );
}

fn reload_without_protection_is_one_shot() {
    let (p, _s, e, url) = setup(vec![
        creds("ann", "secret"),
        creds("ann", "secret"),
        creds("ann", "secret"),
    ]);
    p.set_fingerprint_protection(true);
    assert!(load_and_wait(&p, &e, &url));
    let before = count(&e, &PageEvent::LoadFinished);
    p.reload_without_fingerprint_protection();
    assert!(pump_until(15, || count(&e, &PageEvent::LoadFinished) > before));
    // The next load works as normal, whether or not the switch exists here.
    assert!(load_and_wait(&p, &e, &url));
}

fn main() {
    main_thread();
    run(
        "caps_auth",
        &[
            (
                "challenge_reaches_host_with_realm_and_port",
                challenge_reaches_host_with_realm_and_port,
            ),
            ("credentials_reply_loads_page", credentials_reply_loads_page),
            (
                "cancel_reply_shows_failure_not_loop",
                cancel_reply_shows_failure_not_loop,
            ),
            ("previous_failures_counts_up", previous_failures_counts_up),
            (
                "dropped_auth_reply_still_answers_webkit",
                dropped_auth_reply_still_answers_webkit,
            ),
            (
                "no_host_uses_default_handling",
                no_host_uses_default_handling,
            ),
            (
                "fingerprint_setter_reports_availability",
                fingerprint_setter_reports_availability,
            ),
            (
                "reload_without_protection_is_one_shot",
                reload_without_protection_is_one_shot,
            ),
        ],
    );
}
