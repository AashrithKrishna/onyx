use crate::detect::*;
use crate::dry_run::*;
use crate::*;
use rusqlite::Connection;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Home {
        Home {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn path(&self) -> &Path {
        self.dir.path()
    }
    fn support(&self) -> PathBuf {
        self.path().join("Library/Application Support")
    }
    fn env(&self) -> Env {
        Env::new(self.path(), vec![self.path().join("Applications")])
    }
    fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let p = self.support().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }
}

fn chrome_time(unix: i64) -> i64 {
    (unix + 11_644_473_600) * 1_000_000
}

fn chromium_history(path: &Path, rows: &[(&str, &str, i64, i64)]) -> Connection {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let c = Connection::open(path).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER);").unwrap();
    for (u, t, n, when) in rows {
        c.execute(
            "INSERT INTO urls(url,title,visit_count,last_visit_time) VALUES (?1,?2,?3,?4)",
            rusqlite::params![u, t, n, chrome_time(*when)],
        )
        .unwrap();
    }
    c
}

fn sample_bookmarks() -> serde_json::Value {
    json!({"roots": {
        "bookmark_bar": {"type":"folder","name":"Bookmarks bar","children":[
            {"type":"url","name":"Example","url":"https://example.com/"},
            {"type":"folder","name":"Reading","children":[{"type":"url","name":"Wiki","url":"https://en.wikipedia.org/wiki/Rust"}]},
            {"type":"url","name":"Script","url":"javascript:alert(1)"}
        ]},
        "other": {"type":"folder","name":"Other bookmarks","children":[]},
        "synced": {"type":"folder","name":"Mobile bookmarks","children":[{"type":"url","name":"Mobile","url":"http://example.org/m"}]}
    }})
}

fn write_forbidden(home: &Home, dir: &str) {
    for f in [
        "Cookies",
        "Login Data",
        "Web Data",
        "key4.db",
        "logins.json",
        "cookies.sqlite",
    ] {
        home.write(&format!("{dir}/{f}"), "SECRET");
    }
}

// MARK: - guard

#[test]
fn forbidden_names_are_refused() {
    for n in [
        "Cookies",
        "cookies",
        "Login Data",
        "Web Data",
        "key4.db",
        "logins.json",
        "cookies.sqlite",
        "Cookies-journal",
        "Login Data-wal",
        "cookies.sqlite-shm",
    ] {
        assert!(guard::is_forbidden(Path::new(&format!("/x/y/{n}"))), "{n}");
    }
    assert!(!guard::is_forbidden(Path::new("/x/History")));
    assert!(!guard::is_forbidden(Path::new("/x/places.sqlite")));
    let h = Home::new();
    let p = h.write("Google/Chrome/Default/Cookies", "SECRET");
    assert!(matches!(guard::read(&p), Err(ImportError::Forbidden(_))));
    assert!(matches!(
        guard::open_sqlite_copy(&p),
        Err(ImportError::Forbidden(_))
    ));
}

#[test]
fn reader_never_opens_credential_files() {
    let h = Home::new();
    for dir in [
        "Google/Chrome/Default",
        "Firefox/Profiles/abc.default",
        "Arc/User Data/Default",
        "Dia/User Data/Default",
        "zen/Profiles/x.default",
    ] {
        write_forbidden(&h, dir);
    }
    h.write(
        "Google/Chrome/Default/Bookmarks",
        sample_bookmarks().to_string(),
    );
    h.write(
        "Firefox/Profiles/abc.default/sessionstore.jsonlz4",
        mozlz4::encode(b"{}"),
    );
    h.write(
        "Arc/StorableSidebar.json",
        json!({"sidebar":{"containers":[{"spaces":[]}]}}).to_string(),
    );
    h.write(
        "Dia/StorableProfileContainers.json",
        json!({"containers":[]}).to_string(),
    );
    fs::create_dir_all(h.path().join("Library/Safari")).unwrap();
    fs::write(h.path().join("Library/Safari/Bookmarks.plist"), "x").unwrap();
    let _hist = chromium_history(
        &h.support().join("Google/Chrome/Default/History"),
        &[("https://example.com/", "E", 1, 1_700_000_000)],
    );
    let _ = guard::take_log();
    for kind in BrowserKind::ALL {
        let _ = read_browser(&h.env(), kind);
    }
    let log = guard::take_log();
    assert!(log.len() > 5, "the readers must have opened something");
    assert!(
        log.iter().all(|p| !guard::is_forbidden(p)),
        "opened: {:?}",
        log.iter()
            .filter(|p| guard::is_forbidden(p))
            .collect::<Vec<_>>()
    );
}

// MARK: - detect

fn launch_services(h: &Home, handlers: Vec<(&str, &str)>) {
    let arr: Vec<plist::Value> = handlers
        .into_iter()
        .map(|(scheme, id)| {
            let mut d = plist::Dictionary::new();
            d.insert("LSHandlerURLScheme".into(), scheme.into());
            d.insert("LSHandlerRoleAll".into(), id.into());
            plist::Value::Dictionary(d)
        })
        .collect();
    let mut root = plist::Dictionary::new();
    root.insert("LSHandlers".into(), plist::Value::Array(arr));
    let p = h
        .path()
        .join("Library/Preferences/com.apple.LaunchServices/com.apple.launchservices.secure.plist");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    plist::Value::Dictionary(root).to_file_binary(p).unwrap();
}

#[test]
fn launch_services_plist_https_handler() {
    let h = Home::new();
    launch_services(
        &h,
        vec![
            ("mailto", "com.apple.mail"),
            ("http", "com.google.chrome"),
            ("https", "company.thebrowser.Browser"),
        ],
    );
    assert_eq!(
        default_from_launch_services(h.path()).as_deref(),
        Some("company.thebrowser.Browser")
    );
    assert_eq!(
        LaunchServicesPlist {
            home: h.path().into()
        }
        .default_browser(),
        Some(BrowserKind::Arc)
    );
    assert_eq!(
        kind_from_bundle_id("org.mozilla.firefox"),
        Some(BrowserKind::Firefox)
    );
    assert_eq!(
        kind_from_bundle_id("com.example.ardia"),
        Some(BrowserKind::Ardia)
    );
    assert_eq!(kind_from_bundle_id("com.example.other"), None);
    assert_eq!(
        default_from_launch_services(Path::new("/nonexistent")),
        None
    );
}

#[test]
fn detects_installed_and_puts_default_first() {
    let h = Home::new();
    fs::create_dir_all(h.path().join("Applications/Google Chrome.app")).unwrap();
    fs::create_dir_all(h.path().join("Applications/Zen.app")).unwrap();
    h.write("Arc/StorableSidebar.json", "{}");
    fs::create_dir_all(h.path().join("Library/Safari")).unwrap();
    fs::write(h.path().join("Library/Safari/History.db"), "").unwrap();
    let found = detect(
        &h.env(),
        &LaunchServicesPlist {
            home: h.path().into(),
        },
    );
    let kinds: Vec<_> = found.iter().map(|d| d.kind).collect();
    assert_eq!(
        kinds,
        [
            BrowserKind::Safari,
            BrowserKind::Chrome,
            BrowserKind::Arc,
            BrowserKind::Zen
        ]
    );
    launch_services(&h, vec![("https", "app.zen-browser.zen")]);
    let found = detect(
        &h.env(),
        &LaunchServicesPlist {
            home: h.path().into(),
        },
    );
    assert_eq!(found[0].kind, BrowserKind::Zen);
    assert!(found[0].is_default && found[0].app.is_some() && !found[0].has_data);
    assert!(found.iter().filter(|d| d.is_default).count() == 1);
}

// MARK: - chromium

fn chrome_home() -> Home {
    let h = Home::new();
    let d = "Google/Chrome/Default";
    write_forbidden(&h, d);
    h.write(&format!("{d}/Bookmarks"), sample_bookmarks().to_string());
    h.write(
        &format!("{d}/Preferences"),
        json!({
            "default_search_provider_data": {"template_url_data": {"short_name": "DuckDuckGo", "url": "https://duckduckgo.com/?q={searchTerms}"}},
            "extensions": {"settings": {
                "aaaa": {"from_webstore": true, "state": 1, "disable_reasons": []},
                "bbbb": {"from_webstore": true, "state": 1, "disable_reasons": [1]},
                "cccc": {"from_webstore": false, "state": 1},
                "dddd": {"from_webstore": true, "state": 0}
            }}
        })
        .to_string(),
    );
    h.write("Google/Chrome/Local State", json!({"profile": {"info_cache": {"Default": {"name": "Me"}}}, "os_crypt": {"encrypted_key": "SECRET"}}).to_string());
    h
}

