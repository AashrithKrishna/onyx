//! Step 8 de-risk probe: Bitwarden from the Chrome Web Store, in two data stores at once.
//!
//! `cargo run -p onyx-extensions-mac --example bitwarden_probe`
//!
//! Installs into `$ONYX_DATA_DIR` (or a fresh temp dir), makes two throwaway-named persistent
//! stores A and B, and prints one PASS/FAIL line per check. Windowless: web views load
//! offscreen, so the probe never shows anything or touches other apps. Both stores are removed
//! at the end; WebKit still leaves empty folders in `~/Library/WebKit/bitwarden_probe`, which
//! is safe to delete. It never types credentials.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_foundation::{
    NSDate, NSError, NSPoint, NSRect, NSRunLoop, NSSize, NSString, NSURL, NSURLRequest, NSUUID,
};
use objc2_web_kit::{
    WKContentWorld, WKWebExtensionController, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};
use onyx_extensions_mac::controllers::Controllers;
use onyx_extensions_mac::registry::Registry;
use onyx_extensions_mac::{biometric, native, port, webstore};

const BW: &str = biometric::CHROME_ID;
const LOGIN: &str = "https://onyx-probe.example/login";
const FORM: &str = "<form><input name=email type=email autocomplete=username>\
                    <input name=password type=password autocomplete=current-password></form>";

fn pump_until(limit: Duration, done: impl Fn() -> bool) -> bool {
    let end = Instant::now() + limit;
    while !done() {
        if Instant::now() > end {
            return false;
        }
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
    }
    true
}

fn report(name: &str, ok: bool, detail: &str) {
    println!(
        "{} {name}{}",
        if ok { "PASS" } else { "FAIL" },
        if detail.is_empty() {
            String::new()
        } else {
            format!(" ({detail})")
        }
    );
}

/// Runs `body` as an async function in `view`'s page and waits for its string result.
fn call_js(mtm: MainThreadMarker, view: &WKWebView, body: &str) -> Result<String, String> {
    let out: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
    let sink = Rc::clone(&out);
    let done = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
        // SAFETY: WebKit passes valid objects or nil.
        let r = match unsafe { (value.as_ref(), error.as_ref()) } {
            (_, Some(e)) => Err(e.localizedDescription().to_string()),
            (Some(v), None) => Ok(v
                .downcast_ref::<NSString>()
                .map(|s| s.to_string())
                .unwrap_or_default()),
            (None, None) => Ok(String::new()),
        };
        *sink.borrow_mut() = Some(r);
    });
    // SAFETY: main-thread call with a valid body, world and block.
    unsafe {
        view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
            &NSString::from_str(body),
            None,
            None,
            &WKContentWorld::pageWorld(mtm),
            Some(&done),
        )
    };
    pump_until(Duration::from_secs(10), || out.borrow().is_some());
    out.take().unwrap_or(Err("timed out".into()))
}

fn web_view(mtm: MainThreadMarker, config: &WKWebViewConfiguration) -> Retained<WKWebView> {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 600.0));
    // SAFETY: initialiser on the main thread.
    unsafe { WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, config) }
}

