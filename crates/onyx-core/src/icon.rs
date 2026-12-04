//! Space and profile icons. The wire value stays Nook's `SpaceRecord.icon` string: `""` (the
//! dot), an SF Symbol name, one emoji, or `image:<UUID>` for a picture in `Onyx/Icons/`. The
//! colour is the space's `accent_hex`.

use uuid::Uuid;

use crate::model::SpaceRecord;

/// Nook's placeholder icons from before its picker existed; all draw as the dot (`isDot`).
const DOT_NAMES: [&str; 3] = ["square.grid.2x2", "house", "person.fill"];
const IMAGE_PREFIX: &str = "image:";
/// Nook's fallback space colour.
pub const DEFAULT_HEX: &str = "#7C7C7C";
/// Nook's default profile icon (`ProfileEntity.swift`).
pub const PROFILE_SYMBOL: &str = "person.crop.circle";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Dot,
    Symbol(String),
    Emoji(String),
    Image(Uuid),
}

impl Glyph {
    pub fn parse(s: &str) -> Glyph {
        if s.is_empty() || DOT_NAMES.contains(&s) {
            return Glyph::Dot;
        }
        if let Some(id) = s
            .strip_prefix(IMAGE_PREFIX)
            .and_then(|r| Uuid::parse_str(r).ok())
        {
            return Glyph::Image(id);
        }
        if is_emoji(s) {
            return Glyph::Emoji(s.to_owned());
        }
        Glyph::Symbol(s.to_owned())
    }

    pub fn to_wire(&self) -> String {
        match self {
            Glyph::Dot => String::new(),
            Glyph::Symbol(s) | Glyph::Emoji(s) => s.clone(),
            Glyph::Image(id) => format!(
                "{IMAGE_PREFIX}{}",
                id.as_hyphenated().encode_upper(&mut Uuid::encode_buffer())
            ),
        }
    }
}

/// Nook's `isEmoji`: any scalar above U+007F with the Unicode `Emoji` property.
///
/// shortcut: the `Emoji` property is approximated by the blocks that hold emoji (std has no
/// Unicode property tables and the plan allows no new crate); upgrade to a property table if a
/// non-emoji symbol in those blocks is ever mistaken for an emoji.
pub fn is_emoji(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(u32::from(c),
            0xA9 | 0xAE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21AA
            | 0x231A..=0x23FF | 0x24C2 | 0x25AA..=0x25FE | 0x2600..=0x27BF | 0x2934..=0x2935
            | 0x2B05..=0x2B55 | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x1F000..=0x1FAFF)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    /// Accepts `#RRGGBB` or `RRGGBB`, any case.
    pub fn from_hex(s: &str) -> Option<Rgb> {
        let hex = s.strip_prefix('#').unwrap_or(s);
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(Rgb {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
        })
    }

    /// `#RRGGBB`, uppercase.
    pub fn to_hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Icon {
    pub glyph: Glyph,
    pub colour: Rgb,
}

/// A space's accent, or Nook's grey when it doesn't parse.
pub(crate) fn colour_of(space: &SpaceRecord) -> Rgb {
    Rgb::from_hex(&space.accent_hex)
        .or_else(|| Rgb::from_hex(DEFAULT_HEX))
        .expect("default hex parses")
}

impl SpaceRecord {
    pub fn icon_value(&self) -> Icon {
        Icon {
            glyph: Glyph::parse(&self.icon),
            colour: colour_of(self),
        }
    }
}

/// Every symbol whose name holds each whitespace-separated word of `query` (`.` reads as a
/// space, case-insensitive). An empty query returns the whole catalogue.
pub fn search_symbols(query: &str) -> Vec<&'static str> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    SYMBOLS
        .iter()
        .copied()
        .filter(|name| {
            let spaced = name.replace('.', " ");
            words.iter().all(|w| spaced.contains(w.as_str()))
        })
        .collect()
}

/// Nook's icon catalogue (`SpaceIconCatalog.symbolNames`), in order.
#[rustfmt::skip]
pub const SYMBOLS: &[&str] = &[
    "house.fill", "square.grid.3x3", "briefcase", "building.2", "desktopcomputer", "laptopcomputer", "keyboard", "printer",
    "folder", "doc.text", "tray.full", "calendar", "clock", "alarm", "list.bullet", "checklist",
    "graduationcap", "book", "books.vertical", "pencil", "highlighter", "backpack", "studentdesk", "atom",
    "airplane", "car", "bus", "tram", "bicycle", "figure.walk", "map", "location",
    "globe", "suitcase", "tent", "binoculars", "sailboat", "fuelpump", "mountain.2", "beach.umbrella",
    "dollarsign.circle", "creditcard", "banknote", "chart.line.uptrend.xyaxis", "chart.pie", "cart", "bag", "gift",
    "curlybraces", "chevron.left.forwardslash.chevron.right", "terminal", "hammer", "wrench.and.screwdriver", "gearshape", "cpu", "memorychip",
    "paintpalette", "paintbrush", "pencil.and.ruler", "scribble", "camera", "photo", "film", "theatermasks",
    "music.note", "headphones", "guitars", "pianokeys", "mic", "radio", "speaker.wave.2", "play.rectangle",
    "gamecontroller", "dice", "puzzlepiece", "trophy", "flag", "target", "crown", "sparkles",
    "heart", "heart.text.square", "cross.case", "pills", "bandage", "brain.head.profile", "stethoscope", "lungs",
    "fork.knife", "cup.and.saucer", "wineglass", "birthday.cake", "carrot", "takeoutbag.and.cup.and.straw", "frying.pan", "refrigerator",
    "figure.run", "dumbbell", "soccerball", "basketball", "tennisball", "football", "figure.yoga", "figure.hiking",
    "leaf", "tree", "pawprint", "ladybug", "fish", "hare", "bird", "flame",
    "sun.max", "moon", "cloud", "cloud.rain", "snowflake", "wind", "bolt", "drop",
    "bubble.left", "message", "envelope", "phone", "video", "bell", "megaphone", "at",
    "person", "person.2", "person.3", "figure.2.and.child.holdinghands", "face.smiling", "hand.thumbsup", "hands.clap", "eyes",
    "lightbulb", "key", "lock", "shield", "star", "bookmark", "tag", "pin",
    "magnifyingglass", "link", "paperplane", "cube", "shippingbox", "tortoise", "umbrella", "scissors",
    "newspaper", "archivebox", "trash", "wifi", "battery.100", "externaldrive", "server.rack", "network",
];

