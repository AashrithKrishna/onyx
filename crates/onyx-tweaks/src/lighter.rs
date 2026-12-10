//! Lighter pages: click-to-load embeds and Gmail without Chat and Meet. Each is a site tweak with its own switch (see `keys.rs`).
use serde::{Deserialize, Serialize};

use crate::resources as res;

pub const EMBEDS_MARKER: &str = "// Onyx click-to-load embeds";
pub const GMAIL_MARKER: &str = "// Onyx Gmail lighter";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LighterSettings {
    /// Videos, posts and chat widgets on other sites wait for a click.
    pub embed_facades: bool,
    /// Sites (and their subdomains) where embeds always load.
    pub embed_always_sites: Vec<String>,
    /// Self-test only: the local test server stands in for the providers, and `localhost` for a
    /// provider's own site.
    pub embed_test_mode: bool,
    pub gmail_hide_chat_meet: bool,
}

fn on(host: &str, domain: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == domain || h.ends_with(&format!(".{domain}"))
}

/// The sites whose own pages must keep their players and widgets untouched.
const PROVIDER_DOMAINS: [&str; 14] = [
    "youtube.com",
    "youtube-nocookie.com",
    "youtu.be",
    "vimeo.com",
    "twitter.com",
    "x.com",
    "intercom.com",
    "intercom.io",
    "drift.com",
    "driftt.com",
    "zendesk.com",
    "zdassets.com",
    "hubspot.com",
    "usemessages.com",
];

pub fn is_embed_provider_host(host: &str, test_mode: bool) -> bool {
    (test_mode && host.eq_ignore_ascii_case("localhost"))
        || PROVIDER_DOMAINS.iter().any(|d| on(host, d))
}

/// The facade script for a page on `host`, or `None` where embeds load as usual: the switch is
/// off, the site is a provider's own, or the user said to always load embeds there.
pub fn embeds_script(host: &str, s: &LighterSettings) -> Option<String> {
    if !s.embed_facades
        || is_embed_provider_host(host, s.embed_test_mode)
        || s.embed_always_sites
            .iter()
            .map(|d| d.trim().to_ascii_lowercase())
            .any(|d| !d.is_empty() && on(host, &d))
    {
        return None;
    }
    let config = serde_json::json!({ "test": s.embed_test_mode });
    Some(format!(
        "{EMBEDS_MARKER}\n{}({config});",
        res::EMBED_FACADES
    ))
}

pub fn is_gmail_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("mail.google.com")
}

pub fn gmail_script(host: &str, s: &LighterSettings) -> Option<String> {
    (s.gmail_hide_chat_meet && is_gmail_host(host)).then(|| {
        let config = serde_json::json!({ "test": s.embed_test_mode });
        format!("{GMAIL_MARKER}\n{}({config});", res::GMAIL_LIGHTER)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s() -> LighterSettings {
        LighterSettings {
            embed_facades: true,
            ..Default::default()
        }
    }

    #[test]
    fn facades_on_third_party_sites_only() {
        assert!(embeds_script("news.example.com", &s()).is_some());
        for own in [
            "www.youtube.com",
            "youtube-nocookie.com",
            "vimeo.com",
            "player.vimeo.com",
            "x.com",
            "twitter.com",
            "app.intercom.com",
            "acme.zendesk.com",
            "app.hubspot.com",
        ] {
            assert!(embeds_script(own, &s()).is_none(), "{own}");
        }
        assert!(embeds_script("notyoutube.com", &s()).is_some());
    }

    #[test]
    fn switch_and_per_site_list_turn_it_off() {
        assert!(embeds_script("news.example.com", &LighterSettings::default()).is_none());
        let mut l = s();
        l.embed_always_sites = vec![" Example.com ".into()];
        assert!(embeds_script("news.example.com", &l).is_none());
        assert!(embeds_script("example.org", &l).is_some());
    }

    #[test]
    fn gmail_only_on_gmail() {
        let l = LighterSettings {
            gmail_hide_chat_meet: true,
            ..Default::default()
        };
        assert!(gmail_script("mail.google.com", &l).is_some());
        assert!(gmail_script("docs.google.com", &l).is_none());
        assert!(gmail_script("mail.google.com", &LighterSettings::default()).is_none());
    }
}
