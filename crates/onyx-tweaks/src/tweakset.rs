//! Everything to inject for one URL. The app maps each [`Injection`] to a user script.
use serde::{Deserialize, Serialize};
use url::Url;

use crate::boost::{Boost, boost_to_script, css_for};
use crate::lighter::{self, LighterSettings};
use crate::resources as res;
use crate::sites::{self, YouTubeSettings};
use crate::sponsorblock::is_youtube_host;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Script,
    Style,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum World {
    /// The page's own JS world.
    Page,
    /// A named isolated world. Boost scripts get one with no message handlers.
    Isolated(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Time {
    DocumentStart,
    DocumentEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Injection {
    /// Stable per feature, so the app can replace one without touching the others.
    pub id: String,
    pub kind: Kind,
    pub world: World,
    pub time: Time,
    pub main_frame_only: bool,
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TweakSettings {
    pub youtube: YouTubeSettings,
    pub sponsor_block_enabled: bool,
    pub reddit_sort_hot: bool,
    pub facebook_hide_reels: bool,
    pub facebook_hide_suggested: bool,
    /// Domains where the save button over photos and videos is on.
    pub media_download_sites: Vec<String>,
    pub lighter: LighterSettings,
    pub boosts: Vec<Boost>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TweakSet {
    pub injections: Vec<Injection>,
    /// Navigate here instead (Reddit's Hot sort).
    pub redirect: Option<Url>,
}

fn start(id: &str, kind: Kind, world: World, source: String) -> Injection {
    Injection {
        id: id.into(),
        kind,
        world,
        time: Time::DocumentStart,
        main_frame_only: true,
        source,
    }
}

pub fn tweaks_for(url: &Url, s: &TweakSettings, private: bool) -> TweakSet {
    let mut set = TweakSet::default();
    if !matches!(url.scheme(), "http" | "https") {
        return set;
    }
    let host = url.host_str().unwrap_or_default();

    let css = css_for(url, &s.boosts, private);
    if !css.is_empty() {
        set.injections.push(start(
            "boost-style",
            Kind::Style,
            World::Isolated("OnyxBoostStyle"),
            css,
        ));
    }
    for b in s.boosts.iter().filter(|b| b.applies(url, private)) {
        if let Some(src) = boost_to_script(b) {
            set.injections.push(Injection {
                id: format!("boost-script-{}", b.id),
                kind: Kind::Script,
                world: World::Isolated("OnyxBoostScript"),
                time: Time::DocumentEnd,
                main_frame_only: true,
                source: src,
            });
        }
    }

    if sites::is_youtube_tweak_host(host)
        && let Some(src) = sites::youtube_script(&s.youtube)
    {
        set.injections.push(start(
            "youtube-tweaks",
            Kind::Script,
            World::Isolated("OnyxYouTubeTweaks"),
            src,
        ));
    }
    if s.sponsor_block_enabled && is_youtube_host(host) {
        // Its own isolated world: the app's message handler and the segment delivery live there.
        set.injections.push(start(
            "sponsorblock",
            Kind::Script,
            World::Isolated(crate::sponsorblock::WORLD),
            format!("// Nook SponsorBlock\n{}", res::YOUTUBE_SPONSORBLOCK),
        ));
    }
    if s.reddit_sort_hot && sites::is_reddit_host(host) {
        // Page world: the Hot item calls the sort dropdown's own methods.
        set.injections.push(start(
            "reddit-tweaks",
            Kind::Script,
            World::Page,
            res::REDDIT_TWEAKS.to_string(),
        ));
        set.redirect = sites::reddit_hot_url(url, true);
    }
    if sites::is_facebook_host(host)
        && let Some(src) = sites::facebook_script(s.facebook_hide_reels, s.facebook_hide_suggested)
    {
        // Page world: the hook has to replace the JSON.parse Facebook's own code calls.
        set.injections
            .push(start("facebook-tweaks", Kind::Script, World::Page, src));
    }
    if let Some(src) = lighter::embeds_script(host, &s.lighter) {
        set.injections
            .push(start("embed-facades", Kind::Script, World::Page, src));
    }
    if let Some(src) = lighter::gmail_script(host, &s.lighter) {
        set.injections
            .push(start("gmail-lighter", Kind::Script, World::Page, src));
    }
    if let Some(social) = sites::social_scripts(url, &s.media_download_sites) {
        set.injections.push(start(
            "social-video-source",
            Kind::Script,
            World::Page,
            social.page,
        ));
        set.injections.push(start(
            "social-image-download",
            Kind::Script,
            World::Isolated("OnyxSocialImageTweaks"),
            social.isolated,
        ));
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }
    fn ids(set: &TweakSet) -> Vec<&str> {
        set.injections.iter().map(|i| i.id.as_str()).collect()
    }
    fn all_on() -> TweakSettings {
        TweakSettings {
            youtube: YouTubeSettings {
                hide_shorts: true,
                ..Default::default()
            },
            sponsor_block_enabled: true,
            reddit_sort_hot: true,
            facebook_hide_reels: true,
            facebook_hide_suggested: true,
            media_download_sites: vec!["instagram.com".into()],
            ..Default::default()
        }
    }

    #[test]
    fn youtube_page_gets_youtube_and_sponsorblock_not_reddit() {
        let set = tweaks_for(
            &u("https://www.youtube.com/watch?v=abcdefghijk"),
            &all_on(),
            false,
        );
        assert_eq!(ids(&set), ["youtube-tweaks", "sponsorblock"]);
        assert_eq!(set.redirect, None);
    }

    #[test]
    fn sponsorblock_off_means_no_injection() {
        let s = TweakSettings {
            sponsor_block_enabled: false,
            ..all_on()
        };
        assert_eq!(
            ids(&tweaks_for(&u("https://www.youtube.com/"), &s, false)),
            ["youtube-tweaks"]
        );
        assert!(
            tweaks_for(&u("https://youtu.be/abcdefghijk"), &s, false)
                .injections
                .is_empty()
        );
    }

    #[test]
    fn reddit_page_gets_script_and_redirect() {
        let set = tweaks_for(&u("https://www.reddit.com/r/rust/"), &all_on(), false);
        assert_eq!(ids(&set), ["reddit-tweaks"]);
        assert_eq!(set.redirect.unwrap().path(), "/r/rust/hot/");
        let home = tweaks_for(&u("https://www.reddit.com/"), &all_on(), false);
        assert_eq!(ids(&home), ["reddit-tweaks"]);
        assert_eq!(home.redirect, None);
    }

    #[test]
    fn facebook_and_social_pages() {
        assert_eq!(
            ids(&tweaks_for(
                &u("https://www.facebook.com/"),
                &all_on(),
                false
            )),
            ["facebook-tweaks"]
        );
        let mut s = all_on();
        s.media_download_sites.push("facebook.com".into());
        assert_eq!(
            ids(&tweaks_for(&u("https://www.facebook.com/"), &s, false)),
            [
                "facebook-tweaks",
                "social-video-source",
                "social-image-download"
            ]
        );
    }

    #[test]
    fn unrelated_site_gets_only_matching_boost_style() {
        let mut b = Boost::new("example.com");
        b.brightness = 0.8;
        let s = TweakSettings {
            boosts: vec![b],
            ..all_on()
        };
        let set = tweaks_for(&u("https://sub.example.com/x"), &s, false);
        assert_eq!(ids(&set), ["boost-style"]);
        assert_eq!(set.injections[0].kind, Kind::Style);
        assert!(set.injections[0].source.contains("brightness(0.80)"));
        assert!(
            tweaks_for(&u("https://other.org/"), &s, false)
                .injections
                .is_empty()
        );
    }

    #[test]
    fn boost_script_only_when_enabled_in_own_world_at_end() {
        let mut b = Boost::new("example.com");
        b.script = "document.title='x'".into();
        let mut s = TweakSettings {
            boosts: vec![b.clone()],
            ..Default::default()
        };
        assert!(
            tweaks_for(&u("https://example.com/"), &s, false)
                .injections
                .is_empty()
        );
        s.boosts[0].script_enabled = true;
        let set = tweaks_for(&u("https://example.com/"), &s, false);
        let i = &set.injections[0];
        assert_eq!(i.id, format!("boost-script-{}", b.id));
        assert_eq!(
            (i.world, i.time, i.kind),
            (
                World::Isolated("OnyxBoostScript"),
                Time::DocumentEnd,
                Kind::Script
            )
        );
    }

    #[test]
    fn private_window_skips_anonymous_disabled_boost() {
        let mut b = Boost::new("example.com");
        b.dark_page = true;
        b.disable_on_anonymous = true;
        let s = TweakSettings {
            boosts: vec![b],
            ..Default::default()
        };
        assert_eq!(
            ids(&tweaks_for(&u("https://example.com/"), &s, false)),
            ["boost-style"]
        );
        assert!(
            tweaks_for(&u("https://example.com/"), &s, true)
                .injections
                .is_empty()
        );
    }

    #[test]
    fn lighter_tweaks_inject_only_where_and_when_on() {
        let on = TweakSettings {
            lighter: LighterSettings {
                embed_facades: true,
                gmail_hide_chat_meet: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            ids(&tweaks_for(&u("https://news.example.com/a"), &on, false)),
            ["embed-facades"]
        );
        assert_eq!(
            ids(&tweaks_for(
                &u("https://mail.google.com/mail/u/0/"),
                &on,
                false
            )),
            ["embed-facades", "gmail-lighter"]
        );
        // A provider's own site is left alone; Reddit is a normal site.
        assert!(
            tweaks_for(
                &u("https://www.youtube.com/"),
                &TweakSettings::default(),
                false
            )
            .injections
            .is_empty()
        );
        assert!(
            !ids(&tweaks_for(&u("https://vimeo.com/1"), &on, false)).contains(&"embed-facades")
        );
        assert_eq!(
            ids(&tweaks_for(&u("https://www.reddit.com/"), &on, false)),
            ["embed-facades"]
        );
        let off = TweakSettings::default();
        assert!(
            tweaks_for(&u("https://mail.google.com/"), &off, false)
                .injections
                .is_empty()
        );
    }

    #[test]
    fn ids_are_unique_and_stable() {
        let s = TweakSettings {
            media_download_sites: vec!["youtube.com".into()],
            ..all_on()
        };
        let a = tweaks_for(&u("https://www.youtube.com/"), &s, false);
        let b = tweaks_for(&u("https://www.youtube.com/"), &s, false);
        assert_eq!(a, b);
        let mut v = ids(&a);
        v.sort();
        v.dedup();
        assert_eq!(v.len(), a.injections.len());
    }

    #[test]
    fn non_http_url_gets_nothing() {
        assert_eq!(
            tweaks_for(&u("file:///a.html"), &all_on(), false),
            TweakSet::default()
        );
        assert_eq!(
            tweaks_for(&u("onyx://settings"), &all_on(), false),
            TweakSet::default()
        );
    }

    #[test]
    fn settings_default_is_all_off_and_serde_tolerates_missing() {
        let s: TweakSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, TweakSettings::default());
        assert!(
            tweaks_for(&u("https://www.youtube.com/"), &s, false)
                .injections
                .is_empty()
        );
    }
}
