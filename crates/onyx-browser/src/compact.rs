//! Compact mode's reveal machine: when the hidden sidebar or toolbar slides in and out, from
//! pointer positions and deadlines. Zen's `ZenCompactMode.mjs` and `ZenMouseTracker`
//! (`IsPointerWithinBounds`: the zone past the window edge) plus Nook's in-window trigger strip
//! and keep-open hysteresis. Screen coordinates, y up as AppKit; times in milliseconds.

use onyx_core::split::Rect;
use onyx_settings::{Key, Registry};

pub struct CompactKeys {
    pub enabled: Key<bool>,
    pub hide_sidebar: Key<bool>,
    pub hide_toolbar: Key<bool>,
    pub flash: Key<bool>,
    pub flash_ms: Key<u64>,
    pub hide_after_hover_ms: Key<u64>,
    pub keep_hover_ms: Key<u64>,
    pub edge_h_px: Key<f64>,
    pub edge_v_px: Key<f64>,
    pub background_tab_toast: Key<bool>,
    pub show_on_hover: Key<bool>,
    pub animate: Key<bool>,
}

const KW: &[&str] = &["compact", "hide", "sidebar", "toolbar", "full screen"];

/// Zen 1.25b's `compact-mode.yaml`, except the flash, which technical-plan §2 turns on.
pub fn register(r: &mut Registry) -> CompactKeys {
    CompactKeys {
        enabled: r.register("compact.enabled", false, "Compact mode", KW),
        hide_sidebar: r.register("compact.hide_sidebar", true, "Hide sidebar", KW),
        hide_toolbar: r.register("compact.hide_toolbar", false, "Hide toolbar", KW),
        flash: r.register(
            "compact.flash",
            true,
            "Briefly show the sidebar when something changes",
            KW,
        ),
        flash_ms: r.register("compact.flash_ms", 800, "Compact mode flash (ms)", KW),
        hide_after_hover_ms: r.register(
            "compact.hide_after_hover_ms",
            1000,
            "Hide the toolbar after the pointer leaves (ms)",
            KW,
        ),
        keep_hover_ms: r.register(
            "compact.keep_hover_ms",
            150,
            "Hide the sidebar after the pointer leaves (ms)",
            KW,
        ),
        edge_h_px: r.register(
            "compact.edge_h_px",
            200.0,
            "Keep the sidebar open this far past the window edge (px)",
            KW,
        ),
        edge_v_px: r.register(
            "compact.edge_v_px",
            100.0,
            "Keep the toolbar open this far past the window edge (px)",
            KW,
        ),
        background_tab_toast: r.register(
            "compact.background_tab_toast",
            true,
            "Say when a tab opens in the background",
            KW,
        ),
        show_on_hover: r.register(
            "compact.show_on_hover",
            true,
            "Show the sidebar when the pointer reaches the edge",
            KW,
        ),
        animate: r.register("compact.animate", true, "Animate compact mode", KW),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub window: Rect,
    pub screen: Rect,
    /// The overlay's frame while shown.
    pub revealed: Option<Rect>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    pub menu: bool,
    pub editing: bool,
    pub dragging: bool,
    /// Shown with `ToggleSidebar`.
    pub pinned: bool,
}

impl Holds {
    fn any(&self) -> bool {
        self.menu || self.editing || self.dragging || self.pinned
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Pointer { x: f64, y: f64, t: f64 },
    Tick { t: f64 },
    Flash { t: f64 },
    Holds(Holds),
    AppActive(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// Show, or keep showing with a new tracking mode. `tracking_outside` asks for the local
    /// and global pointer monitors (the pointer is past the window edge).
    Show {
        tracking_outside: bool,
    },
    Hide,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RevealConfig {
    /// In-window trigger strip width (Nook: 6 pt).
    pub trigger: f64,
    /// Keep-open hysteresis past the revealed element inside the window (Nook: 52 pt).
    pub keep_inside: f64,
    /// Extra cross-axis room for the trigger (Nook: 24 pt).
    pub vertical_slack: f64,
    /// How far past the window edge the pointer may go (Zen).
    pub edge_offset: f64,
    pub keep_ms: f64,
    pub flash_ms: f64,
    pub hide_after_hover_ms: f64,
}

impl RevealConfig {
    pub fn sidebar(k: &CompactKeys, r: &Registry) -> RevealConfig {
        RevealConfig {
            trigger: 6.0,
            keep_inside: 52.0,
            vertical_slack: 24.0,
            edge_offset: r.get(&k.edge_h_px),
            keep_ms: r.get(&k.keep_hover_ms) as f64,
            flash_ms: r.get(&k.flash_ms) as f64,
            hide_after_hover_ms: r.get(&k.hide_after_hover_ms) as f64,
        }
    }

    pub fn toolbar(k: &CompactKeys, r: &Registry) -> RevealConfig {
        RevealConfig {
            edge_offset: r.get(&k.edge_v_px),
            keep_ms: r.get(&k.hide_after_hover_ms) as f64,
            ..RevealConfig::sidebar(k, r)
        }
    }
}

/// One hidden element (the sidebar or the toolbar).
pub struct Reveal {
    edge: Edge,
    cfg: RevealConfig,
    shown: bool,
    tracking_outside: bool,
    pointer: Option<(f64, f64)>,
    /// When the pointer left every keep zone.
    outside_since: Option<f64>,
    flash_until: Option<f64>,
    holds: Holds,
    last_t: f64,
}

/// A point in edge-local terms: `d` is the distance inward from the window edge (negative
/// past it), `c` the cross-axis coordinate.
struct Local {
    d: f64,
    c: f64,
}

impl Reveal {
    pub fn new(edge: Edge, cfg: RevealConfig) -> Reveal {
        Reveal {
            edge,
            cfg,
            shown: false,
            tracking_outside: false,
            pointer: None,
            outside_since: None,
            flash_until: None,
            holds: Holds::default(),
            last_t: 0.0,
        }
    }

    pub fn edge(&self) -> Edge {
        self.edge
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    fn local(&self, w: Rect, x: f64, y: f64) -> Local {
        match self.edge {
            Edge::Left => Local { d: x - w.x, c: y },
            Edge::Right => Local {
                d: w.x + w.w - x,
                c: y,
            },
            Edge::Top => Local {
                d: w.y + w.h - y,
                c: x,
            },
        }
    }

    /// The window's cross-axis range.
    fn cross(&self, w: Rect) -> (f64, f64) {
        match self.edge {
            Edge::Left | Edge::Right => (w.y, w.y + w.h),
            Edge::Top => (w.x, w.x + w.w),
        }
    }

    fn triggers(&self, x: f64, y: f64, g: &Geometry) -> bool {
        let p = self.local(g.window, x, y);
        let (c0, c1) = self.cross(g.window);
        let s = self.cfg.vertical_slack;
        if p.c < c0 - s || p.c > c1 + s {
            return false;
        }
        // The screen edge in the same local terms (≤ 0: the screen holds the window).
        let (w, sc) = (g.window, g.screen);
        let screen_edge = match self.edge {
            Edge::Left => sc.x - w.x,
            Edge::Right => w.x + w.w - (sc.x + sc.w),
            Edge::Top => w.y + w.h - (sc.y + sc.h),
        };
        let touches = screen_edge >= -self.cfg.trigger;
        (p.d >= 0.0 && p.d <= self.cfg.trigger)
            || (touches && p.d >= screen_edge && p.d <= screen_edge + self.cfg.trigger)
    }

    /// Whether the pointer keeps a shown element open, and whether it is past the window edge.
    fn keeps(&self, x: f64, y: f64, g: &Geometry) -> (bool, bool) {
        let p = self.local(g.window, x, y);
        let (c0, c1) = self.cross(g.window);
        if g.revealed.is_some_and(|r| r.contains(x, y)) || self.triggers(x, y, g) {
            return (true, !g.window.contains(x, y));
        }
        if g.window.contains(x, y) {
            let depth = g.revealed.map_or(self.cfg.trigger, |r| match self.edge {
                Edge::Left => r.x + r.w - g.window.x,
                Edge::Right => g.window.x + g.window.w - r.x,
                Edge::Top => g.window.y + g.window.h - r.y,
            });
            return (p.d <= depth + self.cfg.keep_inside, false);
        }
        // Zen's `IsPointerWithinBounds`: past the edge it left through, within the offset and
        // the window's other-axis range.
        let outside = p.d < 0.0 && p.d >= -self.cfg.edge_offset && p.c >= c0 && p.c <= c1;
        (outside, outside)
    }

    pub fn handle(&mut self, input: &Input, geo: &Geometry) -> Output {
        match *input {
            Input::Pointer { x, y, t } => {
                self.pointer = Some((x, y));
                self.eval(t, geo)
            }
            Input::Tick { t } => self.eval(t, geo),
            Input::Flash { t } => {
                self.flash_until = Some(t + self.cfg.flash_ms);
                self.last_t = t;
                if self.shown {
                    Output::Nothing
                } else {
                    self.shown = true;
                    self.outside_since = None;
                    self.tracking_outside = false;
                    Output::Show {
                        tracking_outside: false,
                    }
                }
            }
            Input::Holds(h) => {
                let was = self.holds;
                self.holds = h;
                if h.pinned && !self.shown {
                    self.shown = true;
                    self.outside_since = None;
                    return Output::Show {
                        tracking_outside: self.tracking_outside,
                    };
                }
                if was.any() && !h.any() {
                    // The keep timer restarts when a hold clears.
                    self.outside_since = None;
                    let kept = self.pointer.is_some_and(|(x, y)| self.keeps(x, y, geo).0);
                    if was.pinned && !kept && self.shown {
                        return self.hide();
                    }
                    return self.eval(self.last_t, geo);
                }
                Output::Nothing
            }
            Input::AppActive(_) => Output::Nothing,
        }
    }

    fn hide(&mut self) -> Output {
        self.shown = false;
        self.tracking_outside = false;
        self.outside_since = None;
        self.flash_until = None;
        Output::Hide
    }

    fn eval(&mut self, t: f64, g: &Geometry) -> Output {
        self.last_t = t;
        if !self.shown {
            return match self.pointer {
                Some((x, y)) if self.triggers(x, y, g) => {
                    self.shown = true;
                    self.outside_since = None;
                    self.tracking_outside = !g.window.contains(x, y);
                    Output::Show {
                        tracking_outside: self.tracking_outside,
                    }
                }
                _ => Output::Nothing,
            };
        }
        let (keep, outside) = self
            .pointer
            .map_or((false, false), |(x, y)| self.keeps(x, y, g));
        let held = self.holds.any();
        if let Some(f) = self.flash_until {
            if t < f {
                return Output::Nothing;
            }
            self.flash_until = None;
            if !keep && !held {
                return self.hide();
            }
        }
        if keep {
            self.outside_since = None;
            if outside != self.tracking_outside {
                self.tracking_outside = outside;
                return Output::Show {
                    tracking_outside: outside,
                };
            }
            return Output::Nothing;
        }
        if held {
            self.outside_since = None;
            return Output::Nothing;
        }
        let since = *self.outside_since.get_or_insert(t);
        if t - since >= self.cfg.keep_ms {
            self.hide()
        } else {
            Output::Nothing
        }
    }

    /// When the app should send the next `Tick`.
    pub fn deadline(&self) -> Option<f64> {
        if !self.shown {
            return None;
        }
        if let Some(f) = self.flash_until {
            return Some(f);
        }
        if self.holds.any() {
            return None;
        }
        self.outside_since.map(|s| s + self.cfg.keep_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> RevealConfig {
        let mut r = Registry::default();
        let k = register(&mut r);
        RevealConfig::sidebar(&k, &r)
    }

    /// A window at (100, 100) 1000×800 on a 1920×1080 screen; the sidebar overlay 240 wide.
    fn geo() -> Geometry {
        Geometry {
            window: Rect::new(100.0, 100.0, 1000.0, 800.0),
            screen: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            revealed: Some(Rect::new(100.0, 100.0, 240.0, 800.0)),
        }
    }

    fn at(r: &mut Reveal, x: f64, y: f64, t: f64) -> Output {
        r.handle(&Input::Pointer { x, y, t }, &geo())
    }

    fn tick(r: &mut Reveal, t: f64) -> Output {
        r.handle(&Input::Tick { t }, &geo())
    }

    const SHOW: Output = Output::Show {
        tracking_outside: false,
    };

    fn shown() -> Reveal {
        let mut r = Reveal::new(Edge::Left, cfg());
        assert_eq!(at(&mut r, 103.0, 500.0, 0.0), SHOW);
        r
    }

    #[test]
    fn strip_inside_left_edge_reveals() {
        shown();
        // The slack above the window counts for the trigger (past the window: tracked outside).
        let mut r = Reveal::new(Edge::Left, cfg());
        assert_eq!(
            at(&mut r, 102.0, 910.0, 0.0),
            Output::Show {
                tracking_outside: true
            }
        );
    }

    #[test]
    fn pointer_in_middle_does_nothing() {
        let mut r = Reveal::new(Edge::Left, cfg());
        assert_eq!(at(&mut r, 600.0, 500.0, 0.0), Output::Nothing);
        assert_eq!(at(&mut r, 107.0, 500.0, 1.0), Output::Nothing);
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn screen_edge_reveals_when_window_touches_it() {
        let g = Geometry {
            window: Rect::new(2.0, 100.0, 1000.0, 800.0),
            ..geo()
        };
        let mut r = Reveal::new(Edge::Left, cfg());
        assert_eq!(
            r.handle(
                &Input::Pointer {
                    x: 0.0,
                    y: 500.0,
                    t: 0.0
                },
                &g
            ),
            Output::Show {
                tracking_outside: true
            }
        );
        // A window away from the screen edge: the screen edge does nothing.
        let mut r = Reveal::new(Edge::Left, cfg());
        assert_eq!(at(&mut r, 0.0, 500.0, 0.0), Output::Nothing);
    }

    #[test]
    fn leaving_sidebar_hides_after_keep_ms() {
        let mut r = shown();
        assert_eq!(at(&mut r, 800.0, 500.0, 1000.0), Output::Nothing);
        assert_eq!(r.deadline(), Some(1150.0));
        assert_eq!(tick(&mut r, 1149.0), Output::Nothing);
        assert_eq!(tick(&mut r, 1150.0), Output::Hide);
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn hysteresis_keeps_within_52pt() {
        let mut r = shown();
        // The overlay's right edge is at 340: 340 + 52 = 392.
        assert_eq!(at(&mut r, 391.0, 500.0, 10.0), Output::Nothing);
        assert_eq!(tick(&mut r, 500.0), Output::Nothing);
        assert!(r.is_shown());
        at(&mut r, 393.0, 500.0, 600.0);
        assert_eq!(tick(&mut r, 750.0), Output::Hide);
    }

    #[test]
    fn outside_edge_within_200px_keeps_and_beyond_hides() {
        let mut r = shown();
        assert_eq!(
            at(&mut r, 100.0 - 199.0, 500.0, 10.0),
            Output::Show {
                tracking_outside: true
            }
        );
        assert_eq!(tick(&mut r, 1000.0), Output::Nothing);
        assert_eq!(at(&mut r, 100.0 - 201.0, 500.0, 1010.0), Output::Nothing);
        assert_eq!(tick(&mut r, 1160.0), Output::Hide);
    }

    #[test]
    fn outside_past_vertical_range_hides() {
        let mut r = shown();
        at(&mut r, 50.0, 950.0, 10.0);
        assert_eq!(tick(&mut r, 160.0), Output::Hide);
    }

    #[test]
    fn return_from_outside_does_not_flicker() {
        let mut r = shown();
        let outs = [
            at(&mut r, -50.0, 500.0, 10.0),
            tick(&mut r, 300.0),
            at(&mut r, 150.0, 500.0, 310.0),
            tick(&mut r, 600.0),
        ];
        assert!(!outs.contains(&Output::Hide), "{outs:?}");
        assert_eq!(outs[2], SHOW, "back inside: monitors can go");
        assert!(r.is_shown());
    }

    #[test]
    fn menu_or_edit_or_drag_holds_open() {
        for h in [
            Holds {
                menu: true,
                ..Holds::default()
            },
            Holds {
                editing: true,
                ..Holds::default()
            },
            Holds {
                dragging: true,
                ..Holds::default()
            },
        ] {
            let mut r = shown();
            r.handle(&Input::Holds(h), &geo());
            at(&mut r, 800.0, 500.0, 10.0);
            assert_eq!(tick(&mut r, 5000.0), Output::Nothing);
            assert_eq!(r.deadline(), None);
        }
    }

    #[test]
    fn hold_release_restarts_timer() {
        let mut r = shown();
        let menu = Holds {
            menu: true,
            ..Holds::default()
        };
        r.handle(&Input::Holds(menu), &geo());
        at(&mut r, 800.0, 500.0, 10.0);
        tick(&mut r, 500.0);
        assert_eq!(
            r.handle(&Input::Holds(Holds::default()), &geo()),
            Output::Nothing
        );
        assert_eq!(r.deadline(), Some(650.0));
        assert_eq!(tick(&mut r, 649.0), Output::Nothing);
        assert_eq!(tick(&mut r, 650.0), Output::Hide);
    }

    #[test]
    fn pinning_shows_and_unpinning_hides() {
        let mut r = Reveal::new(Edge::Left, cfg());
        at(&mut r, 800.0, 500.0, 0.0);
        let pinned = Holds {
            pinned: true,
            ..Holds::default()
        };
        assert_eq!(r.handle(&Input::Holds(pinned), &geo()), SHOW);
        assert_eq!(tick(&mut r, 9000.0), Output::Nothing);
        assert_eq!(
            r.handle(&Input::Holds(Holds::default()), &geo()),
            Output::Hide
        );
    }

    #[test]
    fn flash_shows_for_800ms_then_hides() {
        let mut r = Reveal::new(Edge::Left, cfg());
        at(&mut r, 800.0, 500.0, 0.0);
        assert_eq!(r.handle(&Input::Flash { t: 100.0 }, &geo()), SHOW);
        assert_eq!(r.deadline(), Some(900.0));
        assert_eq!(tick(&mut r, 899.0), Output::Nothing);
        assert_eq!(tick(&mut r, 900.0), Output::Hide);
    }

    #[test]
    fn flash_while_hovered_stays() {
        let mut r = Reveal::new(Edge::Left, cfg());
        r.handle(&Input::Flash { t: 0.0 }, &geo());
        at(&mut r, 200.0, 500.0, 100.0);
        assert_eq!(tick(&mut r, 800.0), Output::Nothing);
        assert!(r.is_shown());
    }

    #[test]
    fn toolbar_uses_top_edge_and_1000ms() {
        let mut reg = Registry::default();
        let k = register(&mut reg);
        let c = RevealConfig::toolbar(&k, &reg);
        assert_eq!(c.keep_ms, 1000.0);
        assert_eq!(c.edge_offset, 100.0);
        let g = Geometry {
            revealed: Some(Rect::new(100.0, 860.0, 1000.0, 40.0)),
            ..geo()
        };
        let mut r = Reveal::new(Edge::Top, c);
        // The window's top edge is y = 900.
        assert_eq!(
            r.handle(
                &Input::Pointer {
                    x: 500.0,
                    y: 897.0,
                    t: 0.0
                },
                &g
            ),
            SHOW
        );
        // 99 px above the window keeps it; 101 hides after 1000 ms.
        assert_eq!(
            r.handle(
                &Input::Pointer {
                    x: 500.0,
                    y: 999.0,
                    t: 10.0
                },
                &g
            ),
            Output::Show {
                tracking_outside: true
            }
        );
        r.handle(
            &Input::Pointer {
                x: 500.0,
                y: 1001.0,
                t: 20.0,
            },
            &g,
        );
        assert_eq!(r.handle(&Input::Tick { t: 1019.0 }, &g), Output::Nothing);
        assert_eq!(r.handle(&Input::Tick { t: 1020.0 }, &g), Output::Hide);
    }

    #[test]
    fn right_edge_mirrors_left() {
        let g = Geometry {
            revealed: Some(Rect::new(860.0, 100.0, 240.0, 800.0)),
            ..geo()
        };
        let mut r = Reveal::new(Edge::Right, cfg());
        assert_eq!(
            r.handle(
                &Input::Pointer {
                    x: 1097.0,
                    y: 500.0,
                    t: 0.0
                },
                &g
            ),
            SHOW
        );
        assert_eq!(
            r.handle(
                &Input::Pointer {
                    x: 1250.0,
                    y: 500.0,
                    t: 1.0
                },
                &g
            ),
            Output::Show {
                tracking_outside: true
            }
        );
    }

    #[test]
    fn keys_register_with_spec_defaults() {
        let mut r = Registry::default();
        let k = register(&mut r);
        assert!(!r.get(&k.enabled));
        assert!(r.get(&k.hide_sidebar) && !r.get(&k.hide_toolbar));
        assert!(r.get(&k.flash));
        assert_eq!(r.get(&k.flash_ms), 800);
        assert_eq!(r.get(&k.hide_after_hover_ms), 1000);
        assert_eq!(r.get(&k.keep_hover_ms), 150);
        assert_eq!(r.get(&k.edge_h_px), 200.0);
        assert_eq!(r.get(&k.edge_v_px), 100.0);
        assert!(r.get(&k.background_tab_toast) && r.get(&k.show_on_hover) && r.get(&k.animate));
    }
}
