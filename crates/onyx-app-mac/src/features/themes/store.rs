//! The user's own presets and dark style, kept in `theme-presets.json` in the data folder, and
//! reading `.theme` files (import and drag-drop).

use std::path::{Path, PathBuf};

use onyx_core::theme::SpaceTheme;
use onyx_core::theme::presets;
use onyx_core::theme::file::{FORMAT, MAX_THEME_FILE, ThemeFile, ThemeFileError};
use serde::{Deserialize, Serialize};

const FILE: &str = "theme-presets.json";
/// More than anyone saves by hand; caps what a hand-edited file can make the editor draw.
pub const MAX_PRESETS: usize = 45;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Named {
    pub name: String,
    pub theme: SpaceTheme,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    #[serde(default)]
    pub dark_style: Option<String>,
    #[serde(default)]
    pub presets: Vec<Named>,
    /// The built-in "Onyx" preset has been added once; deleting it sticks.
    #[serde(default)]
    pub onyx_seeded: bool,
}

impl Saved {
    /// Missing or unreadable is empty: a bad file never blocks the editor.
    pub fn load(data_dir: &Path) -> Saved {
        Self::try_load(data_dir).unwrap_or_else(|_| Self::seeded(Saved::default()))
    }

    /// Missing is the default; a file that exists but can't be read or parsed is an error.
    pub fn try_load(data_dir: &Path) -> Result<Saved, String> {
        match std::fs::read(data_dir.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b)
                .map(Self::seeded)
                .map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::seeded(Saved::default())),
            Err(e) => Err(e.to_string()),
        }
    }

    fn seeded(mut s: Saved) -> Saved {
        if !s.onyx_seeded {
            s.onyx_seeded = true;
            s.presets.insert(
                0,
                Named {
                    name: presets::ONYX_NAME.to_owned(),
                    theme: presets::onyx_theme(),
                },
            );
        }
        s.presets.truncate(MAX_PRESETS);
        s
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = data_dir.join(format!("{FILE}.tmp"));
        std::fs::create_dir_all(data_dir)?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, data_dir.join(FILE))
    }

    /// Adds `theme` as "Custom N"; the oldest drops off past the cap.
    pub fn add(&mut self, theme: SpaceTheme) {
        let n = (1..)
            .find(|i| !self.presets.iter().any(|p| p.name == format!("Custom {i}")))
            .unwrap_or(1);
        self.presets.push(Named {
            name: format!("Custom {n}"),
            theme,
        });
        if self.presets.len() > MAX_PRESETS {
            self.presets.remove(0);
        }
    }
}

/// The first `.theme` or `.onyxtheme` file or folder among dropped paths.
pub fn theme_path(paths: &[PathBuf]) -> Option<&PathBuf> {
    paths.iter().find(|p| {
        p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("theme") || e.eq_ignore_ascii_case("onyxtheme"))
    })
}

/// Reads a `.theme` file. Anything over the cap is refused before it is read whole.
pub fn read_theme(path: &Path) -> Result<ThemeFile, ThemeFileError> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| ThemeFileError::Invalid(e.to_string()))?;
    let mut bytes = Vec::new();
    file.take(MAX_THEME_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ThemeFileError::Invalid(e.to_string()))?;
    ThemeFile::parse(&bytes)
}

/// The alert's sentence for a file that can't be loaded.
pub fn error_text(e: &ThemeFileError) -> &'static str {
    match e {
        ThemeFileError::NewerFormat(_) => "This theme is from a newer version of Onyx.",
        ThemeFileError::TooLarge => "This file is too large to be an Onyx theme.",
        _ => "This file isn't an Onyx theme.",
    }
}

pub fn theme_file(name: &str, theme: SpaceTheme) -> ThemeFile {
    ThemeFile {
        format: FORMAT,
        name: name.to_string(),
        gradient: theme,
        radius: None,
        content_gap: None,
        fonts: None,
        icons: None,
        layout: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::themes::model;
    use onyx_core::theme::presets::PRESETS;

    #[test]
    fn presets_round_trip_and_number_themselves() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Saved::load(dir.path());
        assert_eq!(s.presets.len(), 1);
        s.add(PRESETS[0].theme());
        s.add(model::blank());
        s.dark_style = Some("night".into());
        s.save(dir.path()).unwrap();
        let back = Saved::load(dir.path());
        assert_eq!(back, s);
        assert_eq!(back.presets[2].name, "Custom 2");
    }

    #[test]
    fn onyx_preset_is_seeded_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Saved::load(dir.path());
        assert_eq!(s.presets[0].name, "Onyx");
        s.presets.clear();
        s.save(dir.path()).unwrap();
        assert!(Saved::load(dir.path()).presets.is_empty());
    }

    #[test]
    fn a_broken_presets_file_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"{nope").unwrap();
        let s = Saved::load(dir.path());
        assert_eq!(s.presets.len(), 1);
        assert_eq!(s.presets[0].name, "Onyx");
    }

    #[test]
    fn presets_are_capped() {
        let mut s = Saved::default();
        for _ in 0..MAX_PRESETS + 5 {
            s.add(model::blank());
        }
        assert_eq!(s.presets.len(), MAX_PRESETS);
    }

    #[test]
    fn theme_files_round_trip_and_hostile_ones_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("Mine.theme");
        let theme = PRESETS[3].theme();
        std::fs::write(&good, theme_file("Mine", theme.clone()).to_bytes()).unwrap();
        let mut back = read_theme(&good).unwrap().gradient;
        // serde_json may round the last bit of a float.
        let (p, q) = (back.dots[0].position, theme.dots[0].position);
        assert!((p.x - q.x).abs() < 1e-12 && (p.y - q.y).abs() < 1e-12);
        back.dots[0].position = q;
        assert_eq!(back, theme);

        let big = dir.path().join("Big.theme");
        std::fs::write(&big, vec![b' '; MAX_THEME_FILE + 1]).unwrap();
        let e = read_theme(&big).unwrap_err();
        assert_eq!(e, ThemeFileError::TooLarge);
        assert_eq!(error_text(&e), "This file is too large to be an Onyx theme.");

        let other = dir.path().join("x.theme");
        std::fs::write(&other, br#"{"hello": 1}"#).unwrap();
        assert_eq!(
            error_text(&read_theme(&other).unwrap_err()),
            "This file isn't an Onyx theme."
        );
    }

    #[test]
    fn only_theme_files_are_picked_from_a_drop() {
        let paths = vec![PathBuf::from("/a/b.png"), PathBuf::from("/a/c.THEME")];
        assert_eq!(theme_path(&paths), Some(&paths[1]));
        assert_eq!(theme_path(&paths[..1]), None);
        let packed = vec![PathBuf::from("/a/Quiet.onyxtheme")];
        assert_eq!(theme_path(&packed), Some(&packed[0]));
    }
}
