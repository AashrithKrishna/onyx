//! What WebKit's interaction state leaves out of a sleeping tab: text typed into plain inputs
//! and textareas, each media element's position and paused state, and the page zoom. Captured
//! before a tab sleeps, put back after it loads again. The scripts run in the app's own content
//! world, so the page cannot see or change them. Never run for private windows (the caller's
//! rule). Anything that could be a secret is skipped by one predicate shared by both scripts.

use serde_json::{Value, json};
use url::Url;

const MAX_RECORD: usize = 256 * 1024;

/// The record's bytes the capture script stops at, so a huge page never crosses whole.
const BUDGET: usize = 200 * 1024;

/// What a capture came back with.
#[derive(Debug, PartialEq, Eq)]
pub enum Capture {
    /// Something worth keeping (JSON for `restore_extras`).
    Record(String),
    /// The page answered: nothing worth keeping, so an old record is stale.
    Nothing,
    /// No answer (the script failed or the page is gone): an old record stays.
    Failed,
}

/// `wanted(el)` is true for a field we may save and restore: a plain, named text input or
/// textarea that is not a password (now or ever, see the `data-onyx-pw` mark the page script
/// leaves when a field's type changes from password), not a one-time code, card, PIN, token or
/// account field, not a masked field, and not marked `autocomplete=off`.
macro_rules! shared {
    () => {
        r##"
  const SECRET_NAME = /pass|pwd|pin|cvv|cvc|ssn|otp|token|secret|card|iban|routing|account/i;
  const SECRET_AC = /(^|\s)(cc-\S*|one-time-code|current-password|new-password|off)(\s|$)/i;
  const wanted = (el) => {
    if (el.tagName === "INPUT") {
      if (!/^(|text|search|email|url)$/i.test(el.getAttribute("type") || "")) return false;
    } else if (el.tagName !== "TEXTAREA") return false;
    if (el.hasAttribute("data-onyx-pw") || el.isContentEditable) return false;
    if (!el.id && !el.getAttribute("name")) return false;
    if (SECRET_AC.test(el.getAttribute("autocomplete") || "")) return false;
    if (el.form && /^off$/i.test(el.form.getAttribute("autocomplete") || "")) return false;
    for (const a of ["name", "id", "placeholder", "aria-label"])
      if (SECRET_NAME.test(el.getAttribute(a) || "")) return false;
    const ts = getComputedStyle(el).webkitTextSecurity;
    return !ts || ts === "none";
  };
  const find = (f) => {
    const el = (f.id && document.getElementById(f.id)) ||
      (f.name && [...document.getElementsByName(f.name)].find((e) => e.tagName === f.tag));
    return el && el.tagName === f.tag && wanted(el) ? el : null;
  };
"##
    };
}

/// Evaluates to a JSON string `{v, url, fields, media}`, or `null` when there is nothing to
/// keep. Only fields whose value differs from the page's own default are kept.
pub(crate) const CAPTURE: &str = concat!(
    "(() => {",
    shared!(),
    r##"
  const fields = [];
  let bytes = 0;
  for (const el of document.querySelectorAll("input,textarea")) {
    if (!wanted(el) || !el.value || el.value === el.defaultValue || el.value.length > 65536) continue;
    if (fields.length >= 200 || bytes + el.value.length > 204800) continue;
    bytes += el.value.length;
    fields.push({ id: el.id || "", name: el.getAttribute("name") || "", tag: el.tagName, v: el.value });
  }
  const media = [];
  [...document.querySelectorAll("video,audio")].forEach((el, i) => {
    if (el.currentTime > 0 && isFinite(el.currentTime) && media.length < 50)
      media.push({ i, t: el.currentTime, paused: el.paused });
  });
  if (!fields.length && !media.length) return null;
  return JSON.stringify({ v: 1, url: location.href, fields, media });
})()"##
);

/// Runs with the record as `R`: fills empty fields the person has not touched and seeks
/// media, retrying for a few seconds while the page builds itself, for as long as the page
/// is still the recorded one. Dispatches `input` (so frameworks see the text), never submits,
/// never plays.
const RESTORE: &str = concat!(
    "(() => {",
    shared!(),
    r##"
  const touched = new Set();
  addEventListener("input", (e) => { if (e.isTrusted) touched.add(e.target); }, true);
  const done = { f: new Set(), m: new Set() };
  const step = () => {
    R.fields.forEach((f, n) => {
      if (done.f.has(n)) return;
      const el = find(f);
      if (!el) return;
      done.f.add(n);
      if (el.value || touched.has(el)) return;
      const set = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value");
      if (set && set.set) set.set.call(el, f.v); else el.value = f.v;
      el.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const ms = [...document.querySelectorAll("video,audio")];
    R.media.forEach((m, n) => {
      const el = ms[m.i];
      if (done.m.has(n) || !el) return;
      done.m.add(n);
      if (el.currentTime < 1) { try { el.currentTime = m.t; } catch (_) {} }
    });
    return done.f.size === R.fields.length && done.m.size === R.media.length;
  };
  let tries = 0;
  const tick = () => {
    if (location.href !== R.url) return;
    if (!step() && ++tries < 20) setTimeout(tick, 250);
  };
  tick();
})()"##
);

