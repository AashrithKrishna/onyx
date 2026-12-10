//! onyx-settings: typed settings keys with search metadata.
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::HashMap, marker::PhantomData};

pub struct Key<T> {
    name: &'static str,
    _t: PhantomData<fn() -> T>,
}

pub mod bar_keys;
pub mod catalogue;
pub mod unowned;
pub mod wired;

/// The Settings window's tabs, in sidebar order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    General,
    Appearance,
    Layout,
    Fonts,
    Spaces,
    Tabs,
    PinnedTabs,
    AdBlocker,
    Privacy,
    Websites,
    Tweaks,
    Boosts,
    Links,
    Extensions,
    Shortcuts,
    Developer,
    Advanced,
}

impl Tab {
    pub const ALL: [Tab; 17] = [
        Tab::General,
        Tab::Appearance,
        Tab::Layout,
        Tab::Fonts,
        Tab::Spaces,
        Tab::Tabs,
        Tab::PinnedTabs,
        Tab::AdBlocker,
        Tab::Privacy,
        Tab::Websites,
        Tab::Tweaks,
        Tab::Boosts,
        Tab::Links,
        Tab::Extensions,
        Tab::Shortcuts,
        Tab::Developer,
        Tab::Advanced,
    ];

    pub fn title(&self) -> &'static str {
        match self {
            Tab::General => "General",
            Tab::Appearance => "Appearance",
            Tab::Layout => "Layout",
            Tab::Fonts => "Fonts",
            Tab::Spaces => "Spaces",
            Tab::Tabs => "Tabs",
            Tab::PinnedTabs => "Pinned tabs",
            Tab::AdBlocker => "Ad blocker",
            Tab::Privacy => "Privacy",
            Tab::Websites => "Websites",
            Tab::Tweaks => "Tweaks",
            Tab::Boosts => "Boosts",
            Tab::Links => "Links",
            Tab::Extensions => "Extensions",
            Tab::Shortcuts => "Shortcuts",
            Tab::Developer => "Developer",
            Tab::Advanced => "Advanced",
        }
    }
}

/// How the Settings window edits a key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Widget {
    Switch,
    Stepper {
        min: f64,
        max: f64,
        step: f64,
    },
    Slider {
        min: f64,
        max: f64,
    },
    /// (value, label) pairs.
    Popup(&'static [(&'static str, &'static str)]),
    Text,
    List,
    Json,
    /// Drawn by the tab's own page body (a font picker); Advanced edits it as text.
    Custom,
    /// A folder path: a label and a "Choose…" button. Empty means the setting's own default.
    Folder,
}

/// Where and how a key shows in the Settings window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Info {
    pub tab: Tab,
    pub widget: Widget,
    pub help: &'static str,
    /// False while no code applies the key yet: it shows only on the Advanced page.
    pub applied: bool,
}

/// The tab a key belongs on, from its prefix.
pub fn tab_for(key: &str) -> Tab {
    const TABLE: &[(&str, Tab)] = &[
        ("adblock.", Tab::AdBlocker),
        ("privacy.", Tab::Privacy),
        ("websites.", Tab::Websites),
        ("fonts.", Tab::Fonts),
        ("ui.font", Tab::Fonts),
        ("theme.", Tab::Appearance),
        ("ui.", Tab::Appearance),
        ("app_icon.", Tab::Appearance),
        ("layout.", Tab::Layout),
        ("compact.", Tab::Layout),
        ("spaces.", Tab::Spaces),
        ("tabs.", Tab::Tabs),
        ("memory.", Tab::Tabs),
        ("session.", Tab::General),
        ("pinned.", Tab::PinnedTabs),
        ("favorites.", Tab::PinnedTabs),
        ("folders.", Tab::PinnedTabs),
        ("tweaks.", Tab::Tweaks),
        ("youtube.", Tab::Tweaks),
        ("sponsorblock.", Tab::Tweaks),
        ("boosts.", Tab::Boosts),
        ("links.", Tab::Links),
        ("window.", Tab::Links),
        ("extensions.", Tab::Extensions),
        ("shortcuts.", Tab::Shortcuts),
        ("developer.", Tab::Developer),
        ("bar.", Tab::General),
        ("general.", Tab::General),
        ("media.", Tab::General),
        ("downloads.", Tab::General),
        ("search.", Tab::General),
    ];
    TABLE
        .iter()
        .find(|(p, _)| key.starts_with(p))
        .map_or(Tab::Advanced, |(_, t)| *t)
}

/// One registered key as the Settings window shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: &'static str,
    pub label: &'static str,
    pub keywords: &'static [&'static str],
    pub default: Value,
    pub value: Value,
    pub modified: bool,
    pub info: Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetError {
    UnknownKey,
    WrongType,
}

