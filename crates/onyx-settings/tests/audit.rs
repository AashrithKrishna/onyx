//! The step 10 gate: every option in the catalogue is registered by its owner.

use onyx_settings::catalogue::{REQUIRED, step_number};
use onyx_settings::unowned::register_unowned;
use onyx_settings::{Registry, Tab, bar_keys};

/// Steps not merged into this branch yet. The orchestrator empties this as they land.
const PENDING_STEPS: &[&str] = &["5b", "5c", "9", "12", "13"];

/// Every register function reachable from this crate's tests. Keys owned by app features
/// (`app-mac/…`) are checked by the app's own audit test.
fn full_registry() -> Registry {
    let mut r = Registry::default();
    onyx_browser::sleeper::register(&mut r);
    onyx_browser::prefs::register(&mut r);
    bar_keys::register(&mut r);
    onyx_security::keys::register(&mut r);
    register_unowned(&mut r);
    r
}

fn missing(r: &Registry, include_pending: bool) -> Vec<String> {
    REQUIRED
        .iter()
        .filter(|row| !row.owner.starts_with("app-mac/"))
        .filter(|row| step_number(row.step) <= 13.0)
        .filter(|row| include_pending || !PENDING_STEPS.contains(&row.step))
        .filter(|row| !r.contains(row.key))
        .map(|row| {
            format!(
                "{} ({}) owned by {} in step {}",
                row.item, row.key, row.owner, row.step
            )
        })
        .collect()
}

#[test]
fn every_required_option_is_registered() {
    let m = missing(&full_registry(), false);
    assert!(m.is_empty(), "missing options:\n{}", m.join("\n"));
}

#[test]
#[ignore = "the orchestrator removes the ignore when steps 5b, 5c, 9, 12 and 13 have merged"]
fn later_steps_are_reported_not_skipped() {
    let m = missing(&full_registry(), true);
    assert!(m.is_empty(), "missing options:\n{}", m.join("\n"));
}

#[test]
fn unowned_keys_do_not_collide() {
    let mut r = full_registry();
    register_unowned(&mut r);
    // An earlier owner of the same name wins.
    let mut r2 = Registry::default();
    r2.register("layout.mode", "only_sidebar".to_string(), "Layout", &[]);
    register_unowned(&mut r2);
    assert_eq!(r2.value_json("layout.mode").unwrap(), "only_sidebar");
}

#[test]
fn unowned_defaults_match_zen_and_nook() {
    let r = full_registry();
    assert_eq!(r.value_json("layout.sidebar_width").unwrap(), 260);
    assert_eq!(r.value_json("layout.drag_from_content_percent").unwrap(), 5);
    assert_eq!(r.value_json("fonts.scale").unwrap(), 1.0);
    assert_eq!(r.value_json("session.max_backups").unwrap(), 7);
    assert_eq!(
        r.value_json("session.startup_mode").unwrap(),
        "favoritesAndSpace"
    );
    assert_eq!(r.value_json("app_icon.style").unwrap(), "gold-onyx");
}

#[test]
fn every_unowned_key_has_label_keywords_and_tab() {
    let mut r = Registry::default();
    register_unowned(&mut r);
    for e in r.entries() {
        let first = e.label.chars().next().unwrap();
        assert!(first.is_uppercase(), "{}: label not sentence case", e.key);
        assert!(
            !e.label.ends_with('.'),
            "{}: label ends with a full stop",
            e.key
        );
        assert!(!e.keywords.is_empty(), "{}: no keywords", e.key);
        assert_ne!(e.info.tab, Tab::Advanced, "{}", e.key);
    }
}

#[test]
fn no_two_required_rows_share_a_key() {
    let mut keys: Vec<_> = REQUIRED.iter().map(|r| r.key).collect();
    keys.sort_unstable();
    let before = keys.len();
    keys.dedup();
    assert_eq!(before, keys.len());
}

#[test]
fn step_numbers_order_lettered_steps_after_their_number() {
    assert!(step_number("5a") > step_number("5"));
    assert!(step_number("5b") < step_number("6"));
    assert_eq!(step_number("10"), 10.0);
}
