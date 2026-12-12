//! The bridge between the tour page and the app. Page → app messages are a fixed set, parsed
//! strictly: an unknown type, an extra or missing field, a wrong type or a body over
//! [`MAX_BODY`] is refused. App → page messages carry fixed ids and counts only, never a page
//! title, URL or folder name (the import summary adds browser and profile names).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The largest message body the app reads.
pub const MAX_BODY: usize = 4096;
/// The most sources one `startImport` may name.
const MAX_SOURCES: usize = 16;
const MAX_EXTENSIONS: usize = 40;
/// The most profile choices one `startImport` may carry.
const MAX_PROFILE_PICKS: usize = 48;

/// An enum with a fixed string id per variant, used on the wire and in the state file.
macro_rules! id_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident = $id:tt),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name { $(#[serde(rename = $id)] $v),* }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),*];

            pub fn id(self) -> &'static str {
                match self { $($name::$v => $id),* }
            }

            pub fn from_id(s: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.id() == s)
            }
        }
    };
}

id_enum!(
    /// The tour's scenes, in order.
    Scene {
        Hello = "hello",
        Presets = "presets",
        Theme = "theme",
        Import = "import",
        Extensions = "extensions",
        Engine = "engine",
        Spaces = "spaces",
        Search = "search",
        Sleep = "sleep",
        Peek = "peek",
        Extras = "extras",
        Done = "done",
    }
);

id_enum!(
    /// The default search engine choices; the ids are `bar.search_engine` values.
    EngineId {
        Google = "google",
        DuckDuckGo = "duckDuckGo",
        Bing = "bing",
        Brave = "brave",
        Kagi = "kagi",
        Ecosia = "ecosia",
        Startpage = "startpage",
    }
);

id_enum!(PresetId {
    Calm = "calm",
    Balanced = "balanced",
    Everything = "everything",
});

id_enum!(
    /// The six tour themes (the prototype's `THEMES`; none of them pink).
    ThemeId {
        Teal = "teal",
        Forest = "forest",
        Ember = "ember",
        Midnight = "midnight",
        Graphite = "graphite",
        Ocean = "ocean",
    }
);

id_enum!(Appearance {
    Auto = "auto",
    Light = "light",
    Dark = "dark",
});

id_enum!(FontId {
    System = "system",
    HelveticaNeue = "helvetica-neue",
    AvenirNext = "avenir-next",
    Georgia = "georgia",
});

id_enum!(Lesson {
    Spaces = "spaces",
    Search = "search",
    Sleep = "sleep",
    Peek = "peek",
});

impl FontId {
    /// The `ui.font` value: "system" or a font family name.
    pub fn family(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::HelveticaNeue => "Helvetica Neue",
            Self::AvenirNext => "Avenir Next",
            Self::Georgia => "Georgia",
        }
    }
}

impl ThemeId {
    /// The four gradient stops (dark to light) and the highlight, from the prototype.
    pub fn colours(self) -> [&'static str; 4] {
        match self {
            Self::Teal => ["#0f3b40", "#1d5a52", "#2a6f6a", "#7fd1c4"],
            Self::Forest => ["#14261a", "#2c4a2a", "#5a6b2f", "#b9d27a"],
            Self::Ember => ["#2a1407", "#6b3410", "#a0611a", "#f2b45a"],
            Self::Midnight => ["#0b1324", "#14305a", "#1f5b86", "#8cc4f0"],
            Self::Graphite => ["#121314", "#26292b", "#3a3f42", "#c9ced1"],
            Self::Ocean => ["#06222e", "#0d4a5e", "#1f7f8c", "#8fe0e6"],
        }
    }

    /// The display name ("Teal").
    pub fn name(self) -> &'static str {
        match self {
            Self::Teal => "Teal",
            Self::Forest => "Forest",
            Self::Ember => "Ember",
            Self::Midnight => "Midnight",
            Self::Graphite => "Graphite",
            Self::Ocean => "Ocean",
        }
    }
}