#[test]
fn bookmarks_become_folder_tree() {
    let h = chrome_home();
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    let p = &b.profiles[0];
    assert_eq!(p.name, "Me");
    assert_eq!(
        p.bookmarks,
        vec![
            Node::folder(
                "Bookmarks bar",
                vec![
                    Node::tab("https://example.com/", "Example"),
                    Node::folder(
                        "Reading",
                        vec![Node::tab("https://en.wikipedia.org/wiki/Rust", "Wiki")]
                    )
                ]
            ),
            Node::folder(
                "Mobile bookmarks",
                vec![Node::tab("http://example.org/m", "Mobile")]
            ),
        ]
    );
}

#[test]
fn history_read_from_copy_with_wal_and_converted_to_unix() {
    let h = chrome_home();
    let path = h.support().join("Google/Chrome/Default/History");
    // The connection stays open, so the rows live in the -wal file as they would in a running browser.
    let _live = chromium_history(
        &path,
        &[
            ("https://example.com/a", "A", 3, 1_700_000_000),
            ("https://example.com/zero", "Z", 0, 1),
            ("chrome://settings", "S", 1, 1),
        ],
    );
    assert!(path.with_file_name("History-wal").exists());
    let before = fs::read(&path).unwrap();
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    assert_eq!(
        b.profiles[0].history,
        vec![HistoryEntry {
            url: "https://example.com/a".into(),
            title: "A".into(),
            visit_count: 3,
            last_visit: 1_700_000_000
        }]
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "the original is untouched"
    );
}

#[test]
fn default_search_from_preferences() {
    let h = chrome_home();
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    let e = b.profiles[0].search_engine.clone().unwrap();
    assert_eq!(e.name, "DuckDuckGo");
    assert_eq!(
        e.url_template.as_deref(),
        Some("https://duckduckgo.com/?q={searchTerms}")
    );
}

#[test]
fn extension_ids_exclude_disabled_and_non_store() {
    let h = chrome_home();
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    assert_eq!(b.profiles[0].extension_ids, vec!["aaaa"]);
}

#[test]
fn session_tabs_best_effort_and_garbage_is_ignored() {
    let h = chrome_home();
    let snss = chromium::build_snss(
        &[
            (1, "https://example.com/one", "One"),
            (2, "https://example.com/two", "Two ✓"),
            (3, "https://example.com/closed", "C"),
        ],
        &[3],
    );
    h.write("Google/Chrome/Default/Sessions/Session_13300000000", &snss);
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    assert_eq!(
        b.profiles[0].spaces[0].tabs,
        vec![
            Node::tab("https://example.com/one", "One"),
            Node::tab("https://example.com/two", "Two ✓")
        ]
    );
    // Truncations and noise give less, never a panic.
    for n in 0..snss.len() {
        let _ = chromium::parse_snss(&snss[..n]);
    }
    assert!(chromium::parse_snss(b"not a session file at all").is_empty());
}

#[test]
fn multiple_profiles() {
    let h = chrome_home();
    h.write(
        "Google/Chrome/Profile 1/Bookmarks",
        sample_bookmarks().to_string(),
    );
    h.write("Google/Chrome/Profile 1/Preferences", "{}");
    h.write("Google/Chrome/Crashpad/junk", "x");
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    assert_eq!(
        b.profiles
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["Me", "Profile 1"]
    );
}

#[test]
fn opera_flat_layout() {
    let h = Home::new();
    h.write(
        "com.operasoftware.Opera/Bookmarks",
        sample_bookmarks().to_string(),
    );
    let b = chromium::read(&h.env(), BrowserKind::Opera).unwrap();
    assert_eq!(b.profiles.len(), 1);
    assert_eq!(b.profiles[0].bookmarks.len(), 2);
}

#[test]
fn missing_dir_is_not_installed_error() {
    let h = Home::new();
    for kind in BrowserKind::ALL {
        assert!(
            matches!(read_browser(&h.env(), kind), Err(ImportError::NotFound(_))),
            "{kind:?}"
        );
    }
}

#[test]
fn malformed_input_is_an_error_not_a_panic() {
    let h = Home::new();
    h.write("Google/Chrome/Default/Bookmarks", "{ not json");
    // The rest of the profile is still read; the bad file is reported, not silently dropped.
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    assert!(b.profiles[0].bookmarks.is_empty());
    assert!(b.profiles[0].notes[0].starts_with("Bookmarks were skipped"));
    h.write("Google/Chrome/Default/History", "this is not a database");
    assert!(chromium::read_history(&h.support().join("Google/Chrome/Default/History")).is_err());
    assert!(arc::parse_sidebar(b"[1,2").is_err());
    assert!(dia::parse(b"nope").is_err());
}

// MARK: - arc and dia

fn arc_sidebar() -> serde_json::Value {
    json!({"sidebar": {"containers": [
        {"global": {}},
        {
            "spaces": ["sp1", {"id": "sp1", "title": "Work", "profile": {"default": true},
                "containerIDs": ["pinned", "c-pin", "unpinned", "c-unp"],
                "customInfo": {"iconType": {"emoji_v2": "💼"}, "windowTheme": {"primaryColorPalette": {"midTone": {"red": 1.0, "green": 0.5, "blue": 0.0}}}}},
                "sp2", {"id": "sp2", "title": "Play", "profile": {"custom": {"_0": {"directoryBasename": "Profile 1"}}}, "containerIDs": ["pinned", "c-pin2", "unpinned", "c-unp2"]}],
            "topAppsContainerIDs": [{"default": true}, "c-fav"],
            "items": [
                "c-pin", {"id": "c-pin", "data": {"itemContainer": {}}, "childrenIds": ["t1", "f1"]},
                "t1", {"id": "t1", "title": "My docs", "data": {"tab": {"savedURL": "https://example.com/docs", "savedTitle": "Docs"}}, "childrenIds": ["t1c"]},
                "t1c", {"id": "t1c", "title": "Child", "data": {"tab": {"savedURL": "", "currentURL": "https://example.com/child", "savedTitle": "Child"}}, "childrenIds": []},
                "f1", {"id": "f1", "title": "Folder", "data": {"list": {}}, "childrenIds": ["t2", "split"]},
                "t2", {"id": "t2", "title": "Two", "data": {"tab": {"savedURL": "https://example.com/two", "savedTitle": "Two"}}, "childrenIds": []},
                "split", {"id": "split", "data": {"splitView": {}}, "childrenIds": ["t3"]},
                "t3", {"id": "t3", "data": {"tab": {"savedURL": "https://example.com/three", "savedTitle": "Three"}}, "childrenIds": []},
                "c-unp", {"id": "c-unp", "data": {"itemContainer": {}}, "childrenIds": ["t4", "t1"]},
                "t4", {"id": "t4", "title": "Four", "data": {"tab": {"savedURL": "https://example.com/four", "savedTitle": "Four"}}, "childrenIds": []},
                "c-fav", {"id": "c-fav", "data": {"itemContainer": {}}, "childrenIds": ["t5"]},
                "t5", {"id": "t5", "data": {"tab": {"savedURL": "https://example.com/fav", "savedTitle": "Fav"}}, "childrenIds": []},
                "c-pin2", {"id": "c-pin2", "data": {"itemContainer": {}}, "childrenIds": []},
                "c-unp2", {"id": "c-unp2", "data": {"itemContainer": {}}, "childrenIds": []}
            ]
        }
    ]}})
}

#[test]
fn arc_spaces_pinned_unpinned_folders() {
    let s = arc::parse_sidebar(arc_sidebar().to_string().as_bytes()).unwrap();
    assert_eq!(s.spaces.len(), 2);
    let work = &s.spaces[0];
    assert_eq!(
        (
            work.title.as_str(),
            work.emoji.as_deref(),
            work.accent.as_deref(),
            work.profile.as_str()
        ),
        ("Work", Some("💼"), Some("#FF8000"), "default")
    );
    assert_eq!(
        work.pinned,
        vec![
            Node::Tab {
                url: "https://example.com/docs".into(),
                title: "Docs".into(),
                custom_title: Some("My docs".into())
            },
            Node::Tab {
                url: "https://example.com/child".into(),
                title: "Child".into(),
                custom_title: None
            },
            Node::folder(
                "Folder",
                vec![
                    Node::tab("https://example.com/two", "Two"),
                    Node::tab("https://example.com/three", "Three")
                ]
            ),
        ]
    );
    // t1 was already placed under pinned: each item is read once.
    assert_eq!(
        work.unpinned,
        vec![Node::tab("https://example.com/four", "Four")]
    );
    assert_eq!(s.spaces[1].profile, "Profile 1");
}

