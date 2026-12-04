//! WKDownload on a real WKWebView, on the main thread.

mod support;

use std::rc::Rc;

use onyx_engine::PageView;
use onyx_engine_webkit::WebKitPage;
use support::*;

fn attachment(_: &str) -> Vec<u8> {
    http(
        "200 OK",
        &[
            ("Content-Type", "text/plain"),
            ("Content-Disposition", "attachment; filename=\"a.txt\""),
        ],
        b"hello download",
    )
}

/// Starts a download of `path` from `server` and waits until the host heard of it.
fn fetch(server: &LocalServer, path: &str, host: TestHost) -> Rc<TestHost> {
    let page = WebKitPage::new(main_thread());
    let host = Rc::new(host);
    page.set_host(host.clone());
    page.load(&server.url(path));
    assert!(pump_until(15, || !host.downloads.borrow().is_empty()));
    let saving = host.save_to.is_some();
    if saving {
        assert!(pump_until(15, || !host.finished.borrow().is_empty()));
    } else {
        pump_for(500);
    }
    drop(page);
    host
}

fn attachment_is_saved_where_the_host_says() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("a.txt");
    let s = LocalServer::new(attachment);
    let host = fetch(
        &s,
        "/a",
        TestHost {
            save_to: Some(target.clone()),
            ..TestHost::default()
        },
    );
    assert_eq!(host.finished.borrow()[0], (target.clone(), Ok(())));
    assert_eq!(std::fs::read(&target).unwrap(), b"hello download");
}

fn cancel_answer_leaves_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let s = LocalServer::new(attachment);
    let host = fetch(&s, "/a", TestHost::default());
    assert!(host.finished.borrow().is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

fn host_sees_the_suggested_name_and_mime() {
    let s = LocalServer::new(attachment);
    let host = fetch(&s, "/a", TestHost::default());
    let req = host.downloads.borrow()[0].clone();
    assert_eq!(req.suggested_filename, "a.txt");
    assert_eq!(req.mime.as_deref(), Some("text/plain"));
    assert_eq!(req.expected_len, Some(14));
    assert_eq!(req.url, s.url("/a"));
}

fn unshowable_mime_becomes_a_download() {
    let s = LocalServer::new(|_| {
        http(
            "200 OK",
            &[("Content-Type", "application/octet-stream")],
            b"\x00\x01",
        )
    });
    let host = fetch(&s, "/bin", TestHost::default());
    assert_eq!(host.downloads.borrow().len(), 1);
}

fn failed_download_reports_error() {
    let dir = tempfile::tempdir().unwrap();
    // Promises 100000 bytes, sends 5, then closes.
    let s = LocalServer::new(|_| {
        b"HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 100000\r\n\r\nshort"
            .to_vec()
    });
    let host = fetch(
        &s,
        "/cut",
        TestHost {
            save_to: Some(dir.path().join("cut.bin")),
            ..TestHost::default()
        },
    );
    assert!(host.finished.borrow()[0].1.is_err());
}

struct DropsReply;
impl onyx_engine::PageHost for DropsReply {
    fn download(
        &self,
        _req: onyx_engine::DownloadRequest,
        _reply: Box<dyn FnOnce(onyx_engine::DownloadAnswer)>,
    ) {
    }
}

fn dropped_download_reply_cancels_instead_of_aborting() {
    let s = LocalServer::new(attachment);
    let page = WebKitPage::new(main_thread());
    page.set_host(Rc::new(DropsReply));
    let events = record(&page);
    page.load(&s.url("/a"));
    assert!(pump_until(15, || s.requested("/a")));
    pump_for(500);
    drop(events);
}

fn main() {
    run(
        "download",
        &[
            (
                "attachment_is_saved_where_the_host_says",
                attachment_is_saved_where_the_host_says,
            ),
            ("cancel_answer_leaves_no_file", cancel_answer_leaves_no_file),
            (
                "host_sees_the_suggested_name_and_mime",
                host_sees_the_suggested_name_and_mime,
            ),
            (
                "unshowable_mime_becomes_a_download",
                unshowable_mime_becomes_a_download,
            ),
            (
                "dropped_download_reply_cancels_instead_of_aborting",
                dropped_download_reply_cancels_instead_of_aborting,
            ),
            (
                "failed_download_reports_error",
                failed_download_reports_error,
            ),
        ],
    );
}
