//! SponsorBlock glue: the page script posts `video-changed`; we fetch that video's segments off
//! the main thread (the crate's fetcher, its cache, the category options) and hand them back to
//! the page if it is still on that video. `segment-skipped` is ignored: there is no setting for
//! reporting views, so nothing is ever reported.

use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use dispatch2::DispatchQueue;
use onyx_engine::PageView;
use onyx_tweaks::sponsorblock::{
    Options, SponsorBlock, UreqFetcher, WORLD, deliver_js, video_id_from_url,
};
use url::Url;
use uuid::Uuid;

use super::keys;
use crate::features::window::find;

/// The video id of a `video-changed` message; anything else (including `segment-skipped`) is None.
pub fn parse_message(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    if v.get("type")?.as_str()? != "video-changed" {
        return None;
    }
    let id = v.get("videoID")?.as_str()?;
    // Same shape check as for a URL, so nothing odd reaches the hash or the API.
    let url = Url::parse(&format!("https://www.youtube.com/watch?v={id}")).ok()?;
    video_id_from_url(&url).filter(|v| v == id)
}

/// Whether a page at `url` is still on video `id`.
pub fn still_on(url: Option<&Url>, id: &str) -> bool {
    url.and_then(video_id_from_url).as_deref() == Some(id)
}

fn shared() -> &'static Mutex<SponsorBlock<UreqFetcher>> {
    static SB: OnceLock<Mutex<SponsorBlock<UreqFetcher>>> = OnceLock::new();
    SB.get_or_init(|| Mutex::new(SponsorBlock::new(UreqFetcher::default())))
}

fn fetch(id: &str, options: &Options) -> Vec<onyx_tweaks::sponsorblock::Segment> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // A poisoned cache only means an earlier fetch panicked; the data is still fine.
    let mut sb = shared().lock().unwrap_or_else(|e| e.into_inner());
    sb.fetch_segments(id, options, now)
}

/// A message from tab `tab` of window `window`. Fetching also happens in private windows (only
/// a hash prefix leaves the machine); nothing about viewing is reported.
pub fn on_message(window: u64, tab: Uuid, body: &str) {
    let Some(id) = parse_message(body) else { return };
    let Some(b) = find(window) else { return };
    let (on, options) = {
        let s = b.cx.settings.borrow();
        (s.get(&keys().sponsorblock), keys().category_options(&s))
    };
    if !on {
        return;
    }
    std::thread::spawn(move || {
        let segments = fetch(&id, &options);
        if segments.is_empty() {
            return;
        }
        let js = deliver_js(&segments, &options);
        DispatchQueue::main().exec_async(move || {
            let Some(page) = find(window).and_then(|b| b.pages.borrow().get(tab)) else {
                return;
            };
            if still_on(page.current_url().as_ref(), &id) {
                page.eval_in_world(&js, Some(WORLD), Box::new(|_| {}));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_video_changed_with_a_real_id_counts() {
        let ok = r#"{"type":"video-changed","videoID":"dQw4w9WgXcQ"}"#;
        assert_eq!(parse_message(ok).as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(parse_message(r#"{"type":"segment-skipped","uuid":"x"}"#), None);
        for bad in [
            r#"{"type":"video-changed","videoID":"short"}"#,
            r#"{"type":"video-changed","videoID":"dQw4w9WgXcQ&x=1"}"#,
            r#"{"type":"video-changed"}"#,
            "not json",
            "\"video-changed\"",
        ] {
            assert_eq!(parse_message(bad), None, "{bad}");
        }
    }

    #[test]
    fn delivery_only_while_still_on_the_video() {
        let u = |s: &str| Url::parse(s).unwrap();
        let id = "dQw4w9WgXcQ";
        assert!(still_on(Some(&u("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=5")), id));
        assert!(!still_on(Some(&u("https://www.youtube.com/watch?v=aaaaaaaaaaa")), id));
        assert!(!still_on(Some(&u("https://www.youtube.com/")), id));
        assert!(!still_on(None, id));
    }
}
