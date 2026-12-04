//! Screenshots, PDF and print on a local page. Main thread, no libtest harness. The page lives
//! in a hidden window-less view; snapshots of a detached view can be blank, so only the
//! container format and size limits are checked, not pixels.
#![cfg(target_os = "macos")]

mod support;

use onyx_engine::caps::PageCapture;
use onyx_engine_webkit::WebKitPage;
use support::*;

fn tall_page() -> (WebKitPage, LocalServer) {
    let server = LocalServer::new(|_| {
        html("<body style='margin:0'><div style='height:6000px;background:#eee'>tall</div></body>")
    });
    // SAFETY: class getter on the main thread.
    let store = unsafe { objc2_web_kit::WKWebsiteDataStore::nonPersistentDataStore(main_thread()) };
    let page = WebKitPage::with_store(main_thread(), &store);
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &server.url("/")));
    (page, server)
}

fn snapshot_visible_returns_png_with_signature() {
    let (p, _s) = tall_page();
    let png = wait(|d| p.snapshot_visible(Some(400.0), d)).expect("a snapshot");
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
}

fn pdf_returns_pdf_header() {
    let (p, _s) = tall_page();
    let pdf = wait(|d| p.pdf(d)).expect("a pdf");
    assert_eq!(&pdf[..4], b"%PDF");
}

fn png_size(png: &[u8]) -> (u32, u32) {
    let be = |i: usize| u32::from_be_bytes(png[i..i + 4].try_into().unwrap());
    (be(16), be(20))
}

fn full_page_png_is_capped_at_max_height() {
    let (p, _s) = tall_page();
    let png = wait(|d| p.full_page_png(1000, d)).expect("a full-page capture");
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(png_size(&png).1, 1000);
    let all = wait(|d| p.full_page_png(100_000, d)).expect("an uncapped capture");
    assert!(png_size(&all).1 > 1000);
}

fn print_operation_exists_for_loaded_page() {
    let (p, _s) = tall_page();
    assert!(p.print_operation().is_some());
}

fn main() {
    main_thread();
    run(
        "caps_capture",
        &[
            (
                "snapshot_visible_returns_png_with_signature",
                snapshot_visible_returns_png_with_signature,
            ),
            ("pdf_returns_pdf_header", pdf_returns_pdf_header),
            (
                "full_page_png_is_capped_at_max_height",
                full_page_png_is_capped_at_max_height,
            ),
            (
                "print_operation_exists_for_loaded_page",
                print_operation_exists_for_loaded_page,
            ),
        ],
    );
}