#[test]
fn arc_favourites_by_profile() {
    let s = arc::parse_sidebar(arc_sidebar().to_string().as_bytes()).unwrap();
    assert_eq!(
        s.favourites["default"],
        vec![Node::tab("https://example.com/fav", "Fav")]
    );
}

fn atc(rules: serde_json::Value) -> Vec<u8> {
    json!({"rules": rules}).to_string().into_bytes()
}

fn rule(pattern: &str, space: &str) -> serde_json::Value {
    json!({"sourceComponents": [{"componentType": {"urlMatch": {"_0": {"contains": {}}, "_1": pattern}}}], "destination": {"space": {"_0": {"space": {"_0": space}}}}})
}

#[test]
fn arc_atc_contains_rule_becomes_routing_rule_other_shapes_skipped() {
    let two_parts = json!({"sourceComponents": [{}, {}], "destination": {}});
    let matches = json!({"sourceComponents": [{"componentType": {"urlMatch": {"_0": {"matches": {}}, "_1": "x"}}}], "destination": {"space": {"_0": {"space": {"_0": "sp1"}}}}});
    let r = arc::parse_routing(&atc(json!([
        rule("example.com/work", "sp1"),
        two_parts,
        matches
    ])));
    assert_eq!(
        r.routes,
        vec![("example.com/work".to_owned(), "sp1".to_owned())]
    );
    assert_eq!(r.skipped, 2);
}

#[test]
fn arc_site_rules_validate_host_and_dedupe() {
    let r = arc::parse_routing(&atc(json!([
        rule("https://Example.com/work", "sp1"),
        rule("example.com/work", "sp2"),
        rule("example.com", "sp1"),
        rule("not a host", "sp1"),
        rule("example.com/bad path!", "sp1"),
        rule("other.org", "unknown")
    ])));
    let names = [
        ("sp1".to_owned(), "Work".to_owned()),
        ("sp2".to_owned(), "Play".to_owned()),
    ]
    .into_iter()
    .collect();
    let (rules, skipped) = arc::site_rules(&r, &names);
    assert_eq!(
        rules,
        vec![
            RoutingRule {
                domain: "example.com".into(),
                path_prefix: Some("/work".into()),
                space: "Work".into()
            },
            RoutingRule {
                domain: "example.com".into(),
                path_prefix: None,
                space: "Work".into()
            }
        ]
    );
    assert_eq!(skipped, 3);
}

#[test]
fn arc_read_end_to_end() {
    let h = Home::new();
    h.write("Arc/StorableSidebar.json", arc_sidebar().to_string());
    h.write(
        "Arc/StorableLinkRouting.json",
        atc(json!([rule("example.com/work", "sp1")])),
    );
    h.write(
        "Arc/User Data/Local State",
        json!({"profile": {"info_cache": {"Default": {"name": "Main"}}}}).to_string(),
    );
    write_forbidden(&h, "Arc/User Data/Default");
    let _hist = chromium_history(
        &h.support().join("Arc/User Data/Default/History"),
        &[("https://example.com/h", "H", 2, 1_700_000_000)],
    );
    h.write(
        "Arc/User Data/Default/Preferences",
        json!({"extensions": {"settings": {"zzzz": {"from_webstore": true, "state": 1}}}})
            .to_string(),
    );
    let b = arc::read(&h.env()).unwrap();
    assert_eq!(b.profiles.len(), 2);
    let main = &b.profiles[0];
    assert_eq!(
        (
            main.name.as_str(),
            main.spaces[0].name.as_str(),
            main.history.len(),
            main.extension_ids.clone()
        ),
        ("Main", "Work", 1, vec!["zzzz".to_owned()])
    );
    assert_eq!(main.spaces[0].favourites.len(), 1);
    assert_eq!(main.routing_rules.len(), 1);
    assert_eq!(b.profiles[1].name, "Profile 1");
}

fn dia_json() -> String {
    let tab = |id: &str, url: &str, title: Option<&str>| json!({"id": id, "contents": [{"variant": {"webContent": {"_0": {"url": url, "title": title}}}}]});
    json!({"version": 1, "containers": [
        {"tabs": [tab("a", "https://example.com/fav", Some("Fav"))], "id": {"container": {"favorites": {}}, "profileID": "Default"}},
        {"tabs": [tab("b", "https://example.com/win", None), tab("c", "", Some("Empty")), {"id": "d", "contents": [{"variant": {}}]}], "id": {"container": {"window": {"_0": "w1"}}, "profileID": "Default"}}
    ]}).to_string()
}

#[test]
fn dia_favourites_and_window_tabs() {
    let p = dia::parse(dia_json().as_bytes()).unwrap();
    assert_eq!(p.len(), 1);
    assert_eq!(
        p[0].favourites,
        vec![Node::tab("https://example.com/fav", "Fav")]
    );
    assert_eq!(
        p[0].window_tabs,
        vec![Node::tab(
            "https://example.com/win",
            "https://example.com/win"
        )]
    );
}

#[test]
fn dia_read_end_to_end() {
    let h = Home::new();
    h.write("Dia/StorableProfileContainers.json", dia_json());
    let b = dia::read(&h.env()).unwrap();
    assert_eq!(b.profiles[0].spaces[0].favourites.len(), 1);
    assert_eq!(b.profiles[0].spaces[0].tabs.len(), 1);
}

// MARK: - firefox and zen

#[test]
fn mozlz4_round_trip() {
    let data = br#"{"windows":[]}"#.repeat(50);
    assert_eq!(mozlz4::decode(&mozlz4::encode(&data)).unwrap(), data);
}

#[test]
fn mozlz4_rejects_bad_magic_and_huge_size() {
    assert!(mozlz4::decode(b"").is_err());
    assert!(mozlz4::decode(b"notmozlz4data").is_err());
    let mut huge = b"mozLz40\0".to_vec();
    huge.extend(u32::MAX.to_le_bytes());
    huge.extend([1, 2, 3]);
    assert!(mozlz4::decode(&huge).is_err());
    let mut short = mozlz4::encode(b"hello hello hello hello");
    short.truncate(14);
    assert!(mozlz4::decode(&short).is_err());
}

fn places(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let c = Connection::open(path).unwrap();
    c.execute_batch(
        "CREATE TABLE moz_places(id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, last_visit_date INTEGER);
         CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY, type INTEGER, parent INTEGER, fk INTEGER, position INTEGER, title TEXT, guid TEXT);
         INSERT INTO moz_places VALUES (1,'https://example.com/a','A',4,1700000000000000),(2,'https://example.com/b','B',0,NULL),(3,'place:sort=8','Q',1,1700000000000000),(4,'https://example.com/tagged','T',1,1700000000000000);
         INSERT INTO moz_bookmarks VALUES (1,2,0,NULL,0,'','root________'),(2,2,1,NULL,0,'menu','menu________'),(3,2,1,NULL,1,'toolbar','toolbar_____'),(4,2,1,NULL,2,'','tags________'),(5,2,1,NULL,3,'unfiled','unfiled_____'),
           (6,1,3,1,0,'Bm A','g6'),(7,2,3,NULL,1,'Sub','g7'),(8,1,7,2,0,'Bm B','g8'),(9,2,4,NULL,0,'tagname','g9'),(10,1,9,4,0,'tagged','g10'),(11,3,3,NULL,2,NULL,'g11'),(12,1,3,3,3,'Query','g12');",
    )
    .unwrap();
}

#[test]
fn places_bookmarks_tree_skips_tags() {
    let h = Home::new();
    places(
        &h.support()
            .join("Firefox/Profiles/abc.default-release/places.sqlite"),
    );
    let b = firefox::read(&h.env(), BrowserKind::Firefox).unwrap();
    let p = &b.profiles[0];
    assert_eq!(p.name, "default-release");
    assert_eq!(
        p.bookmarks,
        vec![Node::folder(
            "Bookmarks toolbar",
            vec![
                Node::tab("https://example.com/a", "Bm A"),
                Node::folder("Sub", vec![Node::tab("https://example.com/b", "Bm B")])
            ]
        )]
    );
}

