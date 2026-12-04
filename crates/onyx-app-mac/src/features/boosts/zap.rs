//! What the picker's messages do to a Boost: validation, the Zap and focus lists, undo within
//! a Zap session, and when the dissolve animation plays.

use onyx_tweaks::boost::{Boost, is_allowed_zap};

pub const ZAP_BAR_TEXT: &str = "Zap elements: click to remove. Esc to finish";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zap,
    Focus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Pick { kind: Kind, selector: String },
    Cancel,
}

/// Parses what the picker script posted: `{"type":"zap"|"pick"|"cancel","selector":"…"}`.
/// Anything else, and a selector that could carry rules (braces, `@import`), is `None`.
pub fn parse(body: &str) -> Option<Message> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let kind = match v.get("type")?.as_str()? {
        "cancel" => return Some(Message::Cancel),
        "zap" => Kind::Zap,
        "pick" => Kind::Focus,
        _ => return None,
    };
    let selector = v.get("selector")?.as_str()?.trim().to_string();
    (is_allowed_zap(&selector) && !selector.starts_with('@'))
        .then_some(Message::Pick { kind, selector })
}

/// Adds the pick to its list (once). Returns whether the Boost changed.
pub fn add(b: &mut Boost, kind: Kind, selector: &str) -> bool {
    let list = match kind {
        Kind::Zap => &mut b.zaps,
        Kind::Focus => &mut b.focus,
    };
    if list.iter().any(|s| s == selector) {
        return false;
    }
    list.push(selector.to_string());
    true
}

/// Removes the newest zap. Returns the selector.
pub fn undo_last(b: &mut Boost) -> Option<String> {
    b.zaps.pop()
}

pub fn remove(b: &mut Boost, kind: Kind, index: usize) -> bool {
    let list = match kind {
        Kind::Zap => &mut b.zaps,
        Kind::Focus => &mut b.focus,
    };
    (index < list.len()).then(|| list.remove(index)).is_some()
}

/// The dissolve plays only when the setting and the Boost both ask for it and Reduce Motion
/// is off.
pub fn should_dissolve(setting: bool, boost: &Boost, reduce_motion: bool) -> bool {
    setting && boost.dissolve_on_zap && !reduce_motion
}

/// How long the dissolve runs before the element is hidden for good.
pub const DISSOLVE_MS: u64 = 260;

/// A script that fades `selector`'s elements out.
pub fn dissolve_script(selector: &str) -> String {
    let sel = serde_json::to_string(selector).expect("a string serialises");
    format!(
        "(()=>{{try{{document.querySelectorAll({sel}).forEach(e=>{{e.style.transition='opacity {ms}ms,transform {ms}ms';\
e.style.opacity='0';e.style.transform='scale(.96)';}});}}catch(_){{}}return 'ok';}})()",
        ms = DISSOLVE_MS
    )
}

/// The picker as a script to evaluate in the picker world: runs the picker, then posts the
/// result (`kind` is "zap" or "pick") to the `onyxTweaks` handler. Evaluates to a short string
/// at once; the pick arrives as a message.
pub fn picker_script(picker: &str, kind: Kind) -> String {
    let kind = match kind {
        Kind::Zap => "zap",
        Kind::Focus => "pick",
    };
    format!(
        "(()=>{{(async()=>{{const sel=await (function(){{{picker}\n}})();\
const m=sel?{{type:'{kind}',selector:sel}}:{{type:'cancel'}};\
window.webkit.messageHandlers.onyxTweaks.postMessage(JSON.stringify(m));}})();return 'started';}})()"
    )
}

/// Stops a picker that is running.
pub const CANCEL_SCRIPT: &str =
    "(()=>{if(window.__nookZapCancel)window.__nookZapCancel();return 'ok';})()";

/// Whether a frame on `frame_host` may talk for a Boost on `boost_host`.
pub fn host_matches(boost_host: &str, include_subdomains: bool, frame_host: &str) -> bool {
    let h = frame_host.to_ascii_lowercase();
    h == boost_host || (include_subdomains && h.ends_with(&format!(".{boost_host}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_message_adds_allowed_zap_only() {
        assert_eq!(
            parse(r##"{"type":"zap","selector":"#ad > div:nth-of-type(2)"}"##),
            Some(Message::Pick { kind: Kind::Zap, selector: "#ad > div:nth-of-type(2)".into() })
        );
        assert_eq!(parse(r#"{"type":"zap","selector":"a{color:red}"}"#), None);
        assert_eq!(parse(r#"{"type":"zap","selector":"@import 'x'"}"#), None);
        assert_eq!(parse(r#"{"type":"zap","selector":""}"#), None);
        assert_eq!(parse(r#"{"type":"zap"}"#), None);
        assert_eq!(parse(r#"{"type":"other","selector":"a"}"#), None);
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"type":"cancel"}"#), Some(Message::Cancel));
    }

    #[test]
    fn focus_vs_zap_go_to_different_lists() {
        let mut b = Boost::new("example.com");
        assert!(add(&mut b, Kind::Zap, ".ad"));
        assert!(add(&mut b, Kind::Focus, "article"));
        assert_eq!((b.zaps.as_slice(), b.focus.as_slice()), ([".ad".to_string()].as_slice(), ["article".to_string()].as_slice()));
        assert!(!add(&mut b, Kind::Zap, ".ad"), "no duplicates");
    }

    #[test]
    fn zap_undo_removes_last() {
        let mut b = Boost::new("example.com");
        add(&mut b, Kind::Zap, ".a");
        add(&mut b, Kind::Zap, ".b");
        assert_eq!(undo_last(&mut b).as_deref(), Some(".b"));
        assert_eq!(b.zaps, [".a"]);
        assert!(remove(&mut b, Kind::Zap, 0));
        assert!(!remove(&mut b, Kind::Zap, 0));
        assert_eq!(undo_last(&mut b), None);
    }

    #[test]
    fn dissolve_skipped_with_reduce_motion() {
        let mut b = Boost::new("example.com");
        assert!(should_dissolve(true, &b, false));
        assert!(!should_dissolve(true, &b, true));
        assert!(!should_dissolve(false, &b, false));
        b.dissolve_on_zap = false;
        assert!(!should_dissolve(true, &b, false));
    }

    #[test]
    fn frames_match_the_boost_host() {
        assert!(host_matches("example.com", true, "www.example.com"));
        assert!(host_matches("example.com", false, "example.com"));
        assert!(!host_matches("example.com", false, "www.example.com"));
        assert!(!host_matches("example.com", true, "notexample.com"));
    }

    #[test]
    fn picker_script_wraps_the_crate_picker() {
        let s = picker_script(onyx_tweaks::resources::ZAP_PICKER, Kind::Focus);
        assert!(s.contains("type:'pick'") && s.contains("onyxTweaks") && s.contains("__nookZapCancel"));
    }
}
