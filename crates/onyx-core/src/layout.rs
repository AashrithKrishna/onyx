//! The three toolbar layouts (Zen's), sidebar side and width, as a pure plan the window applies.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutMode {
    /// Sidebar plus a top toolbar with the address field.
    SidebarToolbar,
    /// Zen's single toolbar: the address field sits in the sidebar (Onyx's look).
    #[default]
    OnlySidebar,
    /// The sidebar starts hidden; compact mode reveals it.
    CollapsedSidebar,
}

impl LayoutMode {
    pub fn from_setting(s: &str) -> Self {
        match s {
            "only_sidebar" => Self::OnlySidebar,
            "collapsed_sidebar" => Self::CollapsedSidebar,
            "sidebar_toolbar" => Self::SidebarToolbar,
            _ => Self::default(),
        }
    }

    pub fn as_setting(&self) -> &'static str {
        match self {
            Self::SidebarToolbar => "sidebar_toolbar",
            Self::OnlySidebar => "only_sidebar",
            Self::CollapsedSidebar => "collapsed_sidebar",
        }
    }
}

/// Where the tabs are listed (`layout.tabs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabLayout {
    /// Today's layout: the sidebar lists the tabs.
    #[default]
    Vertical,
    /// A tab strip along the top of the window; the sidebar starts hidden.
    Horizontal,
    /// The strip on top and the sidebar beside it, without the loose tab list.
    Both,
}

impl TabLayout {
    pub const ALL: [Self; 3] = [Self::Vertical, Self::Horizontal, Self::Both];

    pub fn from_setting(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|t| t.as_setting() == s)
            .unwrap_or_default()
    }

    pub fn as_setting(&self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
            Self::Both => "both",
        }
    }

    /// The name on the picker's cards and menu.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Vertical => "Vertical sidebar",
            Self::Horizontal => "Horizontal tabs",
            Self::Both => "Both",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowControls {
    #[default]
    Standard,
    Mono,
    Hidden,
}