#[test]
fn places_history_counts() {
    let h = Home::new();
    places(
        &h.support()
            .join("Firefox/Profiles/abc.default/places.sqlite"),
    );
    let b = firefox::read(&h.env(), BrowserKind::Firefox).unwrap();
    let hist = &b.profiles[0].history;
    assert_eq!(hist.len(), 2);
    assert!(hist.contains(&HistoryEntry {
        url: "https://example.com/a".into(),
        title: "A".into(),
        visit_count: 4,
        last_visit: 1_700_000_000
    }));
}

fn zen_json() -> serde_json::Value {
    let tab = |url: &str, title: &str, extra: serde_json::Value| {
        let mut t = json!({"entries": [{"url": "about:blank", "title": ""}, {"url": url, "title": title}], "index": 2});
        t.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        t
    };
    json!({
        "spaces": [
            {"uuid": "{s1}", "name": "Home", "icon": "🏠", "theme": {"type": "gradient", "gradientColors": [{"c": [255, 128, 0]}]}},
            {"uuid": "{s2}", "name": "Work", "icon": "", "theme": null}
        ],
        "tabs": [
            tab("https://example.com/ess", "Ess", json!({"zenEssential": true, "zenWorkspace": "{s1}"})),
            tab("https://example.com/pin", "Pin", json!({"pinned": true, "zenWorkspace": "{s1}"})),
            tab("https://example.com/open", "Open", json!({"zenWorkspace": "{s1}"})),
            tab("https://example.com/in-folder", "InFolder", json!({"pinned": true, "zenWorkspace": "{s1}", "groupId": "g1"})),
            tab("https://example.com/nested", "Nested", json!({"pinned": true, "zenWorkspace": "{s1}", "groupId": "g2"})),
            tab("https://example.com/work", "Work", json!({"zenWorkspace": "{s2}"})),
            {"entries": [{"url": "about:blank"}], "zenWorkspace": "{s1}"}
        ],
        "groups": [{"id": "g1", "name": "Folder", "pinned": true}, {"id": "g2", "name": "Inner", "parentGroupId": "g1", "pinned": true}]
    })
}

#[test]
fn zen_sessions_spaces_essentials_pinned_folders() {
    let s = firefox::parse_zen_sessions(&zen_json(), "x");
    assert_eq!(s.len(), 2);
    let home = &s[0];
    assert_eq!(
        (
            home.name.as_str(),
            home.icon.as_deref(),
            home.colour.as_deref()
        ),
        ("Home", Some("🏠"), Some("#FF8000"))
    );
    assert!(home.theme.is_some());
    assert_eq!(
        home.favourites,
        vec![Node::tab("https://example.com/ess", "Ess")]
    );
    assert_eq!(
        home.pinned,
        vec![
            Node::folder(
                "Folder",
                vec![
                    Node::folder(
                        "Inner",
                        vec![Node::tab("https://example.com/nested", "Nested")]
                    ),
                    Node::tab("https://example.com/in-folder", "InFolder")
                ]
            ),
            Node::tab("https://example.com/pin", "Pin")
        ]
    );
    assert_eq!(
        home.tabs,
        vec![Node::tab("https://example.com/open", "Open")]
    );
    assert_eq!(s[1].name, "Work");
    assert_eq!(
        s[1].tabs,
        vec![Node::tab("https://example.com/work", "Work")]
    );
    assert!(firefox::parse_zen_sessions(&json!({"spaces": 5}), "x").is_empty());
}

#[test]
fn zen_falls_back_to_backup_recovery() {
    let h = Home::new();
    let dir = "zen/Profiles/abc.Default (release)";
    h.write(&format!("{dir}/places.sqlite"), "");
    h.write(&format!("{dir}/zen-sessions.jsonlz4"), "corrupt");
    h.write(
        &format!("{dir}/zen-sessions-backup/recovery.baklz4"),
        mozlz4::encode(zen_json().to_string().as_bytes()),
    );
    write_forbidden(&h, dir);
    let b = firefox::read(&h.env(), BrowserKind::Zen).unwrap();
    assert_eq!(b.profiles[0].spaces.len(), 2);
}

#[test]
fn firefox_session_tabs_and_pinned() {
    let h = Home::new();
    let session = json!({"windows": [{"tabs": [
        {"entries": [{"url": "https://example.com/p", "title": "P"}], "index": 1, "pinned": true},
        {"entries": [{"url": "https://example.com/old"}, {"url": "https://example.com/now", "title": "Now"}], "index": 2},
        {"entries": [{"url": "about:newtab"}], "index": 1},
        {"entries": []}
    ]}]});
    h.write(
        "Firefox/Profiles/abc.default/sessionstore-backups/recovery.jsonlz4",
        mozlz4::encode(session.to_string().as_bytes()),
    );
    h.write("Firefox/Profiles/abc.default/places.sqlite", "");
    h.write(
        "Firefox/Profiles/abc.default/extensions.json",
        json!({"addons": [{"id": "uBlock0@raymondhill.net", "type": "extension", "active": true, "location": "app-profile"}, {"id": "builtin@mozilla.org", "type": "extension", "active": true, "location": "app-builtin"}, {"id": "off@x", "type": "extension", "active": false, "location": "app-profile"}]}).to_string(),
    );
    let engines = json!({"metaData": {"defaultEngineId": "ddg-id"}, "engines": [{"id": "ddg-id", "_name": "DuckDuckGo"}]});
    h.write(
        "Firefox/Profiles/abc.default/search.json.mozlz4",
        mozlz4::encode(engines.to_string().as_bytes()),
    );
    let b = firefox::read(&h.env(), BrowserKind::Firefox).unwrap();
    let p = &b.profiles[0];
    assert_eq!(
        p.spaces[0].pinned,
        vec![Node::tab("https://example.com/p", "P")]
    );
    assert_eq!(
        p.spaces[0].tabs,
        vec![Node::tab("https://example.com/now", "Now")]
    );
    assert_eq!(p.extension_ids, vec!["uBlock0@raymondhill.net"]);
    assert_eq!(p.search_engine.clone().unwrap().name, "DuckDuckGo");
}

// MARK: - safari and orion

fn safari_plist() -> Vec<u8> {
    let leaf = |url: &str, title: &str| {
        let mut u = plist::Dictionary::new();
        u.insert("title".into(), title.into());
        let mut d = plist::Dictionary::new();
        d.insert("WebBookmarkType".into(), "WebBookmarkTypeLeaf".into());
        d.insert("URLString".into(), url.into());
        d.insert("URIDictionary".into(), plist::Value::Dictionary(u));
        plist::Value::Dictionary(d)
    };
    let list = |title: &str, children: Vec<plist::Value>| {
        let mut d = plist::Dictionary::new();
        d.insert("WebBookmarkType".into(), "WebBookmarkTypeList".into());
        d.insert("Title".into(), title.into());
        d.insert("Children".into(), plist::Value::Array(children));
        plist::Value::Dictionary(d)
    };
    let root = list(
        "",
        vec![
            list(
                "BookmarksBar",
                vec![
                    leaf("https://example.com/s", "S"),
                    list("Sub", vec![leaf("https://example.com/t", "T")]),
                ],
            ),
            list(
                "com.apple.ReadingList",
                vec![leaf("https://example.com/read", "Read")],
            ),
        ],
    );
    let mut out = Vec::new();
    root.to_writer_binary(&mut out).unwrap();
    out
}

fn safari_history(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let c = Connection::open(path).unwrap();
    c.execute_batch(
        "CREATE TABLE history_items(id INTEGER PRIMARY KEY, url TEXT, visit_count INTEGER);
         CREATE TABLE history_visits(id INTEGER PRIMARY KEY, history_item INTEGER, visit_time REAL, title TEXT);
         INSERT INTO history_items VALUES (1,'https://example.com/a',5),(2,'file:///x',1);
         INSERT INTO history_visits VALUES (1,1,100.5,'Old'),(2,1,700000000.2,'New'),(3,2,1.0,'F');",
    )
    .unwrap();
}

