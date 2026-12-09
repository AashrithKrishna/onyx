//! SponsorBlock: categories, segment fetching (hash-prefix API) and delivery to the page script.
//! All network access goes through [`Fetcher`].
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

pub const BASE_URL: &str = "https://sponsor.ajay.app/api";
const CACHE_TTL_SECS: u64 = 3600;
/// The message handler the page script posts to, and the isolated world both live in.
pub const HANDLER: &str = "nookSponsorBlock";
pub const WORLD: &str = "OnyxSponsorBlock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Sponsor,
    Selfpromo,
    ExclusiveAccess,
    Interaction,
    Intro,
    Outro,
    Preview,
    Filler,
    MusicOfftopic,
    PoiHighlight,
}

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Sponsor,
        Category::Selfpromo,
        Category::ExclusiveAccess,
        Category::Interaction,
        Category::Intro,
        Category::Outro,
        Category::Preview,
        Category::Filler,
        Category::MusicOfftopic,
        Category::PoiHighlight,
    ];

    /// The API's name, and the key in the options map.
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Sponsor => "sponsor",
            Category::Selfpromo => "selfpromo",
            Category::ExclusiveAccess => "exclusive_access",
            Category::Interaction => "interaction",
            Category::Intro => "intro",
            Category::Outro => "outro",
            Category::Preview => "preview",
            Category::Filler => "filler",
            Category::MusicOfftopic => "music_offtopic",
            Category::PoiHighlight => "poi_highlight",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Sponsor => "Sponsor",
            Category::Selfpromo => "Self-promotion",
            Category::ExclusiveAccess => "Exclusive access",
            Category::Interaction => "Interaction reminder",
            Category::Intro => "Intermission or intro",
            Category::Outro => "Endcards or credits",
            Category::Preview => "Preview or recap",
            Category::Filler => "Filler",
            Category::MusicOfftopic => "Non-music section",
            Category::PoiHighlight => "Highlight",
        }
    }

    /// SponsorBlock's official category colour.
    pub fn color(self) -> &'static str {
        match self {
            Category::Sponsor => "#00D400",
            Category::Selfpromo => "#FFFF00",
            Category::ExclusiveAccess => "#008A5C",
            Category::Interaction => "#CC00FF",
            Category::Intro => "#00FFFF",
            Category::Outro => "#0202ED",
            Category::Preview => "#008FD6",
            Category::Filler => "#7300FF",
            Category::MusicOfftopic => "#FF9900",
            Category::PoiHighlight => "#FF1684",
        }
    }

    pub fn default_option(self) -> SkipOption {
        match self {
            Category::Sponsor => SkipOption::Auto,
            Category::PoiHighlight => SkipOption::Manual,
            _ => SkipOption::Disabled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkipOption {
    Auto,
    Manual,
    Disabled,
}

/// Category name -> option, as the page script expects it.
pub type Options = BTreeMap<String, SkipOption>;

pub fn default_options() -> Options {
    Category::ALL
        .iter()
        .map(|c| (c.as_str().to_string(), c.default_option()))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    #[serde(rename = "UUID")]
    pub uuid: String,
    pub segment: Vec<f64>,
    pub category: String,
    pub action_type: String,
    #[serde(default)]
    pub votes: Option<i64>,
    #[serde(default)]
    pub locked: Option<i64>,
}

impl Segment {
    pub fn start(&self) -> f64 {
        self.segment.first().copied().unwrap_or(0.0)
    }

    /// The API is a third party: a range like [0, 1e9] would skip any video to its end.
    fn is_sane(&self) -> bool {
        // A highlight is a single point in time: start equals end.
        let point = self.category == "poi_highlight";
        matches!(self.segment[..], [s, e] if s >= 0.0 && (s < e || (point && s == e)) && e < 86_400.0)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HashResponse {
    #[serde(rename = "videoID")]
    video_id: String,
    #[serde(default)]
    hash: Option<String>,
    segments: Vec<Segment>,
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
#[error("network error: {0}")]
pub struct FetchError(pub String);

pub trait Fetcher {
    fn get(&self, url: &str) -> Result<Response, FetchError>;
    /// Fire-and-forget POST with no body.
    fn post(&self, url: &str) -> Result<(), FetchError>;
}

/// The real fetcher (blocking; call it off the main thread).
pub struct UreqFetcher {
    agent: ureq::Agent,
}

impl Default for UreqFetcher {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        UreqFetcher { agent }
    }
}

impl Fetcher for UreqFetcher {
    fn get(&self, url: &str) -> Result<Response, FetchError> {
        let resp = self
            .agent
            .get(url)
            .call()
            .map_err(|e| FetchError(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp
            .into_body()
            .read_to_vec()
            .map_err(|e| FetchError(e.to_string()))?;
        Ok(Response { status, body })
    }

    fn post(&self, url: &str) -> Result<(), FetchError> {
        self.agent
            .post(url)
            .send_empty()
            .map(|_| ())
            .map_err(|e| FetchError(e.to_string()))
    }
}

pub struct SponsorBlock<F: Fetcher> {
    fetcher: F,
    cache: HashMap<String, (u64, Vec<Segment>)>,
}

fn sha256_hex(input: &str) -> String {
    Sha256::digest(input.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl<F: Fetcher> SponsorBlock<F> {
    pub fn new(fetcher: F) -> Self {
        SponsorBlock {
            fetcher,
            cache: HashMap::new(),
        }
    }

    /// Segments to skip or mute for a video, sorted by start. Asks the privacy-preserving
    /// hash-prefix endpoint (only 4 hex characters of the video's SHA-256 leave the machine) for
    /// the categories that are not disabled. Failures give no segments. `now` is Unix seconds.
    pub fn fetch_segments(&mut self, video_id: &str, options: &Options, now: u64) -> Vec<Segment> {
        let enabled: Vec<&str> = options
            .iter()
            .filter(|(_, o)| **o != SkipOption::Disabled)
            .map(|(k, _)| k.as_str())
            .collect();
        if enabled.is_empty() {
            return Vec::new();
        }
        // Keyed by the enabled categories too, so turning one on is not answered from the cache.
        let key = format!("{video_id}:{}", enabled.join(","));
        if let Some((at, segs)) = self.cache.get(&key)
            && now.saturating_sub(*at) < CACHE_TTL_SECS
        {
            return segs.clone();
        }
        let hash = sha256_hex(video_id);
        let cats = format!(
            "[{}]",
            enabled
                .iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
        let url = format!(
            "{BASE_URL}/skipSegments/{}?categories={}",
            &hash[..4],
            percent_encode(&cats)
        );
        let Ok(resp) = self.fetcher.get(&url) else {
            return Vec::new();
        };
        match resp.status {
            404 => {
                self.remember(key, Vec::new(), now);
                return Vec::new();
            }
            200 => {}
            _ => return Vec::new(),
        }
        let Ok(responses) = serde_json::from_slice::<Vec<HashResponse>>(&resp.body) else {
            return Vec::new();
        };
        let mut segs: Vec<Segment> = responses
            .into_iter()
            .find(|r| {
                r.video_id == video_id
                    || r.hash
                        .as_deref()
                        .is_some_and(|h| h.eq_ignore_ascii_case(&hash))
            })
            .map(|r| r.segments)
            .unwrap_or_default()
            .into_iter()
            .filter(|s| {
                s.is_sane()
                    && enabled.contains(&s.category.as_str())
                    && (matches!(s.action_type.as_str(), "skip" | "mute")
                        || (s.category == "poi_highlight" && s.action_type == "poi"))
            })
            .collect();
        segs.sort_by(|a, b| a.start().total_cmp(&b.start()));
        self.remember(key, segs.clone(), now);
        segs
    }

    fn remember(&mut self, key: String, segs: Vec<Segment>, now: u64) {
        self.cache
            .retain(|_, (at, _)| now.saturating_sub(*at) < CACHE_TTL_SECS);
        self.cache.insert(key, (now, segs));
    }

    /// Tells SponsorBlock a segment was skipped (supports the community data). Nothing is sent
    /// from a private page or once SponsorBlock is off.
    pub fn report_viewed(&self, uuid: &str, private: bool, enabled: bool) {
        if !enabled || private {
            return;
        }
        let _ = self.fetcher.post(&format!(
            "{BASE_URL}/viewedVideoSponsorTime?UUID={}",
            percent_encode(uuid)
        ));
    }
}

/// The JS to evaluate in the page's world to hand it the segments and the per-category options.
pub fn deliver_js(segments: &[Segment], options: &Options) -> String {
    let segs = serde_json::to_string(segments).expect("segments are plain data");
    let opts = serde_json::to_string(options).expect("options are plain data");
    // `</` cannot end a script here (it is evaluated, not parsed as HTML), so no extra escaping.
    format!("window.__nookSponsorBlock?.receiveSegments({segs}, {opts})")
}

pub fn is_youtube_host(host: &str) -> bool {
    const DOMAINS: [&str; 7] = [
        "youtube.com",
        "www.youtube.com",
        "m.youtube.com",
        "music.youtube.com",
        "tv.youtube.com",
        "youtu.be",
        "youtube-nocookie.com",
    ];
    let h = host.to_ascii_lowercase();
    DOMAINS.contains(&h.as_str())
        || h.split_once('.')
            .is_some_and(|(_, rest)| DOMAINS.contains(&rest))
}

/// The video id of a watch, shorts, embed or live URL, or a youtu.be link.
pub fn video_id_from_url(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    if !is_youtube_host(&host) {
        return None;
    }
    let mut segs = url.path_segments()?;
    let id = if host == "youtu.be" {
        segs.next().map(str::to_string)
    } else {
        match segs.next()? {
            "watch" => url
                .query_pairs()
                .find(|(k, _)| k == "v")
                .map(|(_, v)| v.into_owned()),
            "shorts" | "embed" | "live" => segs.next().map(str::to_string),
            _ => None,
        }
    }?;
    (id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(id)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;

    #[derive(Default)]
    struct Canned {
        replies: RefCell<VecDeque<Result<Response, FetchError>>>,
        gets: RefCell<Vec<String>>,
        posts: RefCell<Vec<String>>,
    }
    impl Canned {
        fn with(status: u16, body: &str) -> Canned {
            let c = Canned::default();
            c.push(status, body);
            c
        }
        fn push(&self, status: u16, body: &str) {
            self.replies.borrow_mut().push_back(Ok(Response {
                status,
                body: body.as_bytes().to_vec(),
            }));
        }
    }
    impl Fetcher for &Canned {
        fn get(&self, url: &str) -> Result<Response, FetchError> {
            self.gets.borrow_mut().push(url.to_string());
            self.replies
                .borrow_mut()
                .pop_front()
                .unwrap_or(Err(FetchError("no reply".into())))
        }
        fn post(&self, url: &str) -> Result<(), FetchError> {
            self.posts.borrow_mut().push(url.to_string());
            Ok(())
        }
    }

    const ID: &str = "abcdefghijk";

    fn seg(uuid: &str, s: f64, e: f64, cat: &str, action: &str) -> String {
        format!(
            r#"{{"UUID":"{uuid}","segment":[{s},{e}],"category":"{cat}","actionType":"{action}","votes":3,"locked":0}}"#
        )
    }
    fn body(video: &str, segs: &[String]) -> String {
        format!(
            r#"[{{"videoID":"{video}","segments":[{}]}}]"#,
            segs.join(",")
        )
    }

    #[test]
    fn defaults_match_nook() {
        let o = default_options();
        assert_eq!(o["sponsor"], SkipOption::Auto);
        assert_eq!(o["poi_highlight"], SkipOption::Manual);
        assert_eq!(o["intro"], SkipOption::Disabled);
        assert_eq!(o.len(), 10);
    }

    #[test]
    fn request_uses_four_char_sha256_prefix_and_enabled_categories_only() {
        let c = Canned::with(404, "");
        let mut sb = SponsorBlock::new(&c);
        let mut o = default_options();
        o.insert("intro".into(), SkipOption::Manual);
        sb.fetch_segments(ID, &o, 0);
        let url = c.gets.borrow()[0].clone();
        let prefix = &sha256_hex(ID)[..4];
        assert!(
            url.starts_with(&format!("{BASE_URL}/skipSegments/{prefix}?categories=")),
            "{url}"
        );
        assert!(!url.contains(ID));
        assert!(
            url.ends_with("%5B%22intro%22%2C%22poi_highlight%22%2C%22sponsor%22%5D"),
            "{url}"
        );
    }

    #[test]
    fn matches_video_by_id_and_filters_to_skip_and_mute_sorted() {
        let c = Canned::with(
            200,
            &format!(
                r#"[{{"videoID":"zzzzzzzzzzz","segments":[{}]}},{{"videoID":"{ID}","segments":[{},{},{},{}]}}]"#,
                seg("other", 1.0, 2.0, "sponsor", "skip"),
                seg("late", 50.0, 60.0, "sponsor", "skip"),
                seg("early", 5.0, 9.0, "sponsor", "mute"),
                seg("full", 0.0, 1.0, "sponsor", "full"),
                seg("off", 3.0, 4.0, "intro", "skip"),
            ),
        );
        let got = SponsorBlock::new(&c).fetch_segments(ID, &default_options(), 0);
        assert_eq!(
            got.iter().map(|s| s.uuid.as_str()).collect::<Vec<_>>(),
            ["early", "late"]
        );
    }

    #[test]
    fn matches_video_by_full_hash_when_id_absent() {
        let b = format!(
            r#"[{{"videoID":"x","hash":"{}","segments":[{}]}}]"#,
            sha256_hex(ID).to_uppercase(),
            seg("s", 1.0, 2.0, "sponsor", "skip")
        );
        let c = Canned::with(200, &b);
        assert_eq!(
            SponsorBlock::new(&c)
                .fetch_segments(ID, &default_options(), 0)
                .len(),
            1
        );
    }

    #[test]
    fn invalid_segments_filtered() {
        let bad = [
            seg("neg", -1.0, 5.0, "sponsor", "skip"),
            seg("rev", 9.0, 5.0, "sponsor", "skip"),
            seg("huge", 0.0, 1e9, "sponsor", "skip"),
            seg("day", 0.0, 86400.0, "sponsor", "skip"),
            r#"{"UUID":"len","segment":[1],"category":"sponsor","actionType":"skip"}"#.to_string(),
            seg("ok", 0.0, 5.0, "sponsor", "skip"),
        ];
        let c = Canned::with(200, &body(ID, &bad));
        let got = SponsorBlock::new(&c).fetch_segments(ID, &default_options(), 0);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].uuid, "ok");
    }

    #[test]
    fn enabling_a_category_bypasses_the_cache_and_highlights_are_kept() {
        let b = body(
            ID,
            &[
                seg("hl", 27.9, 27.9, "poi_highlight", "poi"),
                seg("bad", 5.0, 5.0, "sponsor", "skip"),
            ],
        );
        let c = Canned::with(200, &b);
        let mut sb = SponsorBlock::new(&c);
        let got = sb.fetch_segments(ID, &default_options(), 0);
        assert_eq!(
            got.iter().map(|s| s.uuid.as_str()).collect::<Vec<_>>(),
            ["hl"]
        );
        let mut o = default_options();
        o.insert("intro".into(), SkipOption::Manual);
        c.push(404, "");
        assert!(sb.fetch_segments(ID, &o, 1).is_empty());
        assert_eq!(c.gets.borrow().len(), 2);
    }

    #[test]
    fn not_found_is_cached_empty() {
        let c = Canned::with(404, "");
        let mut sb = SponsorBlock::new(&c);
        assert!(sb.fetch_segments(ID, &default_options(), 0).is_empty());
        assert!(sb.fetch_segments(ID, &default_options(), 10).is_empty());
        assert_eq!(c.gets.borrow().len(), 1);
    }

    #[test]
    fn server_error_and_network_error_return_empty_not_cached() {
        let c = Canned::with(500, "oops");
        let mut sb = SponsorBlock::new(&c);
        assert!(sb.fetch_segments(ID, &default_options(), 0).is_empty());
        assert!(sb.fetch_segments(ID, &default_options(), 1).is_empty()); // network error: queue empty
        c.push(200, "not json");
        assert!(sb.fetch_segments(ID, &default_options(), 2).is_empty());
        assert_eq!(c.gets.borrow().len(), 3);
    }

    #[test]
    fn cache_hit_within_ttl_and_expiry_after_one_hour() {
        let b = body(ID, &[seg("s", 1.0, 2.0, "sponsor", "skip")]);
        let c = Canned::with(200, &b);
        let mut sb = SponsorBlock::new(&c);
        assert_eq!(sb.fetch_segments(ID, &default_options(), 100).len(), 1);
        assert_eq!(sb.fetch_segments(ID, &default_options(), 3699).len(), 1);
        assert_eq!(c.gets.borrow().len(), 1);
        c.push(200, &b);
        assert_eq!(sb.fetch_segments(ID, &default_options(), 3700).len(), 1);
        assert_eq!(c.gets.borrow().len(), 2);
    }

    #[test]
    fn all_categories_disabled_makes_no_request() {
        let c = Canned::default();
        let o: Options = Category::ALL
            .iter()
            .map(|c| (c.as_str().to_string(), SkipOption::Disabled))
            .collect();
        assert!(SponsorBlock::new(&c).fetch_segments(ID, &o, 0).is_empty());
        assert!(c.gets.borrow().is_empty());
    }

    #[test]
    fn report_viewed_skipped_when_private_or_disabled() {
        let c = Canned::default();
        let sb = SponsorBlock::new(&c);
        sb.report_viewed("u1", true, true);
        sb.report_viewed("u2", false, false);
        assert!(c.posts.borrow().is_empty());
        sb.report_viewed("a b", false, true);
        assert_eq!(
            c.posts.borrow()[0],
            format!("{BASE_URL}/viewedVideoSponsorTime?UUID=a%20b")
        );
    }

    #[test]
    fn deliver_js_calls_receive_segments() {
        let s: Segment = serde_json::from_str(&seg("u", 1.0, 2.0, "sponsor", "skip")).unwrap();
        let js = deliver_js(&[s], &default_options());
        assert!(
            js.starts_with("window.__nookSponsorBlock?.receiveSegments([{\"UUID\":\"u\""),
            "{js}"
        );
        assert!(js.contains("\"sponsor\":\"auto\"") && js.contains("\"actionType\":\"skip\""));
    }

    #[test]
    fn youtube_hosts() {
        for h in [
            "youtube.com",
            "WWW.YouTube.com",
            "music.youtube.com",
            "youtu.be",
            "x.youtube-nocookie.com",
        ] {
            assert!(is_youtube_host(h), "{h}");
        }
        for h in ["notyoutube.com", "youtube.com.evil.io", "example.com"] {
            assert!(!is_youtube_host(h), "{h}");
        }
    }

    #[test]
    fn video_id_from_watch_shorts_embed_and_youtu_be() {
        let id = |s: &str| video_id_from_url(&Url::parse(s).unwrap());
        assert_eq!(
            id("https://www.youtube.com/watch?v=abcdefghijk&t=3"),
            Some(ID.into())
        );
        assert_eq!(
            id("https://www.youtube.com/shorts/abcdefghijk"),
            Some(ID.into())
        );
        assert_eq!(
            id("https://www.youtube.com/embed/abcdefghijk"),
            Some(ID.into())
        );
        assert_eq!(id("https://youtu.be/abcdefghijk?si=x"), Some(ID.into()));
        assert_eq!(id("https://www.youtube.com/watch?v=short"), None);
        assert_eq!(id("https://www.youtube.com/feed/subscriptions"), None);
        assert_eq!(id("https://example.com/watch?v=abcdefghijk"), None);
    }
}