/// A message from the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inbound {
    Ready,
    ApplyPreset(PresetId),
    SetTheme(ThemeId),
    SetAppearance(Appearance),
    SetFont(FontId),
    SetEngine(EngineId),
    /// Chrome Web Store ids the person ticked on the extensions step.
    InstallExtensions(Vec<String>),
    DetectBrowsers,
    StartImport(Vec<String>),
    /// `StartImport` with the profiles chosen per browser: `(source id, profile id)`. A source
    /// with no pick is read whole.
    StartImportProfiles(Vec<String>, Vec<(String, String)>),
    MarkLesson(Lesson),
    Goto(Scene),
    InstallBitwarden,
    OpenAiSetup,
    SetDefaultBrowser,
    Finish {
        skipped: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    TooLarge,
    NotJson,
    UnknownType,
    BadField(&'static str),
}

/// Parses one message body. Checks the length before reading anything.
pub fn parse(body: &str) -> Result<Inbound, ParseError> {
    if body.len() > MAX_BODY {
        return Err(ParseError::TooLarge);
    }
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(body) else {
        return Err(ParseError::NotJson);
    };
    let ty = m
        .get("type")
        .and_then(Value::as_str)
        .ok_or(ParseError::UnknownType)?;
    let (msg, fields): (Inbound, &[&str]) = match ty {
        "ready" => (Inbound::Ready, &[]),
        "applyPreset" => (
            Inbound::ApplyPreset(id(&m, "preset", PresetId::from_id)?),
            &["preset"],
        ),
        "setTheme" => (
            Inbound::SetTheme(id(&m, "theme", ThemeId::from_id)?),
            &["theme"],
        ),
        "setAppearance" => (
            Inbound::SetAppearance(id(&m, "appearance", Appearance::from_id)?),
            &["appearance"],
        ),
        "setFont" => (
            Inbound::SetFont(id(&m, "font", FontId::from_id)?),
            &["font"],
        ),
        "setEngine" => (
            Inbound::SetEngine(id(&m, "engine", EngineId::from_id)?),
            &["engine"],
        ),
        "installExtensions" => (Inbound::InstallExtensions(extension_ids(&m)?), &["ids"]),
        "detectBrowsers" => (Inbound::DetectBrowsers, &[]),
        "startImport" => {
            let picks = profile_picks(&m)?;
            let list = sources(&m)?;
            (
                if picks.is_empty() {
                    Inbound::StartImport(list)
                } else {
                    Inbound::StartImportProfiles(list, picks)
                },
                &["sources", "profiles"],
            )
        }
        "markLesson" => (
            Inbound::MarkLesson(id(&m, "lesson", Lesson::from_id)?),
            &["lesson"],
        ),
        "goto" => (Inbound::Goto(id(&m, "scene", Scene::from_id)?), &["scene"]),
        "installBitwarden" => (Inbound::InstallBitwarden, &[]),
        "openAISetup" => (Inbound::OpenAiSetup, &[]),
        "setDefaultBrowser" => (Inbound::SetDefaultBrowser, &[]),
        "finish" => {
            let skipped = m
                .get("skipped")
                .and_then(Value::as_bool)
                .ok_or(ParseError::BadField("skipped"))?;
            (Inbound::Finish { skipped }, &["skipped"])
        }
        _ => return Err(ParseError::UnknownType),
    };
    if m.keys()
        .any(|k| k != "type" && !fields.contains(&k.as_str()))
    {
        return Err(ParseError::BadField("extra"));
    }
    Ok(msg)
}

fn id<T>(
    m: &Map<String, Value>,
    field: &'static str,
    from: fn(&str) -> Option<T>,
) -> Result<T, ParseError> {
    m.get(field)
        .and_then(Value::as_str)
        .and_then(from)
        .ok_or(ParseError::BadField(field))
}

/// Source ids: short lowercase words, at most [`MAX_SOURCES`].
fn sources(m: &Map<String, Value>) -> Result<Vec<String>, ParseError> {
    let bad = ParseError::BadField("sources");
    let list = m.get("sources").and_then(Value::as_array).ok_or(bad)?;
    if list.len() > MAX_SOURCES {
        return Err(bad);
    }
    list.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| {
                    (1..=24).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase())
                })
                .map(str::to_owned)
                .ok_or(bad)
        })
        .collect()
}

/// The optional `profiles` of `startImport`: `{source, profile}` pairs, at most
/// [`MAX_PROFILE_PICKS`]. A profile id is a short printable string (a folder name or a UUID);
/// the app checks it against the profiles it listed.
fn profile_picks(m: &Map<String, Value>) -> Result<Vec<(String, String)>, ParseError> {
    let bad = ParseError::BadField("profiles");
    let Some(v) = m.get("profiles") else {
        return Ok(Vec::new());
    };
    let list = v.as_array().ok_or(bad)?;
    if list.len() > MAX_PROFILE_PICKS {
        return Err(bad);
    }
    list.iter()
        .map(|p| {
            let o = p.as_object().filter(|o| o.len() == 2).ok_or(bad)?;
            let source = o
                .get("source")
                .and_then(Value::as_str)
                .filter(|s| {
                    (1..=24).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase())
                })
                .ok_or(bad)?;
            let profile = o
                .get("profile")
                .and_then(Value::as_str)
                .filter(|s| (1..=64).contains(&s.len()) && !s.chars().any(char::is_control))
                .ok_or(bad)?;
            Ok((source.to_owned(), profile.to_owned()))
        })
        .collect()
}