/// The page's answer with the page's address and zoom added; `Nothing` when there is nothing
/// worth keeping (no typed text, no media position, zoom 1).
pub(crate) fn merge_record(page_answer: Option<&str>, zoom: f64, url: Option<&Url>) -> Capture {
    let mut rec: Value = match page_answer {
        Some(s) => match serde_json::from_str(s) {
            Ok(v) => v,
            Err(_) => return Capture::Failed,
        },
        None if (zoom - 1.0).abs() < 1e-6 => return Capture::Nothing,
        None => json!({ "v": 1, "url": url.map_or("", Url::as_str), "fields": [], "media": [] }),
    };
    if (zoom - 1.0).abs() >= 1e-6
        && let Some(o) = rec.as_object_mut()
    {
        o.insert("zoom".into(), json!(zoom));
    }
    let out = rec.to_string();
    if out.len() <= MAX_RECORD && out.len() <= BUDGET + 4096 {
        Capture::Record(out)
    } else {
        Capture::Failed
    }
}

/// The record's zoom and the script that puts back its fields and media, or `None` for a
/// record that is not ours or is for another address than `current` (the file is untrusted:
/// it is parsed here, never pasted into a script).
pub(crate) fn restore_plan(record: &str, current: Option<&Url>) -> Option<(Option<f64>, String)> {
    if record.len() > MAX_RECORD {
        return None;
    }
    let rec: Value = serde_json::from_str(record).ok()?;
    if rec.get("v")? != 1 || !rec.get("fields")?.is_array() || !rec.get("media")?.is_array() {
        return None;
    }
    if Url::parse(rec.get("url")?.as_str()?).ok().as_ref() != Some(current?) {
        return None;
    }
    let zoom = rec.get("zoom").and_then(Value::as_f64);
    // The record travels as a string literal for JSON.parse, so nothing in it can become code.
    let literal = Value::String(rec.to_string()).to_string();
    Some((zoom, format!("((R) => {RESTORE})(JSON.parse({literal}))")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn nothing_to_keep_is_nothing_and_garbage_is_a_failure() {
        assert_eq!(merge_record(None, 1.0, None), Capture::Nothing);
        assert_eq!(merge_record(Some("not json"), 1.0, None), Capture::Failed);
    }

    #[test]
    fn zoom_is_added_and_kept_alone() {
        let page = u("http://a.test/p#x");
        let Capture::Record(r) = merge_record(
            Some(r#"{"v":1,"url":"http://a.test/p#x","fields":[],"media":[]}"#),
            1.5,
            Some(&page),
        ) else {
            panic!()
        };
        assert!(r.contains("\"zoom\":1.5"));
        let Capture::Record(z) = merge_record(None, 1.2, Some(&page)) else {
            panic!()
        };
        assert_eq!(restore_plan(&z, Some(&page)).unwrap().0, Some(1.2));
    }

    #[test]
    fn restore_needs_the_same_page_including_the_fragment() {
        let rec = r#"{"v":1,"url":"http://a.test/p#x","fields":[],"media":[]}"#;
        assert!(restore_plan(rec, Some(&u("http://a.test/p#x"))).is_some());
        assert!(restore_plan(rec, Some(&u("http://a.test/p#y"))).is_none());
        assert!(restore_plan(rec, Some(&u("http://b.test/p#x"))).is_none());
        assert!(restore_plan(rec, None).is_none());
    }

    #[test]
    fn restore_never_pastes_record_text_as_code() {
        let rec = r#"{"v":1,"url":"http://a.test/","fields":[{"id":"t","name":"","tag":"INPUT","v":"\"));alert(1);//"}],"media":[]}"#;
        let (_, js) = restore_plan(rec, Some(&u("http://a.test/"))).unwrap();
        assert!(js.contains("JSON.parse(\""));
        assert!(
            !js.contains("\"));alert(1);//\"}]"),
            "quote must stay escaped: {js}"
        );
    }

    #[test]
    fn foreign_or_huge_records_are_refused() {
        let page = u("http://a.test/");
        assert!(restore_plan("{}", Some(&page)).is_none());
        assert!(restore_plan(r#"{"v":2,"fields":[],"media":[]}"#, Some(&page)).is_none());
        assert!(restore_plan(&"x".repeat(MAX_RECORD + 1), Some(&page)).is_none());
    }
}