impl WindowControls {
    pub fn from_setting(s: &str) -> Self {
        match s {
            "mono" => Self::Mono,
            "hidden" => Self::Hidden,
            _ => Self::Standard,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

pub const SIDEBAR_MIN: f64 = 180.0;
pub const SIDEBAR_MAX: f64 = 500.0;
/// The icons-only sidebar beside the tab strip (the "both" layout).
pub const SIDEBAR_SLIM: f64 = 72.0;
/// The width of a sidebar nobody has resized (Zen's; the registry default too). Wide enough for
/// the bottom row of two spaces.
pub const SIDEBAR_DEFAULT: f64 = 260.0;

/// 180 to 500; NaN is the default.
pub fn clamp_width(w: f64) -> f64 {
    if w.is_nan() {
        SIDEBAR_DEFAULT
    } else {
        w.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayoutSettings {
    pub mode: LayoutMode,
    pub tabs: TabLayout,
    pub sidebar_right: bool,
    pub sidebar_width: f64,
    pub window_controls: WindowControls,
    pub drag_from_content: bool,
    pub drag_percent: f64,
    pub hide_content_border: bool,
}

impl Default for LayoutSettings {
    fn default() -> Self {
        Self {
            mode: LayoutMode::default(),
            tabs: TabLayout::Vertical,
            sidebar_right: false,
            sidebar_width: SIDEBAR_DEFAULT,
            window_controls: WindowControls::Mono,
            drag_from_content: true,
            drag_percent: 5.0,
            hide_content_border: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayoutPlan {
    pub sidebar_visible: bool,
    /// The address field sits in the sidebar header.
    pub toolbar_in_sidebar: bool,
    pub top_toolbar: bool,
    /// A tab strip runs across the top of the window.
    pub tabs_on_top: bool,
    /// The sidebar lists the loose tabs (not when the strip does).
    pub sidebar_lists_tabs: bool,
    pub sidebar_edge: Edge,
    pub sidebar_width: f64,
}

/// What the window should look like. `compact_hidden` is compact mode hiding the sidebar.
pub fn plan(s: &LayoutSettings, compact_hidden: bool) -> LayoutPlan {
    let mut p = LayoutPlan {
        sidebar_visible: !compact_hidden && s.mode != LayoutMode::CollapsedSidebar,
        toolbar_in_sidebar: s.mode == LayoutMode::OnlySidebar,
        top_toolbar: s.mode != LayoutMode::OnlySidebar,
        tabs_on_top: false,
        sidebar_lists_tabs: s.tabs != TabLayout::Both,
        sidebar_edge: if s.sidebar_right {
            Edge::Right
        } else {
            Edge::Left
        },
        sidebar_width: clamp_width(s.sidebar_width),
    };
    if s.tabs != TabLayout::Vertical {
        p.tabs_on_top = true;
        p.top_toolbar = true;
        p.toolbar_in_sidebar = false;
        // Horizontal tabs start with the sidebar hidden; "both" keeps it.
        p.sidebar_visible &= s.tabs == TabLayout::Both;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(mode: LayoutMode) -> LayoutSettings {
        LayoutSettings {
            mode,
            ..Default::default()
        }
    }

    #[test]
    fn only_sidebar_moves_address_into_sidebar() {
        let p = plan(&with(LayoutMode::OnlySidebar), false);
        assert!(p.toolbar_in_sidebar && !p.top_toolbar && p.sidebar_visible);
    }

    #[test]
    fn sidebar_toolbar_has_top_toolbar_and_sidebar() {
        let p = plan(&with(LayoutMode::SidebarToolbar), false);
        assert!(!p.toolbar_in_sidebar && p.top_toolbar && p.sidebar_visible);
    }

    #[test]
    fn collapsed_starts_hidden() {
        let p = plan(&with(LayoutMode::CollapsedSidebar), false);
        assert!(!p.sidebar_visible && p.top_toolbar);
    }

    fn tabs(t: TabLayout) -> LayoutPlan {
        plan(
            &LayoutSettings {
                tabs: t,
                ..with(LayoutMode::OnlySidebar)
            },
            false,
        )
    }

    /// Horizontal tabs: the strip and a top toolbar with the address, no sidebar.
    #[test]
    fn horizontal_tabs_hide_the_sidebar_and_take_the_toolbar() {
        let p = tabs(TabLayout::Horizontal);
        assert!(p.tabs_on_top && p.top_toolbar && !p.toolbar_in_sidebar && !p.sidebar_visible);
    }

    /// Both: the strip and the sidebar, which no longer lists the loose tabs.
    #[test]
    fn both_keeps_the_sidebar_but_not_its_tab_list() {
        let p = tabs(TabLayout::Both);
        assert!(p.tabs_on_top && p.top_toolbar && p.sidebar_visible && !p.sidebar_lists_tabs);
        let v = tabs(TabLayout::Vertical);
        assert!(!v.tabs_on_top && v.sidebar_visible && v.sidebar_lists_tabs);
    }

    #[test]
    fn tab_layout_round_trips_and_falls_back_to_vertical() {
        for t in TabLayout::ALL {
            assert_eq!(TabLayout::from_setting(t.as_setting()), t);
        }
        assert_eq!(TabLayout::from_setting("zzz"), TabLayout::Vertical);
    }

    #[test]
    fn compact_hidden_wins_over_mode() {
        assert!(!plan(&with(LayoutMode::SidebarToolbar), true).sidebar_visible);
    }

    #[test]
    fn width_clamps_180_to_500() {
        let w = |x| {
            plan(
                &LayoutSettings {
                    sidebar_width: x,
                    ..Default::default()
                },
                false,
            )
            .sidebar_width
        };
        assert_eq!(w(10.0), 180.0);
        assert_eq!(w(900.0), 500.0);
        assert_eq!(w(f64::NAN), SIDEBAR_DEFAULT);
        assert_eq!(
            plan(
                &LayoutSettings {
                    sidebar_right: true,
                    ..Default::default()
                },
                false
            )
            .sidebar_edge,
            Edge::Right
        );
    }

    #[test]
    fn unknown_mode_falls_back_to_only_sidebar() {
        assert_eq!(LayoutMode::from_setting("zzz"), LayoutMode::OnlySidebar);
        assert_eq!(
            WindowControls::from_setting("zzz"),
            WindowControls::Standard
        );
        for m in [
            LayoutMode::SidebarToolbar,
            LayoutMode::OnlySidebar,
            LayoutMode::CollapsedSidebar,
        ] {
            assert_eq!(LayoutMode::from_setting(m.as_setting()), m);
        }
    }
}
