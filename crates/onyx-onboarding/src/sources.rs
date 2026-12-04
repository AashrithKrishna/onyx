//! What can be imported: Nook (Onyx's own schema) and every browser `onyx_importers` reads.

use std::path::Path;

use onyx_importers::detect::{DefaultBrowser, detect};
use onyx_importers::{BrowserKind, Env};

use crate::state::OnboardingState;

/// Every browser the import offers (the owner's call, 2026-12-05: all of them).
pub const BROWSERS: [BrowserKind; 12] = BrowserKind::ALL;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Nook,
    Browser(BrowserKind),
}

impl Source {
    pub fn id(self) -> String {
        match self {
            Source::Nook => "nook".into(),
            Source::Browser(k) => k.name().to_ascii_lowercase(),
        }
    }

    pub fn from_id(id: &str) -> Option<Source> {
        if id == "nook" {
            return Some(Source::Nook);
        }
        BROWSERS
            .into_iter()
            .find(|k| k.name().eq_ignore_ascii_case(id))
            .map(Source::Browser)
    }

    pub fn name(self) -> &'static str {
        match self {
            Source::Nook => "Nook",
            Source::Browser(k) => k.name(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceRow {
    pub source: Source,
    pub name: &'static str,
    pub is_default: bool,
    pub found: bool,
    pub already_imported: bool,
}

/// The sources found on this Mac: the default browser first, then Nook, then the rest in
/// `BrowserKind::ALL` order. Safari is listed whenever it is installed, because without Full
/// Disk Access its files can't even be seen.
pub fn rows(
    env: &Env,
    default: &dyn DefaultBrowser,
    nook_dir: &Path,
    state: &OnboardingState,
) -> Vec<SourceRow> {
    let row = |source: Source, is_default: bool| SourceRow {
        source,
        name: source.name(),
        is_default,
        found: true,
        already_imported: state.imported.contains(&source.id()),
    };
    let mut out: Vec<SourceRow> = detect(env, default)
        .into_iter()
        .filter(|d| d.has_data || (d.kind == BrowserKind::Safari && d.app.is_some()))
        .map(|d| row(Source::Browser(d.kind), d.is_default))
        .collect();
    if nook_dir.join("structure.json").exists() {
        let at = usize::from(out.first().is_some_and(|r| r.is_default));
        out.insert(at, row(Source::Nook, false));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_importers::detect::NoDefault;
    use std::fs;

    struct Def(BrowserKind);
    impl DefaultBrowser for Def {
        fn default_browser(&self) -> Option<BrowserKind> {
            Some(self.0)
        }
    }

    fn home() -> (tempfile::TempDir, Env) {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::new(dir.path(), vec![dir.path().join("Applications")]);
        (dir, env)
    }

    fn with_data(env: &Env, kind: BrowserKind) {
        if kind == BrowserKind::Safari {
            fs::create_dir_all(env.safari_dir()).unwrap();
            fs::write(env.safari_dir().join("Bookmarks.plist"), b"").unwrap();
        } else {
            fs::create_dir_all(env.app_support().join(kind.support_dirs()[0])).unwrap();
        }
    }

    fn ids(rows: &[SourceRow]) -> Vec<String> {
        rows.iter().map(|r| r.source.id()).collect()
    }

    #[test]
    fn source_list_is_nook_and_every_browser() {
        let all: Vec<String> = BROWSERS.iter().map(|k| Source::Browser(*k).id()).collect();
        assert_eq!(
            all,
            [
                "safari", "chrome", "brave", "edge", "vivaldi", "opera", "arc", "dia", "ardia",
                "orion", "firefox", "zen"
            ]
        );
        for id in all.iter().map(String::as_str).chain(["nook"]) {
            assert_eq!(Source::from_id(id).unwrap().id(), id);
        }
        assert_eq!(Source::from_id("netscape"), None);
    }

    #[test]
    fn default_browser_is_first_then_nook_then_fixed_order() {
        let (dir, env) = home();
        for k in [
            BrowserKind::Chrome,
            BrowserKind::Vivaldi,
            BrowserKind::Ardia,
        ] {
            with_data(&env, k);
        }
        let nook = dir.path().join("nook");
        fs::create_dir_all(&nook).unwrap();
        fs::write(nook.join("structure.json"), b"{}").unwrap();
        let r = rows(
            &env,
            &Def(BrowserKind::Vivaldi),
            &nook,
            &OnboardingState::default(),
        );
        assert_eq!(ids(&r), ["vivaldi", "nook", "chrome", "ardia"]);
        assert!(r[0].is_default && !r[1].is_default);
        let r = rows(&env, &NoDefault, &nook, &OnboardingState::default());
        assert_eq!(ids(&r), ["nook", "chrome", "vivaldi", "ardia"]);
    }

    #[test]
    fn undetected_sources_are_omitted() {
        let (dir, env) = home();
        with_data(&env, BrowserKind::Firefox);
        // An app without data has nothing to import.
        fs::create_dir_all(dir.path().join("Applications/Google Chrome.app")).unwrap();
        let r = rows(
            &env,
            &NoDefault,
            &dir.path().join("no-nook"),
            &OnboardingState::default(),
        );
        assert_eq!(ids(&r), ["firefox"]);
    }

    #[test]
    fn installed_safari_is_listed_even_when_its_files_are_hidden() {
        let (dir, env) = home();
        fs::create_dir_all(dir.path().join("Applications/Safari.app")).unwrap();
        let r = rows(&env, &NoDefault, &dir.path().join("x"), &Default::default());
        assert_eq!(ids(&r), ["safari"]);
    }

    #[test]
    fn already_imported_nook_is_flagged() {
        let (dir, env) = home();
        let nook = dir.path().join("nook");
        fs::create_dir_all(&nook).unwrap();
        fs::write(nook.join("structure.json"), b"{}").unwrap();
        let state = OnboardingState {
            imported: vec!["nook".into()],
            ..Default::default()
        };
        let r = rows(&env, &NoDefault, &nook, &state);
        assert!(r[0].already_imported);
    }
}
