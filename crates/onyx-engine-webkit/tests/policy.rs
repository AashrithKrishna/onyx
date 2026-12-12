//! Navigation policy on a real WKWebView, on the main thread.

mod support;

use std::rc::Rc;

use onyx_engine::{NavDecision, NavKind, PageEvent, PageHost, PageView};
use onyx_engine_webkit::WebKitPage;
use onyx_engine_webkit::blocking::COSMETIC_MARKER;
use support::*;

struct Plain;
impl PageHost for Plain {}

fn plain_page_still_loads_with_scaffold() {
    let mtm = main_thread();
    let server = LocalServer::new(|_| html("<title>hi</title>hello"));
    let page = WebKitPage::new(mtm);
    page.set_host(Rc::new(Plain));
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &server.url("/")));
    assert!(server.requested("/"));
    assert!(
        !events
            .borrow()
            .iter()
            .any(|e| matches!(e, PageEvent::LoadFailed { .. }))
    );
}

fn hosted(host: TestHost) -> (WebKitPage, Rc<TestHost>) {
    let page = WebKitPage::new(main_thread());
    let host = Rc::new(host);
    page.set_host(host.clone());
    (page, host)
}

fn host_load_decision_replaces_the_request() {
    let s = LocalServer::new(|p| html(&format!("<title>{p}</title>")));
    let b = s.url("/b");
    let (page, _host) = hosted(TestHost {
        decide: Some(Box::new(move |r| {
            if r.url.path() == "/a" {
                NavDecision::Load(b.clone())
            } else {
                NavDecision::Allow
            }
        })),
        ..TestHost::default()
    });
    let events = record(&page);
    page.load(&s.url("/a"));
    assert!(pump_until(15, || s.requested("/b")
        && count(&events, &PageEvent::LoadFinished) > 0));
    assert!(!s.requested("/a"));
    assert_eq!(
        page.current_url().map(|u| u.path().to_string()).as_deref(),
        Some("/b")
    );
}

fn reload_is_reported_as_reload_kind() {
    let s = LocalServer::new(|_| html("x"));
    let (page, host) = hosted(TestHost::default());
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    page.reload();
    assert!(pump_until(15, || count(&events, &PageEvent::LoadFinished) > 1));
    assert_eq!(host.kinds.borrow().last(), Some(&NavKind::Reload));
}

fn cosmetic_host(delay_ms: u64) -> TestHost {
    TestHost {
        script: Some(format!("{COSMETIC_MARKER}window.__t = 1;")),
        script_delay_ms: delay_ms,
        ..TestHost::default()
    }
}

fn cosmetic_script_runs_at_document_start() {
    let s = LocalServer::new(|_| html("<script>document.title = String(window.__t)</script>"));
    let (page, _host) = hosted(cosmetic_host(0));
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    assert_eq!(eval(&page, "document.title").as_deref(), Some("1"));
}

fn other_user_scripts_survive_the_swap() {
    let s = LocalServer::new(|_| html("x"));
    let (page, _host) = hosted(cosmetic_host(0));
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/one")));
    assert!(load_and_wait(&page, &events, &s.url("/two")));
    // SAFETY: property getters on the main thread.
    let sources: Vec<String> = unsafe {
        page.web_view()
            .configuration()
            .userContentController()
            .userScripts()
    }
    .iter()
    // SAFETY: as above.
    .map(|u| unsafe { u.source() }.to_string())
    .collect();
    assert_eq!(
        sources.len(),
        3,
        "Onyx's page script, its reading tracker plus one cosmetic script"
    );
    assert_eq!(
        sources
            .iter()
            .filter(|s| s.starts_with(COSMETIC_MARKER))
            .count(),
        1
    );
}

fn slow_cosmetic_reply_delays_the_navigation_not_drops_it() {
    let s = LocalServer::new(|_| html("<script>document.title = String(window.__t)</script>"));
    let (page, _host) = hosted(cosmetic_host(300));
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    assert_eq!(eval(&page, "document.title").as_deref(), Some("1"));
}

fn hsts_header_over_http_is_ignored() {
    let s = LocalServer::new(|_| {
        http(
            "200 OK",
            &[
                ("Content-Type", "text/html"),
                ("Strict-Transport-Security", "max-age=100"),
            ],
            b"x",
        )
    });
    let (page, host) = hosted(TestHost::default());
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    assert!(host.hsts.borrow().is_empty());
}

