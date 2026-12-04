//! The Little window's rules: its settings keys, the hotkey string and its validation, the
//! policy for a link that arrives from another app, and when focus goes back to the app the
//! user came from. Pure: AppKit and Carbon live in the app crate.

use std::fmt;

use onyx_settings::{Key, Registry};
use url::Url;

/// Option-only hotkeys broke in macOS 15.0. Flipped only after trying them on the current macOS.
pub const OPTION_ONLY_ALLOWED: bool = false;

/// AppKit's character for F1; F2 to F12 follow it (`NSF1FunctionKey`).
const F1: u32 = 0xF704;

/// A global hotkey: one key and its modifiers. Function keys F1 to F12 are `'\u{F704}'` onward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub key: char,
    pub cmd: bool,
    pub ctrl: bool,
    pub opt: bool,
    pub shift: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyError {
    Empty,
    NoKey,
    TwoKeys,
    NeedsCmdOrCtrl,
    Unknown(String),
}

impl Hotkey {
    /// `"ctrl+cmd+l"`: case-insensitive, any order, one key (a letter, a digit, `space`, `f1` to `f12`).
    pub fn parse(s: &str) -> Result<Hotkey, HotkeyError> {
        if s.trim().is_empty() {
            return Err(HotkeyError::Empty);
        }
        let mut h = Hotkey {
            key: '\0',
            cmd: false,
            ctrl: false,
            opt: false,
            shift: false,
        };
        let mut have_key = false;
        for part in s.split('+') {
            let t = part.trim().to_lowercase();
            match t.as_str() {
                "cmd" | "command" => h.cmd = true,
                "ctrl" | "control" => h.ctrl = true,
                "opt" | "option" | "alt" => h.opt = true,
                "shift" => h.shift = true,
                _ => {
                    let key = key_from_name(&t).ok_or_else(|| HotkeyError::Unknown(t.clone()))?;
                    if have_key {
                        return Err(HotkeyError::TwoKeys);
                    }
                    h.key = key;
                    have_key = true;
                }
            }
        }
        if have_key {
            Ok(h)
        } else {
            Err(HotkeyError::NoKey)
        }
    }

    /// A hotkey needs Cmd or Ctrl, unless Option-only hotkeys are allowed.
    pub fn validate(&self) -> Result<(), HotkeyError> {
        let option_only = self.opt && !self.cmd && !self.ctrl;
        if self.cmd || self.ctrl || (OPTION_ONLY_ALLOWED && option_only) {
            Ok(())
        } else {
            Err(HotkeyError::NeedsCmdOrCtrl)
        }
    }
}

fn key_from_name(t: &str) -> Option<char> {
    let mut chars = t.chars();
    let first = chars.next()?;
    if chars.next().is_none() && (first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Some(first);
    }
    if t == "space" {
        return Some(' ');
    }
    let n: u32 = t.strip_prefix('f')?.parse().ok()?;
    (1..=12)
        .contains(&n)
        .then(|| char::from_u32(F1 + n - 1))
        .flatten()
}

impl fmt::Display for Hotkey {
    /// Canonical order: `ctrl+opt+shift+cmd+key`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "ctrl"),
            (self.opt, "opt"),
            (self.shift, "shift"),
            (self.cmd, "cmd"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            ' ' => write!(f, "space"),
            k if (k as u32) >= F1 && (k as u32) < F1 + 12 => write!(f, "f{}", k as u32 - F1 + 1),
            k => write!(f, "{k}"),
        }
    }
}

pub struct LittleKeys {
    pub hotkey_enabled: Key<bool>,
    pub hotkey: Key<String>,
    pub float_over_fullscreen: Key<bool>,
    pub width: Key<f64>,
    pub height: Key<f64>,
    /// `tab` or `little_window`: where links from other apps go.
    pub external_target: Key<String>,
}

