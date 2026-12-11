//! A tab that sleeps comes back with its typed text and media position, and nothing secret is
//! written: type into a local page, set an audio position, save ahead of time, sleep, wake and
//! read everything back; then sleep five tabs at once.

use super::steps::{b, ctl, eval, got, open};
use super::*;

const READ: &str = "JSON.stringify({t:t.value,ta:ta.value,ce:ce.textContent,pw:pw.value,cc:cc.value,\
                    sp:sp.value,cvv:cvv.value,off:off.value,pre:pre.value,at:a.currentTime,paused:a.paused})";

/// Never on disk: password, a password toggled to text, card, tel/cvv, autocomplete=off,
/// a prefilled value and rich text.
const SECRETS: [&str; 7] = [
    "secret-pw",
    "4111111111111111",
    "tog-secret",
    "cvv-7731",
    "off-text",
    "a@b.test",
    "rich text",
];

fn tab() -> uuid::Uuid {
    id("state tab").expect("the state tab")
}

fn record_of(t: uuid::Uuid) -> String {
    b().pages
        .borrow()
        .cache()
        .extras(t)
        .map(|r| String::from_utf8_lossy(&r).into_owned())
        .unwrap_or_default()
}

fn record() -> String {
    record_of(tab())
}

fn has_typed_text(r: &str) -> bool {
    r.contains("hello typed") && r.contains("line1\\nline2")
}

fn settle() {
    b().pages.borrow().finish_writes();
}

thread_local! {
    static FIVE: std::cell::RefCell<Vec<uuid::Uuid>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn steps() -> Vec<Step> {
    let mut v = vec![
        step("tab state", "open a local page with fields and audio", 700, || {
            let t = open("/state", "State");
            set_id("state tab", t);
            pass("opened")
        }),
        step("tab state", "type into the fields and set the audio position", 2500, || {
            eval(
                "state set",
                "t.value='hello typed';ta.value='line1\\nline2';ce.textContent='rich text';\
                 pw.value='secret-pw';cc.value='4111111111111111';\
                 sp.type='text';sp.value='tog-secret';cvv.value='cvv-7731';off.value='off-text';\
                 a.readyState>=1?(a.currentTime=1.0,'ready'):'not ready'",
            );
            pass("sent")
        }),
        step("tab state", "the audio was ready to seek", 400, || {
            let r = got("state set");
            expect(r == "ready", "ready", format!("answer {r:?}"))
        }),
        step("tab state", "save ahead of time", 300, || {
            with(|r| r.strs.remove("presaved"));
            let started = b().presave_tab_then(
                tab(),
                Box::new(|wrote| with(|r| drop(r.strs.insert("presaved", wrote.to_string())))),
            );
            expect(started, "started", "the tab has no live page")
        }),
        step("tab state", "the record has the typed text and none of the secrets", 800, || {
            settle();
            let r = record();
            let leaked: Vec<&&str> = SECRETS.iter().filter(|s| r.contains(**s)).collect();
            let ok = got("presaved") == "true" && has_typed_text(&r) && leaked.is_empty() && r.contains("\"media\":[{");
            expect(ok, "saved ahead of time", format!("presaved={} leaked={leaked:?} record={r}", got("presaved")))
        })
        .retry(4),
        step("tab state", "delete the record and open another tab", 300, || {
            b().pages.borrow().cache().remove_extras(tab());
            open("/p?t=Other", "Other");
            pass("opened")
        }),
        step("tab state", "put the first tab to sleep", 900, || {
            b().sleep(vec![tab()]);
            let live = b().pages.borrow().get(tab()).is_some();
            expect(!live, "asleep", "the tab is still live")
        }),
        step("tab state", "sleeping saved the record again, still without secrets", 800, || {
            settle();
            let r = record();
            let leaked: Vec<&&str> = SECRETS.iter().filter(|s| r.contains(**s)).collect();
            expect(has_typed_text(&r) && leaked.is_empty(), "saved at sleep", format!("leaked={leaked:?} record={r}"))
        })
        .retry(4),
        step("tab state", "wake the tab", 200, || {
            let _ = ctl().borrow_mut().select(tab());
            pass("selected")
        }),
        step("tab state", "ask the woken page", 3500, || {
            eval("state read", READ);
            pass("sent")
        }),
        step("tab state", "typed text and audio position came back, secrets did not", 400, || {
            let r = got("state read");
            let ok = r.contains("\"t\":\"hello typed\"")
                && r.contains("\"ta\":\"line1\\nline2\"")
                && ["ce", "pw", "cc", "sp", "cvv", "off"].iter().all(|k| r.contains(&format!("\"{k}\":\"\"")))
                && r.contains("\"pre\":\"a@b.test\"")
                && r.contains("\"paused\":true");
            let at = r
                .split("\"at\":")
                .nth(1)
                .and_then(|s| s.split(',').next())
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            expect(ok && (at - 1.0).abs() < 0.3, format!("all back ({r})"), format!("read {r}"))
        }),
        step("tab state", "the record was used once and its file is gone", 100, || {
            expect(record().is_empty(), "file deleted after restore", format!("still there: {}", record()))
        }),
        step("tab state", "open a third tab", 300, || {
            open("/p?t=Third", "Third");
            pass("opened")
        }),
        step("tab state", "put the woken tab to sleep again", 900, || {
            b().sleep(vec![tab()]);
            expect(b().pages.borrow().get(tab()).is_none(), "asleep", "still live")
        }),
        step("tab state", "the sleeping tab has a record", 500, || {
            settle();
            expect(!record().is_empty(), "it has a record", "no record yet")
        })
        .retry(8),
        step("tab state", "close the sleeping tab", 300, || {
            let _ = ctl().borrow_mut().close(tab());
            pass("closed")
        }),
        step("tab state", "closing the sleeping tab deleted its record", 500, || {
            settle();
            expect(record().is_empty(), "record deleted", format!("still there: {}", record()))
        })
        .retry(4),
    ];
    for n in 0..5 {
        v.push(step("tab state", "open one of five tabs", 800, move || {
            let t = open(&format!("/state?n={n}"), "Five");
            FIVE.with(|f| f.borrow_mut().push(t));
            pass("opened")
        }));
        v.push(step("tab state", "type into it", 1800, move || {
            eval("five set", &format!("t.value='five-{n}-text';'ok'"));
            pass("sent")
        }));
    }
    v.push(step("tab state", "open a sixth tab to stay on", 500, || {
        open("/p?t=Stay", "Stay");
        pass("opened")
    }));
    v.push(step("tab state", "put the five to sleep at once", 700, || {
        let ids = FIVE.with(|f| f.borrow().clone());
        b().sleep(ids.clone());
        let asleep = ids.iter().all(|t| b().pages.borrow().get(*t).is_none());
        expect(asleep, "five asleep", "a tab is still live")
    }));
    v.push(
        step("tab state", "all five records are written and every page is let go", 700, || {
            settle();
            let ids = FIVE.with(|f| f.borrow().clone());
            let wrote = ids.iter().enumerate().all(|(n, t)| record_of(*t).contains(&format!("five-{n}-text")));
            let left = crate::features::page_area::captures_in_flight();
            expect(wrote && left == 0, "five records, no page held", format!("wrote={wrote} still held={left}"))
        })
        .retry(4),
    );
    v
}