#[test]
fn safari_bookmarks_plist_tree_skips_reading_list() {
    let n = safari::parse_bookmarks(&safari_plist()).unwrap();
    assert_eq!(
        n,
        vec![Node::folder(
            "Favorites",
            vec![
                Node::tab("https://example.com/s", "S"),
                Node::folder("Sub", vec![Node::tab("https://example.com/t", "T")])
            ]
        )]
    );
    assert!(safari::parse_bookmarks(b"garbage").is_err());
}

#[test]
fn safari_history_db() {
    let h = Home::new();
    safari_history(&h.path().join("Library/Safari/History.db"));
    fs::write(
        h.path().join("Library/Safari/Bookmarks.plist"),
        safari_plist(),
    )
    .unwrap();
    let b = safari::read(&h.env()).unwrap();
    assert_eq!(
        b.profiles[0].history,
        vec![HistoryEntry {
            url: "https://example.com/a".into(),
            title: "New".into(),
            visit_count: 5,
            last_visit: 700_000_000 + 978_307_200
        }]
    );
    assert_eq!(b.profiles[0].bookmarks.len(), 1);
}

#[cfg(unix)]
#[test]
fn safari_permission_denied_is_needs_full_disk_access() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new();
    let p = h.path().join("Library/Safari/Bookmarks.plist");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, safari_plist()).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&p).is_ok() {
        return; // running as root: nothing to deny
    }
    let r = safari::read(&h.env());
    let rows = dry_run(&h.env(), &detect(&h.env(), &NoDefault));
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(r, Err(ImportError::NeedsFullDiskAccess)));
    assert!(rows[0].needs_full_disk_access);
}

#[test]
fn orion_unknown_layout_fails_soft() {
    let h = Home::new();
    h.write("Orion/Defaults/history", "not sqlite");
    h.write("Orion/Defaults/favourites.plist", "not a plist");
    let b = orion::read(&h.env()).unwrap();
    assert!(b.profiles[0].history.is_empty() && b.profiles[0].spaces.is_empty());
    let h = Home::new();
    safari_history(&h.support().join("Orion/Defaults/history"));
    assert_eq!(orion::read(&h.env()).unwrap().profiles[0].history.len(), 1);
}

// MARK: - dry run

#[test]
fn dry_run_counts_per_browser_and_reports_errors() {
    let h = chrome_home();
    let _hist = chromium_history(
        &h.support().join("Google/Chrome/Default/History"),
        &[("https://example.com/a", "A", 3, 1_700_000_000)],
    );
    h.write("Arc/StorableSidebar.json", "{ broken");
    fs::create_dir_all(h.path().join("Applications/Safari.app")).unwrap();
    let found = detect(&h.env(), &NoDefault);
    let rows = dry_run(&h.env(), &found);
    assert_eq!(rows.len(), 3);
    let chrome = rows
        .iter()
        .find(|r| r.kind == Some(BrowserKind::Chrome))
        .unwrap();
    assert_eq!(
        (
            chrome.profiles,
            chrome.bookmarks,
            chrome.folders,
            chrome.history,
            chrome.extensions
        ),
        (1, 3, 3, 1, 1)
    );
    assert!(
        rows.iter()
            .find(|r| r.kind == Some(BrowserKind::Arc))
            .unwrap()
            .error
            .is_some()
    );
    assert!(
        rows.iter()
            .find(|r| r.kind == Some(BrowserKind::Safari))
            .unwrap()
            .error
            .is_some()
    );
}

#[test]
fn real_machine_counts_only() {
    if std::env::var("ONYX_REAL_IMPORT").as_deref() != Ok("1") {
        return;
    }
    let env = Env::system();
    let found = detect(
        &env,
        &LaunchServicesPlist {
            home: env.home.clone(),
        },
    );
    let rows = dry_run(&env, &found);
    assert_eq!(rows.len(), found.len());
    for (d, r) in found.iter().zip(&rows) {
        println!(
            "{:<8} default={} app={} profiles={} spaces={} tabs={} folders={} bookmarks={} history={} extensions={} rules={} fda={} error={}",
            d.kind.name(),
            d.is_default,
            d.app.is_some(),
            r.profiles,
            r.spaces,
            r.tabs,
            r.folders,
            r.bookmarks,
            r.history,
            r.extensions,
            r.routing_rules,
            r.needs_full_disk_access,
            r.error.is_some()
        );
    }
}

// MARK: - convert

mod convert_tests {
    use super::*;
    use crate::convert::*;
    use onyx_core::model::Parent;
    use onyx_core::tree::TabTree;
    use url::Url;

    fn bundle(profile: ImportedProfile) -> ImportBundle {
        ImportBundle {
            source: BrowserKind::Arc,
            profiles: vec![profile],
            skipped_routing_rules: 0,
            notes: vec![],
        }
    }

    fn sample() -> ImportedProfile {
        ImportedProfile {
            name: "Main".into(),
            spaces: vec![ImportedSpace {
                name: "Work".into(),
                icon: Some("💼".into()),
                colour: Some("#112233".into()),
                favourites: vec![Node::tab("https://example.com/fav", "Fav")],
                pinned: vec![Node::folder(
                    "F",
                    vec![Node::tab("https://example.com/p", "P")],
                )],
                tabs: vec![
                    Node::tab("https://example.com/t", "T"),
                    Node::tab("ftp://example.com/x", "Ftp"),
                    Node::tab("https://example.com/t2", "T2"),
                ],
                ..Default::default()
            }],
            bookmarks: vec![Node::folder(
                "Bar",
                vec![Node::tab("https://example.com/bm", "Bm")],
            )],
            routing_rules: vec![RoutingRule {
                domain: "example.com".into(),
                path_prefix: None,
                space: "Work".into(),
            }],
            ..Default::default()
        }
    }

    fn base() -> TabTree {
        TabTree::first_launch("Personal", Url::parse("https://example.com/").unwrap(), 0.0)
    }

    fn space_named(t: &TabTree, n: &str) -> uuid::Uuid {
        t.ordered_spaces()
            .into_iter()
            .find(|s| s.name == n)
            .unwrap()
            .id
    }

    #[test]
    fn spaces_pinned_favourites_tabs_land_in_sections() {
        let mut t = base();
        let r = merge_into(&mut t, &bundle(sample()), &ConvertOptions::default(), 1.0);
        let w = space_named(&t, "Work");
        let sp = t.space(w).unwrap();
        assert_eq!(
            (sp.icon.as_str(), sp.accent_hex.as_str()),
            ("💼", "#112233")
        );
        assert_eq!(t.favorites(w).len(), 1);
        let pinned = t.children(&Parent::Pinned { space_id: w });
        assert!(pinned[0].is_folder());
        assert_eq!(
            t.children(&Parent::Folder {
                item_id: pinned[0].id
            })
            .len(),
            1
        );
        let tabs: Vec<_> = t
            .children(&Parent::Tabs { space_id: w })
            .iter()
            .map(|i| i.page_title().unwrap().to_owned())
            .collect();
        assert_eq!(tabs, ["T", "T2"]);
        assert_eq!(r.skipped, 1);
        assert_eq!(
            r.routing_rules,
            vec![ConvertedRule {
                domain: "example.com".into(),
                path_prefix: None,
                space_id: w
            }]
        );
        assert_eq!(
            t.ordered_spaces()
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["Personal", "Work", "Imported"]
        );
    }