/// The emoji tab's first page; the full set comes from the system Emoji & Symbols palette.
#[rustfmt::skip]
pub const COMMON_EMOJI: &[&str] = &[
    "😀", "😎", "🤓", "🥳", "😴", "🤔", "🙂", "😇",
    "🏠", "💼", "🏢", "💻", "⌨️", "🖥️", "📱", "🖨️",
    "📚", "📖", "✏️", "🎓", "🧪", "🔬", "🧠", "📝",
    "✈️", "🚗", "🚲", "🗺️", "🌍", "🏖️", "⛰️", "🏕️",
    "💰", "💳", "📈", "🛒", "🎁", "🛍️", "🏦", "🧾",
    "🎵", "🎧", "🎮", "🎬", "📷", "🎨", "🎲", "🏆",
    "⚽", "🏀", "🏃", "🧘", "🍎", "☕", "🍕", "🍳",
    "🌱", "🌳", "🐶", "🐱", "🔥", "⭐", "❤️", "🚀",
];

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn parse_matches_nook_rules() {
        for dot in ["", "house", "square.grid.2x2", "person.fill"] {
            assert_eq!(Glyph::parse(dot), Glyph::Dot, "{dot:?}");
        }
        assert_eq!(Glyph::parse("🚀"), Glyph::Emoji("🚀".into()));
        assert_eq!(Glyph::parse("star"), Glyph::Symbol("star".into()));
        let id = "0F0F0F0F-0000-4000-8000-000000000001";
        assert_eq!(
            Glyph::parse(&format!("image:{id}")),
            Glyph::Image(Uuid::parse_str(id).unwrap())
        );
        assert_eq!(
            Glyph::parse("image:nope"),
            Glyph::Symbol("image:nope".into())
        );
    }

    fn any_glyph() -> impl Strategy<Value = Glyph> {
        prop_oneof![
            Just(Glyph::Dot),
            proptest::sample::select(SYMBOLS).prop_map(|s| Glyph::Symbol(s.to_owned())),
            proptest::sample::select(COMMON_EMOJI).prop_map(|s| Glyph::Emoji(s.to_owned())),
            any::<u128>().prop_map(|n| Glyph::Image(Uuid::from_u128(n))),
        ]
    }

    proptest! {
        #[test]
        fn wire_round_trips(g in any_glyph()) {
            prop_assert_eq!(Glyph::parse(&g.to_wire()), g);
        }
    }

    #[test]
    fn image_wire_is_uppercase() {
        let g = Glyph::Image(Uuid::from_u128(0xabc));
        assert_eq!(g.to_wire(), "image:00000000-0000-0000-0000-000000000ABC");
    }

    #[test]
    fn hex_round_trip_and_rejects_garbage() {
        let c = Rgb::from_hex("#1e90ff").unwrap();
        assert_eq!(
            c,
            Rgb {
                r: 0x1E,
                g: 0x90,
                b: 0xFF
            }
        );
        assert_eq!(c.to_hex(), "#1E90FF");
        assert_eq!(Rgb::from_hex("1E90FF"), Some(c));
        assert_eq!(Rgb::from_hex(&c.to_hex()), Some(c));
        for bad in ["#zzzzzz", "#12345", "", "#1234567", "#000"] {
            assert_eq!(Rgb::from_hex(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn search_symbols_needs_every_word() {
        assert_eq!(search_symbols("cloud rain"), ["cloud.rain"]);
        assert_eq!(search_symbols("").len(), 160);
        assert_eq!(SYMBOLS.len(), 160);
        assert_eq!(COMMON_EMOJI.len(), 64);
        assert!(COMMON_EMOJI.iter().all(|e| is_emoji(e)));
        assert!(search_symbols("  ").len() == 160);
        assert_eq!(search_symbols("CLOUD RAIN"), ["cloud.rain"]);
    }

    #[test]
    fn icon_value_falls_back_to_nook_grey() {
        let mut tree = crate::tree::TabTree::default();
        let id = Uuid::new_v4();
        tree.create_space(id, "A", "star", "#000", None, 0.0)
            .unwrap();
        let icon = tree.space(id).unwrap().icon_value();
        assert_eq!(icon.glyph, Glyph::Symbol("star".into()));
        assert_eq!(icon.colour.to_hex(), DEFAULT_HEX);
    }
}
