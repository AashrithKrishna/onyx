//! Site routing: a new tab opened from a link or the system goes to the space a rule names.
//! The rules are `routing.json` in the data folder (a list of `onyx-tweaks` rules); a rule
//! whose space is gone is ignored. A navigation inside an existing tab never reroutes.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::Path;

use onyx_tweaks::RoutingTable;
use url::Url;
use uuid::Uuid;

/// Loads the rules; a missing or unreadable file is no rules.
pub fn load(data_dir: &Path) -> RoutingTable {
    std::fs::read(data_dir.join("routing.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The space `url` should open in, if that is not the current one: a rule covers it, its space
/// still exists, and the window is not private.
pub fn target(
    table: &RoutingTable,
    url: &Url,
    current: Uuid,
    live: &HashSet<Uuid>,
    private: bool,
) -> Option<Uuid> {
    if private || !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    table.route(url).filter(|s| *s != current && live.contains(s))
}

/// What routing needs from the window.
pub trait Env {
    fn current_space(&self) -> Uuid;
    fn space_name(&self, space: Uuid) -> String;
    fn switch_space(&self, space: Uuid);
    fn new_tab(&self, url: &Url);
    fn toast(&self, text: &str);
}

thread_local! {
    static PREVIOUS: Cell<Option<Uuid>> = const { Cell::new(None) };
}

/// Opens `url` in `to`: switches there, makes the tab, and says so. Remembers where it came
/// from for [`switch_back`].
pub fn open_in(env: &dyn Env, url: &Url, to: Uuid) {
    PREVIOUS.with(|p| p.set(Some(env.current_space())));
    env.switch_space(to);
    env.new_tab(url);
    env.toast(&format!(
        "Opened in {}. Use Navigate, then Switch back, to return.",
        env.space_name(to)
    ));
}

/// Goes back to the space before the last routed tab, if it still exists.
pub fn switch_back(env: &dyn Env, live: &HashSet<Uuid>) -> bool {
    match PREVIOUS.with(Cell::take).filter(|s| live.contains(s)) {
        Some(prev) => {
            env.switch_space(prev);
            true
        }
        None => false,
    }
}

/// "Open in space" submenu: the spaces in order, as (id, name), without the current one.
#[allow(dead_code, reason = "the link menu's Open in space item is not built yet")]
pub fn space_choices(spaces: &[(Uuid, String)], current: Uuid) -> Vec<(Uuid, String)> {
    spaces.iter().filter(|(id, _)| *id != current).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use onyx_tweaks::RoutingRule;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    struct Fake {
        current: Cell<Uuid>,
        log: RefCell<Vec<String>>,
    }
    impl Env for Fake {
        fn current_space(&self) -> Uuid {
            self.current.get()
        }
        fn space_name(&self, _: Uuid) -> String {
            "Work".into()
        }
        fn switch_space(&self, s: Uuid) {
            self.current.set(s);
            self.log.borrow_mut().push("switch".into());
        }
        fn new_tab(&self, url: &Url) {
            self.log.borrow_mut().push(format!("tab {url}"));
        }
        fn toast(&self, t: &str) {
            self.log.borrow_mut().push(format!("toast {t}"));
        }
    }

    fn rig() -> (RoutingTable, Uuid, Uuid, HashSet<Uuid>) {
        let (home, work) = (Uuid::new_v4(), Uuid::new_v4());
        let t = RoutingTable {
            rules: vec![RoutingRule::new("work.test", None, work).unwrap()],
        };
        (t, home, work, HashSet::from([home, work]))
    }

    #[test]
    fn routing_creates_tab_in_target_space_and_toasts() {
        let (t, home, work, live) = rig();
        let url = u("https://app.work.test/x");
        let to = target(&t, &url, home, &live, false).unwrap();
        assert_eq!(to, work);
        let env = Fake { current: Cell::new(home), log: RefCell::default() };
        open_in(&env, &url, to);
        let log = env.log.borrow();
        assert_eq!(log[0], "switch");
        assert_eq!(log[1], "tab https://app.work.test/x");
        assert!(log[2].starts_with("toast Opened in Work."));
    }

    #[test]
    fn routing_ignores_same_space_and_non_web_urls() {
        let (t, _home, work, live) = rig();
        assert_eq!(target(&t, &u("https://work.test/"), work, &live, false), None);
        assert_eq!(target(&t, &u("file:///work.test"), work, &live, false), None);
        assert_eq!(target(&t, &u("https://other.test/"), Uuid::new_v4(), &live, false), None);
    }

    #[test]
    fn routing_ignores_dead_target_space() {
        let (t, home, work, mut live) = rig();
        live.remove(&work);
        assert_eq!(target(&t, &u("https://work.test/"), home, &live, false), None);
    }

    #[test]
    fn routing_skipped_in_private_window() {
        let (t, home, _work, live) = rig();
        assert_eq!(target(&t, &u("https://work.test/"), home, &live, true), None);
    }

    #[test]
    fn routing_longest_match_wins_through_table() {
        let (home, a, b) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let t = RoutingTable {
            rules: vec![
                RoutingRule::new("example.com", None, a).unwrap(),
                RoutingRule::new("docs.example.com", None, b).unwrap(),
            ],
        };
        let live = HashSet::from([home, a, b]);
        assert_eq!(target(&t, &u("https://docs.example.com/"), home, &live, false), Some(b));
    }

    #[test]
    fn open_in_space_submenu_lists_spaces_in_order() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let spaces = vec![(a, "Home".to_string()), (b, "Work".to_string()), (c, "Play".to_string())];
        let names: Vec<_> = space_choices(&spaces, b).into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["Home", "Play"]);
    }

    #[test]
    fn switch_back_toast_restores_previous_space() {
        let (t, home, work, live) = rig();
        let env = Fake { current: Cell::new(home), log: RefCell::default() };
        open_in(&env, &u("https://work.test/"), work);
        assert_eq!(env.current.get(), work);
        assert!(switch_back(&env, &live));
        assert_eq!(env.current.get(), home);
        assert!(!switch_back(&env, &live), "only once");
        let _ = t;
    }

    #[test]
    fn missing_file_is_no_rules() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).rules.is_empty());
        std::fs::write(dir.path().join("routing.json"), "nonsense").unwrap();
        assert!(load(dir.path()).rules.is_empty());
    }
}
