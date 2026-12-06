//! Font choices: the interface roles, the size scale, website fonts and the bundled families.

/// A font setting, saved as a plain string: `"system"`, `"inherit"` or a family name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FontChoice {
    #[default]
    System,
    /// Same as the interface font.
    Inherit,
    Family(String),
}

/// The longest family name kept from a settings or `.theme` file.
pub const MAX_NAME: usize = 64;

impl FontChoice {
    /// Trims, drops control characters and caps at 64 characters. Empty is `System`.
    pub fn parse(s: &str) -> Self {
        let clean: String = s
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(MAX_NAME)
            .collect();
        match clean.as_str() {
            "" | "system" => FontChoice::System,
            "inherit" => FontChoice::Inherit,
            _ => FontChoice::Family(clean),
        }
    }

    pub fn as_setting(&self) -> String {
        match self {
            FontChoice::System => "system".into(),
            FontChoice::Inherit => "inherit".into(),
            FontChoice::Family(f) => f.clone(),
        }
    }

    pub fn family(&self) -> Option<&str> {
        match self {
            FontChoice::Family(f) => Some(f),
            _ => None,
        }
    }
}

/// The fonts websites get when they do not set their own.
#[derive(Debug, Clone, PartialEq)]
pub struct WebFontSettings {
    pub standard: FontChoice,
    pub serif: FontChoice,
    pub sans: FontChoice,
    pub fixed: FontChoice,
    pub minimum_size: u32,
    pub default_size: u32,
    pub fixed_size: u32,
}

impl Default for WebFontSettings {
    fn default() -> Self {
        Self {
            standard: FontChoice::System,
            serif: FontChoice::System,
            sans: FontChoice::System,
            fixed: FontChoice::System,
            minimum_size: 0,
            default_size: 16,
            fixed_size: 13,
        }
    }
}

/// Sizes into their ranges: minimum 0 to 24, the others 9 to 32.
pub fn clamp_web(w: &WebFontSettings) -> WebFontSettings {
    WebFontSettings {
        minimum_size: w.minimum_size.min(24),
        default_size: w.default_size.clamp(9, 32),
        fixed_size: w.fixed_size.clamp(9, 32),
        ..w.clone()
    }
}

/// Where a piece of interface text sits, so each can have its own family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Ui,
    TabTitle,
    UrlBar,
    Heading,
}

/// The interface type scale: the only sizes native UI text uses, in points before the user's
/// `fonts.scale` is applied. Pick one by what the text is, never by a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    /// Badges and counters.
    Micro,
    /// Secondary notes, details and hints.
    Caption,
    /// Small labels, section headers.
    Label,
    /// Rows, fields, buttons, address bar, body text.
    Body,
    /// Panel headings, command bar rows.
    Title,
    /// Page headings, the command bar field.
    Heading,
    /// Settings page titles.
    Display,
}

impl Text {
    pub const ALL: [Text; 7] = [
        Text::Micro,
        Text::Caption,
        Text::Label,
        Text::Body,
        Text::Title,
        Text::Heading,
        Text::Display,
    ];

    pub const fn points(self) -> f64 {
        match self {
            Text::Micro => 10.0,
            Text::Caption => 11.0,
            Text::Label => 12.0,
            Text::Body => 13.0,
            Text::Title => 15.0,
            Text::Heading => 20.0,
            Text::Display => 26.0,
        }
    }

    /// The scale entry whose size is nearest `points`.
    pub fn nearest(points: f64) -> Text {
        Text::ALL
            .into_iter()
            .min_by(|a, b| {
                (a.points() - points)
                    .abs()
                    .total_cmp(&(b.points() - points).abs())
            })
            .unwrap_or(Text::Body)
    }
}

/// The weights native UI text uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

impl Weight {
    /// `NSFontManager`'s 0 to 15 scale (5 regular, 9 bold).
    pub const fn manager_weight(self) -> isize {
        match self {
            Weight::Regular => 5,
            Weight::Medium => 6,
            Weight::Semibold => 8,
            Weight::Bold => 9,
        }
    }

    /// The weight nearest an `NSFontManager` weight.
    pub fn from_manager(w: isize) -> Weight {
        match w {
            ..=5 => Weight::Regular,
            6..=7 => Weight::Medium,
            8 => Weight::Semibold,
            _ => Weight::Bold,
        }
    }
}

pub const SCALE_MIN: f32 = 0.8;
pub const SCALE_MAX: f32 = 1.4;

