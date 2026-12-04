//! Certificate errors and session exceptions on a real WKWebView, against `openssl s_server`
//! with a throwaway self-signed certificate for localhost.

mod support;

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;

use onyx_engine::{CertErrorKind, PageEvent, PageView};
use onyx_engine_webkit::WebKitPage;
use support::*;

const OPENSSL: &str = "/opt/homebrew/bin/openssl";

struct TlsServer {
    child: Child,
    port: u16,
    _dir: tempfile::TempDir,
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn openssl() -> Option<&'static str> {
    [OPENSSL, "/usr/bin/openssl"]
        .into_iter()
        .find(|p| Path::new(p).exists())
}

/// Serves `index.html` (a full HTTP response with an HSTS header) over TLS on a free port.
fn tls_server() -> TlsServer {
    let bin = openssl().expect("openssl");
    let dir = tempfile::tempdir().unwrap();
    let ok = Command::new(bin)
        .current_dir(dir.path())
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=localhost",
            "-days",
            "2",
            "-keyout",
            "key.pem",
            "-out",
            "cert.pem",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok, "openssl made a certificate");
    std::fs::write(
        dir.path().join("index.html"),
        "HTTP/1.0 200 OK\r\nContent-Type: text/html\r\nStrict-Transport-Security: max-age=600\r\n\r\n<title>secret</title>body",
    )
    .unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let child = Command::new(bin)
        .current_dir(dir.path())
        .args([
            "s_server", "-quiet", "-HTTP", "-cert", "cert.pem", "-key", "key.pem", "-accept",
        ])
        .arg(port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Wait until it listens.
    assert!(pump_until(10, || std::net::TcpStream::connect((
        "127.0.0.1",
        port
    ))
    .is_ok()));
    TlsServer {
        child,
        port,
        _dir: dir,
    }
}

fn url(port: u16) -> url::Url {
    url::Url::parse(&format!("https://localhost:{port}/index.html")).unwrap()
}

fn cert_error(events: &[PageEvent]) -> Option<CertErrorKind> {
    events.iter().find_map(|e| match e {
        PageEvent::CertificateError { kind, .. } => Some(*kind),
        _ => None,
    })
}

fn untrusted_certificate_emits_certificate_error() {
    let s = tls_server();
    let page = WebKitPage::new(main_thread());
    page.set_host(Rc::new(TestHost::default()));
    let events = record(&page);
    page.load(&url(s.port));
    assert!(pump_until(15, || cert_error(&events.borrow()).is_some()));
    assert!(matches!(
        cert_error(&events.borrow()),
        Some(CertErrorKind::Untrusted | CertErrorKind::UnknownRoot)
    ));
    assert!(
        !events
            .borrow()
            .iter()
            .any(|e| matches!(e, PageEvent::LoadFailed { .. }))
    );
}

fn allowing(port: u16) -> TestHost {
    TestHost {
        cert_ok: Some(Box::new(move |h, p| h == "localhost" && p == port)),
        ..TestHost::default()
    }
}

fn exception_lets_the_page_load() {
    let s = tls_server();
    let page = WebKitPage::new(main_thread());
    page.set_host(Rc::new(TestHost::default()));
    let events = record(&page);
    page.load(&url(s.port));
    assert!(pump_until(15, || cert_error(&events.borrow()).is_some()));
    // The user proceeds: the host now has the exception.
    page.set_host(Rc::new(allowing(s.port)));
    page.reload_after_exception();
    assert!(pump_until(15, || count(&events, &PageEvent::LoadFinished) > 0));
    assert_eq!(eval(&page, "document.title").as_deref(), Some("secret"));
}

fn exception_is_not_used_for_another_port() {
    let a = tls_server();
    let b = tls_server();
    let page = WebKitPage::new(main_thread());
    page.set_host(Rc::new(allowing(a.port)));
    let events = record(&page);
    page.load(&url(b.port));
    assert!(pump_until(15, || cert_error(&events.borrow()).is_some()));
    assert_eq!(count(&events, &PageEvent::LoadFinished), 0);
}

fn hsts_header_over_https_reaches_host() {
    let s = tls_server();
    let page = WebKitPage::new(main_thread());
    let host = Rc::new(allowing(s.port));
    page.set_host(host.clone());
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &url(s.port)));
    assert_eq!(
        host.hsts.borrow().first(),
        Some(&("localhost".to_string(), "max-age=600".to_string()))
    );
}

fn safe_browsing_flag_is_on() {
    assert!(WebKitPage::new(main_thread()).safe_browsing_enabled());
}

fn main() {
    if openssl().is_none() {
        println!("challenge: skipped, no openssl");
        return;
    }
    run(
        "challenge",
        &[
            (
                "untrusted_certificate_emits_certificate_error",
                untrusted_certificate_emits_certificate_error,
            ),
            ("exception_lets_the_page_load", exception_lets_the_page_load),
            (
                "exception_is_not_used_for_another_port",
                exception_is_not_used_for_another_port,
            ),
            (
                "hsts_header_over_https_reaches_host",
                hsts_header_over_https_reaches_host,
            ),
            ("safe_browsing_flag_is_on", safe_browsing_flag_is_on),
        ],
    );
}
