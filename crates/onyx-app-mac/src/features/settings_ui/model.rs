//! The Settings window's pure parts: which rows a tab shows, applying a change, search hits,
//! deep links, contributions and the coalesced save.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2_app_kit::NSView;
use onyx_settings::{Entry, Registry, SetError, Tab, Widget};
use serde_json::Value;

use crate::context::AppContext;

/// The rows a tab shows: applied keys of that tab; Advanced shows every key.
pub fn visible_entries(reg: &Registry, tab: Tab) -> Vec<Entry> {
    reg.entries()
        .into_iter()
        .filter(|e| {
            tab == Tab::Advanced
                || (super::present::home_tab(e.key, e.info.tab) == tab
                    && e.info.applied
                    && e.info.widget != Widget::Custom)
        })
        .collect()
}

/// Sets `key` to `v`; a value of the wrong type is refused and the old one stays.
pub fn apply_change(reg: &mut Registry, key: &str, v: Value) -> Result<(), SetError> {
    reg.set_json(key, v)
}

/// A search result: a setting (`key`) or a registered item (`item` indexes [`items`]), with its
/// title, a one-line description and the title of the tab it lives on.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub key: &'static str,
    pub label: &'static str,
    pub tab: &'static str,
    pub help: &'static str,
    pub item: Option<usize>,
}

/// Something besides a settings row the search can find: a card, a button, a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Item {
    pub title: &'static str,
    pub help: &'static str,
    pub keywords: &'static [&'static str],
    pub tab: Tab,
    /// The header or row text to scroll to on `tab` (empty: just show the tab).
    pub anchor: &'static str,
    /// An action to run instead of showing the tab, as `dispatch_action` takes it.
    pub action: Option<&'static str>,
}

thread_local! {
    static ITEMS: RefCell<Vec<Item>> = const { RefCell::new(Vec::new()) };
}

/// Makes `item` searchable. Call next to `contribute`, from a feature's `install()`.
pub fn register_item(item: Item) {
    ITEMS.with(|i| i.borrow_mut().push(item));
}

pub fn items() -> Vec<Item> {
    ITEMS.with(|i| i.borrow().clone())
}

/// How well `q` matches (0 is best): every word must be in the title, keywords, help or
/// `extra`; the rank is the best place any word was found: title start, a title word, anywhere
/// in the title or a keyword, then help text.
pub fn rank(q: &str, title: &str, keywords: &[&str], help: &str, extra: &str) -> Option<u8> {
    let (title, help, extra) = (title.to_lowercase(), help.to_lowercase(), extra.to_lowercase());
    let keys = keywords.join(" ").to_lowercase();
    let mut best = u8::MAX;
    for w in q.to_lowercase().split_whitespace() {
        let r = if title.starts_with(w) {
            0
        } else if title.split(|c: char| !c.is_alphanumeric()).any(|t| t.starts_with(w)) {
            1
        } else if title.contains(w) || keys.contains(w) {
            2
        } else if help.contains(w) || extra.contains(w) {
            3
        } else {
            return None;
        };
        best = best.min(r);
    }
    (best != u8::MAX).then_some(best)
}

/// Matches for `q` among the registered items, then the settings (their labels, keywords, help
/// and choice labels), best first; ties keep registration order.
pub fn search(reg: &Registry, q: &str) -> Vec<Hit> {
    let q = q.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, Hit)> = Vec::new();
    for (i, it) in items().iter().enumerate() {
        if let Some(r) = rank(q, it.title, it.keywords, it.help, "") {
            found.push((r, Hit { key: "", label: it.title, tab: it.tab.title(), help: it.help, item: Some(i) }));
        }
    }
    for e in reg.entries() {
        let help = super::present::help_for(e.key, e.info.help);
        let choices = match e.info.widget {
            onyx_settings::Widget::Popup(p) => p.iter().map(|(_, l)| *l).collect::<Vec<_>>().join(" "),
            _ => String::new(),
        };
        if let Some(r) = rank(q, e.label, e.keywords, help, &choices) {
            found.push((r, Hit { key: e.key, label: e.label, tab: tab_of(&e).title(), help, item: None }));
        }
    }
    found.sort_by_key(|(r, _)| *r);
    found.into_iter().map(|(_, h)| h).collect()
}

/// Where `e` shows: its own tab, or Advanced when no code applies it yet.
pub fn tab_of(e: &Entry) -> Tab {
    if e.info.applied {
        super::present::home_tab(e.key, e.info.tab)
    } else {
        Tab::Advanced
    }
}