/// Clamps to 0.8 to 1.4; NaN is 1.0.
pub fn clamp_scale(s: f32) -> f32 {
    if s.is_nan() {
        1.0
    } else {
        s.clamp(SCALE_MIN, SCALE_MAX)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontSettings {
    pub ui: FontChoice,
    pub tab_titles: FontChoice,
    pub url_bar: FontChoice,
    pub headings: FontChoice,
    pub scale: f32,
    pub web: WebFontSettings,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            ui: FontChoice::System,
            tab_titles: FontChoice::Inherit,
            url_bar: FontChoice::Inherit,
            headings: FontChoice::Inherit,
            scale: 1.0,
            web: WebFontSettings::default(),
        }
    }
}

impl FontSettings {
    /// The role's choice, with `Inherit` resolved to the interface font.
    pub fn choice(&self, role: Role) -> &FontChoice {
        let c = match role {
            Role::Ui => &self.ui,
            Role::TabTitle => &self.tab_titles,
            Role::UrlBar => &self.url_bar,
            Role::Heading => &self.headings,
        };
        match c {
            FontChoice::Inherit if self.ui == FontChoice::Inherit => &FontChoice::System,
            FontChoice::Inherit => &self.ui,
            c => c,
        }
    }

    pub fn scaled(&self, points: f64) -> f64 {
        points * f64::from(clamp_scale(self.scale))
    }

    /// The bundled families any role or website font uses, each once.
    pub fn families_in_use(&self) -> Vec<&'static BundledFont> {
        let mut out: Vec<&'static BundledFont> = Vec::new();
        let roles = [Role::Ui, Role::TabTitle, Role::UrlBar, Role::Heading].map(|r| self.choice(r));
        let web = [
            &self.web.standard,
            &self.web.serif,
            &self.web.sans,
            &self.web.fixed,
        ];
        for c in roles.into_iter().chain(web) {
            if let Some(b) = c.family().and_then(bundled)
                && !out.iter().any(|o| o.slug == b.slug)
            {
                out.push(b);
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sans,
    Serif,
    Mono,
}

/// A family shipped in `Contents/Resources/Fonts/<slug>/`, OFL 1.1.
#[derive(Debug, PartialEq, Eq)]
pub struct BundledFont {
    pub slug: &'static str,
    pub family: &'static str,
    pub kind: Kind,
    /// Paths relative to `Fonts/<slug>/`.
    pub files: &'static [&'static str],
}

const fn font(
    slug: &'static str,
    family: &'static str,
    kind: Kind,
    files: &'static [&'static str],
) -> BundledFont {
    BundledFont {
        slug,
        family,
        kind,
        files,
    }
}

pub static BUNDLED: &[BundledFont] = &[
    font("inter", "Inter", Kind::Sans, &["Inter[opsz,wght].ttf"]),
    font("geist", "Geist", Kind::Sans, &["Geist[wght].ttf"]),
    font(
        "ibm-plex-sans",
        "IBM Plex Sans",
        Kind::Sans,
        &["IBMPlexSans[wdth,wght].ttf"],
    ),
    font("manrope", "Manrope", Kind::Sans, &["Manrope[wght].ttf"]),
    font("figtree", "Figtree", Kind::Sans, &["Figtree[wght].ttf"]),
    font(
        "atkinson-hyperlegible-next",
        "Atkinson Hyperlegible Next",
        Kind::Sans,
        &["AtkinsonHyperlegibleNext[wght].ttf"],
    ),
    font(
        "literata",
        "Literata",
        Kind::Serif,
        &["Literata[opsz,wght].ttf"],
    ),
    font(
        "source-serif-4",
        "Source Serif 4",
        Kind::Serif,
        &["SourceSerif4[opsz,wght].ttf"],
    ),
    font(
        "jetbrains-mono",
        "JetBrains Mono",
        Kind::Mono,
        &["JetBrainsMono[wght].ttf"],
    ),
    font(
        "ibm-plex-mono",
        "IBM Plex Mono",
        Kind::Mono,
        &["IBMPlexMono-Regular.ttf", "IBMPlexMono-Bold.ttf"],
    ),
];

