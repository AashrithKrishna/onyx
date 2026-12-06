//! Per-store controllers. `harness = false`: WebKit's extension API needs the main thread, so
//! this has its own `main` and pumps the run loop. Only throwaway (private) stores are used,
//! so nothing is written outside the temp dir.
#![cfg(target_os = "macos")]

use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_foundation::{NSDate, NSRunLoop};
use objc2_web_kit::WKWebsiteDataStore;
use onyx_extensions_mac::controllers::{Controllers, base_url};
use onyx_extensions_mac::registry::{Installed, Registry, Source};

const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn pump(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }
}

fn main() {
    let mtm = MainThreadMarker::new().expect("harness = false runs on the main thread");
    let data = tempfile::tempdir().unwrap();
    let installed = Installed {
        id: ID.into(),
        version: "1.0".into(),
        name: "Probe".into(),
        source: Source::File,
        installed_at: 0,
        hidden: false,
    };
    let pkg = Registry::package_dir(data.path(), &installed);
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("manifest.json"),
        r#"{"manifest_version":3,"name":"Probe","version":"1.0","permissions":["storage"],
            "background":{"service_worker":"bg.js"}}"#,
    )
    .unwrap();
    std::fs::write(pkg.join("bg.js"), "").unwrap();
    let mut registry = Registry::default();
    registry.upsert(installed);
    registry.save(data.path()).unwrap();

    let controllers = Controllers::new(mtm, data.path().to_path_buf());
    // SAFETY: store constructors on the main thread.
    let (a, b) = unsafe {
        (
            WKWebsiteDataStore::nonPersistentDataStore(mtm),
            WKWebsiteDataStore::nonPersistentDataStore(mtm),
        )
    };
    let ca = controllers.controller_for_private(1, &a);
    let cb = controllers.controller_for_private(2, &b);
    assert!(!std::ptr::eq(&*ca, &*cb), "two stores get two controllers");
    assert!(
        std::ptr::eq(&*ca, &*controllers.controller_for_private(1, &a)),
        "same store, same controller"
    );
    println!("ok: two_stores_get_two_controllers");

    pump("package load", || !controllers.extensions().is_empty());
    for c in [&ca, &cb] {
        let context = controllers
            .context(c, ID)
            .expect("loaded into every controller");
        // SAFETY: getters on the main thread.
        unsafe {
            assert!(context.isLoaded());
            assert_eq!(context.uniqueIdentifier().to_string(), ID);
            assert_eq!(
                context.baseURL().absoluteString().unwrap().to_string(),
                base_url(ID)
            );
        }
    }
    println!("ok: extension_loads_in_each_controller_with_stable_identity");

    controllers.uninstall(ID).unwrap();
    assert!(controllers.context(&ca, ID).is_none());
    assert!(Registry::load(data.path()).get(ID).is_none());
    println!("ok: uninstall_unloads_everywhere");
}