/// `settings.open:<key>` names a key: dotted lower-case letters, digits and underscores.
pub fn deep_link(action: &str) -> Option<&str> {
    let key = action.strip_prefix("settings.open:")?;
    let ok = !key.is_empty()
        && !key.starts_with('.')
        && !key.ends_with('.')
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.');
    ok.then_some(key)
}

/// The JSON for a control's reading, shaped like the key's default (integers stay integers).
pub fn number_value(default: &Value, x: f64) -> Value {
    if default.is_u64() {
        Value::from(x.round().max(0.0) as u64)
    } else if default.is_i64() {
        Value::from(x.round() as i64)
    } else {
        // Two decimals: a slider's float noise never reaches the settings file.
        Value::from((x * 100.0).round() / 100.0)
    }
}

/// A list editor's text: comma-separated, blanks dropped.
pub fn list_value(text: &str) -> Value {
    Value::Array(
        text.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.to_string()))
            .collect(),
    )
}

pub fn list_text(v: &Value) -> String {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

pub const ALLOWLIST_HINT: &str = "Enter a site like example.com.";

/// An ad blocker allowlist entry is a bare host: no scheme, no path.
pub fn allowlist_entry_ok(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty()
        && !s.contains("://")
        && !s.contains(['/', ' ', '?', '#', '@'])
        && s.contains('.')
        && url::Url::parse(&format!("http://{s}/"))
            .ok()
            .and_then(|u| u.host_str().map(|h| h.eq_ignore_ascii_case(s)))
            .unwrap_or(false)
}

/// Checks a value before it is set; `Err` carries the message to show.
pub fn validate(key: &str, v: &Value) -> Result<(), &'static str> {
    if key == "adblock.allowlist"
        && v.as_array()
            .is_some_and(|a| a.iter().any(|x| !x.as_str().is_some_and(allowlist_entry_ok)))
    {
        return Err(ALLOWLIST_HINT);
    }
    Ok(())
}

/// How a value reads next to its stepper or slider.
pub fn value_text(key: &str, widget: &Widget, v: &Value) -> String {
    let x = v.as_f64().unwrap_or(0.0);
    match widget {
        _ if key == "fonts.scale" || key == "zoom.default" => format!("{}%", (x * 100.0).round()),
        Widget::Slider { .. } if v.is_f64() => format!("{x:.2}"),
        _ => format!("{}", x.round()),
    }
}

/// The settings file: saved keys this registry doesn't know are kept (another window's or a
/// later version's), registered keys come from the registry, so a reset key is gone, and so
/// are the keys a migration replaced.
pub fn merged_for_save(saved: Value, reg: &Registry) -> Value {
    let mut out = saved.as_object().cloned().unwrap_or_default();
    out.retain(|k, _| !reg.contains(k) && !onyx_settings::wired::MIGRATED_KEYS.contains(&k.as_str()));
    if let Value::Object(now) = reg.to_json() {
        out.extend(now);
    }
    Value::Object(out)
}

/// Settings a private window changes for its own session only: a site it allowed pop-ups on or
/// turned the ad blocker off for. Whatever else a private window saves, these stay as the file
/// has them.
pub const PRIVATE_SESSION_ONLY: [&str; 5] = ["adblock.allowlist", "page.popup_sites", "page.dark_sites", "page.lighter_sites", "page.lighter_off_sites"];

/// `json` (about to be written by a private window) with each of `keys` put back as `saved`
/// has it, or removed when `saved` has none.
pub fn keep_saved(json: &mut Value, saved: &Value, keys: &[&str]) {
    let Some(out) = json.as_object_mut() else { return };
    for k in keys {
        match saved.get(*k) {
            Some(v) => out.insert((*k).to_owned(), v.clone()),
            None => out.remove(*k),
        };
    }
}

/// Coalesces saves: the first change schedules one write, later ones ride along.
#[derive(Default)]
pub struct Coalescer {
    pending: bool,
}

impl Coalescer {
    /// True when the caller should schedule a write.
    pub fn mark(&mut self) -> bool {
        !std::mem::replace(&mut self.pending, true)
    }

    /// The scheduled write is running.
    pub fn take(&mut self) -> bool {
        std::mem::replace(&mut self.pending, false)
    }
}

/// Builds a view another feature adds below a tab's generated rows.
pub type Make = Box<dyn Fn(&AppContext) -> Retained<NSView>>;

thread_local! {
    static CONTRIBUTIONS: RefCell<Vec<(Tab, std::rc::Rc<Make>)>> = const { RefCell::new(Vec::new()) };
}

