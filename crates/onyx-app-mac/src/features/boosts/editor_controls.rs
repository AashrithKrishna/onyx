//! What each control in the Boost editor does to a [`Boost`], without any AppKit: the ranges,
//! the clamping, the script warning gate, and undo history.

use onyx_settings::Registry;
use onyx_tweaks::boost::{Boost, TextCase, is_hex_color};
use onyx_tweaks::keys::TweakKeys;
use url::Url;

pub const BRIGHTNESS: (f64, f64) = (0.5, 1.5);
pub const CONTRAST: (f64, f64) = (0.5, 1.5);
pub const SATURATION: (f64, f64) = (0.0, 2.0);
pub const TINT_STRENGTH: (f64, f64) = (0.05, 0.8);
pub const SIZE: (f64, f64) = (0.5, 2.0);

pub const SCRIPT_WARNING: &str =
    "Scripts run on every page of this site and can read what you type there.";

/// One change from one control.
#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    Enabled(bool),
    /// `#RRGGBB`, or `None` for no tint.
    Tint(Option<String>),
    TintStrength(f64),
    Brightness(f64),
    Contrast(f64),
    Saturation(f64),
    SmartInvert(bool),
    Size(f64),
    Case(TextCase),
    Font(String),
    Css(String),
    Script(String),
    DisableOnAnonymous(bool),
    DissolveOnZap(bool),
}

fn clamp(v: f64, (lo, hi): (f64, f64)) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { 1.0_f64.clamp(lo, hi) }
}

/// Applies `c` to `b`. Numbers are clamped to the slider's range; a bad colour clears the tint.
pub fn apply(b: &mut Boost, c: Control) {
    match c {
        Control::Enabled(v) => b.is_enabled = v,
        Control::Tint(t) => b.tint = t.filter(|t| is_hex_color(t)).unwrap_or_default(),
        Control::TintStrength(v) => b.tint_strength = clamp(v, TINT_STRENGTH),
        Control::Brightness(v) => b.brightness = clamp(v, BRIGHTNESS),
        Control::Contrast(v) => b.contrast = clamp(v, CONTRAST),
        Control::Saturation(v) => b.saturation = clamp(v, SATURATION),
        Control::SmartInvert(v) => b.dark_page = v,
        Control::Size(v) => b.size = clamp(v, SIZE),
        Control::Case(v) => b.text_case = v,
        Control::Font(v) => b.font_family = v,
        Control::Css(v) => b.css = v,
        Control::Script(v) => b.script = v,
        Control::DisableOnAnonymous(v) => b.disable_on_anonymous = v,
        Control::DissolveOnZap(v) => b.dissolve_on_zap = v,
    }
}

/// The case control's segments, in order.
pub const CASES: [(TextCase, &str); 4] = [
    (TextCase::None, "None"),
    (TextCase::Uppercase, "Upper"),
    (TextCase::Lowercase, "Lower"),
    (TextCase::Capitalize, "Title"),
];

/// A script stays off until the person has seen [`SCRIPT_WARNING`] and accepted it. The
/// acceptance lasts as long as the editor is open.
#[derive(Debug, Default)]
pub struct ScriptGate {
    accepted: bool,
}

impl ScriptGate {
    /// Turns the script on if the warning was accepted (now, via `accepted_now`, or earlier).
    /// Returns whether it is on.
    pub fn enable(&mut self, b: &mut Boost, accepted_now: bool) -> bool {
        self.accepted |= accepted_now;
        b.script_enabled = self.accepted;
        self.accepted
    }

    pub fn needs_warning(&self) -> bool {
        !self.accepted
    }
}

/// Snapshots for the editor's undo: each edit records the Boost as it was.
#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Boost>,
    redo: Vec<Boost>,
}

impl History {
    pub fn record(&mut self, before: Boost) {
        self.undo.push(before);
        self.redo.clear();
    }

    /// The Boost to go back to, given the current one (which becomes redo-able).
    pub fn undo(&mut self, current: &Boost) -> Option<Boost> {
        let prev = self.undo.pop()?;
        self.redo.push(current.clone());
        Some(prev)
    }

    pub fn redo(&mut self, current: &Boost) -> Option<Boost> {
        let next = self.redo.pop()?;
        self.undo.push(current.clone());
        Some(next)
    }
}

