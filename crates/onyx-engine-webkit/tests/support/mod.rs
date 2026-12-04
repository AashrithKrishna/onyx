//! Shared main-thread harness for the `harness = false` WebKit tests: a run loop pump, a
//! 127.0.0.1 HTTP server, an event recorder and a tiny runner.
#![allow(dead_code, reason = "each test binary uses a different part")]

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::WebKitPage;

pub fn main_thread() -> MainThreadMarker {
    let mtm = MainThreadMarker::new().expect("tests run on the main thread");
    NSApplication::sharedApplication(mtm)
        .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    mtm
}

/// Spins the main run loop until `done` or the timeout; returns whether `done` became true.
pub fn pump_until(timeout_secs: u64, done: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(timeout_secs);
    while !done() {
        if Instant::now() > end {
            return false;
        }
        let date = NSDate::dateWithTimeIntervalSinceNow(0.02);
        // SAFETY: running the current (main) thread's run loop in the default mode.
        unsafe { NSRunLoop::currentRunLoop().runMode_beforeDate(NSDefaultRunLoopMode, &date) };
    }
    true
}

/// Spins the run loop for `ms` milliseconds.
pub fn pump_for(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    pump_until(ms / 1000 + 2, || Instant::now() > end);
}

pub type Respond = dyn Fn(&str) -> Vec<u8> + Send + Sync;

/// An HTTP/1.0 server on 127.0.0.1 that records each request path.
pub struct LocalServer {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl LocalServer {
    pub fn new(respond: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> LocalServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let respond: Arc<Respond> = Arc::new(respond);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (seen, respond) = (seen.clone(), respond.clone());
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
                    let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                    seen.lock().unwrap().push(path.clone());
                    let _ = stream.write_all(&respond(&path));
                });
            }
        });
        LocalServer { port, requests }
    }

    pub fn url(&self, path: &str) -> url::Url {
        url::Url::parse(&format!("http://127.0.0.1:{}{path}", self.port)).unwrap()
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    pub fn requested(&self, path: &str) -> bool {
        self.requests().iter().any(|p| p == path)
    }
}

/// A full HTTP/1.0 response.
pub fn http(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.0 {status}\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("Connection: close\r\n\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(body);
    out
}

pub fn html(body: &str) -> Vec<u8> {
    http("200 OK", &[("Content-Type", "text/html")], body.as_bytes())
}

/// Records every event a page sends.
pub fn record(page: &WebKitPage) -> Rc<RefCell<Vec<PageEvent>>> {
    let events = Rc::new(RefCell::new(Vec::new()));
    let e = events.clone();
    page.set_event_sink(Box::new(move |ev| e.borrow_mut().push(ev)));
    events
}

pub fn count(events: &RefCell<Vec<PageEvent>>, want: &PageEvent) -> usize {
    events.borrow().iter().filter(|e| *e == want).count()
}

/// Loads `url` and waits for `LoadFinished`.
pub fn load_and_wait(page: &WebKitPage, events: &RefCell<Vec<PageEvent>>, url: &url::Url) -> bool {
    let before = count(events, &PageEvent::LoadFinished);
    page.load(url);
    pump_until(15, || count(events, &PageEvent::LoadFinished) > before)
}

/// Runs the JavaScript `src` and returns its string result.
pub fn eval(page: &WebKitPage, src: &str) -> Option<String> {
    use block2::RcBlock;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSError, NSString};
    let out: Rc<RefCell<Option<Option<String>>>> = Rc::default();
    let o = out.clone();
    let block = RcBlock::new(move |r: *mut AnyObject, _e: *mut NSError| {
        // SAFETY: WebKit passes the result object or nil.
        let s = unsafe { r.as_ref() }
            .and_then(|o| o.downcast_ref::<NSString>())
            .map(|s| s.to_string());
        *o.borrow_mut() = Some(s);
    });
    // SAFETY: the block lives until WebKit calls it on the main thread.
    unsafe {
        page.web_view()
            .evaluateJavaScript_completionHandler(&NSString::from_str(src), Some(&block))
    };
    pump_until(10, || out.borrow().is_some());
    out.borrow_mut().take().flatten()
}

