//! Stream E's checks (welcome search-engine step, live folder options, extensions manager).
//! One file, so the other streams' self-test edits don't collide with it.

use super::steps::cx;
use super::*;

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(engine_scene());
    v.extend(live_options());
    v.extend(extensions_manager());
    v.extend(bring_extensions());
    v
}

fn engine_value() -> Option<String> {
    cx().settings.borrow().value_json("bar.search_engine").and_then(|v| v.as_str().map(str::to_owned))
}

fn engine_scene() -> Vec<Step> {
    use crate::features::import_tour::welcome;
    vec![
        step("stream e", "welcome: choosing an engine sets bar.search_engine", 100, || {
            let was_showing = welcome::is_showing();
            if !was_showing {
                welcome::show(cx(), true);
            }
            welcome::receive(r#"{"type":"setEngine","engine":"kagi"}"#);
            let got = engine_value();
            welcome::receive(r#"{"type":"setEngine","engine":"google"}"#);
            if !was_showing {
                welcome::dismiss();
            }
            expect(got.as_deref() == Some("kagi"), "kagi applied", format!("got {got:?}"))
        }),
        step("stream e", "welcome: an unknown engine is refused", 0, || {
            let before = engine_value();
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"setEngine","engine":"evil"}"#);
            }
            expect(engine_value() == before, "unchanged", "engine changed")
        }),
    ]
}

fn live_options() -> Vec<Step> {
    use crate::features::live::options_ui::{options_for, set_options};
    use onyx_live::{LiveKind, StoredOptions, fetch::github_queries};
    vec![step("stream e", "live folder options reach the GitHub query and the schedule", 0, || {
        let (cx, id) = (cx(), uuid::Uuid::new_v4());
        let kind = LiveKind::GithubPulls;
        let d = options_for(&cx, id, &kind);
        if !(d.assigned_me && !d.author_me && d.max_items == 25) {
            return fail(format!("defaults are wrong: {d:?}"));
        }
        let o = StoredOptions {
            author_me: true,
            assigned_me: false,
            review_requested: true,
            include_drafts: false,
            repo_excludes: "acme/old, acme/legacy".into(),
            interval_mins: 30,
            ..d
        };
        set_options(&cx, id, o);
        let got = options_for(&cx, id, &kind);
        let q = github_queries(&kind, &got.to_live()).unwrap_or_default();
        let all = q.join("\n");
        let ok = q.len() == 2
            && all.contains("author:@me")
            && all.contains("user-review-requested:@me")
            && !all.contains("assignee:@me")
            && all.contains("draft:false")
            && all.contains("-repo:acme/old")
            && all.contains("-repo:acme/legacy")
            && got.interval() == std::time::Duration::from_secs(1800);
        // Leave no test data behind.
        let _ = std::fs::remove_file(cx.data_dir.join("live-options.json"));
        expect(ok, "filters, drafts, excludes and interval applied", format!("queries {q:?}"))
    })]
}

fn texts(view: &objc2_app_kit::NSView, out: &mut Vec<String>) {
    for v in view.subviews().iter() {
        if let Some(t) = v.downcast_ref::<objc2_app_kit::NSTextField>() {
            out.push(t.stringValue().to_string());
        }
        texts(&v, out);
    }
}

const EXT_ID: &str = "abcdefghijklmnopabcdefghijklmnop";