/// Store ids: valid Chrome Web Store ids only, at most [`MAX_EXTENSIONS`].
fn extension_ids(m: &Map<String, Value>) -> Result<Vec<String>, ParseError> {
    let bad = ParseError::BadField("ids");
    let list = m.get("ids").and_then(Value::as_array).ok_or(bad)?;
    if list.len() > MAX_EXTENSIONS {
        return Err(bad);
    }
    list.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| crate::extensions::is_store_id(s))
                .map(str::to_owned)
                .ok_or(bad)
        })
        .collect()
}

/// One extension on the "Bring your extensions" step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExtensionCard {
    /// The Chrome Web Store id.
    pub id: String,
    pub name: String,
    /// The browser it came from.
    pub from: String,
}

/// One browser on the import scene.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserCard {
    /// A source id: "nook", "chrome", ….
    pub id: String,
    /// The browser's own name ("Chrome").
    pub name: String,
    pub is_default: bool,
    pub already_imported: bool,
    /// "ready", "needsFullDiskAccess", "notFound" or "failed".
    pub state: String,
    /// The browser's profiles when it has several (the page asks which to bring over).
    pub profiles: Vec<ProfileCard>,
}

/// One profile of a browser, named as the browser names it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileCard {
    pub id: String,
    pub name: String,
    pub last_used: bool,
}

/// Counts read or written so far.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub spaces: usize,
    pub tabs: usize,
    pub bookmarks: usize,
    pub history: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressView {
    /// The source just read.
    pub source: String,
    /// "ready", "needsFullDiskAccess", "notFound" or "failed".
    pub state: String,
    /// Sources read so far, of `total`.
    pub done: usize,
    pub total: usize,
    pub counts: Counts,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoneView {
    pub counts: Counts,
    /// Sources that could not be read or written.
    pub failed: usize,
    /// Sources waiting for Full Disk Access.
    pub needs_access: Vec<String>,
    /// A heading for `lines`.
    pub title: String,
    /// What came over per browser and what was left out and why, one sentence each. Counts,
    /// browser names and profile names only.
    pub lines: Vec<String>,
}

/// What the page needs on `ready`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StateView {
    pub scene: String,
    pub preset: Option<String>,
    pub theme: Option<String>,
    pub appearance: Option<String>,
    pub font: Option<String>,
    pub engine: Option<String>,
    pub lessons: Vec<String>,
    pub ticked: Vec<String>,
    pub imported: Vec<String>,
    pub reduce_motion: bool,
    pub replay: bool,
    pub bitwarden: bool,
}

/// A message to the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Outbound {
    State(StateView),
    Browsers {
        browsers: Vec<BrowserCard>,
    },
    ImportProgress(ProgressView),
    ImportDone(DoneView),
    /// The extensions the imported browsers had that Onyx can install.
    Extensions {
        items: Vec<ExtensionCard>,
    },
    /// The result of `installExtensions`: the ids added, and how many failed or were declined.
    ExtensionsDone {
        installed: Vec<String>,
        failed: usize,
    },
    LessonDone {
        lesson: Lesson,
    },
    Capability {
        name: String,
        available: bool,
    },
    Unavailable {
        what: String,
    },
    /// The reply to `setDefaultBrowser`: "asked", "notEligible" or "failed".
    DefaultBrowser {
        reply: String,
    },
}

