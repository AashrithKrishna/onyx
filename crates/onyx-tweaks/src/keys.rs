//! Settings keys for Boosts, site tweaks, SponsorBlock and social save. Read back into the
//! [`TweakSettings`] that [`crate::tweaks_for`] takes (its `boosts` come from the store).
use onyx_settings::{Info, Key, Registry, Tab, Widget};

use crate::lighter::LighterSettings;
use crate::sites::{HomeSection, VIDEOS_PER_ROW, YouTubeSettings};
use crate::sponsorblock::{Category, Options, SkipOption, default_options};
use crate::tweakset::TweakSettings;

/// Sites where the save button shows by default (the ones the social scripts understand).
pub fn default_social_sites() -> Vec<String> {
    vec!["instagram.com".into(), "facebook.com".into()]
}

pub struct TweakKeys {
    pub boosts_enabled: Key<bool>,
    pub dissolve_on_zap: Key<bool>,
    pub custom_fonts: Key<bool>,
    pub invert_channel_floor: Key<u32>,
    pub disable_on_anonymous: Key<bool>,
    pub hide_shorts: Key<bool>,
    pub hidden_home_sections: Key<Vec<String>>,
    pub videos_per_row: Key<u32>,
    pub frame_thumbnails: Key<bool>,
    pub no_hover_preview: Key<bool>,
    pub no_autoplay_next: Key<bool>,
    pub embed_facades: Key<bool>,
    pub embed_always_sites: Key<Vec<String>>,
    pub gmail_hide_chat_meet: Key<bool>,
    pub sponsorblock: Key<bool>,
    /// One per [`Category::ALL`], same order.
    pub categories: Vec<Key<String>>,
    pub reddit_sort_hot: Key<bool>,
    pub facebook_hide_reels: Key<bool>,
    pub facebook_hide_suggested: Key<bool>,
    pub social_sites: Key<Vec<String>>,
}

fn category_key(c: Category) -> (&'static str, &'static str) {
    match c {
        Category::Sponsor => ("tweaks.sponsorblock.sponsor", "SponsorBlock: sponsor"),
        Category::Selfpromo => (
            "tweaks.sponsorblock.selfpromo",
            "SponsorBlock: self-promotion",
        ),
        Category::ExclusiveAccess => (
            "tweaks.sponsorblock.exclusive_access",
            "SponsorBlock: exclusive access",
        ),
        Category::Interaction => (
            "tweaks.sponsorblock.interaction",
            "SponsorBlock: interaction reminder",
        ),
        Category::Intro => (
            "tweaks.sponsorblock.intro",
            "SponsorBlock: intermission or intro",
        ),
        Category::Outro => (
            "tweaks.sponsorblock.outro",
            "SponsorBlock: endcards or credits",
        ),
        Category::Preview => (
            "tweaks.sponsorblock.preview",
            "SponsorBlock: preview or recap",
        ),
        Category::Filler => ("tweaks.sponsorblock.filler", "SponsorBlock: filler"),
        Category::MusicOfftopic => (
            "tweaks.sponsorblock.music_offtopic",
            "SponsorBlock: non-music section",
        ),
        Category::PoiHighlight => (
            "tweaks.sponsorblock.poi_highlight",
            "SponsorBlock: highlight",
        ),
    }
}

fn option_str(o: SkipOption) -> String {
    match o {
        SkipOption::Auto => "auto",
        SkipOption::Manual => "manual",
        SkipOption::Disabled => "disabled",
    }
    .into()
}

fn parse_option(s: &str) -> Option<SkipOption> {
    match s {
        "auto" => Some(SkipOption::Auto),
        "manual" => Some(SkipOption::Manual),
        "disabled" => Some(SkipOption::Disabled),
        _ => None,
    }
}

fn info(tab: Tab, widget: Widget, help: &'static str) -> Info {
    Info {
        tab,
        widget,
        help,
        applied: true,
    }
}