/// The bundled family named `family`, ignoring case.
pub fn bundled(family: &str) -> Option<&'static BundledFont> {
    BUNDLED
        .iter()
        .find(|b| b.family.eq_ignore_ascii_case(family))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_round_trips_as_plain_string() {
        for s in ["Inter", "system", "inherit"] {
            assert_eq!(FontChoice::parse(s).as_setting(), s);
        }
        assert_eq!(
            FontChoice::parse("Inter"),
            FontChoice::Family("Inter".into())
        );
    }

    #[test]
    fn parse_trims_caps_and_strips_control_chars() {
        let long = "x".repeat(10_000);
        assert_eq!(FontChoice::parse(&long).as_setting().chars().count(), 64);
        assert_eq!(
            FontChoice::parse("In\u{0}ter"),
            FontChoice::Family("Inter".into())
        );
        assert_eq!(
            FontChoice::parse("  Inter \n"),
            FontChoice::Family("Inter".into())
        );
    }

    #[test]
    fn empty_is_system() {
        assert_eq!(FontChoice::parse(""), FontChoice::System);
        assert_eq!(FontChoice::parse(" \u{7} "), FontChoice::System);
    }

    #[test]
    fn inherit_resolves_to_ui_for_every_role() {
        let s = FontSettings {
            ui: FontChoice::Family("Inter".into()),
            ..Default::default()
        };
        for r in [Role::Ui, Role::TabTitle, Role::UrlBar, Role::Heading] {
            assert_eq!(s.choice(r), &FontChoice::Family("Inter".into()));
        }
        let sys = FontSettings::default();
        assert_eq!(sys.choice(Role::Heading), &FontChoice::System);
        let odd = FontSettings {
            ui: FontChoice::Inherit,
            ..Default::default()
        };
        assert_eq!(odd.choice(Role::Ui), &FontChoice::System);
    }

    #[test]
    fn unknown_family_falls_back() {
        assert!(bundled("Nope").is_none());
        assert_eq!(FontChoice::parse("Nope").as_setting(), "Nope");
        assert!(bundled("inter").is_some());
    }

    #[test]
    fn type_scale_is_ordered_and_nearest_snaps_to_an_entry() {
        let sizes: Vec<f64> = Text::ALL.iter().map(|t| t.points()).collect();
        assert!(sizes.windows(2).all(|w| w[0] < w[1]), "{sizes:?}");
        assert_eq!(Text::nearest(12.5), Text::Label);
        assert_eq!(Text::nearest(13.0), Text::Body);
        assert_eq!(Text::nearest(19.0), Text::Heading);
        for t in Text::ALL {
            assert_eq!(Text::nearest(t.points()), t);
        }
        assert_eq!(
            Weight::from_manager(Weight::Semibold.manager_weight()),
            Weight::Semibold
        );
        assert_eq!(Weight::from_manager(4), Weight::Regular);
        assert_eq!(Weight::from_manager(12), Weight::Bold);
    }

    #[test]
    fn scale_clamps() {
        assert_eq!(clamp_scale(0.1), 0.8);
        assert_eq!(clamp_scale(9.0), 1.4);
        assert_eq!(clamp_scale(f32::NAN), 1.0);
        let s = FontSettings {
            scale: 2.0,
            ..Default::default()
        };
        assert!((s.scaled(10.0) - 14.0).abs() < 1e-5);
    }

    #[test]
    fn families_in_use_lists_only_bundled_and_dedupes() {
        let mut s = FontSettings {
            ui: FontChoice::Family("Inter".into()),
            url_bar: FontChoice::Family("Inter".into()),
            headings: FontChoice::Family("Helvetica".into()),
            ..Default::default()
        };
        s.web.serif = FontChoice::Family("Literata".into());
        let slugs: Vec<_> = s.families_in_use().iter().map(|b| b.slug).collect();
        assert_eq!(slugs, ["inter", "literata"]);
    }

    #[test]
    fn bundled_catalogue_has_ten_ofl_families_with_files() {
        assert_eq!(BUNDLED.len(), 10);
        let mut slugs: Vec<_> = BUNDLED.iter().map(|b| b.slug).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), 10);
        assert!(BUNDLED.iter().all(|b| !b.files.is_empty()));
        assert!(BUNDLED.iter().filter(|b| b.kind == Kind::Mono).count() >= 2);
        assert!(BUNDLED.iter().filter(|b| b.kind == Kind::Serif).count() >= 2);
    }

    #[test]
    fn web_sizes_clamp() {
        let w = WebFontSettings {
            minimum_size: 99,
            default_size: 1,
            fixed_size: 100,
            ..Default::default()
        };
        let c = clamp_web(&w);
        assert_eq!((c.minimum_size, c.default_size, c.fixed_size), (24, 9, 32));
    }

    #[test]
    fn defaults_are_system_and_one_point_zero() {
        let s = FontSettings::default();
        assert_eq!(s.ui, FontChoice::System);
        assert_eq!(s.tab_titles, FontChoice::Inherit);
        assert_eq!(s.scale, 1.0);
        assert_eq!(
            (s.web.minimum_size, s.web.default_size, s.web.fixed_size),
            (0, 16, 13)
        );
    }
}