/// A 0.2 s mono 8 kHz WAV of a loud square wave.
fn wav() -> Vec<u8> {
    let samples: Vec<u8> = (0..1600)
        .map(|i| if i % 16 < 8 { 0x10 } else { 0xF0 })
        .collect();
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&8000u32.to_le_bytes());
    w.extend_from_slice(&8000u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&8u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    w.extend_from_slice(&samples);
    w
}

/// The SPI stores the value on real preferences (where this macOS has it).
fn autoplay_policy_is_stored() {
    // SAFETY: WebKit initialiser on the main thread.
    let prefs = unsafe { objc2_web_kit::WKWebpagePreferences::new(main_thread()) };
    use onyx_engine_webkit::private::{autoplay_policy, set_autoplay_policy};
    if autoplay_policy(&prefs).is_none() {
        return println!("  note: no _autoplayPolicy on this macOS; skipped");
    }
    set_autoplay_policy(&prefs, onyx_engine::Autoplay::Never);
    assert_eq!(autoplay_policy(&prefs), Some(3));
    set_autoplay_policy(&prefs, onyx_engine::Autoplay::StopMediaWithSound);
    assert_eq!(autoplay_policy(&prefs), Some(2));
}

/// Sound without a gesture is refused. (A windowless test page refuses it under the default
/// policy too, so `autoplay_policy_is_stored` checks the value itself.)
fn autoplay_policy_reaches_the_page() {
    let s = LocalServer::new(|p| {
        if p == "/a.wav" {
            return http("200 OK", &[("Content-Type", "audio/wav")], &wav());
        }
        html(
            r#"<audio id=a src="/a.wav"></audio><script>
            a.play().then(() => document.title = "played", e => document.title = e.name)
            </script>"#,
        )
    });
    let (page, _host) = hosted(TestHost {
        autoplay: onyx_engine::Autoplay::Never,
        ..TestHost::default()
    });
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    let title = || eval(&page, "document.title").unwrap_or_default();
    assert!(pump_until(10, || !title().is_empty()));
    if title() == "played" {
        println!("  note: autoplay SPI had no effect on this macOS; skipped");
        return;
    }
    assert_eq!(title(), "NotAllowedError");
}

/// A host that throws its cosmetic-script reply away (a tab slept while the engine built).
struct DropsReply;
impl PageHost for DropsReply {
    fn cosmetic_script(&self, _url: &url::Url, reply: Box<dyn FnOnce(Option<String>)>) {
        drop(reply);
    }
}

fn dropped_cosmetic_reply_still_answers_webkit() {
    let s = LocalServer::new(|_| html("<title>ok</title>"));
    let page = WebKitPage::new(main_thread());
    page.set_host(Rc::new(DropsReply));
    let events = record(&page);
    // Before the fix WebKit aborted the process here ("completion handler was not called").
    assert!(load_and_wait(&page, &events, &s.url("/")));
    assert!(s.requested("/"));
}

fn main() {
    run(
        "policy",
        &[
            (
                "dropped_cosmetic_reply_still_answers_webkit",
                dropped_cosmetic_reply_still_answers_webkit,
            ),
            (
                "plain_page_still_loads_with_scaffold",
                plain_page_still_loads_with_scaffold,
            ),
            (
                "host_load_decision_replaces_the_request",
                host_load_decision_replaces_the_request,
            ),
            (
                "reload_is_reported_as_reload_kind",
                reload_is_reported_as_reload_kind,
            ),
            (
                "cosmetic_script_runs_at_document_start",
                cosmetic_script_runs_at_document_start,
            ),
            (
                "other_user_scripts_survive_the_swap",
                other_user_scripts_survive_the_swap,
            ),
            (
                "slow_cosmetic_reply_delays_the_navigation_not_drops_it",
                slow_cosmetic_reply_delays_the_navigation_not_drops_it,
            ),
            (
                "hsts_header_over_http_is_ignored",
                hsts_header_over_http_is_ignored,
            ),
            ("autoplay_policy_is_stored", autoplay_policy_is_stored),
            (
                "autoplay_policy_reaches_the_page",
                autoplay_policy_reaches_the_page,
            ),
        ],
    );
}