/// Registers every key. Panics, like the registry, if one is already registered.
pub fn register(r: &mut Registry) -> TweakKeys {
    let k = TweakKeys {
        boosts_enabled: r.register(
            "boosts.enabled",
            true,
            "Boosts",
            &["boost", "site style", "zen"],
        ),
        dissolve_on_zap: r.register(
            "boosts.dissolve_on_zap",
            true,
            "Dissolve elements when zapped",
            &["zap", "animation", "remove element"],
        ),
        custom_fonts: r.register(
            "boosts.custom_fonts",
            false,
            "Custom fonts in Boosts",
            &["font", "boost", "typeface"],
        ),
        invert_channel_floor: r.register(
            "boosts.invert_channel_floor",
            15u32,
            "Smart invert channel floor",
            &["dark page", "invert", "brightness floor"],
        ),
        disable_on_anonymous: r.register(
            "boosts.disable_on_anonymous",
            true,
            "Turn off Boosts in private windows by default",
            &["private", "anonymous", "incognito"],
        ),
        hide_shorts: r.register(
            "tweaks.youtube.hide_shorts",
            false,
            "YouTube: hide Shorts",
            &["shorts", "youtube", "reels"],
        ),
        hidden_home_sections: r.register(
            "tweaks.youtube.hidden_home_sections",
            Vec::<String>::new(),
            "YouTube: hidden home sections",
            &["home", "posts", "playables", "shelves", "surveys", "chips"],
        ),
        videos_per_row: r.register(
            "tweaks.youtube.videos_per_row",
            0u32,
            "YouTube: videos per row",
            &["grid", "columns", "thumbnails per row"],
        ),
        frame_thumbnails: r.register(
            "tweaks.youtube.frame_thumbnails",
            false,
            "YouTube: frame thumbnails",
            &["thumbnail", "border"],
        ),
        no_hover_preview: r.register(
            "tweaks.youtube.no_hover_preview",
            false,
            "YouTube: no video previews when hovering",
            &["autoplay", "preview", "thumbnail", "hover", "lighter"],
        ),
        no_autoplay_next: r.register(
            "tweaks.youtube.no_autoplay_next",
            false,
            "YouTube: don't autoplay the next video",
            &["autoplay", "up next", "lighter"],
        ),
        embed_facades: r.register(
            "tweaks.embeds.facades",
            true,
            "Load embedded videos, posts and chat widgets only when clicked",
            &[
                "embed",
                "youtube",
                "vimeo",
                "intercom",
                "chat widget",
                "facade",
                "lighter",
                "memory",
            ],
        ),
        embed_always_sites: r.register(
            "tweaks.embeds.always_sites",
            Vec::<String>::new(),
            "Sites where embeds always load",
            &["embed", "always load", "facade"],
        ),
        gmail_hide_chat_meet: r.register(
            "tweaks.gmail.hide_chat_meet",
            false,
            "Gmail: don't load Chat, Spaces and Meet",
            &["gmail", "chat", "meet", "spaces", "lighter", "memory"],
        ),
        sponsorblock: r.register(
            "tweaks.youtube.sponsorblock",
            false,
            "SponsorBlock",
            &["skip sponsors", "youtube", "segments"],
        ),
        categories: Category::ALL
            .iter()
            .map(|c| {
                let (key, label) = category_key(*c);
                r.register(
                    key,
                    option_str(c.default_option()),
                    label,
                    &["sponsorblock", "category"],
                )
            })
            .collect(),
        reddit_sort_hot: r.register(
            "tweaks.reddit.sort_hot",
            false,
            "Reddit: sort by Hot",
            &["reddit", "hot", "sort"],
        ),
        facebook_hide_reels: r.register(
            "tweaks.facebook.hide_reels",
            false,
            "Facebook: hide Reels",
            &["facebook", "reels"],
        ),
        facebook_hide_suggested: r.register(
            "tweaks.facebook.hide_suggested",
            false,
            "Facebook: hide suggested posts",
            &["facebook", "suggested", "feed"],
        ),
        social_sites: r.register(
            "tweaks.social.save_sites",
            default_social_sites(),
            "Sites with a save button on photos and videos",
            &[
                "instagram",
                "facebook",
                "save image",
                "save video",
                "download media",
            ],
        ),
    };
    r.describe(
        "boosts.invert_channel_floor",
        info(
            Tab::Boosts,
            Widget::Stepper {
                min: 0.0,
                max: 60.0,
                step: 1.0,
            },
            "",
        ),
    );
    r.describe(
        "tweaks.youtube.videos_per_row",
        info(
            Tab::Tweaks,
            Widget::Stepper {
                min: 0.0,
                max: 8.0,
                step: 1.0,
            },
            "0 keeps YouTube's own layout; otherwise 3 to 8.",
        ),
    );
    r.describe(
        "tweaks.youtube.hidden_home_sections",
        info(
            Tab::Tweaks,
            Widget::Custom,
            "Chosen in the YouTube section.",
        ),
    );
    r.describe(
        "tweaks.embeds.always_sites",
        info(
            Tab::Tweaks,
            Widget::List,
            "One site per line, such as example.com. Takes effect on the next page load.",
        ),
    );
    r.describe(
        "tweaks.social.save_sites",
        info(
            Tab::Tweaks,
            Widget::List,
            "One site per line, such as instagram.com.",
        ),
    );
    for c in Category::ALL {
        r.describe(
            category_key(c).0,
            info(
                Tab::Tweaks,
                Widget::Custom,
                "Chosen in the SponsorBlock section.",
            ),
        );
    }
    k
}

