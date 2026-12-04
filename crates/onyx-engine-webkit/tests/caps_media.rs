//! Media scripts on a real web view, on the main thread.

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use onyx_downloads::media::{parse_state, scripts};
use onyx_engine::caps::PageMedia;
use onyx_engine_webkit::WebKitPage;
use support::*;

fn open(body: &'static str) -> (LocalServer, WebKitPage) {
    let s = LocalServer::new(move |_| html(body));
    let page = WebKitPage::new(main_thread());
    let events = record(&page);
    assert!(load_and_wait(&page, &events, &s.url("/")));
    (s, page)
}

fn run_script(page: &WebKitPage, script: &str, wait: u64) -> (Option<String>, f64) {
    let out: Rc<RefCell<Option<Option<String>>>> = Rc::default();
    let o = out.clone();
    let t = Instant::now();
    page.run_media_script(script, Box::new(move |r| *o.borrow_mut() = Some(r)));
    assert!(pump_until(wait, || out.borrow().is_some()));
    (out.take().flatten(), t.elapsed().as_secs_f64())
}

/// A page whose media elements look loaded and playing, with a media session title.
const PLAYING: &str = "<video></video><script>\
Object.defineProperty(HTMLMediaElement.prototype,'readyState',{get:()=>4});\
Object.defineProperty(HTMLMediaElement.prototype,'paused',{get:()=>false});\
navigator.mediaSession.metadata=new MediaMetadata({title:'Song  name'});</script>";

fn media_state_script_reads_title_and_playing() {
    let (_s, page) = open(PLAYING);
    let (json, _) = run_script(&page, scripts::STATE, 10);
    let state = parse_state(&json.expect("a state")).expect("valid JSON");
    assert_eq!(state.title, "Song  name");
    assert!(state.playing && !state.muted);
}

fn state_is_none_without_media() {
    let (_s, page) = open("<p>nothing plays</p>");
    assert_eq!(run_script(&page, scripts::STATE, 10).0, None);
    assert_eq!(run_script(&page, scripts::PLAY_PAUSE, 10).0, None);
}

fn toggle_mute_flips_every_media_element() {
    let (_s, page) = open(PLAYING);
    assert_eq!(
        run_script(&page, scripts::TOGGLE_MUTE, 10).0.as_deref(),
        Some("muted")
    );
    assert_eq!(
        run_script(&page, scripts::TOGGLE_MUTE, 10).0.as_deref(),
        Some("unmuted")
    );
}

fn media_script_returns_none_after_timeout() {
    let (_s, page) = open("<p>busy</p>");
    // The page answers only after three seconds; the two-second limit gives up first.
    let (answer, took) = run_script(
        &page,
        "(() => { const t = Date.now(); while (Date.now() - t < 3000) {} return 'late'; })()",
        10,
    );
    assert_eq!(answer, None);
    assert!(took < 2.9, "gave up after {took} seconds");
}

fn main() {
    run(
        "caps_media",
        &[
            (
                "media_state_script_reads_title_and_playing",
                media_state_script_reads_title_and_playing,
            ),
            ("state_is_none_without_media", state_is_none_without_media),
            (
                "toggle_mute_flips_every_media_element",
                toggle_mute_flips_every_media_element,
            ),
            (
                "media_script_returns_none_after_timeout",
                media_script_returns_none_after_timeout,
            ),
        ],
    );
}