fn main() {
    let mtm = MainThreadMarker::new().expect("examples run on the main thread");
    let _keep;
    let data_dir: PathBuf = match std::env::var_os("ONYX_DATA_DIR") {
        Some(d) => d.into(),
        None => {
            let t = tempfile::tempdir().expect("temp dir");
            let p = t.path().to_path_buf();
            _keep = t;
            p
        }
    };
    println!("data dir: {}", data_dir.display());

    if Registry::load(&data_dir).get(BW).is_none() {
        let installed = webstore::download(BW).and_then(|crx| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            webstore::install_crx(&data_dir, BW, &crx, now)
        });
        match installed {
            Ok(i) => report(
                "installed from the Chrome Web Store",
                true,
                &format!("{} {}", i.name, i.version),
            ),
            Err(e) => {
                report("installed from the Chrome Web Store", false, &e.to_string());
                return;
            }
        }
    }

    let controllers = Controllers::new(mtm, data_dir.clone());
    // SAFETY: class methods on the main thread with fresh UUIDs.
    let ids = [NSUUID::UUID(), NSUUID::UUID()];
    let stores: Vec<Retained<WKWebsiteDataStore>> = ids
        .iter()
        .map(|id| unsafe { WKWebsiteDataStore::dataStoreForIdentifier(id, mtm) })
        .collect();
    let ctrls: Vec<Retained<WKWebExtensionController>> = stores
        .iter()
        .map(|s| controllers.controller_for(s))
        .collect();

    let loaded = pump_until(Duration::from_secs(20), || {
        ctrls.iter().all(|c| {
            controllers
                .context(c, BW)
                .is_some_and(|x| unsafe { x.isLoaded() })
        })
    });
    report("loaded in both", loaded, "");
    if !loaded {
        cleanup(mtm, ids.to_vec(), stores, ctrls, controllers);
        return;
    }
    let contexts: Vec<_> = ctrls
        .iter()
        .map(|c| controllers.context(c, BW).unwrap())
        .collect();

    // Background.
    let results: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    for ctx in &contexts {
        let sink = Rc::clone(&results);
        let block = RcBlock::new(move |e: *mut NSError| {
            // SAFETY: WebKit passes a valid error or nil.
            sink.borrow_mut()
                .push(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        // SAFETY: main-thread call with a valid block.
        unsafe { ctx.loadBackgroundContentWithCompletionHandler(&block) };
    }
    pump_until(Duration::from_secs(20), || {
        results.borrow().len() == contexts.len()
    });
    let errors: Vec<String> = results.borrow().iter().flatten().cloned().collect();
    report(
        "background started",
        results.borrow().len() == 2 && errors.is_empty(),
        &errors.join("; "),
    );

    // Content scripts, and a login form in each store's page.
    let url = NSURL::URLWithString(&NSString::from_str(LOGIN)).unwrap();
    // SAFETY: getter on the main thread.
    let injected = contexts
        .iter()
        .all(|c| unsafe { c.hasInjectedContentForURL(&url) });
    report("content injected", injected, LOGIN);
    let pages: Vec<_> = stores
        .iter()
        .zip(&ctrls)
        .map(|(store, ctrl)| {
            // SAFETY: WebKit setters on the main thread.
            let config = unsafe {
                let c = WKWebViewConfiguration::new(mtm);
                c.setWebsiteDataStore(store);
                c.setWebExtensionController(Some(ctrl));
                c
            };
            let view = web_view(mtm, &config);
            // SAFETY: main-thread load of a static string.
            unsafe { view.loadHTMLString_baseURL(&NSString::from_str(FORM), Some(&url)) };
            view
        })
        .collect();

    // chrome.storage per store: write A's name in A and B's in B, then read both back.
    let popup = Registry::load(&data_dir)
        .get(BW)
        .map(|i| Registry::package_dir(&data_dir, i).join("manifest.json"))
        .and_then(|m| std::fs::read(m).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|m| m["action"]["default_popup"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "popup/index.html".into());
    let ext_views: Vec<_> = contexts
        .iter()
        .map(|ctx| {
            // SAFETY: getters and a load on the main thread.
            unsafe {
                let config = ctx
                    .webViewConfiguration()
                    .expect("loaded context has a configuration");
                let view = web_view(mtm, &config);
                let page = ctx
                    .baseURL()
                    .URLByAppendingPathComponent(&NSString::from_str(&popup))
                    .unwrap();
                view.loadRequest(&NSURLRequest::requestWithURL(&page));
                view
            }
        })
        .collect();
    pump_until(Duration::from_secs(5), || {
        ext_views.iter().all(|v| unsafe { !v.isLoading() })
    });
    let names = ["A", "B"];
    let mut writes = Vec::new();
    for (view, name) in ext_views.iter().zip(names) {
        writes.push(call_js(
            mtm,
            view,
            &format!("await chrome.storage.local.set({{onyxProbe: '{name}'}}); return 'ok';"),
        ));
    }
    let reads: Vec<_> = ext_views
        .iter()
        .map(|v| {
            call_js(
                mtm,
                v,
                "return String((await chrome.storage.local.get('onyxProbe')).onyxProbe);",
            )
        })
        .collect();
    let ok = reads.iter().zip(names).all(|(r, n)| r.as_deref() == Ok(n));
    report(
        "chrome.storage per store",
        ok,
        &format!("writes {writes:?}, reads {reads:?}"),
    );

    // Native messaging host.
    let home = std::env::home_dir().unwrap_or_default();
    match native::find_host(
        biometric::APPLICATION_ID,
        &format!("chrome-extension://{BW}/"),
        &native::manifest_dirs(&home),
    ) {
        Ok(h) => report(
            "host manifest found",
            true,
            &format!(
                "{} signed by team: {}",
                h.binary.display(),
                h.team_id
                    .as_deref()
                    .is_some_and(|tid| native::signed_by_team(&h.binary, tid))
            ),
        ),
        Err(e) => report("host manifest found", false, &e.to_string()),
    }
    let started = pump_until(Duration::from_secs(20), || {
        port::delegate_log().iter().any(|l| l.contains("Native"))
    });
    report(
        "handshake started",
        started,
        &port::delegate_log().join(" | "),
    );

    drop(ext_views);
    drop(pages);
    drop(contexts);
    cleanup(mtm, ids.to_vec(), stores, ctrls, controllers);
}

fn cleanup(
    mtm: MainThreadMarker,
    ids: Vec<Retained<NSUUID>>,
    stores: Vec<Retained<WKWebsiteDataStore>>,
    ctrls: Vec<Retained<WKWebExtensionController>>,
    controllers: Controllers,
) {
    drop(ctrls);
    drop(controllers);
    drop(stores);
    let left = Rc::new(RefCell::new(ids.len()));
    for id in &ids {
        let left = Rc::clone(&left);
        let block = RcBlock::new(move |_e: *mut NSError| *left.borrow_mut() -= 1);
        // SAFETY: class method on the main thread; nothing uses the store any more.
        unsafe {
            WKWebsiteDataStore::removeDataStoreForIdentifier_completionHandler(id, &block, mtm)
        };
    }
    let ok = pump_until(Duration::from_secs(10), || *left.borrow() == 0);
    println!(
        "{} removed both test stores",
        if ok { "ok" } else { "warning: not" }
    );
}
