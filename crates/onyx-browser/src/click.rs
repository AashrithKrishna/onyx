//! What a modified link click does: Zen's activation-method strings (`"shift"`, `"alt"`,
//! `"accel+alt"`), the click-to-action decision, and the `links.*` and `peek.*` keys.

pub use onyx_core::shortcuts::Mods;
use onyx_settings::{Key, Registry};
use url::Url;

/// A parsed activation method. `None` never matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activation(pub Option<Mods>);

impl Activation {
    /// Zen's grammar: case-insensitive names `ctrl`, `alt`, `shift`, `meta`, `accel` joined
    /// with `+`. On macOS `accel` and `meta` are Cmd and `alt` is Option. `none`, an empty
    /// string or any unknown name gives a method that never matches.
    pub fn parse(s: &str) -> Activation {
        let mut m = Mods::default();
        for part in s.split('+') {
            match part.trim().to_ascii_lowercase().as_str() {
                "ctrl" => m.ctrl = true,
                "alt" => m.opt = true,
                "shift" => m.shift = true,
                "meta" | "accel" => m.cmd = true,
                _ => return Activation(None),
            }
        }
        Activation(Some(m))
    }

    /// An exact set match: extra modifiers don't count as a match.
    pub fn matches(&self, m: Mods) -> bool {
        self.0 == Some(m)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClickAction {
    Default,
    Peek,
    Split,
    LittleWindow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClickContext {
    pub mods: Mods,
    pub from_favourite: bool,
    pub same_site: bool,
    pub private: bool,
}

/// True when both URLs share a registrable domain (eTLD+1).
pub fn same_site(link: &Url, opener: &Url) -> bool {
    use onyx_core::url_input::display;
    display(link).registrable == display(opener).registrable
}

/// Exact matches in the order Little window (only when available and not private), split,
/// Peek; then a plain click from a favourite to another site opens Peek when that rule is on.
pub fn route(
    ctx: &ClickContext,
    peek: &Activation,
    split: &Activation,
    little: &Activation,
    favourite_links_in_peek: bool,
    little_window_available: bool,
) -> ClickAction {
    if little_window_available && !ctx.private && little.matches(ctx.mods) {
        ClickAction::LittleWindow
    } else if split.matches(ctx.mods) {
        ClickAction::Split
    } else if peek.matches(ctx.mods)
        || (ctx.mods == Mods::default()
            && ctx.from_favourite
            && !ctx.same_site
            && favourite_links_in_peek)
    {
        ClickAction::Peek
    } else {
        ClickAction::Default
    }
}

/// Cmd-click and middle-click open a background tab; Cmd-Shift-click a foreground one.
/// `Some(true)` means foreground. Anything with Option or Control is not ours.
pub fn tab_click(cmd: bool, opt: bool, ctrl: bool, shift: bool, middle: bool) -> Option<bool> {
    if opt || ctrl {
        return None;
    }
    match (cmd, middle) {
        (true, _) => Some(shift),
        (false, true) => Some(false),
        _ => None,
    }
}

pub struct LinkKeys {
    pub peek: Key<String>,
    pub split: Key<String>,
    pub little_window: Key<String>,
}

pub struct PeekKeys {
    pub animation_ms: Key<u64>,
    pub context_search: Key<bool>,
    pub favourite_links: Key<bool>,
}

const LINK_KW: &[&str] = &[
    "link",
    "click",
    "modifier",
    "peek",
    "split",
    "little window",
];
const PEEK_KW: &[&str] = &["peek", "glance", "preview", "link"];

/// Zen 1.25b's `glance.yaml` and `little-window.yaml` defaults.
pub fn register(r: &mut Registry) -> (LinkKeys, PeekKeys) {
    let links = LinkKeys {
        peek: r.register(
            "links.peek_activation",
            "shift".to_string(),
            "Shift-click opens a link in Peek",
            LINK_KW,
        ),
        split: r.register(
            "links.split_activation",
            "alt".to_string(),
            "Option-click opens a link in split view",
            LINK_KW,
        ),
        little_window: r.register(
            "links.little_window_activation",
            "accel+alt".to_string(),
            "Cmd-Option-click opens a link in a Little window",
            LINK_KW,
        ),
    };
    let peek = PeekKeys {
        animation_ms: r.register("peek.animation_ms", 400, "Peek animation (ms)", PEEK_KW),
        context_search: r.register(
            "peek.context_search",
            true,
            "Show \"Search in Peek\" in the context menu",
            PEEK_KW,
        ),
        favourite_links: r.register(
            "peek.favourite_links",
            true,
            "Open links that leave a favourite in Peek",
            PEEK_KW,
        ),
    };
    (links, peek)
}

#[cfg(test)]
mod tests {
    #[test]
    fn tab_clicks() {
        use super::tab_click;
        assert_eq!(tab_click(true, false, false, false, false), Some(false));
        assert_eq!(tab_click(true, false, false, true, false), Some(true));
        assert_eq!(tab_click(false, false, false, false, true), Some(false));
        assert_eq!(tab_click(false, false, false, false, false), None);
        assert_eq!(tab_click(true, true, false, false, false), None);
    }

    use super::*;

    const NONE: Mods = Mods {
        cmd: false,
        opt: false,
        ctrl: false,
        shift: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ..NONE
    };
    const OPT: Mods = Mods { opt: true, ..NONE };
    const CMD_OPT: Mods = Mods {
        cmd: true,
        opt: true,
        ..NONE
    };

    fn ctx(mods: Mods) -> ClickContext {
        ClickContext {
            mods,
            from_favourite: false,
            same_site: false,
            private: false,
        }
    }

    fn defaults() -> (Activation, Activation, Activation) {
        (
            Activation::parse("shift"),
            Activation::parse("alt"),
            Activation::parse("accel+alt"),
        )
    }

    #[test]
    fn parse_zen_methods() {
        assert_eq!(Activation::parse("shift"), Activation(Some(SHIFT)));
        assert_eq!(Activation::parse("alt"), Activation(Some(OPT)));
        assert_eq!(Activation::parse("accel+alt"), Activation(Some(CMD_OPT)));
        assert_eq!(
            Activation::parse("Ctrl+Shift"),
            Activation(Some(Mods {
                ctrl: true,
                shift: true,
                ..NONE
            }))
        );
        assert_eq!(Activation::parse("meta"), Activation::parse("accel"));
    }

    #[test]
    fn parse_none_and_garbage_never_match() {
        for s in ["none", "", "hyper", "shift+banana", "+"] {
            let a = Activation::parse(s);
            assert_eq!(a, Activation(None), "{s:?}");
            assert!(!a.matches(NONE) && !a.matches(SHIFT));
        }
    }

    #[test]
    fn exact_match_only() {
        let shift = Activation::parse("shift");
        assert!(!shift.matches(Mods { opt: true, ..SHIFT }));
        assert!(shift.matches(SHIFT));
    }

    #[test]
    fn defaults_route_shift_alt_cmd_opt() {
        let (p, s, l) = defaults();
        assert_eq!(
            route(&ctx(SHIFT), &p, &s, &l, true, true),
            ClickAction::Peek
        );
        assert_eq!(route(&ctx(OPT), &p, &s, &l, true, true), ClickAction::Split);
        assert_eq!(
            route(&ctx(CMD_OPT), &p, &s, &l, true, true),
            ClickAction::LittleWindow
        );
        assert_eq!(
            route(&ctx(CMD_OPT), &p, &s, &l, true, false),
            ClickAction::Default
        );
        assert_eq!(
            route(&ctx(Mods { opt: true, ..SHIFT }), &p, &s, &l, true, true),
            ClickAction::Default
        );
        assert_eq!(
            route(&ctx(NONE), &p, &s, &l, true, true),
            ClickAction::Default
        );
    }

    #[test]
    fn same_method_resolves_little_then_split_then_peek() {
        let a = Activation::parse("shift");
        assert_eq!(
            route(&ctx(SHIFT), &a, &a, &a, true, true),
            ClickAction::LittleWindow
        );
        assert_eq!(
            route(&ctx(SHIFT), &a, &a, &a, true, false),
            ClickAction::Split
        );
    }

    #[test]
    fn private_window_never_routes_to_little_window() {
        let (p, s, l) = defaults();
        let c = ClickContext {
            private: true,
            ..ctx(CMD_OPT)
        };
        assert_eq!(route(&c, &p, &s, &l, true, true), ClickAction::Default);
    }

    #[test]
    fn favourite_to_other_site_opens_peek() {
        let (p, s, l) = defaults();
        let c = ClickContext {
            from_favourite: true,
            ..ctx(NONE)
        };
        assert_eq!(route(&c, &p, &s, &l, true, false), ClickAction::Peek);
    }

    #[test]
    fn favourite_to_same_site_navigates() {
        let (p, s, l) = defaults();
        let c = ClickContext {
            from_favourite: true,
            same_site: true,
            ..ctx(NONE)
        };
        assert_eq!(route(&c, &p, &s, &l, true, false), ClickAction::Default);
        let a = Url::parse("https://mail.google.com/x").unwrap();
        let b = Url::parse("https://docs.google.com/y").unwrap();
        assert!(same_site(&a, &b));
        assert!(!same_site(&a, &Url::parse("https://example.com").unwrap()));
    }

    #[test]
    fn favourite_rule_off_navigates() {
        let (p, s, l) = defaults();
        let c = ClickContext {
            from_favourite: true,
            ..ctx(NONE)
        };
        assert_eq!(route(&c, &p, &s, &l, false, false), ClickAction::Default);
    }

    #[test]
    fn keys_register_with_zen_defaults() {
        let mut r = Registry::default();
        let (links, peek) = register(&mut r);
        assert_eq!(r.get(&links.peek), "shift");
        assert_eq!(r.get(&links.split), "alt");
        assert_eq!(r.get(&links.little_window), "accel+alt");
        assert_eq!(r.get(&peek.animation_ms), 400);
        assert!(r.get(&peek.context_search) && r.get(&peek.favourite_links));
        for q in ["Shift-click", "Option-click", "Cmd-Option-click"] {
            assert!(!r.search(q).is_empty(), "{q}");
        }
    }
}
