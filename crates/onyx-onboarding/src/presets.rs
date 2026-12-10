//! The tour's three starting presets. A preset is absolute: applying one first returns every
//! key any preset touches to its default, then sets its own. Keys that later steps register
//! (`layout.*`) are reported as not registered until then; [`apply_missing`] fills them in.

use onyx_settings::Registry;
use serde_json::{Value, json};

use crate::msg::PresetId;

/// Every key any preset sets.
pub const TOUCHED_KEYS: [&str; 5] = [
    "memory.saving_level",
    "tabs.switcher.card",
    "layout.compact.sidebar",
    "layout.compact.toolbar",
    "layout.toolbar",
];

/// The keys and values a preset sets. Balanced is the registry defaults.
pub fn values(id: PresetId) -> Vec<(&'static str, Value)> {
    match id {
        PresetId::Calm => vec![
            ("memory.saving_level", json!("aggressive")),
            ("tabs.switcher.card", json!(false)),
            ("layout.compact.sidebar", json!(true)),
            ("layout.compact.toolbar", json!(true)),
        ],
        PresetId::Balanced => Vec::new(),
        PresetId::Everything => vec![
            ("memory.saving_level", json!("balanced")),
            ("tabs.switcher.card", json!(true)),
            ("layout.toolbar", json!("sidebar_and_toolbar")),
        ],
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub applied: Vec<&'static str>,
    pub not_registered: Vec<&'static str>,
}

pub fn apply_preset(r: &mut Registry, id: PresetId) -> ApplyReport {
    for k in TOUCHED_KEYS {
        r.clear(k);
    }
    let mut report = ApplyReport::default();
    for (k, v) in values(id) {
        if r.set_json(k, v).is_ok() {
            report.applied.push(k);
        } else {
            report.not_registered.push(k);
        }
    }
    report
}

/// Sets the chosen preset's registered keys that hold no value yet. Returns how many.
pub fn apply_missing(r: &mut Registry, chosen: PresetId) -> usize {
    let mut n = 0;
    for (k, v) in values(chosen) {
        if !r.is_set(k) && r.set_json(k, v).is_ok() {
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> Registry {
        let mut r = Registry::default();
        r.register("memory.saving_level", "balanced".to_string(), "Sleep", &[]);
        r.register("tabs.switcher.card", true, "Card", &[]);
        r
    }

    #[test]
    fn balanced_clears_every_touched_key() {
        let mut r = registry();
        apply_preset(&mut r, PresetId::Everything);
        assert!(r.is_set("memory.saving_level"));
        let report = apply_preset(&mut r, PresetId::Balanced);
        assert_eq!(report, ApplyReport::default());
        for k in TOUCHED_KEYS {
            assert!(!r.is_set(k), "{k}");
        }
    }

    #[test]
    fn calm_sets_registered_and_reports_pending_keys() {
        let mut r = registry();
        let report = apply_preset(&mut r, PresetId::Calm);
        assert_eq!(
            report.applied,
            ["memory.saving_level", "tabs.switcher.card"]
        );
        assert_eq!(
            report.not_registered,
            ["layout.compact.sidebar", "layout.compact.toolbar"]
        );
        assert_eq!(r.to_json()["memory.saving_level"], "aggressive");
    }

    #[test]
    fn apply_missing_skips_explicitly_set_keys() {
        let mut r = registry();
        r.set_json("memory.saving_level", json!("balanced"))
            .unwrap();
        r.register("layout.compact.sidebar", false, "Compact sidebar", &[]);
        let n = apply_missing(&mut r, PresetId::Calm);
        // tabs.switcher.card and layout.compact.sidebar; layout.compact.toolbar is unregistered.
        assert_eq!(n, 2);
        assert_eq!(r.to_json()["memory.saving_level"], "balanced");
        assert_eq!(r.to_json()["layout.compact.sidebar"], true);
    }

    #[test]
    fn preset_keys_are_not_user_settings_we_never_register() {
        for id in PresetId::ALL {
            for (k, _) in values(*id) {
                assert!(
                    k.bytes()
                        .all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'.'),
                    "{k}"
                );
                assert!(TOUCHED_KEYS.contains(&k), "{k}");
            }
        }
    }
}