impl TweakKeys {
    /// The current options per SponsorBlock category.
    pub fn category_options(&self, r: &Registry) -> Options {
        let mut o = default_options();
        for (c, key) in Category::ALL.iter().zip(&self.categories) {
            if let Some(v) = parse_option(&r.get(key)) {
                o.insert(c.as_str().to_string(), v);
            }
        }
        o
    }

    /// The settings as [`TweakSettings`], with `boosts` left empty for the store to fill.
    pub fn read(&self, r: &Registry) -> TweakSettings {
        let per_row = r.get(&self.videos_per_row);
        let hidden = r
            .get(&self.hidden_home_sections)
            .into_iter()
            .filter_map(|s| serde_json::from_value::<HomeSection>(s.into()).ok())
            .collect();
        TweakSettings {
            youtube: YouTubeSettings {
                hide_shorts: r.get(&self.hide_shorts),
                hidden_home_sections: hidden,
                videos_per_row: if VIDEOS_PER_ROW.contains(&(per_row.min(255) as u8)) {
                    per_row as u8
                } else {
                    0
                },
                frame_thumbnails: r.get(&self.frame_thumbnails),
                no_hover_preview: r.get(&self.no_hover_preview),
                no_autoplay_next: r.get(&self.no_autoplay_next),
            },
            sponsor_block_enabled: r.get(&self.sponsorblock),
            reddit_sort_hot: r.get(&self.reddit_sort_hot),
            facebook_hide_reels: r.get(&self.facebook_hide_reels),
            facebook_hide_suggested: r.get(&self.facebook_hide_suggested),
            media_download_sites: r.get(&self.social_sites),
            lighter: LighterSettings {
                embed_facades: r.get(&self.embed_facades),
                embed_always_sites: r.get(&self.embed_always_sites),
                embed_test_mode: false,
                gmail_hide_chat_meet: r.get(&self.gmail_hide_chat_meet),
            },
            boosts: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> (Registry, TweakKeys) {
        let mut r = Registry::default();
        // Keys other steps hold must not clash.
        r.register("privacy.https_first", true, "HTTPS first", &[]);
        let k = register(&mut r);
        (r, k)
    }

    #[test]
    fn register_once_with_defaults() {
        let (r, k) = reg();
        assert!(r.get(&k.boosts_enabled));
        assert!(r.get(&k.dissolve_on_zap));
        assert!(!r.get(&k.custom_fonts));
        assert_eq!(r.get(&k.invert_channel_floor), 15);
        assert!(r.get(&k.disable_on_anonymous));
        assert!(!r.get(&k.hide_shorts));
        assert_eq!(r.get(&k.videos_per_row), 0);
        assert!(!r.get(&k.sponsorblock));
        assert!(!r.get(&k.reddit_sort_hot));
        let again = std::panic::catch_unwind(|| {
            let mut r2 = Registry::default();
            register(&mut r2);
            register(&mut r2);
        });
        assert!(again.is_err());
    }

    #[test]
    fn read_builds_tweak_settings_matching_registry() {
        let (mut r, k) = reg();
        r.set(&k.hide_shorts, true);
        r.set(&k.videos_per_row, 5);
        r.set(
            &k.hidden_home_sections,
            vec!["posts".into(), "bogus".into()],
        );
        r.set(&k.sponsorblock, true);
        r.set(&k.reddit_sort_hot, true);
        r.set(&k.facebook_hide_reels, true);
        r.set(&k.facebook_hide_suggested, true);
        r.set(&k.social_sites, vec!["example.com".into()]);
        let s = k.read(&r);
        assert!(s.youtube.hide_shorts);
        assert_eq!(s.youtube.videos_per_row, 5);
        assert_eq!(s.youtube.hidden_home_sections, [HomeSection::Posts]);
        assert!(s.sponsor_block_enabled && s.reddit_sort_hot);
        assert!(s.facebook_hide_reels && s.facebook_hide_suggested);
        assert_eq!(s.media_download_sites, ["example.com"]);
        assert!(s.boosts.is_empty());
    }

    #[test]
    fn every_tweak_settings_field_has_a_key() {
        // A new field fails here until it gets a key (and a line in this list).
        let fields: Vec<String> = serde_json::to_value(TweakSettings::default())
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let covered = [
            "youtube",
            "sponsorBlockEnabled",
            "redditSortHot",
            "facebookHideReels",
            "facebookHideSuggested",
            "mediaDownloadSites",
            "lighter",
            "boosts",
        ];
        let mut f = fields.clone();
        f.sort();
        let mut c: Vec<String> = covered.iter().map(|s| s.to_string()).collect();
        c.sort();
        assert_eq!(f, c);
        let yt: Vec<String> = serde_json::to_value(YouTubeSettings::default())
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(yt.len(), 6);
    }

    #[test]
    fn categories_default_to_nook_options() {
        let (r, k) = reg();
        assert_eq!(k.categories.len(), 10);
        assert_eq!(k.category_options(&r), default_options());
        let mut r = r;
        r.set(&k.categories[0], "manual".to_string());
        assert_eq!(k.category_options(&r)["sponsor"], SkipOption::Manual);
        r.set(&k.categories[1], "nonsense".to_string());
        assert_eq!(
            k.category_options(&r)["selfpromo"],
            Category::Selfpromo.default_option()
        );
    }

    #[test]
    fn videos_per_row_clamped_to_3_8_or_zero() {
        let (mut r, k) = reg();
        for (v, want) in [(0, 0), (1, 0), (2, 0), (3, 3), (8, 8), (9, 0), (1000, 0)] {
            r.set(&k.videos_per_row, v);
            assert_eq!(k.read(&r).youtube.videos_per_row, want, "{v}");
        }
    }

    #[test]
    fn social_sites_default_nonempty_and_lowercase() {
        let s = default_social_sites();
        assert!(!s.is_empty());
        assert!(s.iter().all(|d| *d == d.to_lowercase()));
    }

    #[test]
    fn keys_searchable() {
        let (r, _) = reg();
        assert!(r.search("shorts").contains(&"tweaks.youtube.hide_shorts"));
    }
}
