//! Per-site scripts: YouTube, Reddit, Facebook, and the social image/video save button.
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::resources as res;

pub const YOUTUBE_MARKER: &str = "// Nook YouTube Tweaks";
pub const FACEBOOK_MARKER: &str = "// Nook Facebook Tweaks";
pub const SOCIAL_MARKER: &str = "// Nook Social Image Download";
pub const SOCIAL_PAGE_MARKER: &str = "// Nook Social Video Source";
/// The message handler the social save script posts `{url, note}` to (isolated world).
pub const SOCIAL_HANDLER: &str = "nookSocialImageDownload";
pub const VIDEOS_PER_ROW: RangeInclusive<u8> = 3..=8;

// MARK: YouTube

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HomeSection {
    Posts,
    Playables,
    OtherShelves,
    Surveys,
    FilterChips,
}

const SHORTS: &str = "ytm-shorts-lockup-view-model, ytm-shorts-lockup-view-model-v2";
const POST_ITEMS: &str = "ytd-post-renderer, ytd-backstage-post-thread-renderer";
const GAME_ITEMS: &str = "ytd-mini-game-card-view-model, ytd-game-card-renderer";

impl HomeSection {
    pub fn selector(self) -> String {
        match self {
            HomeSection::Posts => format!("ytd-rich-section-renderer:has({POST_ITEMS})"),
            HomeSection::Playables => format!("ytd-rich-section-renderer:has({GAME_ITEMS})"),
            // Shorts, posts and playables keep their own toggles.
            HomeSection::OtherShelves => format!(
                "ytd-rich-section-renderer:has(ytd-rich-shelf-renderer):not(:has({SHORTS}, {POST_ITEMS}, {GAME_ITEMS}))"
            ),
            HomeSection::Surveys => {
                "ytd-rich-section-renderer:has(ytd-inline-survey-renderer, ytd-statement-banner-renderer, ytd-brand-video-shelf-renderer)".into()
            }
            HomeSection::FilterChips => "ytd-feed-filter-chip-bar-renderer".into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct YouTubeSettings {
    pub hide_shorts: bool,
    pub hidden_home_sections: Vec<HomeSection>,
    /// 0 leaves YouTube's automatic layout; otherwise 3 to 8.
    pub videos_per_row: u8,
    pub frame_thumbnails: bool,
    pub no_hover_preview: bool,
    /// Turns the player's Autoplay switch off.
    pub no_autoplay_next: bool,
}

fn shorts_selectors() -> Vec<String> {
    vec![
        format!("ytd-rich-section-renderer:has({SHORTS})"),
        format!("grid-shelf-view-model:has({SHORTS})"),
        "ytd-reel-shelf-renderer".into(),
        "ytd-rich-item-renderer:has(a[href^=\"/shorts/\"])".into(),
        "ytd-video-renderer:has(a[href^=\"/shorts/\"])".into(),
        "yt-lockup-view-model:has(a[href^=\"/shorts/\"])".into(),
        "ytd-guide-entry-renderer:has(a[href^=\"/shorts\"])".into(),
        "ytd-mini-guide-entry-renderer:has(a[href^=\"/shorts\"])".into(),
        "yt-tab-shape[tab-title=\"Shorts\"]".into(), // English UI only
    ]
}

/// One rule per selector: an unknown selector in a list would drop the whole rule.
pub fn youtube_css(s: &YouTubeSettings) -> String {
    let mut hidden: Vec<String> = Vec::new();
    if s.hide_shorts {
        hidden.extend(shorts_selectors());
    }
    hidden.extend(
        s.hidden_home_sections
            .iter()
            .map(|h| format!("ytd-browse[page-subtype=\"home\"] {}", h.selector())),
    );
    let mut rules: Vec<String> = hidden
        .iter()
        .map(|h| format!("{h} {{ display: none !important; }}"))
        .collect();
    if s.hidden_home_sections.contains(&HomeSection::FilterChips) {
        // The masthead backdrop stays sized for the chip bar and would cover the first row.
        rules.push("ytd-app:has(ytd-browse[page-subtype=\"home\"]:not([hidden])) #frosted-glass.with-chipbar { height: var(--ytd-masthead-height, 56px) !important; }".into());
    }
    if VIDEOS_PER_ROW.contains(&s.videos_per_row) {
        let n = s.videos_per_row;
        rules.push(format!("ytd-rich-grid-renderer {{ --ytd-rich-grid-items-per-row: {n} !important; --ytd-rich-grid-posts-per-row: {n} !important; }}"));
    }
    if s.no_hover_preview {
        rules.push("ytd-video-preview { display: none !important; }".into());
    }
    if s.frame_thumbnails {
        rules.push("img[data-nook-frame] { width: 100% !important; height: 100% !important; object-fit: cover !important; }".into());
    }
    rules.join("\n")
}

/// The user script for youtube.com, or `None` when no YouTube option is on.
pub fn youtube_script(s: &YouTubeSettings) -> Option<String> {
    let css = youtube_css(s);
    if css.is_empty() && !s.frame_thumbnails && !s.no_hover_preview && !s.no_autoplay_next {
        return None;
    }
    let config = serde_json::json!({ "css": css, "frameThumbnails": s.frame_thumbnails, "noHoverPreview": s.no_hover_preview, "noAutoplayNext": s.no_autoplay_next });
    Some(format!(
        "{YOUTUBE_MARKER}\n{}({config});",
        res::YOUTUBE_TWEAKS
    ))
}

pub fn is_youtube_tweak_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "www.youtube.com" | "youtube.com"
    )
}

// MARK: Reddit

fn is_reddit(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "reddit.com" | "www.reddit.com"
    )
}

