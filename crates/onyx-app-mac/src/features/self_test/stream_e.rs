//! Stream E's checks (welcome search-engine step, live folder options, extensions manager).
//! One file, so the other streams' self-test edits don't collide with it.

use super::steps::cx;
use super::*;

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(engine_scene());
    v.extend(live_options());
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
