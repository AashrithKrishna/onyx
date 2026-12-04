//! onyx-settings: typed settings keys with search metadata.
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::HashMap, marker::PhantomData};

pub struct Key<T> {
    name: &'static str,
    _t: PhantomData<fn() -> T>,
}

pub mod bar_keys;

/// A settings search result with its current value.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingHit {
    pub key: &'static str,
    pub label: &'static str,
    pub value: Value,
}

struct Meta {
    key: &'static str,
    label: &'static str,
    keywords: &'static [&'static str],
}

#[derive(Default)]
pub struct Registry {
    defaults: HashMap<&'static str, Value>,
    values: HashMap<&'static str, Value>,
    meta: Vec<Meta>,
}

impl Registry {
    pub fn register<T: Serialize + DeserializeOwned + Clone>(
        &mut self,
        key: &'static str,
        default: T,
        label: &'static str,
        keywords: &'static [&'static str],
    ) -> Key<T> {
        assert!(
            !self.defaults.contains_key(key),
            "settings key {key} registered twice"
        );
        let v = serde_json::to_value(&default).expect("settings default must serialise");
        self.defaults.insert(key, v);
        self.meta.push(Meta {
            key,
            label,
            keywords,
        });
        Key {
            name: key,
            _t: PhantomData,
        }
    }

    pub fn get<T: Serialize + DeserializeOwned + Clone>(&self, k: &Key<T>) -> T {
        let default = &self.defaults[k.name];
        self.values
            .get(k.name)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_else(|| {
                serde_json::from_value(default.clone()).expect("default round-trips")
            })
    }

    pub fn set<T: Serialize + DeserializeOwned + Clone>(&mut self, k: &Key<T>, v: T) {
        if let Ok(v) = serde_json::to_value(v) {
            self.values.insert(k.name, v);
        }
    }

    /// The persisted form: an object of the values that have been set.
    pub fn to_json(&self) -> Value {
        Value::Object(
            self.values
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone()))
                .collect(),
        )
    }

    /// Loads values saved by `to_json`. Unregistered keys are ignored; a value of the wrong type
    /// is kept but `get` falls back to the default for it.
    pub fn load_json(&mut self, json: &Value) {
        let Some(map) = json.as_object() else { return };
        for (name, value) in map {
            if let Some((key, _)) = self.defaults.get_key_value(name.as_str()) {
                self.values.insert(key, value.clone());
            }
        }
    }

    /// Keys whose label or keywords contain `q` (case-insensitive), in registration order.
    pub fn search(&self, q: &str) -> Vec<&'static str> {
        self.search_hits(q).into_iter().map(|h| h.key).collect()
    }

    /// Like `search`, with each setting's label and current value.
    pub fn search_hits(&self, q: &str) -> Vec<SettingHit> {
        let q = q.to_lowercase();
        self.meta
            .iter()
            .filter(|m| {
                m.label.to_lowercase().contains(&q)
                    || m.keywords.iter().any(|k| k.to_lowercase().contains(&q))
            })
            .map(|m| SettingHit {
                key: m.key,
                label: m.label,
                value: self
                    .values
                    .get(m.key)
                    .unwrap_or(&self.defaults[m.key])
                    .clone(),
            })
            .collect()
    }

    /// Flips a bool setting. `false` when the key is missing or its value is not a bool.
    pub fn toggle_bool(&mut self, key: &str) -> bool {
        let Some((name, default)) = self.defaults.get_key_value(key) else {
            return false;
        };
        let Some(now) = self.values.get(name).unwrap_or(default).as_bool() else {
            return false;
        };
        self.values.insert(name, Value::Bool(!now));
        true
    }

    /// Sets a registered key to a raw JSON value. `false` (and nothing changes) when the key is
    /// not registered.
    pub fn set_json(&mut self, key: &str, v: Value) -> bool {
        let Some((name, _)) = self.defaults.get_key_value(key) else {
            return false;
        };
        self.values.insert(name, v);
        true
    }

    /// Drops the value of `key`, so `get` returns the default again.
    pub fn clear(&mut self, key: &str) {
        self.values.remove(key);
    }

    /// True when `key` holds a value that was set or loaded, not the default.
    pub fn is_set(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_returns_default() {
        let mut r = Registry::default();
        let k = r.register("ui.font", "Inter".to_string(), "Interface font", &[]);
        assert_eq!(r.get(&k), "Inter");
    }

    #[test]
    fn set_then_get() {
        let mut r = Registry::default();
        let k = r.register("ui.font", "Inter".to_string(), "Interface font", &[]);
        r.set(&k, "Menlo".to_string());
        assert_eq!(r.get(&k), "Menlo");
    }

    #[test]
    #[should_panic(expected = "registered twice")]
    fn duplicate_key_panics() {
        let mut r = Registry::default();
        r.register("a", 1u8, "A", &[]);
        r.register("a", "x".to_string(), "A", &[]);
    }

    #[test]
    fn search_matches_label_and_keywords() {
        let mut r = Registry::default();
        r.register(
            "ui.font",
            "Inter".to_string(),
            "Interface font",
            &["typeface"],
        );
        r.register("a.b", 1u8, "Other", &[]);
        assert_eq!(r.search("type"), vec!["ui.font"]);
        assert_eq!(r.search("OTHER"), vec!["a.b"]);
    }

    #[test]
    fn search_hits_return_label_and_value() {
        let mut r = Registry::default();
        let k = r.register(
            "ui.font",
            "Inter".to_string(),
            "Interface font",
            &["typeface"],
        );
        let hits = r.search_hits("type");
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].key, hits[0].label), ("ui.font", "Interface font"));
        assert_eq!(hits[0].value, "Inter");
        r.set(&k, "Menlo".to_string());
        assert_eq!(r.search_hits("font")[0].value, "Menlo");
    }

    #[test]
    fn toggle_bool_flips_and_rejects_other_types() {
        let mut r = Registry::default();
        let b = r.register("a.on", true, "On", &[]);
        r.register("a.n", 1u8, "N", &[]);
        assert!(r.toggle_bool("a.on"));
        assert!(!r.get(&b));
        assert!(r.toggle_bool("a.on"));
        assert!(r.get(&b));
        assert!(!r.toggle_bool("a.n"));
        assert!(!r.toggle_bool("missing"));
    }

    #[test]
    fn set_json_rejects_unregistered_and_sets_registered() {
        let mut r = Registry::default();
        let k = r.register("tabs.sleep.mode", "standard".to_string(), "Sleep", &[]);
        assert!(!r.set_json("layout.missing", serde_json::json!(true)));
        assert!(r.to_json().get("layout.missing").is_none());
        assert!(r.set_json("tabs.sleep.mode", serde_json::json!("power_saving")));
        assert_eq!(r.get(&k), "power_saving");
    }

    #[test]
    fn clear_returns_to_default() {
        let mut r = Registry::default();
        let k = r.register("a.n", 1u8, "N", &[]);
        r.set(&k, 5);
        r.clear("a.n");
        assert_eq!(r.get(&k), 1);
        r.clear("never.registered");
    }

    #[test]
    fn is_set_tracks_explicit_values() {
        let mut r = Registry::default();
        let k = r.register("a.n", 1u8, "N", &[]);
        assert!(!r.is_set("a.n"));
        r.set(&k, 1);
        assert!(r.is_set("a.n"));
        r.clear("a.n");
        assert!(!r.is_set("a.n"));
        r.load_json(&serde_json::json!({"a.n": 3}));
        assert!(r.is_set("a.n"));
    }

    #[test]
    fn json_round_trip_and_unknown_keys() {
        let mut r = Registry::default();
        let k = r.register("ui.font", "Inter".to_string(), "Interface font", &[]);
        r.set(&k, "Menlo".to_string());
        let json = r.to_json();

        let mut fresh = Registry::default();
        let k2 = fresh.register("ui.font", "Inter".to_string(), "Interface font", &[]);
        fresh.load_json(&json);
        assert_eq!(fresh.get(&k2), "Menlo");

        fresh.load_json(&serde_json::json!({"gone.key": 1, "ui.font": 7}));
        assert_eq!(fresh.get(&k2), "Inter"); // wrong type falls back to the default
        assert!(fresh.to_json().get("gone.key").is_none());
    }
}