impl Outbound {
    /// A call to the page's receiver. The JSON has `<`, `>`, `&`, U+2028 and U+2029 escaped,
    /// so it can never end a script or a string literal early.
    pub fn to_js(&self) -> String {
        let json = serde_json::to_string(self).expect("outbound messages serialise");
        let mut out = String::with_capacity(json.len() + 32);
        out.push_str("window.onyxNative.receive(");
        for c in json.chars() {
            match c {
                '<' => out.push_str("\\u003c"),
                '>' => out.push_str("\\u003e"),
                '&' => out.push_str("\\u0026"),
                '\u{2028}' => out.push_str("\\u2028"),
                '\u{2029}' => out.push_str("\\u2029"),
                c => out.push(c),
            }
        }
        out.push(')');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_message_in_the_fixed_set() {
        let cases = [
            (r#"{"type":"ready"}"#, Inbound::Ready),
            (
                r#"{"type":"applyPreset","preset":"calm"}"#,
                Inbound::ApplyPreset(PresetId::Calm),
            ),
            (
                r#"{"type":"setTheme","theme":"ocean"}"#,
                Inbound::SetTheme(ThemeId::Ocean),
            ),
            (
                r#"{"type":"setAppearance","appearance":"dark"}"#,
                Inbound::SetAppearance(Appearance::Dark),
            ),
            (
                r#"{"type":"setFont","font":"avenir-next"}"#,
                Inbound::SetFont(FontId::AvenirNext),
            ),
            (
                r#"{"type":"setEngine","engine":"duckDuckGo"}"#,
                Inbound::SetEngine(EngineId::DuckDuckGo),
            ),
            (
                r#"{"type":"installExtensions","ids":["cjpalhdlnbpafiamejdnhcphjbkeiagm"]}"#,
                Inbound::InstallExtensions(vec!["cjpalhdlnbpafiamejdnhcphjbkeiagm".into()]),
            ),
            (r#"{"type":"detectBrowsers"}"#, Inbound::DetectBrowsers),
            (
                r#"{"type":"startImport","sources":["chrome","safari"]}"#,
                Inbound::StartImport(vec!["chrome".into(), "safari".into()]),
            ),
            (
                r#"{"type":"markLesson","lesson":"peek"}"#,
                Inbound::MarkLesson(Lesson::Peek),
            ),
            (
                r#"{"type":"goto","scene":"theme"}"#,
                Inbound::Goto(Scene::Theme),
            ),
            (r#"{"type":"installBitwarden"}"#, Inbound::InstallBitwarden),
            (r#"{"type":"openAISetup"}"#, Inbound::OpenAiSetup),
            (
                r#"{"type":"setDefaultBrowser"}"#,
                Inbound::SetDefaultBrowser,
            ),
            (
                r#"{"type":"finish","skipped":true}"#,
                Inbound::Finish { skipped: true },
            ),
        ];
        for (body, want) in cases {
            assert_eq!(parse(body), Ok(want), "{body}");
        }
    }

    #[test]
    fn engine_must_be_one_of_the_listed_ids() {
        assert!(parse(r#"{"type":"setEngine","engine":"evil"}"#).is_err());
        assert!(parse(r#"{"type":"setEngine","engine":"https://x"}"#).is_err());
    }

    #[test]
    fn install_extensions_takes_only_store_ids() {
        assert!(parse(r#"{"type":"installExtensions","ids":["../../etc"]}"#).is_err());
        assert!(parse(r#"{"type":"installExtensions","ids":[1]}"#).is_err());
        assert!(parse(r#"{"type":"installExtensions"}"#).is_err());
        assert_eq!(
            parse(r#"{"type":"installExtensions","ids":[]}"#),
            Ok(Inbound::InstallExtensions(vec![]))
        );
    }

    #[test]
    fn unknown_type_is_rejected() {
        assert_eq!(parse(r#"{"type":"eval"}"#), Err(ParseError::UnknownType));
        assert_eq!(parse(r#"{"preset":"calm"}"#), Err(ParseError::UnknownType));
        assert_eq!(parse("[1]"), Err(ParseError::NotJson));
        assert_eq!(parse("nope"), Err(ParseError::NotJson));
    }

    #[test]
    fn extra_field_is_rejected() {
        assert_eq!(
            parse(r#"{"type":"ready","x":1}"#),
            Err(ParseError::BadField("extra"))
        );
        assert_eq!(
            parse(r#"{"type":"setTheme","theme":"teal","url":"https://x"}"#),
            Err(ParseError::BadField("extra"))
        );
    }

    #[test]
    fn wrong_field_type_is_rejected() {
        assert_eq!(
            parse(r#"{"type":"finish","skipped":"yes"}"#),
            Err(ParseError::BadField("skipped"))
        );
        assert_eq!(
            parse(r#"{"type":"startImport","sources":"chrome"}"#),
            Err(ParseError::BadField("sources"))
        );
        assert_eq!(
            parse(r#"{"type":"startImport","sources":["../etc"]}"#),
            Err(ParseError::BadField("sources"))
        );
        assert_eq!(
            parse(r#"{"type":"setFont","font":3}"#),
            Err(ParseError::BadField("font"))
        );
    }

    #[test]
    fn body_over_4kib_is_too_large() {
        let body = format!(r#"{{"type":"ready","pad":"{}"}}"#, "a".repeat(MAX_BODY));
        assert_eq!(parse(&body), Err(ParseError::TooLarge));
    }

    #[test]
    fn preset_theme_font_ids_are_closed_sets() {
        for body in [
            r#"{"type":"setTheme","theme":"hot-pink"}"#,
            r#"{"type":"applyPreset","preset":"max"}"#,
            r#"{"type":"setFont","font":"Comic Sans"}"#,
            r#"{"type":"setAppearance","appearance":"sepia"}"#,
            r#"{"type":"goto","scene":"secret"}"#,
        ] {
            assert!(
                matches!(parse(body), Err(ParseError::BadField(_))),
                "{body}"
            );
        }
    }

    #[test]
    fn mark_lesson_accepts_only_the_four_lessons() {
        for l in Lesson::ALL {
            let body = format!(r#"{{"type":"markLesson","lesson":"{}"}}"#, l.id());
            assert_eq!(parse(&body), Ok(Inbound::MarkLesson(*l)));
        }
        assert!(parse(r#"{"type":"markLesson","lesson":"ai"}"#).is_err());
    }

    #[test]
    fn too_many_sources_are_rejected() {
        let list = vec!["\"chrome\""; MAX_SOURCES + 1].join(",");
        let body = format!(r#"{{"type":"startImport","sources":[{list}]}}"#);
        assert_eq!(parse(&body), Err(ParseError::BadField("sources")));
    }

    #[test]
    fn to_js_wraps_valid_json() {
        let msg = Outbound::Unavailable {
            what: "</script><b>&\u{2028}\u{2029}".into(),
        };
        let js = msg.to_js();
        assert!(js.starts_with("window.onyxNative.receive(") && js.ends_with(')'));
        assert!(!js.contains("</script>") && !js.contains('<') && !js.contains('&'));
        assert!(!js.contains('\u{2028}') && !js.contains('\u{2029}'));
        let inner = &js["window.onyxNative.receive(".len()..js.len() - 1];
        let back: Value = serde_json::from_str(inner).unwrap();
        assert_eq!(back["type"], "unavailable");
        assert_eq!(back["what"], "</script><b>&\u{2028}\u{2029}");
    }

    #[test]
    fn outbound_shapes_are_flat_and_tagged() {
        let v: Value = serde_json::to_value(Outbound::LessonDone {
            lesson: Lesson::Search,
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({"type":"lessonDone","lesson":"search"})
        );
        let v: Value = serde_json::to_value(Outbound::ImportDone(DoneView::default())).unwrap();
        assert_eq!(v["type"], "importDone");
        assert_eq!(v["counts"]["history"], 0);
    }

    #[test]
    fn every_theme_colour_is_not_pink() {
        use onyx_core::theme::{Rgb, presets::is_excluded_hue};
        for t in ThemeId::ALL {
            for hex in t.colours() {
                let c = Rgb::from_hex(hex).unwrap();
                assert!(!is_excluded_hue(c), "{hex} in {}", t.id());
            }
        }
    }
    #[test]
    fn start_import_may_carry_profile_picks() {
        assert_eq!(
            parse(
                r#"{"type":"startImport","sources":["chrome"],"profiles":[{"source":"chrome","profile":"Profile 1"}]}"#
            ),
            Ok(Inbound::StartImportProfiles(
                vec!["chrome".into()],
                vec![("chrome".into(), "Profile 1".into())]
            ))
        );
        // No picks: the plain message, as before.
        assert_eq!(
            parse(r#"{"type":"startImport","sources":["chrome"],"profiles":[]}"#),
            Ok(Inbound::StartImport(vec!["chrome".into()]))
        );
        for bad in [
            r#""profiles":"x""#,
            r#""profiles":[{"source":"chrome"}]"#,
            r#""profiles":[{"source":"Chrome","profile":"a"}]"#,
            r#""profiles":[{"source":"chrome","profile":""}]"#,
            r#""profiles":[{"source":"chrome","profile":"a\nb"}]"#,
            r#""profiles":[{"source":"chrome","profile":"a","extra":1}]"#,
        ] {
            let body = format!(r#"{{"type":"startImport","sources":["chrome"],{bad}}}"#);
            assert_eq!(parse(&body), Err(ParseError::BadField("profiles")), "{bad}");
        }
    }
}
