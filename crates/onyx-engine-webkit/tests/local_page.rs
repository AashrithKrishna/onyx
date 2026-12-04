//! Main-thread WebKit test (no libtest harness) for `LocalPage`: messages only from the main
//! frame, no way off the origin (navigation, fetch, XHR, window.open), and nothing after
//! `destroy`. Exits 0 on success, 1 on a failed check, 4 on timeout.

use std::cell::RefCell;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::exit;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSString;
use onyx_engine_webkit::local_page::LocalPage;

thread_local! {
    static GOT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static PAGE: RefCell<Option<LocalPage>> = const { RefCell::new(None) };
    static VIEW: RefCell<Option<objc2::rc::Retained<objc2_web_kit::WKWebView>>> = const { RefCell::new(None) };
}

fn got() -> Vec<String> {
    GOT.with(|g| g.borrow().clone())
}

fn check(name: &str, ok: bool) {
    if ok {
        println!("ok: {name}");
    } else {
        eprintln!("FAILED: {name} (messages: {:?})", got());
        exit(1);
    }
}

fn after(ms: u64, f: impl FnOnce() + Send + 'static) {
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_millis(ms)).unwrap(),
        f,
    );
}

fn post(js: &str) {
    PAGE.with(|p| p.borrow().as_ref().unwrap().post(js));
}

fn main() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/local_page");
    let page = LocalPage::new(
        mtm,
        root,
        "welcome",
        Box::new(|m| GOT.with(|g| g.borrow_mut().push(m.to_owned()))),
    );
    page.load("ping.html");
    PAGE.with(|p| *p.borrow_mut() = Some(page));

    after(2000, move || {
        check(
            "accepts_message_from_main_frame",
            got().contains(&"main".into()),
        );
        check(
            "drops_message_from_iframe",
            !got().contains(&"frame".into()),
        );
        post("say('posted'); say('frame-ran-' + window.frameRan);");
        let base = format!("http://127.0.0.1:{port}");
        post(&format!(
            "fetch('{base}/f').then(() => say('fetch-ok'), () => say('fetch-blocked'));
             const x = new XMLHttpRequest();
             x.onload = () => say('xhr-ok'); x.onerror = () => say('xhr-blocked');
             try {{ x.open('GET', '{base}/x'); x.send(); }} catch (e) {{ say('xhr-blocked'); }}
             say(window.open('{base}/w') === null ? 'open-null' : 'open-window');"
        ));
        after(1500, move || {
            check(
                "post_runs_js_only_in_this_page",
                got().contains(&"posted".into()),
            );
            // The iframe really ran and tried to post, so the drop above means something.
            check(
                "iframe_script_ran",
                got().contains(&"frame-ran-true".into()),
            );
            check(
                "blocks_fetch_and_xhr",
                got().contains(&"fetch-blocked".into()) && got().contains(&"xhr-blocked".into()),
            );
            check(
                "window_open_is_refused",
                got().contains(&"open-null".into()),
            );
            post(&format!("location = '{base}/nav';"));
            after(2000, move || {
                post("say('still-here')");
                after(800, move || {
                    check(
                        "blocks_navigation_off_origin",
                        got().contains(&"still-here".into()) && listener.accept().is_err(),
                    );
                    let page = PAGE.with(|p| p.borrow_mut().take().unwrap());
                    let view = page.view();
                    page.destroy();
                    let before = got().len();
                    // SAFETY: main thread; no completion handler.
                    unsafe {
                        view.evaluateJavaScript_completionHandler(
                            &NSString::from_str(
                                "try { window.webkit.messageHandlers.onyx.postMessage('late'); } catch (e) {}",
                            ),
                            None,
                        )
                    };
                    VIEW.with(|v| *v.borrow_mut() = Some(view));
                    after(1000, move || {
                        check("destroy_releases_the_handler", got().len() == before);
                        exit(0);
                    });
                });
            });
        });
    });
    after(30_000, || {
        eprintln!("timeout");
        exit(4);
    });
    app.run();
}