/// `boosts.invert_channel_floor`, 0 to 60.
pub fn invert_floor(r: &Registry, k: &TweakKeys) -> u32 {
    r.get(&k.invert_channel_floor).min(60)
}

/// The host a new Boost for the page at `url` would be for: http and https pages only.
pub fn new_boost_host(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    Some(Boost::normalize_host(url.host_str()?)).filter(|h| !h.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_changes_map_to_boost_fields() {
        let mut b = Boost::new("example.com");
        for (c, check) in [
            (Control::Brightness(0.8), (|b: &Boost| b.brightness == 0.8) as fn(&Boost) -> bool),
            (Control::Contrast(1.2), |b| b.contrast == 1.2),
            (Control::Saturation(0.0), |b| b.saturation == 0.0),
            (Control::Tint(Some("#112233".into())), |b| b.tint == "#112233"),
            (Control::TintStrength(0.5), |b| b.tint_strength == 0.5),
            (Control::SmartInvert(true), |b| b.dark_page),
            (Control::Size(1.5), |b| b.size == 1.5),
            (Control::Case(TextCase::Uppercase), |b| b.text_case == TextCase::Uppercase),
            (Control::Font("Inter".into()), |b| b.font_family == "Inter"),
            (Control::Css("a{}".into()), |b| b.css == "a{}"),
            (Control::Script("1".into()), |b| b.script == "1"),
            (Control::Enabled(false), |b| !b.is_enabled),
            (Control::DisableOnAnonymous(true), |b| b.disable_on_anonymous),
            (Control::DissolveOnZap(false), |b| !b.dissolve_on_zap),
        ] {
            apply(&mut b, c.clone());
            assert!(check(&b), "{c:?}");
        }
        apply(&mut b, Control::Brightness(f64::NAN));
        assert_eq!(b.brightness, 1.0);
        apply(&mut b, Control::Contrast(99.0));
        assert_eq!(b.contrast, CONTRAST.1);
        apply(&mut b, Control::Tint(Some("red; x".into())));
        assert_eq!(b.tint, "");
    }

    #[test]
    fn shuffle_then_undo_restores_visuals() {
        let mut b = Boost::new("example.com");
        let mut h = History::default();
        h.record(b.clone());
        b.shuffle(42);
        assert!(!b.tint.is_empty());
        let back = h.undo(&b).unwrap();
        assert_eq!(back.tint, "");
        assert_eq!(back.tint_strength, 0.35);
        // Redo brings the shuffle back.
        let again = h.redo(&back).unwrap();
        assert_eq!(again.tint, b.tint);
        assert!(h.undo(&Boost::default()).is_some());
        assert!(h.undo(&Boost::default()).is_none());
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut h = History::default();
        let b = Boost::new("example.com");
        h.record(b.clone());
        h.undo(&b);
        h.record(b.clone());
        assert!(h.redo(&b).is_none());
    }

    #[test]
    fn script_toggle_requires_warning_acceptance() {
        let mut b = Boost::new("example.com");
        let mut gate = ScriptGate::default();
        assert!(gate.needs_warning());
        assert!(!gate.enable(&mut b, false));
        assert!(!b.script_enabled);
        assert!(gate.enable(&mut b, true));
        assert!(b.script_enabled);
        // Accepted once: later toggles need no second warning.
        b.script_enabled = false;
        assert!(!gate.needs_warning());
        assert!(gate.enable(&mut b, false));
    }

    #[test]
    fn new_boost_requires_http_host() {
        let u = |s| Url::parse(s).unwrap();
        assert_eq!(new_boost_host(&u("https://www.Example.com/x")).as_deref(), Some("example.com"));
        assert_eq!(new_boost_host(&u("file:///a.html")), None);
        assert_eq!(new_boost_host(&u("onyx://settings")), None);
        assert_eq!(new_boost_host(&u("http://localhost/")), None);
    }

    #[test]
    fn invert_floor_read_from_key() {
        let mut r = Registry::default();
        let k = onyx_tweaks::keys::register(&mut r);
        assert_eq!(invert_floor(&r, &k), 15);
        r.set(&k.invert_channel_floor, 40);
        assert_eq!(invert_floor(&r, &k), 40);
        r.set(&k.invert_channel_floor, 500);
        assert_eq!(invert_floor(&r, &k), 60);
    }
}