fn extensions_manager() -> Vec<Step> {
    use crate::features::extensions::{existing, manager};
    use onyx_extensions_mac::registry::{Installed, Registry, Source};
    vec![
        step("stream e", "extensions: install a local package", 800, || {
            let cx = cx();
            let installed = Installed {
                id: EXT_ID.into(),
                version: "1.0".into(),
                name: "Probe extension".into(),
                source: Source::File,
                installed_at: 0,
                hidden: false,
            };
            let pkg = Registry::package_dir(&cx.data_dir, &installed);
            let _ = std::fs::create_dir_all(&pkg);
            let manifest = r#"{"manifest_version":3,"name":"Probe extension","version":"1.0","permissions":["storage","tabs"],"background":{"service_worker":"bg.js"}}"#;
            let _ = std::fs::write(pkg.join("manifest.json"), manifest);
            let _ = std::fs::write(pkg.join("bg.js"), "");
            let mut registry = Registry::load(&cx.data_dir);
            registry.upsert(installed.clone());
            let _ = registry.save(&cx.data_dir);
            match existing() {
                Some(c) => {
                    c.install(&installed);
                    pass("installed")
                }
                None => fail("no extension controllers"),
            }
        }),
        step("stream e", "extensions: the manager lists it with its permissions", 0, || {
            let mut t = Vec::new();
            texts(&manager::body(cx().mtm), &mut t);
            let all = t.join(" | ");
            expect(
                all.contains("Probe extension") && all.contains("Version 1.0") && all.contains("browsing history"),
                "listed with version and permissions",
                format!("page text: {all}"),
            )
        }),
        step("stream e", "extensions: hiding keeps it installed and off the toolbar list", 0, || {
            let Some(c) = existing() else { return fail("no controllers") };
            let _ = c.set_hidden(EXT_ID, true);
            let hidden = c.is_hidden(EXT_ID);
            let saved = Registry::load(&cx().data_dir).get(EXT_ID).is_some_and(|i| i.hidden);
            let _ = c.set_hidden(EXT_ID, false);
            expect(hidden && saved, "hidden flag set and saved", format!("hidden {hidden} saved {saved}"))
        }),
        step("stream e", "extensions: a hidden extension is reachable from the overflow menu", 0, || {
            use crate::features::extensions::toolbar;
            let Some(c) = existing() else { return fail("no controllers") };
            let none = toolbar::overflow_menu(cx().mtm).is_none();
            let _ = c.set_hidden(EXT_ID, true);
            let menu = toolbar::overflow_menu(cx().mtm);
            let titles: Vec<String> = menu
                .as_ref()
                .map(|m| m.itemArray().iter().map(|i| i.title().to_string()).collect())
                .unwrap_or_default();
            let _ = c.set_hidden(EXT_ID, false);
            let gone = toolbar::overflow_menu(cx().mtm).is_none();
            expect(
                none && gone && titles == ["Probe extension"],
                "no menu with nothing hidden; the hidden extension is listed; none after showing it",
                format!("empty at start {none}, titles {titles:?}, gone after {gone}"),
            )
        }),
        step("stream e", "extensions: remove deletes its files and registry entry", 0, || {
            let Some(c) = existing() else { return fail("no controllers") };
            let cx = cx();
            let dir = onyx_extensions_mac::registry::extensions_dir(&cx.data_dir).join(EXT_ID);
            let removed = c.uninstall(EXT_ID).is_ok();
            let gone = !dir.exists()
                && c.installed().iter().all(|i| i.id != EXT_ID)
                && Registry::load(&cx.data_dir).get(EXT_ID).is_none();
            expect(removed && gone, "removed", format!("removed {removed}, gone {gone}"))
        }),
    ]
}

fn bring_extensions() -> Vec<Step> {
    vec![step("stream e", "Bring your extensions: the fixture Chrome's extension is offered; nothing found offers nothing", 0, || {
        use onyx_importers::{BrowserKind, Env};
        use onyx_onboarding::{service, sources::Source};
        let Some(home) = std::env::var_os("ONYX_IMPORT_HOME").map(std::path::PathBuf::from) else {
            return fail("no fixture home");
        };
        let profile = home.join("Library/Application Support/Google/Chrome/Default");
        let prefs = profile.join("Preferences");
        let ublock = "cjpalhdlnbpafiamejdnhcphjbkeiagm";
        let _ = std::fs::write(
            &prefs,
            format!(r#"{{"extensions":{{"settings":{{"{ublock}":{{"from_webstore":true,"state":1}},"bogus":{{"from_webstore":false,"state":1}}}}}}}}"#),
        );
        let read = |h: &std::path::Path| {
            service::read_selected(&Env::new(h, vec![]), h, &[Source::Browser(BrowserKind::Chrome)], 0, &|_| {})
        };
        let offered = onyx_onboarding::extensions::suggest(&read(&home));
        let _ = std::fs::remove_file(&prefs);
        let none = onyx_onboarding::extensions::suggest(&read(&home));
        expect(
            offered.len() == 1 && offered[0].id == ublock && offered[0].name == "uBlock Origin" && none.is_empty(),
            "offered uBlock Origin once; with no Preferences nothing is offered",
            format!("offered {offered:?}, without prefs {none:?}"),
        )
    })]
}