    #[test]
    fn bookmarks_become_folders_in_imported_space() {
        let mut t = base();
        merge_into(&mut t, &bundle(sample()), &ConvertOptions::default(), 1.0);
        let imp = space_named(&t, "Imported");
        let top = t.children(&Parent::Pinned { space_id: imp });
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].display_title(), "Arc bookmarks");
        assert!(t.subtree(top[0].id).len() >= 3);
        // A chosen space is used instead of "Imported".
        let mut t = base();
        let personal = space_named(&t, "Personal");
        merge_into(
            &mut t,
            &bundle(sample()),
            &ConvertOptions {
                bookmarks_space: Some(personal),
            },
            1.0,
        );
        assert!(t.ordered_spaces().iter().all(|s| s.name != "Imported"));
        assert_eq!(t.children(&Parent::Pinned { space_id: personal }).len(), 1);
    }

    #[test]
    fn merge_twice_is_idempotent() {
        let mut t = base();
        merge_into(&mut t, &bundle(sample()), &ConvertOptions::default(), 1.0);
        let (items, spaces) = (t.items.len(), t.spaces.len());
        let r = merge_into(&mut t, &bundle(sample()), &ConvertOptions::default(), 2.0);
        assert_eq!((t.items.len(), t.spaces.len()), (items, spaces));
        assert_eq!((r.tabs, r.folders, r.spaces_created), (0, 0, 0));
    }

    #[test]
    fn deep_folders_flatten_to_max_depth() {
        let mut node = Node::tab("https://example.com/leaf", "Leaf");
        for i in (0..8).rev() {
            node = Node::folder(
                &format!("L{i}"),
                vec![Node::tab(&format!("https://example.com/{i}"), "x"), node],
            );
        }
        let mut t = base();
        let p = ImportedProfile {
            name: "d".into(),
            bookmarks: vec![node],
            ..Default::default()
        };
        let r = merge_into(&mut t, &bundle(p), &ConvertOptions::default(), 1.0);
        assert_eq!(r.tabs, 9, "no tab is lost");
        assert!(r.folders <= onyx_core::tree::TabTree::MAX_FOLDER_DEPTH + 1);
        assert!(!t.repair(3.0), "the tree needs no repair");
    }

    #[test]
    fn merged_tree_needs_no_repair() {
        let mut t = base();
        merge_into(&mut t, &bundle(sample()), &ConvertOptions::default(), 1.0);
        assert!(!t.repair(2.0));
    }

    #[test]
    fn non_http_urls_skipped() {
        let mut t = base();
        let p = ImportedProfile {
            name: "x".into(),
            spaces: vec![ImportedSpace {
                name: "S".into(),
                tabs: vec![
                    Node::tab("javascript:alert(1)", "J"),
                    Node::tab("chrome://settings", "C"),
                    Node::tab("not a url", "N"),
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let r = merge_into(&mut t, &bundle(p), &ConvertOptions::default(), 1.0);
        assert_eq!((r.tabs, r.skipped), (0, 3));
    }

    #[test]
    fn works_on_first_launch_tree() {
        let mut t = base();
        let before = t.items.len();
        merge_into(&mut t, &bundle(sample()), &ConvertOptions::default(), 1.0);
        assert!(t.items.len() > before);
        assert!(
            t.items.iter().any(|i| i.page_title() == Some("New Tab")),
            "the first-launch tab stays"
        );
    }
}

#[test]
fn arc_rule_with_non_ascii_host_is_skipped_not_a_panic() {
    let r = arc::parse_routing(&atc(json!([rule("www.例子.com", "sp1")])));
    let names = [("sp1".to_owned(), "Work".to_owned())]
        .into_iter()
        .collect();
    let (rules, skipped) = arc::site_rules(&r, &names);
    assert!(rules.is_empty());
    assert_eq!(skipped, 1);
}

#[test]
fn bad_profile_does_not_hide_readable_ones() {
    let h = chrome_home();
    h.write("Google/Chrome/Profile 1/Bookmarks", "{not json");
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    assert_eq!(b.profiles.len(), 2);
    assert!(b.profiles[0].notes.is_empty());
    assert!(b.profiles[1].bookmarks.is_empty());
    assert!(b.profiles[1].notes[0].contains("format Onyx doesn't understand"));
}

#[test]
fn safari_history_with_wrong_schema_is_an_error() {
    let h = Home::new();
    let p = h.path().join("Library/Safari/History.db");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    Connection::open(&p)
        .unwrap()
        .execute_batch("create table other(x)")
        .unwrap();
    assert!(safari::read(&h.env()).is_err());
}

// MARK: - permissions, running browsers, profiles, schema drift

/// (path, length, mtime) of every file and folder under `root`.
fn snapshot(root: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64, std::time::SystemTime)>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let m = fs::metadata(&p).unwrap();
            out.push((p.clone(), m.len(), m.modified().unwrap()));
            if m.is_dir() {
                walk(&p, out);
            }
        }
    }
    let mut v = Vec::new();
    walk(root, &mut v);
    v.sort();
    v
}

#[test]
fn reading_never_changes_the_source_browsers_files() {
    let h = chrome_home();
    // A running Chrome: History open with its rows still in the -wal, and a write lock held.
    let live = chromium_history(
        &h.support().join("Google/Chrome/Default/History"),
        &[("https://example.com/a", "A", 3, 1_700_000_000)],
    );
    live.execute_batch("BEGIN EXCLUSIVE").unwrap();
    h.write(
        "Firefox/Profiles/abc.default/sessionstore.jsonlz4",
        mozlz4::encode(b"{}"),
    );
    places(
        &h.support()
            .join("Firefox/Profiles/abc.default/places.sqlite"),
    );
    h.write("Arc/StorableSidebar.json", arc_sidebar().to_string());
    h.write("Dia/StorableProfileContainers.json", dia_json());
    let safari = h.path().join("Library/Safari");
    fs::create_dir_all(&safari).unwrap();
    fs::write(safari.join("Bookmarks.plist"), safari_plist()).unwrap();
    safari_history(&safari.join("History.db"));
    let before = snapshot(h.path());
    for kind in BrowserKind::ALL {
        let _ = read_browser(&h.env(), kind);
        let _ = list_profiles(&h.env(), kind);
    }
    let b = chromium::read(&h.env(), BrowserKind::Chrome).unwrap();
    assert_eq!(
        b.profiles[0].history.len(),
        1,
        "read while the browser holds a write lock"
    );
    live.execute_batch("ROLLBACK").unwrap();
    assert_eq!(
        snapshot(h.path()),
        before,
        "no file changed, none was added"
    );
}

#[cfg(unix)]
#[test]
fn a_refused_read_is_a_permission_error_never_nothing_found() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new();
    let safari = h.path().join("Library/Safari");
    fs::create_dir_all(&safari).unwrap();
    safari_history(&safari.join("History.db"));
    fs::set_permissions(&safari, fs::Permissions::from_mode(0o000)).unwrap();
    let probe = fs::read_dir(&safari).is_err();
    let r = safari::read(&h.env());
    let copy = guard::open_sqlite_copy(&safari.join("History.db"));
    fs::set_permissions(&safari, fs::Permissions::from_mode(0o700)).unwrap();
    if !probe {
        return; // running as root: nothing to deny
    }
    assert!(matches!(r, Err(ImportError::NeedsFullDiskAccess)));
    assert!(copy.err().is_some_and(|e| e.is_permission()));

    // The same for another browser: a profile macOS refuses is reported, not dropped quietly.
    let c = chrome_home();
    let hist = c.support().join("Google/Chrome/Default/History");
    chromium_history(&hist, &[("https://example.com/", "E", 1, 1)]);
    fs::set_permissions(&hist, fs::Permissions::from_mode(0o000)).unwrap();
    let r = chromium::read(&c.env(), BrowserKind::Chrome);
    fs::set_permissions(&hist, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(r.err().is_some_and(|e| e.is_permission()));
}

#[test]
fn safari_inside_its_container_is_found() {
    let h = Home::new();
    let dir = h
        .path()
        .join("Library/Containers/com.apple.Safari/Data/Library/Safari");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Bookmarks.plist"), safari_plist()).unwrap();
    assert!(detect(&h.env(), &NoDefault)[0].has_data);
    assert_eq!(
        safari::read(&h.env()).unwrap().profiles[0].bookmarks.len(),
        1
    );
}

#[test]
fn safari_bookmarks_survive_a_history_schema_change_with_a_note() {
    let h = Home::new();
    let dir = h.path().join("Library/Safari");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Bookmarks.plist"), safari_plist()).unwrap();
    Connection::open(dir.join("History.db"))
        .unwrap()
        .execute_batch("create table other(x)")
        .unwrap();
    let p = &safari::read(&h.env()).unwrap().profiles[0];
    assert_eq!(p.bookmarks.len(), 1);
    assert!(p.history.is_empty());
    assert!(p.notes[0].starts_with("History was skipped"));
}

#[test]
fn chromium_profiles_are_listed_by_name_with_the_last_used_flagged() {
    let h = chrome_home();
    h.write(
        "Google/Chrome/Profile 2/Bookmarks",
        sample_bookmarks().to_string(),
    );
    h.write("Google/Chrome/Person 7/Preferences", "{}");
    h.write(
        "Google/Chrome/Local State",
        json!({"profile": {
            "last_used": "Profile 2",
            "info_cache": {"Default": {"name": "Me"}, "Profile 2": {"name": "Work"}, "Person 7": {"name": "Kids"}}
        }})
        .to_string(),
    );
    let l = list_profiles(&h.env(), BrowserKind::Chrome).unwrap();
    let got: Vec<_> = l
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str(), p.last_used))
        .collect();
    assert_eq!(
        got,
        [
            ("Default", "Me", false),
            ("Person 7", "Kids", false),
            ("Profile 2", "Work", true)
        ]
    );
    let only = ["Profile 2".to_string()];
    let b = read_browser_profiles(&h.env(), BrowserKind::Chrome, Some(&only)).unwrap();
    assert_eq!(b.profiles.len(), 1);
    assert_eq!(
        (b.profiles[0].id.as_str(), b.profiles[0].name.as_str()),
        ("Profile 2", "Work")
    );
}

