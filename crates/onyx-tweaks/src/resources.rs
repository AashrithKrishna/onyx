//! JS copied from Nook (GPL-3.0, same as Onyx), with Onyx's small fixes. See `resources/`.
pub const YOUTUBE_TWEAKS: &str = include_str!("../resources/youtube-tweaks.js");
pub const YOUTUBE_SPONSORBLOCK: &str = include_str!("../resources/youtube-sponsorblock.js");
pub const SOCIAL_IMAGE_DOWNLOAD: &str = include_str!("../resources/social-image-download.js");
pub const SOCIAL_VIDEO_SOURCE: &str = include_str!("../resources/social-video-source.js");
pub const FACEBOOK_FEED_PRUNE: &str = include_str!("../resources/facebook-feed-prune.js");
pub const REDDIT_TWEAKS: &str = include_str!("../resources/reddit-tweaks.js");
pub const EMBED_FACADES: &str = include_str!("../resources/embed-facades.js");
pub const GMAIL_LIGHTER: &str = include_str!("../resources/gmail-lighter.js");
/// Zap's element picker: resolves with a CSS selector, or `""` on Escape.
pub const ZAP_PICKER: &str = include_str!("../resources/zap-picker.js");

#[cfg(test)]
mod tests {
    #[test]
    fn save_button_ignores_synthetic_clicks() {
        let js = super::SOCIAL_IMAGE_DOWNLOAD;
        let guard = js
            .find("if (!event.isTrusted) return;")
            .expect("an isTrusted guard");
        assert!(guard < js.find("postMessage(source)").unwrap());
    }
}
