//! The tour's progress, in `<data dir>/onboarding.json`, so a quit resumes where it stopped.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::msg::{Appearance, EngineId, FontId, Lesson, PresetId, Scene, ThemeId};

pub const FILE: &str = "onboarding.json";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OnboardingState {
    pub format_version: u32,
    /// The tour was finished or skipped.
    pub done: bool,
    pub scene: Scene,
    pub preset: Option<PresetId>,
    pub theme: Option<ThemeId>,
    pub appearance: Option<Appearance>,
    pub font: Option<FontId>,
    pub engine: Option<EngineId>,
    pub lessons: Vec<Lesson>,
    /// Source ids ticked on the import scene.
    pub ticked: Vec<String>,
    /// Source ids imported at least once.
    pub imported: Vec<String>,
    /// Onyx restarted for Full Disk Access with Safari still to import.
    pub pending_safari: bool,
}

impl Default for OnboardingState {
    fn default() -> Self {
        OnboardingState {
            format_version: FORMAT_VERSION,
            done: false,
            scene: Scene::Hello,
            preset: None,
            theme: None,
            appearance: None,
            font: None,
            engine: None,
            lessons: Vec::new(),
            ticked: Vec::new(),
            imported: Vec::new(),
            pending_safari: false,
        }
    }
}

impl OnboardingState {
    /// Where the tour opens: the import scene while Safari waits, the start once finished
    /// (a replay), else the scene it was on.
    pub fn resume_scene(&self) -> Scene {
        if self.pending_safari {
            Scene::Import
        } else if self.done {
            Scene::Hello
        } else {
            self.scene
        }
    }

    /// Records a lesson once.
    pub fn mark_lesson(&mut self, l: Lesson) {
        if !self.lessons.contains(&l) {
            self.lessons.push(l);
        }
    }
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// The saved state; a missing, unreadable or corrupt file gives the default. Never panics.
pub fn load(dir: &Path) -> OnboardingState {
    std::fs::read(path(dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save(dir: &Path, s: &OnboardingState) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec_pretty(s).map_err(io::Error::other)?;
    onyx_store::atomic::write(&path(dir), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), OnboardingState::default());
    }

    #[test]
    fn corrupt_file_is_default_and_not_overwritten_until_save() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(path(dir.path()), b"{ nope").unwrap();
        assert_eq!(load(dir.path()), OnboardingState::default());
        assert_eq!(std::fs::read(path(dir.path())).unwrap(), b"{ nope");
        save(dir.path(), &OnboardingState::default()).unwrap();
        assert_eq!(load(dir.path()), OnboardingState::default());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = OnboardingState {
            scene: Scene::Peek,
            preset: Some(PresetId::Calm),
            theme: Some(ThemeId::Forest),
            appearance: Some(Appearance::Dark),
            font: Some(FontId::Georgia),
            ticked: vec!["chrome".into()],
            imported: vec!["nook".into()],
            ..Default::default()
        };
        s.mark_lesson(Lesson::Spaces);
        s.mark_lesson(Lesson::Spaces);
        save(dir.path(), &s).unwrap();
        let back = load(dir.path());
        assert_eq!(back, s);
        assert_eq!(back.lessons, vec![Lesson::Spaces]);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path(dir.path())).unwrap()).unwrap();
        assert_eq!(raw["formatVersion"], 1);
        assert_eq!(raw["font"], "georgia");
    }

    #[test]
    fn resume_scene_is_import_when_safari_pending() {
        let s = OnboardingState {
            scene: Scene::Theme,
            pending_safari: true,
            ..Default::default()
        };
        assert_eq!(s.resume_scene(), Scene::Import);
    }

    #[test]
    fn resume_scene_after_quit_mid_theme_is_theme() {
        let dir = tempfile::tempdir().unwrap();
        let s = OnboardingState {
            scene: Scene::Theme,
            theme: Some(ThemeId::Ocean),
            ..Default::default()
        };
        save(dir.path(), &s).unwrap();
        let back = load(dir.path());
        assert_eq!(back.resume_scene(), Scene::Theme);
        assert_eq!(back.theme, Some(ThemeId::Ocean));
    }

    #[test]
    fn done_state_resumes_at_hello_for_replay() {
        let s = OnboardingState {
            done: true,
            scene: Scene::Done,
            ..Default::default()
        };
        assert_eq!(s.resume_scene(), Scene::Hello);
    }
}