pub fn register(r: &mut Registry) -> LittleKeys {
    LittleKeys {
        hotkey_enabled: r.register(
            "little.hotkey_enabled",
            true,
            "Little window hotkey",
            &["little window", "hotkey", "shortcut", "global"],
        ),
        hotkey: r.register(
            "little.hotkey",
            "ctrl+cmd+l".to_string(),
            "Little window shortcut",
            &["little window", "hotkey", "shortcut", "keys"],
        ),
        float_over_fullscreen: r.register(
            "little.float_over_fullscreen",
            true,
            "Float the Little window over full-screen apps",
            &["little window", "fullscreen", "full screen", "float"],
        ),
        width: r.register(
            "little.width",
            860.0,
            "Little window width",
            &["little window", "size", "width"],
        ),
        height: r.register(
            "little.height",
            620.0,
            "Little window height",
            &["little window", "size", "height"],
        ),
        external_target: r.register(
            "links.external_target",
            "tab".to_string(),
            "Open links from other apps in",
            &[
                "external links",
                "default browser",
                "little window",
                "links",
            ],
        ),
    }
}

impl LittleKeys {
    /// Width and height in points, kept within 400 to 2000.
    pub fn size(&self, r: &Registry) -> (f64, f64) {
        (
            r.get(&self.width).clamp(400.0, 2000.0),
            r.get(&self.height).clamp(400.0, 2000.0),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalTarget {
    Tab,
    LittleWindow,
}

/// The setting's target; anything but `little_window` reads as a tab.
pub fn external_target(keys: &LittleKeys, r: &Registry) -> ExternalTarget {
    match r.get(&keys.external_target).as_str() {
        "little_window" => ExternalTarget::LittleWindow,
        _ => ExternalTarget::Tab,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalDecision {
    Open(ExternalTarget, Url),
    Refuse,
}

/// Only `http` and `https` addresses with a host are opened. Everything else is refused (the
/// app lets `onyx://` take its own path before calling this).
pub fn decide_external(url: &Url, target: ExternalTarget) -> ExternalDecision {
    if matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|h| !h.is_empty()) {
        ExternalDecision::Open(target, url.clone())
    } else {
        ExternalDecision::Refuse
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviousApp {
    pub pid: i32,
    pub bundle_id: Option<String>,
}

/// Focus goes back only to a previous app that exists, isn't Onyx and still runs, when the
/// panel was key at close, wasn't promoted to a tab, and no other Onyx window took key since.
pub fn should_return_focus(
    prev: Option<&PreviousApp>,
    own_pid: i32,
    prev_running: bool,
    panel_was_key: bool,
    promoted: bool,
    another_onyx_window_key: bool,
) -> bool {
    prev.is_some_and(|p| p.pid != own_pid)
        && prev_running
        && panel_was_key
        && !promoted
        && !another_onyx_window_key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(s: &str) -> Hotkey {
        Hotkey::parse(s).unwrap()
    }

    #[test]
    fn hotkey_parses_any_order_and_case() {
        let a = h("ctrl+cmd+l");
        assert_eq!(a, h("CMD+Ctrl+L"));
        assert_eq!(a, h(" l + command + control "));
        assert!(a.cmd && a.ctrl && !a.opt && !a.shift && a.key == 'l');
    }

    #[test]
    fn hotkey_round_trips_canonical() {
        for s in [
            "ctrl+cmd+l",
            "ctrl+opt+shift+cmd+space",
            "cmd+f5",
            "shift+cmd+9",
            "ctrl+f12",
        ] {
            assert_eq!(h(s).to_string(), s);
        }
        assert_eq!(
            h("cmd+shift+opt+ctrl+k").to_string(),
            "ctrl+opt+shift+cmd+k"
        );
    }

    #[test]
    fn hotkey_without_cmd_or_ctrl_is_refused() {
        for s in ["opt+space", "shift+l", "opt+shift+l"] {
            let want = if OPTION_ONLY_ALLOWED && s.starts_with("opt") {
                Ok(())
            } else {
                Err(HotkeyError::NeedsCmdOrCtrl)
            };
            assert_eq!(h(s).validate(), want, "{s}");
        }
        assert_eq!(h("cmd+l").validate(), Ok(()));
        assert_eq!(h("ctrl+shift+l").validate(), Ok(()));
    }

    #[test]
    fn option_only_follows_the_const() {
        let ok = h("opt+space").validate().is_ok();
        assert_eq!(ok, OPTION_ONLY_ALLOWED);
        // Option with Cmd never needs the const.
        assert!(h("opt+cmd+space").validate().is_ok());
    }

    #[test]
    fn hotkey_needs_exactly_one_key() {
        assert_eq!(Hotkey::parse(""), Err(HotkeyError::Empty));
        assert_eq!(Hotkey::parse("  "), Err(HotkeyError::Empty));
        assert_eq!(Hotkey::parse("cmd+ctrl"), Err(HotkeyError::NoKey));
        assert_eq!(Hotkey::parse("cmd+a+b"), Err(HotkeyError::TwoKeys));
        assert_eq!(
            Hotkey::parse("cmd+f13"),
            Err(HotkeyError::Unknown("f13".into()))
        );
        assert_eq!(
            Hotkey::parse("cmd+;"),
            Err(HotkeyError::Unknown(";".into()))
        );
    }

    #[test]
    fn keys_register_with_defaults() {
        let mut r = Registry::default();
        let k = register(&mut r);
        assert!(r.get(&k.hotkey_enabled));
        assert_eq!(r.get(&k.hotkey), "ctrl+cmd+l");
        assert!(r.get(&k.float_over_fullscreen));
        assert_eq!((r.get(&k.width), r.get(&k.height)), (860.0, 620.0));
        assert_eq!(r.get(&k.external_target), "tab");
        assert_eq!(external_target(&k, &r), ExternalTarget::Tab);
        assert!(h(&r.get(&k.hotkey)).validate().is_ok());
    }

    #[test]
    fn keys_are_searchable() {
        let mut r = Registry::default();
        register(&mut r);
        for q in [
            "little window",
            "hotkey",
            "default browser",
            "external links",
        ] {
            assert!(!r.search(q).is_empty(), "{q}");
        }
        assert!(
            r.search("external links")
                .contains(&"links.external_target")
        );
    }

    #[test]
    fn bad_external_target_reads_as_tab() {
        let mut r = Registry::default();
        let k = register(&mut r);
        r.set(&k.external_target, "little_window".to_string());
        assert_eq!(external_target(&k, &r), ExternalTarget::LittleWindow);
        for bad in ["", "window", "LITTLE_WINDOW"] {
            r.set(&k.external_target, bad.to_string());
            assert_eq!(external_target(&k, &r), ExternalTarget::Tab, "{bad}");
        }
    }

    #[test]
    fn size_clamps() {
        let mut r = Registry::default();
        let k = register(&mut r);
        r.set(&k.width, 10.0);
        r.set(&k.height, 99999.0);
        assert_eq!(k.size(&r), (400.0, 2000.0));
    }

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn external_http_https_open() {
        for s in ["http://example.com/a", "https://example.com"] {
            assert_eq!(
                decide_external(&u(s), ExternalTarget::Tab),
                ExternalDecision::Open(ExternalTarget::Tab, u(s))
            );
        }
        assert!(matches!(
            decide_external(&u("https://a.b"), ExternalTarget::LittleWindow),
            ExternalDecision::Open(ExternalTarget::LittleWindow, _)
        ));
    }

    #[test]
    fn external_other_schemes_refused() {
        for s in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
            "onyx://settings",
            "ftp://example.com/x",
            "about:blank",
        ] {
            assert_eq!(
                decide_external(&u(s), ExternalTarget::Tab),
                ExternalDecision::Refuse,
                "{s}"
            );
        }
    }

    #[test]
    fn external_without_host_refused() {
        // http(s) URLs always parse with a host; hostless ones are other schemes.
        for s in ["mailto:a@example.com", "tel:123"] {
            assert_eq!(
                decide_external(&u(s), ExternalTarget::Tab),
                ExternalDecision::Refuse
            );
        }
    }

    #[test]
    fn focus_returns_only_in_the_clean_case() {
        let app = PreviousApp {
            pid: 10,
            bundle_id: None,
        };
        let onyx = PreviousApp {
            pid: 99,
            bundle_id: None,
        };
        // (prev, running, was_key, promoted, other_key, expected)
        let table = [
            (Some(&app), true, true, false, false, true),
            (None, true, true, false, false, false),
            (Some(&onyx), true, true, false, false, false),
            (Some(&app), false, true, false, false, false),
            (Some(&app), true, false, false, false, false),
            (Some(&app), true, true, true, false, false),
            (Some(&app), true, true, false, true, false),
        ];
        for (prev, running, key, promoted, other, want) in table {
            assert_eq!(
                should_return_focus(prev, 99, running, key, promoted, other),
                want,
                "{prev:?} {running} {key} {promoted} {other}"
            );
        }
    }
}
