//! The settings keys this crate owns.

use onyx_settings::{Key, Registry};

pub struct Keys {
    pub adblock_enabled: Key<bool>,
    pub adblock_allowlist: Key<Vec<String>>,
    pub strip_tracking_params: Key<bool>,
    pub skip_redirects: Key<bool>,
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