#[test]
fn firefox_profiles_use_profiles_ini_names_and_default() {
    let h = Home::new();
    for d in ["aaa.default", "bbb.work"] {
        h.write(&format!("Firefox/Profiles/{d}/places.sqlite"), "");
    }
    h.write(
        "Firefox/profiles.ini",
        "[Profile1]\nName=Work stuff\nIsRelative=1\nPath=Profiles/bbb.work\n\n\
         [Profile0]\nName=default\nIsRelative=1\nPath=Profiles/aaa.default\nDefault=1\n\n\
         [Install4F96D1932A9F858E]\nDefault=Profiles/bbb.work\nLocked=1\n",
    );
    let l = list_profiles(&h.env(), BrowserKind::Firefox).unwrap();
    let got: Vec<_> = l.iter().map(|p| (p.name.as_str(), p.last_used)).collect();
    assert_eq!(got, [("default", false), ("Work stuff", true)]);
    let only = ["aaa.default".to_string()];
    let b = read_browser_profiles(&h.env(), BrowserKind::Firefox, Some(&only)).unwrap();
    assert_eq!(b.profiles.len(), 1);
    assert_eq!(b.profiles[0].id, "aaa.default");
}

#[test]
fn arc_and_dia_list_their_profiles() {
    let h = Home::new();
    h.write("Arc/StorableSidebar.json", arc_sidebar().to_string());
    h.write("Dia/StorableProfileContainers.json", dia_json());
    let arc = list_profiles(&h.env(), BrowserKind::Arc).unwrap();
    assert!(!arc.is_empty());
    let all = read_browser(&h.env(), BrowserKind::Arc).unwrap();
    let only = [arc[0].id.clone()];
    let one = read_browser_profiles(&h.env(), BrowserKind::Arc, Some(&only)).unwrap();
    assert_eq!(one.profiles.len(), 1);
    assert!(one.profiles.len() <= all.profiles.len());
    assert!(
        !list_profiles(&h.env(), BrowserKind::Dia)
            .unwrap()
            .is_empty()
    );
    assert!(
        list_profiles(&h.env(), BrowserKind::Safari)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn firefox_reads_the_live_session_not_a_stale_leftover() {
    let h = Home::new();
    let tab = |u: &str| json!({"windows": [{"tabs": [{"entries": [{"url": u}], "index": 1}]}]});
    let d = "Firefox/Profiles/abc.default";
    h.write(&format!("{d}/places.sqlite"), "");
    h.write(
        &format!("{d}/sessionstore.jsonlz4"),
        mozlz4::encode(tab("https://example.com/stale").to_string().as_bytes()),
    );
    std::thread::sleep(std::time::Duration::from_millis(30));
    h.write(
        &format!("{d}/sessionstore-backups/recovery.jsonlz4"),
        mozlz4::encode(tab("https://example.com/live").to_string().as_bytes()),
    );
    let b = firefox::read(&h.env(), BrowserKind::Firefox).unwrap();
    assert_eq!(
        b.profiles[0].spaces[0].tabs,
        vec![Node::tab("https://example.com/live", "")]
    );
}

#[test]
fn firefox_missing_tables_are_skipped_with_a_note() {
    let h = Home::new();
    let p = h
        .support()
        .join("Firefox/Profiles/abc.default/places.sqlite");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    Connection::open(&p)
        .unwrap()
        .execute_batch("create table moz_places(id integer primary key, url text)")
        .unwrap();
    let b = firefox::read(&h.env(), BrowserKind::Firefox).unwrap();
    assert_eq!(b.profiles[0].notes.len(), 2, "{:?}", b.profiles[0].notes);
}

#[test]
fn chromium_bookmark_without_a_type_is_still_imported() {
    let b = chromium::parse_bookmarks(
        json!({"roots": {"bookmark_bar": {"type": "folder", "name": "Bar", "children": [
            {"name": "No type", "url": "https://example.com/"}, {"name": "?", "future_field": 1}
        ]}}})
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(count_nodes(&b).0, 1);
}

#[test]
fn only_the_import_scratch_folder_is_ever_cleared() {
    let h = Home::new();
    let scratch = h.path().join(guard::SCRATCH_NAME);
    fs::create_dir_all(scratch.join("copy-1")).unwrap();
    fs::write(scratch.join("copy-1/History"), "x").unwrap();
    let other = h.path().join("Tabs");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("keep"), "x").unwrap();
    guard::clear_dir(&other);
    assert!(
        other.join("keep").exists(),
        "a folder with another name is refused"
    );
    guard::clear_dir(&scratch);
    assert!(!scratch.exists());
}

fn zen_places_db(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE zen_workspaces(id INTEGER PRIMARY KEY, uuid TEXT, name TEXT, icon TEXT, container_id INTEGER, position INTEGER, theme_type TEXT, theme_colors TEXT, created_at INTEGER);
             CREATE TABLE zen_pins(id INTEGER PRIMARY KEY, uuid TEXT, title TEXT, url TEXT, container_id INTEGER, workspace_uuid TEXT, position INTEGER, is_essential INTEGER, is_group INTEGER, folder_parent_uuid TEXT, extra_future_column TEXT);
             INSERT INTO zen_workspaces(uuid,name,icon,theme_type,theme_colors,created_at) VALUES ('w1','Home','🏠','gradient','[{\"c\":[255,128,0]}]',1),('w2','Work','','',NULL,2);
             INSERT INTO zen_pins(uuid,title,url,workspace_uuid,position,is_essential,is_group,folder_parent_uuid) VALUES
               ('p1','Ess','https://example.com/ess','w1',0,1,0,NULL),
               ('p2','Pin','https://example.com/pin','w1',1,0,0,NULL),
               ('f1','Folder',NULL,'w1',2,0,1,NULL),
               ('p3','In','https://example.com/in','w1',3,0,0,'f1'),
               ('p4','WorkPin','https://example.com/work','w2',0,0,0,NULL),
               ('p5','Bad','javascript:1','w2',1,0,0,NULL);",
        )
        .unwrap();
}

#[test]
fn zen_workspaces_in_places_sqlite_become_spaces() {
    let h = Home::new();
    let d = "zen/Profiles/abc.Default (release)";
    zen_places_db(&h.support().join(d).join("places.sqlite"));
    let session = json!({"windows": [{"tabs": [
        {"entries": [{"url": "https://example.com/open1", "title": "O1"}], "index": 1, "zenWorkspace": "w2"},
        {"entries": [{"url": "https://example.com/open2"}], "index": 1},
        {"entries": [{"url": "https://example.com/p"}], "index": 1, "pinned": true}
    ]}]});
    h.write(
        &format!("{d}/sessionstore-backups/recovery.jsonlz4"),
        mozlz4::encode(session.to_string().as_bytes()),
    );
    let b = firefox::read(&h.env(), BrowserKind::Zen).unwrap();
    let sp = &b.profiles[0].spaces;
    assert_eq!(
        sp.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["Home", "Work"]
    );
    assert_eq!(sp[0].icon.as_deref(), Some("🏠"));
    assert_eq!(sp[0].colour.as_deref(), Some("#FF8000"));
    assert_eq!(
        sp[0].favourites,
        vec![Node::tab("https://example.com/ess", "Ess")]
    );
    assert_eq!(
        sp[0].pinned,
        vec![
            Node::tab("https://example.com/pin", "Pin"),
            Node::folder("Folder", vec![Node::tab("https://example.com/in", "In")])
        ]
    );
    assert_eq!(sp[0].tabs, vec![Node::tab("https://example.com/open2", "")]);
    assert_eq!(
        sp[1].pinned,
        vec![Node::tab("https://example.com/work", "WorkPin")]
    );
    assert_eq!(
        sp[1].tabs,
        vec![Node::tab("https://example.com/open1", "O1")]
    );
}

#[test]
fn zen_without_the_workspace_tables_or_with_odd_ones_is_not_an_error() {
    let c = Connection::open_in_memory().unwrap();
    assert!(firefox::zen_places_spaces(&c, "x").is_empty());
    c.execute_batch(
        "CREATE TABLE zen_workspaces(uuid TEXT); INSERT INTO zen_workspaces VALUES ('a');",
    )
    .unwrap();
    let s = firefox::zen_places_spaces(&c, "Fallback");
    assert_eq!(s[0].1.name, "Fallback");
}

#[test]
fn zen_session_folders_key_is_read_like_groups() {
    let mut v = zen_json();
    let g = v["groups"].take();
    v["folders"] = g;
    let s = firefox::parse_zen_sessions(&v, "x");
    assert!(
        s[0].pinned
            .iter()
            .any(|n| matches!(n, Node::Folder { title, .. } if title == "Folder"))
    );
}

fn safari_with_profiles(h: &Home) -> PathBuf {
    let main = h.path().join("Library/Safari");
    let container = h
        .path()
        .join("Library/Containers/com.apple.Safari/Data/Library/Safari");
    fs::create_dir_all(&main).unwrap();
    fs::write(main.join("Bookmarks.plist"), safari_plist()).unwrap();
    safari_history(&main.join("History.db"));
    // Work: history in a folder named by its server id; Play: by its external uuid.
    let work = container.join("Profiles/srv-work");
    fs::create_dir_all(&work).unwrap();
    safari_history(&work.join("History.db"));
    fs::create_dir_all(container.join("Profiles/uuid-play")).unwrap();
    Connection::open(container.join("SafariTabs.db"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE bookmarks(id INTEGER PRIMARY KEY, parent INTEGER, type INTEGER, subtype INTEGER, title TEXT, url TEXT, external_uuid TEXT, server_id TEXT, order_index INTEGER, future TEXT);
             INSERT INTO bookmarks(id,parent,type,subtype,title,external_uuid,server_id) VALUES (10,0,1,2,'Work','uuid-work','srv-work'),(11,0,1,2,'Play','uuid-play',NULL);
             INSERT INTO bookmarks(id,parent,type,subtype,title) VALUES (20,0,1,0,'Default group'),(21,10,1,0,'Work group'),(22,10,1,0,'');
             INSERT INTO bookmarks(id,parent,type,title,url,order_index) VALUES (30,20,0,'D','https://example.com/d',0),(31,21,0,'W','https://example.com/w',0),(32,21,0,'Bad','javascript:1',1);",
        )
        .unwrap();
    container
}

#[test]
fn safari_profiles_are_listed_and_read_with_their_own_history_and_tab_groups() {
    let h = Home::new();
    safari_with_profiles(&h);
    let l = list_profiles(&h.env(), BrowserKind::Safari).unwrap();
    let got: Vec<_> = l
        .iter()
        .map(|p| (p.name.as_str(), p.id.as_str(), p.last_used))
        .collect();
    assert_eq!(
        got,
        [
            ("Personal", "DefaultProfile", true),
            ("Work", "uuid-work", false),
            ("Play", "uuid-play", false)
        ]
    );
    let b = read_browser(&h.env(), BrowserKind::Safari).unwrap();
    assert_eq!(b.profiles.len(), 3);
    let (personal, work) = (&b.profiles[0], &b.profiles[1]);
    assert_eq!(personal.bookmarks.len(), 1);
    assert_eq!(personal.spaces[0].name, "Default group");
    assert_eq!(
        personal.spaces[0].tabs,
        vec![Node::tab("https://example.com/d", "D")]
    );
    assert!(
        !work.history.is_empty(),
        "history found by the server id folder"
    );
    assert_eq!(
        work.spaces[0].tabs,
        vec![Node::tab("https://example.com/w", "W")]
    );
    assert!(b.profiles[2].history.is_empty() && b.profiles[2].notes.is_empty());
    let only = ["uuid-work".to_string()];
    let one = read_browser_profiles(&h.env(), BrowserKind::Safari, Some(&only)).unwrap();
    assert_eq!(one.profiles.len(), 1);
    assert_eq!(one.profiles[0].name, "Work");
}

#[test]
fn safari_without_tab_database_is_one_profile() {
    let h = Home::new();
    let dir = h.path().join("Library/Safari");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Bookmarks.plist"), safari_plist()).unwrap();
    assert!(
        list_profiles(&h.env(), BrowserKind::Safari)
            .unwrap()
            .is_empty()
    );
    assert_eq!(safari::read(&h.env()).unwrap().profiles.len(), 1);
}

#[test]
fn zen_pins_that_loop_or_name_themselves_do_not_hang_or_explode() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE zen_workspaces(uuid TEXT, name TEXT, created_at INTEGER);
         INSERT INTO zen_workspaces VALUES ('w','Home',1);
         CREATE TABLE zen_pins(uuid TEXT, title TEXT, url TEXT, workspace_uuid TEXT, position INTEGER, is_essential INTEGER, is_group INTEGER, folder_parent_uuid TEXT);
         INSERT INTO zen_pins VALUES ('a','A',NULL,'w',0,0,1,'a'),('b','B',NULL,'w',1,0,1,'c'),('c','C',NULL,'w',2,0,1,'b'),
           ('t','Tab','https://example.com/t','w',3,0,0,NULL),('x','InLoop','https://example.com/x','w',4,0,0,'b');",
    )
    .unwrap();
    // Many folders all inside each other: still one pass.
    for i in 0..40 {
        c.execute(
            "INSERT INTO zen_pins VALUES (?1,'F',NULL,'w',9,0,1,?2)",
            rusqlite::params![format!("loop{i}"), format!("loop{}", (i + 1) % 40)],
        )
        .unwrap();
    }
    let s = firefox::zen_places_spaces(&c, "x");
    assert_eq!(
        s[0].1.pinned,
        vec![Node::tab("https://example.com/t", "Tab")]
    );
}