/// Runs each test, prints the results, and exits non-zero if any failed.
pub fn run(name: &str, tests: &[(&str, fn())]) {
    let mut failed = 0;
    for (test, f) in tests {
        match std::panic::catch_unwind(f) {
            Ok(()) => println!("ok: {name}::{test}"),
            Err(_) => {
                eprintln!("FAILED: {name}::{test}");
                failed += 1;
            }
        }
    }
    println!("{name}: {} passed, {failed} failed", tests.len() - failed);
    std::process::exit(if failed == 0 { 0 } else { 1 });
}

use std::path::{Path, PathBuf};

use onyx_engine::{
    Autoplay, DownloadAnswer, DownloadRequest, MediaRequest, NavDecision, NavKind, NavRequest,
    PageHost,
};

type Pred<T> = Box<dyn Fn(&T) -> bool>;
type Decide = Box<dyn Fn(&NavRequest) -> NavDecision>;
type CertOk = Box<dyn Fn(&str, u16) -> bool>;

/// A `PageHost` whose answers each test sets, and which records what it was asked.
#[derive(Default)]
pub struct TestHost {
    pub decide: Option<Decide>,
    pub exempt: Option<Pred<url::Url>>,
    pub script: Option<String>,
    /// Reply to the cosmetic script request after this many milliseconds.
    pub script_delay_ms: u64,
    pub cert_ok: Option<CertOk>,
    pub save_to: Option<PathBuf>,
    pub autoplay: Autoplay,
    pub media_answer: bool,
    pub kinds: RefCell<Vec<NavKind>>,
    pub hsts: RefCell<Vec<(String, String)>>,
    pub downloads: RefCell<Vec<DownloadRequest>>,
    pub finished: RefCell<Vec<(PathBuf, Result<(), String>)>>,
    pub media: RefCell<Vec<MediaRequest>>,
}

thread_local! {
    static LATE: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
}

fn run_late() {
    let late = LATE.with(|l| std::mem::take(&mut *l.borrow_mut()));
    for f in late {
        f();
    }
}

impl PageHost for TestHost {
    fn decide_navigation(&self, req: &NavRequest) -> NavDecision {
        self.kinds.borrow_mut().push(req.kind);
        self.decide.as_ref().map_or(NavDecision::Allow, |d| d(req))
    }
    fn exempt_from_blocking(&self, url: &url::Url) -> bool {
        self.exempt.as_ref().is_some_and(|e| e(url))
    }
    fn cosmetic_script(&self, _url: &url::Url, reply: Box<dyn FnOnce(Option<String>)>) {
        let script = self.script.clone();
        if self.script_delay_ms == 0 {
            return reply(script);
        }
        LATE.with(|l| l.borrow_mut().push(Box::new(move || reply(script))));
        let when =
            dispatch2::DispatchTime::try_from(Duration::from_millis(self.script_delay_ms)).unwrap();
        let _ = dispatch2::DispatchQueue::main().after(when, run_late);
    }
    fn media_capture(&self, req: MediaRequest, reply: Box<dyn FnOnce(bool)>) {
        self.media.borrow_mut().push(req);
        reply(self.media_answer)
    }
    fn autoplay(&self, _url: &url::Url) -> Autoplay {
        self.autoplay
    }
    fn cert_exception(&self, host: &str, port: u16) -> bool {
        self.cert_ok.as_ref().is_some_and(|c| c(host, port))
    }
    fn note_hsts(&self, host: &str, header: &str) {
        self.hsts.borrow_mut().push((host.into(), header.into()));
    }
    fn download(&self, req: DownloadRequest, reply: Box<dyn FnOnce(DownloadAnswer)>) {
        self.downloads.borrow_mut().push(req);
        reply(match &self.save_to {
            Some(p) => DownloadAnswer::Save(p.clone()),
            None => DownloadAnswer::Cancel,
        })
    }
    fn download_finished(&self, path: &Path, result: Result<(), String>) {
        self.finished
            .borrow_mut()
            .push((path.to_path_buf(), result));
    }
}

/// Runs `start` with a callback and pumps the run loop until the callback fires.
pub fn wait<T: 'static>(start: impl FnOnce(Box<dyn FnOnce(T)>)) -> T {
    let slot: Rc<RefCell<Option<T>>> = Rc::default();
    let s = slot.clone();
    start(Box::new(move |v| *s.borrow_mut() = Some(v)));
    assert!(
        pump_until(15, || slot.borrow().is_some()),
        "timed out waiting for a callback"
    );
    slot.borrow_mut().take().unwrap()
}
