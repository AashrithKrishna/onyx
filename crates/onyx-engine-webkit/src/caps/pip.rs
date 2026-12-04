//! Picture-in-picture through the page's own video element (`webkitSetPresentationMode`).

use onyx_engine::caps::{PagePip, Rect};

use crate::view::WebKitPage;

const SCRIPT: &str = include_str!("../../resources/pip-pick.js");

fn script(action: &str, screened: bool) -> String {
    SCRIPT
        .replace("__ACTION__", action)
        .replace("__SCREENED__", if screened { "true" } else { "false" })
}

/// The script for `set_pip`'s arguments.
pub(crate) fn set_script(on: Option<bool>, screened: bool) -> String {
    let action = match on {
        Some(true) => "on",
        Some(false) => "off",
        None => "toggle",
    };
    script(action, screened)
}

pub(crate) fn parse_rect(json: &str) -> Option<Rect> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let n = |k: &str| v.get(k)?.as_f64().filter(|n| n.is_finite());
    let r = Rect {
        x: n("x")?,
        y: n("y")?,
        width: n("width")?,
        height: n("height")?,
    };
    (r.width > 0.0 && r.height > 0.0).then_some(r)
}

impl PagePip for WebKitPage {
    fn set_pip(&self, on: Option<bool>, screened: bool, done: Box<dyn FnOnce(bool)>) {
        self.eval_in_world(
            &set_script(on, screened),
            None,
            Box::new(move |r| done(r.as_deref() == Some("true"))),
        );
    }

    fn is_pip(&self, done: Box<dyn FnOnce(bool)>) {
        self.eval_in_world(
            &script("is", false),
            None,
            Box::new(move |r| done(r.as_deref() == Some("true"))),
        );
    }

    fn video_rect(&self, done: Box<dyn FnOnce(Option<Rect>)>) {
        self.eval_in_world(
            &script("rect", false),
            None,
            Box::new(move |r| done(r.as_deref().and_then(parse_rect))),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_fill_their_placeholders() {
        let s = set_script(Some(true), true);
        assert!(s.contains("const action = \"on\"") && s.contains("if (true &&"));
        assert!(!s.contains("__ACTION__") && !s.contains("__SCREENED__"));
        assert!(set_script(None, false).contains("\"toggle\""));
        assert!(set_script(Some(false), false).contains("\"off\""));
    }

    #[test]
    fn rect_parses_only_sane_values() {
        assert_eq!(
            parse_rect(r#"{"x":1,"y":2,"width":30,"height":20}"#),
            Some(Rect {
                x: 1.0,
                y: 2.0,
                width: 30.0,
                height: 20.0
            })
        );
        assert_eq!(parse_rect(r#"{"x":1,"y":2,"width":0,"height":20}"#), None);
        assert_eq!(parse_rect(r#"{"x":1}"#), None);
        assert_eq!(parse_rect("nope"), None);
    }
}
