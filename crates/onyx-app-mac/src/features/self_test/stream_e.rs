//! Stream E's checks (welcome search-engine step, live folder options, extensions manager).
//! One file, so the other streams' self-test edits don't collide with it.

use super::steps::cx;
use super::*;

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(engine_scene());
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