/// Adds a body below `tab`'s generated rows, built when the tab is first shown. Call from a
/// feature's `install()`.
pub fn contribute(tab: Tab, make: Make) {
    CONTRIBUTIONS.with(|c| c.borrow_mut().push((tab, std::rc::Rc::new(make))));
}

/// `tab`'s contributions, in registration order.
pub fn contributions(tab: Tab) -> Vec<std::rc::Rc<Make>> {
    CONTRIBUTIONS.with(|c| {
        c.borrow()
            .iter()
            .filter(|(t, _)| *t == tab)
            .map(|(_, m)| m.clone())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_private_save_keeps_the_session_only_keys_as_the_file_has_them() {
        use serde_json::json;
        let saved = json!({"adblock.allowlist": ["kept.test"], "ui.font": "Inter"});
        let mut now = json!({"adblock.allowlist": ["kept.test", "private.test"], "page.popup_sites": ["private.test"], "ui.font": "Menlo"});
        super::keep_saved(&mut now, &saved, &super::PRIVATE_SESSION_ONLY);
        assert_eq!(now, json!({"adblock.allowlist": ["kept.test"], "ui.font": "Menlo"}));
    }

    use super::*;
    use serde_json::json;

    fn reg() -> Registry {
        let mut r = Registry::default();
        onyx_security::keys::register(&mut r);
        onyx_settings::unowned::register_unowned(&mut r);
        r
    }

    #[test]
    fn tab_list_has_seventeen_titles_in_order() {
        let titles: Vec<_> = Tab::ALL.iter().map(Tab::title).collect();
        assert_eq!(titles.len(), 17);
        assert_eq!(titles[0], "General");
        assert_eq!(titles[16], "Advanced");
        assert!(titles.iter().all(|t| !t.ends_with('.')));
    }

    #[test]
    fn rows_for_tab_skip_unapplied_keys() {
        let r = reg();
        // Any key nothing honours yet: off its own tab, on Advanced (none left is fine).
        for e in r.entries().iter().filter(|e| !e.info.applied) {
            let own = visible_entries(&r, e.info.tab);
            assert!(own.iter().all(|x| x.key != e.key));
            assert!(visible_entries(&r, Tab::Advanced).iter().any(|x| x.key == e.key));
        }
        assert_eq!(visible_entries(&r, Tab::Advanced).len(), r.entries().len());
        let fonts = visible_entries(&r, Tab::Fonts);
        assert!(fonts.iter().any(|e| e.key == "fonts.scale"));
    }

    #[test]
    fn on_change_rejects_wrong_type_and_leaves_value() {
        let mut r = reg();
        assert_eq!(
            apply_change(&mut r, "adblock.enabled", json!("no")),
            Err(SetError::WrongType)
        );
        assert_eq!(r.value_json("adblock.enabled"), Some(json!(true)));
        apply_change(&mut r, "adblock.enabled", json!(false)).unwrap();
        assert_eq!(r.value_json("adblock.enabled"), Some(json!(false)));
    }

    #[test]
    fn search_hits_carry_tab_titles() {
        let r = reg();
        let hits = search(&r, "tracking");
        let hit = hits
            .iter()
            .find(|h| h.key == "privacy.strip_tracking_params")
            .unwrap();
        assert_eq!(hit.tab, "Privacy");
        assert!(search(&r, "  ").is_empty());
        // Unapplied keys are found on Advanced.
        for e in r.entries().iter().filter(|e| !e.info.applied) {
            let found = search(&r, e.label);
            assert!(found.iter().any(|h| h.key == e.key && h.tab == "Advanced"), "{}", e.key);
        }
    }

    #[test]
    fn rank_needs_every_word_and_prefers_titles() {
        let t = "Import from another browser";
        let k = ["chrome", "bookmarks"];
        assert_eq!(rank("import from browser", t, &k, "", ""), Some(0));
        assert_eq!(rank("IMPORT", t, &k, "", ""), Some(0));
        assert_eq!(rank("browser", t, &k, "", ""), Some(1));
        assert_eq!(rank("chrome", t, &k, "", ""), Some(2));
        assert_eq!(rank("history", t, &k, "Brings over history", ""), Some(3));
        assert_eq!(rank("import firefox", t, &k, "", ""), None);
        assert_eq!(rank("   ", t, &k, "", ""), None);
    }

    #[test]
    fn items_are_found_by_title_keyword_and_help_and_listed_before_settings() {
        register_item(Item {
            title: "Import passwords",
            help: "From a CSV file",
            keywords: &["csv", "safari"],
            tab: Tab::Privacy,
            anchor: "",
            action: Some("passwords.show"),
        });
        let r = reg();
        let hits = search(&r, "passwords safari");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item, Some(0));
        assert_eq!(hits[0].tab, "Privacy");
        assert_eq!(search(&r, "qwzxv").len(), 0);
        assert_eq!(search(&r, "from a csv")[0].label, "Import passwords");
        assert!(search(&r, "zzqxj nonsense").is_empty());
    }

    #[test]
    fn settings_are_found_by_a_word_in_their_help() {
        let r = reg();
        let (e, word) = r
            .entries()
            .into_iter()
            .find_map(|e| {
                let help = crate::features::settings_ui::present::help_for(e.key, e.info.help);
                let w = help.split(|c: char| !c.is_alphabetic()).find(|w| w.len() > 5 && !e.label.to_lowercase().contains(&w.to_lowercase()))?;
                Some((e, w.to_owned()))
            })
            .expect("some registered setting has help text");
        assert!(search(&r, &word).iter().any(|h| h.key == e.key), "{word}");
    }

    #[test]
    fn deep_link_key_parses() {
        assert_eq!(
            deep_link("settings.open:privacy.strip_tracking_params"),
            Some("privacy.strip_tracking_params")
        );
        for bad in ["settings.open:", "settings.open:A b", "settings.open:.x", "other:x"] {
            assert_eq!(deep_link(bad), None, "{bad}");
        }
    }

    #[test]
    fn contributions_are_returned_in_registration_order() {
        let mtm_free = |n: usize| -> Make { Box::new(move |_| panic!("not built in tests {n}")) };
        contribute(Tab::Boosts, mtm_free(1));
        contribute(Tab::Privacy, mtm_free(2));
        contribute(Tab::Boosts, mtm_free(3));
        assert_eq!(contributions(Tab::Boosts).len(), 2);
        assert_eq!(contributions(Tab::Privacy).len(), 1);
        assert!(contributions(Tab::Links).is_empty());
    }

    #[test]
    fn allowlist_rejects_scheme_path_and_empty() {
        for bad in ["https://a.com", "a.com/x", "", "  ", "nodot"] {
            assert!(!allowlist_entry_ok(bad), "{bad}");
        }
        assert!(allowlist_entry_ok("example.com"));
        assert_eq!(validate("adblock.allowlist", &json!(["a.com", "b.com/x"])), Err(ALLOWLIST_HINT));
        assert_eq!(validate("adblock.allowlist", &json!(["a.com"])), Ok(()));
        assert_eq!(validate("other", &json!(["x"])), Ok(()));
    }

    #[test]
    fn saves_are_coalesced() {
        let mut c = Coalescer::default();
        let scheduled = [c.mark(), c.mark(), c.mark()];
        assert_eq!(scheduled, [true, false, false]);
        assert!(c.take());
        assert!(c.mark());
    }

    #[test]
    fn save_keeps_unknown_keys_and_drops_reset_ones() {
        let mut r = reg();
        r.set_json("fonts.scale", json!(1.2)).unwrap();
        let saved = json!({"other.key": 1, "adblock.enabled": false, "fonts.scale": 1.1});
        let out = merged_for_save(saved, &r);
        assert_eq!(out["other.key"], 1);
        assert_eq!(out["fonts.scale"], 1.2);
        assert!(out.get("adblock.enabled").is_none());
        // A migrated key does not come back at the next launch.
        let saved = json!({"session.continue_where_left_off": false, "other.key": 1});
        let out = merged_for_save(saved, &r);
        assert!(out.get("session.continue_where_left_off").is_none());
        assert_eq!(out["other.key"], 1);
    }

    #[test]
    fn numbers_keep_their_kind() {
        assert_eq!(number_value(&json!(3), 4.6), json!(5));
        assert_eq!(number_value(&json!(1.0), 1.2345), json!(1.23));
        assert_eq!(list_value(" a.com, ,b.com"), json!(["a.com", "b.com"]));
        assert_eq!(list_text(&json!(["a", "b"])), "a, b");
        let w = Widget::Stepper { min: 0.0, max: 9.0, step: 1.0 };
        assert_eq!(value_text("fonts.scale", &w, &json!(1.2)), "120%");
        assert_eq!(value_text("zoom.default", &w, &json!(1.0)), "100%");
        assert_eq!(value_text("x", &w, &json!(7)), "7");
    }
}
