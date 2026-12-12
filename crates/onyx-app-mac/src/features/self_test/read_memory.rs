//! Find anything you've read (feature name "read_memory"): a passage the shown page reports as read
//! is kept and found by the bar's search, opens scrolled to it, and nothing is kept when the
//! page claims another site or Remember what you read is off. Private windows are covered by
//! `onyx-browser`'s recorder tests and `is_private` in the command bar's `on_read`.

use onyx_engine::{PageEvent, ReadPassage};

use super::steps::{b, cx, history_db, open};
use super::*;

fn set(key: &str, v: serde_json::Value) {
    crate::features::settings_ui::set(&cx(), key, v);
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Sends a "read" report for the shown tab, as its page script would, claiming `url` (the
/// shown page's own address when `None`).
pub(super) fn report(word: &str, url: Option<url::Url>) -> Outcome {
    let br = b();
    let Some(tab) = br.shown() else {
        return fail("no shown tab");
    };
    let current = br.pages.borrow().page_info(tab).and_then(|(u, _)| u);
    let Some(url) = url.or(current) else {
        return fail("the shown tab has no address");
    };
    let text = format!("The self-test read this passage about {word} for long enough to count it.");
    crate::features::dispatch_page_event_for_test(
        &br.cx,
        tab,
        &PageEvent::ReadPassages {
            url,
            passages: vec![ReadPassage {
                text,
                heading: Some("Self-test".into()),
                ms: 9000,
            }],
        },
    );
    pass(format!("reported {word}"))
}

pub(super) fn found(word: &str) -> Result<Vec<onyx_history::PageMatch>, Outcome> {
    let db = history_db().ok_or_else(|| fail("history db will not open"))?;
    db.search_read(word, now(), 0, 5)
        .map_err(|e| fail(format!("search failed: {e}")))
}

pub fn steps() -> Vec<Step> {
    vec![
        step("read_memory", "start: a web page is shown and remembering is on", 0, || {
            set("privacy.remember_reading", true.into());
            // Earlier sections signed in to this local site and saved a login for it: forget both.
            crate::features::command_bar::forget_signed_in_for_test();
            crate::features::passwords::service::with_vault(|v| {
                for (l, _) in v.logins().unwrap_or_default().into_iter().map(|l| (l, ())) {
                    if l.origin.starts_with("http://127.0.0.1") {
                        let _ = v.delete_login(l.id);
                    }
                }
            });
            open("/p?t=Memory", "Memory");
            pass("opened /p?t=Memory")
        }),
        step("read_memory", "the shown page reports a passage", 2500, || {
            report("zebrapassageRead", None)
        }),
        step("read_memory", "the passage is kept and found, and opens at it", 1500, || {
            match found("zebrapassageRead") {
                Ok(m) => {
                    let at = m.first().map(|h| h.open_url.clone()).unwrap_or_default();
                    expect(
                        m.len() == 1 && at.contains("#:~:text=The%20self%2Dtest"),
                        format!("found, opens at {at}"),
                        format!("{} hit(s): {m:?}", m.len()),
                    )
                }
                Err(o) => o,
            }
        }),
        step("read_memory", "a page claiming another site's address", 0, || {
            report(
                "zebrapassageForged",
                url::Url::parse("https://another-site.test/stolen").ok(),
            )
        }),
        step("read_memory", "remembering turned off", 0, || {
            set("privacy.remember_reading", false.into());
            report("zebrapassageOff", None)
        }),
        step("read_memory", "neither was kept", 1500, || {
            set("privacy.remember_reading", true.into());
            match (found("zebrapassageForged"), found("zebrapassageOff")) {
                (Ok(a), Ok(b)) => expect(
                    a.is_empty() && b.is_empty(),
                    "nothing kept for the forged address or with remembering off",
                    format!("forged {} hit(s), off {} hit(s)", a.len(), b.len()),
                ),
                (Err(o), _) | (_, Err(o)) => o,
            }
        }),
        step("read_memory", "the tracker runs only while remembering is on and the page is shown", 0, || {
            set("privacy.remember_reading", false.into());
            super::steps::eval_reading("rm off", "String(window.__onyxReading())");
            pass("asked with remembering off")
        })
        .retry(1),
        step("read_memory", "off: the page's reading timers and observers are stopped", 800, || {
            let off = super::steps::got("rm off");
            set("privacy.remember_reading", true.into());
            super::steps::eval_reading("rm on", "String(window.__onyxReading()) + ',' + String(document.hidden)");
            expect(off == "false", "the tracker was off", format!("tracker said {off}"))
        })
        .retry(3),
        step("read_memory", "on: it runs exactly when the page is visible", 800, || {
            let on = super::steps::got("rm on");
            let want = match on.split(',').nth(1) {
                Some("true") => "false",
                _ => "true",
            };
            expect(
                on.split(',').next() == Some(want),
                format!("tracker {on} (running only while visible)"),
                format!("tracker said {on}"),
            )
        })
        .retry(3),
        step("read_memory", "a page script posting a read to the page-world handler", 0, || {
            super::steps::eval(
                "rm forge",
                r#"(() => { try { window.webkit.messageHandlers.onyx.postMessage(JSON.stringify({t:"read",u:location.href,v:[{text:"The page itself forged this passage about zebrapassageFake to look read.",h:"x",ms:9000}]})); return "posted"; } catch (e) { return "blocked " + e; } })()"#,
            );
            pass("posted")
        }),
        step("read_memory", "it is not kept", 1500, || match found("zebrapassageFake") {
            Ok(m) => expect(m.is_empty(), "a forged read was ignored", format!("{} hit(s)", m.len())),
            Err(o) => o,
        }),
        step("read_memory", "a read to delete", 0, || {
            set("privacy.remember_reading", true.into());
            report("zebrapassageDelete", None)
        }),
        step("read_memory", "Delete what was read forgets it", 1500, || {
            match found("zebrapassageDelete") {
                Ok(m) if !m.is_empty() => {}
                Ok(_) => return fail("the read was not kept before deleting"),
                Err(o) => return o,
            }
            let n = crate::features::command_bar::delete_read_for_test();
            match found("zebrapassageDelete") {
                Ok(m) => expect(m.is_empty() && n >= 1, format!("{n} passage(s) deleted"), format!("{n} deleted, {} still found", m.len())),
                Err(o) => o,
            }
        }),
        step("read_memory", "the Privacy page has the Delete what was read button", 800, || {
            crate::features::settings_ui::window::open_on(onyx_settings::Tab::Privacy);
            let Some(view) = crate::features::settings_ui::window::content_view() else {
                return fail("no settings view");
            };
            if !super::steps::has_text(&view, "Delete what was read") {
                return fail("no Delete what was read row on the Privacy page");
            }
            let dir = with(|r| r.dir.clone());
            super::snap::view(&view, &dir.join("settings-privacy-delete-read.png"));
            pass("shot settings-privacy-delete-read")
        }),
    ]
}