/// The Hot version of a sortless subreddit or custom feed URL.
pub fn reddit_hot_url(url: &Url, enabled: bool) -> Option<Url> {
    if !enabled || !is_reddit(url.host_str()?) {
        return None;
    }
    let parts: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    let is_feed = (parts.len() == 2 && parts[0] == "r")
        || (parts.len() == 4 && parts[0] == "user" && parts[2] == "m");
    if !is_feed {
        return None;
    }
    let mut out = url.clone();
    out.set_path(&format!("/{}/hot/", parts.join("/")));
    Some(out)
}

pub fn is_reddit_host(host: &str) -> bool {
    is_reddit(host)
}

// MARK: Facebook

pub fn is_facebook_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "facebook.com" || h.ends_with(".facebook.com")
}

pub fn facebook_script(hide_reels: bool, hide_suggested: bool) -> Option<String> {
    (hide_reels || hide_suggested).then(|| {
        format!(
            "{FACEBOOK_MARKER}\n(function(){{ if (!/(^|\\.)facebook\\.com$/.test(location.hostname)) return;\nvar f = window.__nookFBFilter = window.__nookFBFilter || {{}};\nf.reels = {hide_reels}; f.suggested = {hide_suggested};\n{}\n}})();",
            res::FACEBOOK_FEED_PRUNE
        )
    })
}

// MARK: Social image and video save

pub struct SocialScripts {
    /// Runs in the page world (reads video URLs from React props).
    pub page: String,
    /// Runs in an isolated world with the [`SOCIAL_HANDLER`] message handler.
    pub isolated: String,
}

