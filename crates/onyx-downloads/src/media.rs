//! The media-controls card: which hosts count, which tab it follows, and the page scripts.

use serde::Deserialize;
use url::Url;
use uuid::Uuid;

/// What the card shows for one tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaState {
    pub title: String,
    pub host: String,
    pub playing: bool,
    pub muted: bool,
    pub can_next: bool,
    pub can_prev: bool,
    pub tab: Uuid,
}

/// Sites that play audio or video the card should watch. Written for Onyx: Nook's
/// `isMediaHostURL` source was not in this checkout.
const MEDIA_HOSTS: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "music.youtube.com",
    "open.spotify.com",
    "soundcloud.com",
    "twitch.tv",
    "vimeo.com",
    "netflix.com",
    "bandcamp.com",
    "music.apple.com",
    "tv.apple.com",
    "tidal.com",
    "deezer.com",
    "primevideo.com",
    "disneyplus.com",
    "hulu.com",
    "dailymotion.com",
    "max.com",
];

pub fn is_media_host(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    url.host_str().is_some_and(|h| {
        let h = h.to_ascii_lowercase();
        MEDIA_HOSTS
            .iter()
            .any(|d| h == *d || h.ends_with(&format!(".{d}")))
    })
}

/// The tab the card follows. `candidates` run from the least to the most recently active; a
/// playing tab beats a paused one, and among equals the latest wins. A muted tab still counts.
pub fn pick_active(candidates: &[MediaState]) -> Option<Uuid> {
    candidates
        .iter()
        .rev()
        .find(|c| c.playing)
        .or_else(|| candidates.last())
        .map(|c| c.tab)
}

/// What the `STATE` script reports, before the app adds the tab and host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialState {
    pub title: String,
    pub playing: bool,
    pub muted: bool,
    pub can_next: bool,
    pub can_prev: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Raw {
    title: String,
    playing: bool,
    muted: bool,
    can_next: bool,
    can_prev: bool,
}

/// Parses the `STATE` script's JSON. `None` for anything that is not valid JSON (a `NaN` from
/// the page, say) or not an object. The title loses control characters and keeps 120.
pub fn parse_state(json: &str) -> Option<PartialState> {
    let raw: Raw = serde_json::from_str(json).ok()?;
    let title: String = raw
        .title
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>()
        .trim()
        .to_string();
    Some(PartialState {
        title,
        playing: raw.playing,
        muted: raw.muted,
        can_next: raw.can_next,
        can_prev: raw.can_prev,
    })
}

/// The page scripts. Each is an expression returning a string, or `null` when the frame has
/// no media. The engine runs them in every frame and takes the first answer.
pub mod scripts {
    pub const PLAY_PAUSE: &str = include_str!("../resources/play-pause.js");
    pub const NEXT: &str = include_str!("../resources/next.js");
    pub const PREVIOUS: &str = include_str!("../resources/previous.js");
    pub const TOGGLE_MUTE: &str = include_str!("../resources/toggle-mute.js");
    pub const STATE: &str = include_str!("../resources/state.js");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(tab: Uuid, playing: bool) -> MediaState {
        MediaState {
            title: "t".into(),
            host: "h".into(),
            playing,
            muted: false,
            can_next: false,
            can_prev: false,
            tab,
        }
    }

    #[test]
    fn media_host_rules_match_the_list() {
        let u = |s| Url::parse(s).unwrap();
        assert!(is_media_host(&u("https://www.youtube.com/watch?v=1")));
        assert!(is_media_host(&u("https://music.youtube.com/")));
        assert!(is_media_host(&u("https://open.spotify.com/track/1")));
        assert!(!is_media_host(&u("https://notyoutube.com/")));
        assert!(!is_media_host(&u("file:///a.mp3")));
        assert!(!is_media_host(&u("https://example.com/")));
    }

    #[test]
    fn pick_active_prefers_playing_then_recent() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(pick_active(&[]), None);
        assert_eq!(
            pick_active(&[st(a, false), st(b, true), st(c, false)]),
            Some(b)
        );
        assert_eq!(
            pick_active(&[st(a, true), st(b, true), st(c, false)]),
            Some(b)
        );
        assert_eq!(pick_active(&[st(a, false), st(b, false)]), Some(b));
        let mut muted = st(a, true);
        muted.muted = true;
        assert_eq!(pick_active(&[muted]), Some(a));
    }

    #[test]
    fn parse_state_cleans_title_and_rejects_nan() {
        let long = "x".repeat(300);
        let p = parse_state(&format!(
            r#"{{"title":"  Song\u0000\n name {long}","playing":true,"muted":false,"canNext":true,"canPrev":false}}"#
        ))
        .unwrap();
        assert!(p.title.starts_with("Song name") && p.title.chars().count() <= 120);
        assert!(p.playing && p.can_next && !p.can_prev);
        assert_eq!(parse_state(r#"{"title":"a","playing":NaN}"#), None);
        assert_eq!(parse_state("null"), None);
        assert_eq!(parse_state("not json"), None);
        assert_eq!(parse_state("{}").unwrap().title, "");
    }

    #[test]
    fn media_scripts_nonempty_and_have_source_header() {
        for s in [
            scripts::PLAY_PAUSE,
            scripts::NEXT,
            scripts::PREVIOUS,
            scripts::TOGGLE_MUTE,
            scripts::STATE,
        ] {
            assert!(s.len() > 100);
            assert!(s.starts_with("// Onyx media controls"), "{}", &s[..40]);
        }
    }
}