/// Same JSON type, counting every number as one type except that an integer key takes only
/// integers.
fn same_type(default: &Value, v: &Value) -> bool {
    match (default, v) {
        (Value::Number(d), Value::Number(n)) => !(d.is_u64() || d.is_i64()) || !n.is_f64(),
        (Value::Bool(_), Value::Bool(_))
        | (Value::String(_), Value::String(_))
        | (Value::Array(_), Value::Array(_))
        | (Value::Object(_), Value::Object(_)) => true,
        (Value::Null, _) => true,
        _ => false,
    }
}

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
    info: HashMap<&'static str, Info>,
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

    /// The key already registered under `name`, for a step that shares a key another one
    /// registered first. `None` if there is none.
    pub fn existing_key<T>(&self, name: &'static str) -> Option<Key<T>> {
        self.defaults.contains_key(name).then_some(Key {
            name,
            _t: PhantomData,
        })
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

    /// Whether `key` is registered.
    pub fn contains(&self, key: &str) -> bool {
        self.defaults.contains_key(key)
    }

    /// Records where and how `key` shows. An unregistered key panics in debug builds and is
    /// ignored in release.
    pub fn describe(&mut self, key: &'static str, info: Info) {
        debug_assert!(self.contains(key), "describe of unregistered key {key}");
        if self.contains(key) {
            self.info.insert(key, info);
        }
    }

    /// `key`'s description, or one inferred from its prefix and default's type.
    pub fn info(&self, key: &str) -> Info {
        if let Some(i) = self.info.get(key) {
            return *i;
        }
        let widget = match self.defaults.get(key) {
            Some(Value::Bool(_)) => Widget::Switch,
            Some(Value::Number(n)) => Widget::Stepper {
                min: if n.is_f64() { -1e9 } else { 0.0 },
                max: 1e9,
                step: if n.is_f64() { 0.1 } else { 1.0 },
            },
            Some(Value::String(_)) => Widget::Text,
            Some(Value::Array(_)) => Widget::List,
            _ => Widget::Json,
        };
        Info {
            tab: tab_for(key),
            widget,
            help: "",
            applied: true,
        }
    }

    /// Every key in registration order.
    pub fn entries(&self) -> Vec<Entry> {
        self.meta
            .iter()
            .map(|m| {
                let default = self.defaults[m.key].clone();
                let saved = self.values.get(m.key);
                Entry {
                    key: m.key,
                    label: m.label,
                    keywords: m.keywords,
                    value: saved.cloned().unwrap_or_else(|| default.clone()),
                    modified: saved.is_some_and(|v| *v != default),
                    default,
                    info: self.info(m.key),
                }
            })
            .collect()
    }

    /// Drops the saved value: `get` returns the default and `to_json` omits the key.
    pub fn reset(&mut self, key: &str) {
        self.values.remove(key);
    }

    /// The current value, saved or default; `None` for an unknown key.
    pub fn value_json(&self, key: &str) -> Option<Value> {
        self.values
            .get(key)
            .or_else(|| self.defaults.get(key))
            .cloned()
    }

    /// Sets `key` from JSON, refusing a value whose type differs from the default's.
    pub fn set_json(&mut self, key: &str, v: Value) -> Result<(), SetError> {
        let (name, default) = self
            .defaults
            .get_key_value(key)
            .ok_or(SetError::UnknownKey)?;
        if !same_type(default, &v) {
            return Err(SetError::WrongType);
        }
        self.values.insert(name, v);
        Ok(())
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
        assert!(
            r.set_json("layout.missing", serde_json::json!(true))
                .is_err()
        );
        assert!(r.to_json().get("layout.missing").is_none());
        assert!(
            r.set_json("tabs.sleep.mode", serde_json::json!("power_saving"))
                .is_ok()
        );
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

    fn sample() -> Registry {
        let mut r = Registry::default();
        r.register("a.on", true, "On", &["switch"]);
        r.register("a.n", 3u32, "N", &[]);
        r.register("a.f", 1.5f64, "F", &[]);
        r.register("a.s", "x".to_string(), "S", &[]);
        r.register("a.v", vec!["a".to_string()], "V", &[]);
        r.register("a.o", serde_json::json!({"k": 1}), "O", &[]);
        r
    }

    #[test]
    fn entries_follow_registration_order_with_modified_flag() {
        let mut r = sample();
        r.set_json("a.n", serde_json::json!(4)).unwrap();
        let e = r.entries();
        let keys: Vec<_> = e.iter().map(|e| e.key).collect();
        assert_eq!(keys, ["a.on", "a.n", "a.f", "a.s", "a.v", "a.o"]);
        assert!(e[1].modified && !e[0].modified);
        assert_eq!(e[1].value, 4);
        assert_eq!(e[1].default, 3);
    }

    #[test]
    fn reset_removes_saved_value_and_get_returns_default() {
        let mut r = Registry::default();
        let k = r.register("a.n", 3u32, "N", &[]);
        r.set(&k, 9);
        r.reset("a.n");
        assert_eq!(r.get(&k), 3);
        assert!(!r.entries()[0].modified);
    }

    #[test]
    fn to_json_after_reset_omits_key() {
        let mut r = sample();
        r.set_json("a.s", serde_json::json!("y")).unwrap();
        r.reset("a.s");
        assert!(r.to_json().get("a.s").is_none());
    }

    #[test]
    fn info_defaults_infer_widget_from_type() {
        let r = sample();
        assert_eq!(r.info("a.on").widget, Widget::Switch);
        assert!(matches!(r.info("a.n").widget, Widget::Stepper { .. }));
        assert!(matches!(r.info("a.f").widget, Widget::Stepper { .. }));
        assert_eq!(r.info("a.s").widget, Widget::Text);
        assert_eq!(r.info("a.v").widget, Widget::List);
        assert_eq!(r.info("a.o").widget, Widget::Json);
        assert!(r.info("a.on").applied);
        assert_eq!(r.info("a.on").tab, Tab::Advanced);
    }

    #[test]
    fn describe_overrides_inference() {
        let mut r = sample();
        let info = Info {
            tab: Tab::Fonts,
            widget: Widget::Slider { min: 0.0, max: 9.0 },
            help: "h",
            applied: false,
        };
        r.describe("a.n", info);
        assert_eq!(r.info("a.n"), info);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "unregistered")]
    fn describe_unknown_key_panics_in_debug() {
        let mut r = sample();
        r.describe("nope", r.info("a.n"));
    }

    #[test]
    fn tab_for_prefix_table() {
        for (k, t) in [
            ("adblock.enabled", Tab::AdBlocker),
            ("privacy.x", Tab::Privacy),
            ("fonts.scale", Tab::Fonts),
            ("ui.font", Tab::Fonts),
            ("ui.appearance", Tab::Appearance),
            ("theme.x", Tab::Appearance),
            ("app_icon.style", Tab::Appearance),
            ("layout.mode", Tab::Layout),
            ("compact.x", Tab::Layout),
            ("spaces.x", Tab::Spaces),
            ("tabs.x", Tab::Tabs),
            ("memory.saving_level", Tab::Tabs),
            ("session.x", Tab::General),
            ("search.x", Tab::General),
            ("pinned.x", Tab::PinnedTabs),
            ("favorites.x", Tab::PinnedTabs),
            ("folders.x", Tab::PinnedTabs),
            ("tweaks.x", Tab::Tweaks),
            ("youtube.x", Tab::Tweaks),
            ("sponsorblock.x", Tab::Tweaks),
            ("boosts.x", Tab::Boosts),
            ("links.x", Tab::Links),
            ("window.x", Tab::Links),
            ("extensions.x", Tab::Extensions),
            ("shortcuts.x", Tab::Shortcuts),
            ("developer.x", Tab::Developer),
            ("bar.x", Tab::General),
            ("general.x", Tab::General),
            ("media.x", Tab::General),
            ("downloads.x", Tab::General),
            ("unknown.thing", Tab::Advanced),
        ] {
            assert_eq!(tab_for(k), t, "{k}");
        }
        assert_eq!(Tab::ALL.len(), 17);
        assert_eq!(tab_for("websites.x"), Tab::Websites);
        assert_eq!(Tab::PinnedTabs.title(), "Pinned tabs");
    }

    #[test]
    fn set_json_rejects_wrong_type_and_keeps_old_value() {
        let mut r = sample();
        assert_eq!(
            r.set_json("a.on", serde_json::json!("yes")),
            Err(SetError::WrongType)
        );
        assert_eq!(
            r.set_json("a.n", serde_json::json!(1.5)),
            Err(SetError::WrongType)
        );
        assert_eq!(
            r.set_json("zz", serde_json::json!(1)),
            Err(SetError::UnknownKey)
        );
        assert_eq!(r.value_json("a.on"), Some(serde_json::json!(true)));
        r.set_json("a.f", serde_json::json!(2)).unwrap();
        assert_eq!(r.value_json("a.f"), Some(serde_json::json!(2)));
    }

    #[test]
    fn search_still_finds_by_keyword() {
        let r = sample();
        assert_eq!(r.search("switch"), vec!["a.on"]);
    }
}