fn clean_sites(sites: &[String]) -> Vec<String> {
    sites
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The save-button scripts when `url` is on one of the user's sites (or a subdomain of one).
pub fn social_scripts(url: &Url, sites: &[String]) -> Option<SocialScripts> {
    let host = url.host_str()?.to_ascii_lowercase();
    let domains = clean_sites(sites);
    if !domains
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
    {
        return None;
    }
    let list = serde_json::to_string(&domains).expect("strings serialise");
    Some(SocialScripts {
        page: format!("{SOCIAL_PAGE_MARKER}\n{}", res::SOCIAL_VIDEO_SOURCE),
        isolated: format!(
            "{SOCIAL_MARKER}\nconst NOOK_DOWNLOAD_SITES = {list};\n{}",
            res::SOCIAL_IMAGE_DOWNLOAD
        ),
    })
}

/// The URL to save from a message the script posted, or `None`. Only https is accepted.
pub fn social_message_url(body: &serde_json::Value) -> Option<Url> {
    let url = Url::parse(body.get("url")?.as_str()?).ok()?;
    (url.scheme() == "https").then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn shorts_selectors_one_rule_each() {
        let css = youtube_css(&YouTubeSettings {
            hide_shorts: true,
            ..Default::default()
        });
        assert_eq!(css.lines().count(), shorts_selectors().len());
        assert!(
            css.lines()
                .all(|l| l.ends_with("{ display: none !important; }"))
        );
    }

    #[test]
    fn home_section_rules_scoped_to_home_browse() {
        let css = youtube_css(&YouTubeSettings {
            hidden_home_sections: vec![HomeSection::Posts, HomeSection::Surveys],
            ..Default::default()
        });
        assert_eq!(css.lines().count(), 2);
        assert!(css.lines().all(|l| {
            l.starts_with("ytd-browse[page-subtype=\"home\"] ytd-rich-section-renderer:has(")
        }));
    }

    #[test]
    fn filter_chips_adds_masthead_fix() {
        let css = youtube_css(&YouTubeSettings {
            hidden_home_sections: vec![HomeSection::FilterChips],
            ..Default::default()
        });
        assert!(
            css.contains("ytd-feed-filter-chip-bar-renderer")
                && css.contains("#frosted-glass.with-chipbar")
        );
    }

    #[test]
    fn videos_per_row_only_in_3_to_8() {
        for n in [0u8, 2, 9] {
            assert_eq!(
                youtube_css(&YouTubeSettings {
                    videos_per_row: n,
                    ..Default::default()
                }),
                ""
            );
        }
        assert!(
            youtube_css(&YouTubeSettings {
                videos_per_row: 5,
                ..Default::default()
            })
            .contains("items-per-row: 5 !important")
        );
    }

    #[test]
    fn no_script_when_nothing_enabled() {
        assert_eq!(youtube_script(&YouTubeSettings::default()), None);
    }

    #[test]
    fn script_embeds_config_json_after_resource() {
        let s = youtube_script(&YouTubeSettings {
            frame_thumbnails: true,
            no_hover_preview: true,
            ..Default::default()
        })
        .unwrap();
        assert!(s.starts_with(YOUTUBE_MARKER));
        let call = &s[s
            .rfind("({\"css\"")
            .expect("config call after the resource")..];
        assert!(
            call.contains("\"frameThumbnails\":true") && call.contains("\"noHoverPreview\":true"),
            "{call}"
        );
        assert!(s.trim_end().ends_with(");"));
    }

    #[test]
    fn reddit_hot_url_for_subreddit_and_custom_feed_only() {
        let hot = |s: &str, on| reddit_hot_url(&u(s), on).map(|x| x.to_string());
        assert_eq!(
            hot("https://www.reddit.com/r/rust", true).as_deref(),
            Some("https://www.reddit.com/r/rust/hot/")
        );
        assert_eq!(
            hot("https://reddit.com/r/rust/?x=1", true).as_deref(),
            Some("https://reddit.com/r/rust/hot/?x=1")
        );
        assert_eq!(
            hot("https://www.reddit.com/user/a/m/feed/", true).as_deref(),
            Some("https://www.reddit.com/user/a/m/feed/hot/")
        );
        assert_eq!(hot("https://www.reddit.com/r/rust/hot/", true), None);
        assert_eq!(
            hot("https://www.reddit.com/r/rust/comments/abc/t/", true),
            None
        );
        assert_eq!(hot("https://www.reddit.com/", true), None);
        assert_eq!(hot("https://old.reddit.com/r/rust/", true), None);
        assert_eq!(hot("https://example.com/r/rust/", true), None);
        assert_eq!(hot("https://www.reddit.com/r/rust/", false), None);
    }

    #[test]
    fn facebook_flags_in_script_and_none_when_both_off() {
        assert_eq!(facebook_script(false, false), None);
        let s = facebook_script(true, false).unwrap();
        assert!(
            s.contains("f.reels = true; f.suggested = false;") && s.starts_with(FACEBOOK_MARKER)
        );
        assert!(s.contains(res::FACEBOOK_FEED_PRUNE));
        assert!(is_facebook_host("m.facebook.com") && !is_facebook_host("notfacebook.com"));
    }

    #[test]
    fn social_matches_host_and_subdomains_only() {
        let sites = vec!["instagram.com".to_string()];
        assert!(social_scripts(&u("https://www.instagram.com/p/x"), &sites).is_some());
        assert!(social_scripts(&u("https://instagram.com/"), &sites).is_some());
        assert!(social_scripts(&u("https://notinstagram.com/"), &sites).is_none());
        assert!(social_scripts(&u("https://instagram.com/"), &[]).is_none());
    }

    #[test]
    fn social_sites_trimmed_lowercased_and_json_escaped() {
        let sites = vec!["  VSCO.co ".to_string(), "".into(), "a\"b.com".into()];
        let s = social_scripts(&u("https://vsco.co/x"), &sites).unwrap();
        assert!(
            s.isolated
                .contains("const NOOK_DOWNLOAD_SITES = [\"vsco.co\",\"a\\\"b.com\"];"),
            "{}",
            &s.isolated[..120]
        );
        assert!(s.page.starts_with(SOCIAL_PAGE_MARKER));
    }

    #[test]
    fn social_message_accepts_only_https() {
        let m = |s: &str| social_message_url(&serde_json::json!({"url": s}));
        assert!(m("https://cdn.example.com/a.jpg").is_some());
        assert!(m("http://cdn.example.com/a.jpg").is_none());
        assert!(m("file:///etc/passwd").is_none());
        assert!(social_message_url(&serde_json::json!({"note": "x"})).is_none());
    }
}