#[test]
fn profile_ids_that_are_not_one_folder_name_are_never_joined_onto_a_path() {
    for bad in ["../x", "..", ".", "a/b", "/etc", "", "a\\b", "a\0b"] {
        assert!(!guard::safe_component(bad), "{bad:?}");
    }
    for ok in ["Default", "Profile 1", "abc.default-release", "3F2A-uuid"] {
        assert!(guard::safe_component(ok), "{ok}");
    }
    let h = Home::new();
    // A file one level up that a traversal would reach.
    h.write("Arc/Outside/History", "x");
    let mut side = arc_sidebar();
    let text = side.to_string().replace("\"default\"", "\"../Outside\"");
    side = serde_json::from_str(&text).unwrap();
    h.write("Arc/StorableSidebar.json", side.to_string());
    h.write(
        "Dia/StorableProfileContainers.json",
        dia_json().replace("Default", "../Outside"),
    );
    h.write("Dia/Outside/History", "x");
    guard::take_log();
    let _ = read_browser(&h.env(), BrowserKind::Arc);
    let _ = read_browser(&h.env(), BrowserKind::Dia);
    assert!(
        guard::take_log()
            .iter()
            .all(|p| !p.to_string_lossy().contains("Outside")),
        "a traversing id was opened"
    );
    // Safari: a hostile profile folder key is dropped.
    let c = safari_with_profiles(&h);
    Connection::open(c.join("SafariTabs.db"))
        .unwrap()
        .execute_batch("INSERT INTO bookmarks(id,parent,type,subtype,title,external_uuid) VALUES (50,0,1,2,'Evil','../../..');")
        .unwrap();
    let l = list_profiles(&h.env(), BrowserKind::Safari).unwrap();
    assert!(l.iter().all(|p| p.name != "Evil"));
}

#[test]
fn copies_need_a_scratch_folder_and_a_failure_to_make_it_is_not_a_permission_error() {
    assert!(
        matches!(guard::scratch_in(None), Err(ImportError::Scratch(_))),
        "no fallback to the system temp folder"
    );
    // A scratch "folder" that is really a file cannot be made.
    let h = Home::new();
    let file = h.path().join("not-a-folder");
    fs::write(&file, "x").unwrap();
    let e = guard::scratch_in(Some(&file.join("sub"))).err().unwrap();
    assert!(matches!(e, ImportError::Scratch(_)));
    assert!(!e.is_permission(), "never reported as Full Disk Access");
    assert!(e.plain().contains("temporary folder"));
}
