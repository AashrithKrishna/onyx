//! The settings keys this crate owns.

use onyx_settings::{Key, Registry};

pub struct Keys {
    pub adblock_enabled: Key<bool>,
    pub adblock_allowlist: Key<Vec<String>>,
    pub lighter_sites: Key<Vec<String>>,
    pub lighter_off_sites: Key<Vec<String>>,
    pub strip_tracking_params: Key<bool>,
    pub skip_redirects: Key<bool>,
    /// One switch per downloadable filter list, in `LISTS` order.
    pub lists: [Key<bool>; 6],
}

/// The filter lists a person can switch: (list name, settings key, label, on by default). The
/// last three are extra lists, off until switched on; Onyx downloads them only then.
pub const LISTS: [(&str, &str, &str, bool); 6] = [
    ("EasyList", "adblock.list.easylist", "EasyList (ads)", true),
    (
        "EasyPrivacy",
        "adblock.list.easyprivacy",
        "EasyPrivacy (trackers)",
        true,
    ),
    (
        "AdGuard URL Tracking Protection",
        "adblock.list.adguard_url",
        "AdGuard URL tracking protection",
        true,
    ),
    (
        "Fanboy Annoyances",
        "adblock.list.annoyances",
        "Annoyances (pop-ups, overlays, newsletter prompts)",
        false,
    ),
    (
        "Fanboy Cookie Monster",
        "adblock.list.cookie_banners",
        "Cookie banners",
        false,
    ),
    (
        "Fanboy Social",
        "adblock.list.social",
        "Social media widgets",
        false,
    ),
];

/// The names of the lists switched off in `r`.
pub fn disabled_lists(r: &Registry) -> Vec<String> {
    LISTS
        .iter()
        .filter(|(_, key, ..)| r.value_json(key).and_then(|v| v.as_bool()) == Some(false))
        .map(|(name, ..)| (*name).to_owned())
        .collect()
}

pub fn register(r: &mut Registry) -> Keys {
    Keys {
        adblock_enabled: r.register(
            "adblock.enabled",
            true,
            "Block ads and trackers",
            &["adblock", "ad blocker", "content blocker", "trackers"],
        ),
        adblock_allowlist: r.register(
            "adblock.allowlist",
            Vec::<String>::new(),
            "Sites where the ad blocker is off",
            &["adblock", "allowlist", "exceptions"],
        ),
        lighter_sites: r.register(
            "page.lighter_sites",
            Vec::<String>::new(),
            "Sites that open in the lighter mode",
            &["lighter", "lockdown", "memory", "reading"],
        ),
        lighter_off_sites: r.register(
            "page.lighter_off_sites",
            Vec::<String>::new(),
            "Sites kept out of the automatic lighter mode",
            &["lighter", "lockdown", "memory", "reading", "maximum"],
        ),
        strip_tracking_params: r.register(
            "privacy.strip_tracking_params",
            true,
            "Remove tracking parameters from links",
            &["privacy", "tracking", "utm", "fbclid"],
        ),
        skip_redirects: r.register(
            "privacy.skip_redirects",
            true,
            "Skip tracking redirects",
            &["privacy", "tracking", "redirect"],
        ),
        lists: LISTS.map(|(_, key, label, on)| {
            r.register(
                key,
                on,
                label,
                &["adblock", "filter list", "easylist", "lists"],
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_register_with_defaults() {
        let mut r = Registry::default();
        let k = register(&mut r);
        assert!(r.get(&k.adblock_enabled));
        assert!(r.get(&k.adblock_allowlist).is_empty());
        assert!(r.get(&k.strip_tracking_params));
        assert!(r.get(&k.skip_redirects));
        assert!(k.lists[..3].iter().all(|l| r.get(l)));
        // The extra lists are off until the user switches them on.
        assert!(k.lists[3..].iter().all(|l| !r.get(l)));
        assert_eq!(
            disabled_lists(&r),
            [
                "Fanboy Annoyances",
                "Fanboy Cookie Monster",
                "Fanboy Social"
            ]
        );
    }

    #[test]
    fn a_list_switched_off_is_named() {
        let mut r = Registry::default();
        let k = register(&mut r);
        for l in &k.lists[3..] {
            r.set(l, true);
        }
        r.set(&k.lists[1], false);
        assert_eq!(disabled_lists(&r), ["EasyPrivacy"]);
    }

    #[test]
    fn keys_are_searchable() {
        let mut r = Registry::default();
        register(&mut r);
        assert!(
            r.search("tracking")
                .contains(&"privacy.strip_tracking_params")
        );
    }
}
