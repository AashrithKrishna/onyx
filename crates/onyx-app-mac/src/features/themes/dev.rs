//! The developer level: a theme as a `.onyxtheme` folder on disk that any editor can open, a
//! watcher that applies each valid save live, and packing and unpacking `.onyxtheme` files.
//!
//! Everything read from disk goes through `onyx_core::theme::package`, which caps sizes,
//! checks images by content and never lets a file name choose a path.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained, DispatchSource, DispatchTime};
use onyx_core::theme::SpaceTheme;
use onyx_core::theme::overrides::Background;
use onyx_core::theme::package::{self, Package, Problem};
use uuid::Uuid;

use super::background;

/// The schema, shipped in the bundle and written next to each theme so editors autocomplete.
pub const SCHEMA: &str = include_str!("../../../resources/themes/onyxtheme.schema.json");
pub const SCHEMA_FILE: &str = package::SCHEMA_REF;
const DEBOUNCE: Duration = Duration::from_millis(250);

/// `<data>/theme-dev/<space>.onyxtheme`.
pub fn dev_dir(data_dir: &Path, space: Uuid) -> PathBuf {
    data_dir.join("theme-dev").join(format!("{space}.onyxtheme"))
}

fn extension_of(name: &str) -> &str {
    name.rsplit_once('.').map_or("png", |(_, e)| e)
}

/// The theme with its image bytes, its image named `background.<ext>` as inside a package.
pub fn package_of(data_dir: &Path, name: &str, theme: &SpaceTheme, preview: Option<Vec<u8>>) -> Package {
    let mut theme = theme.clone();
    let mut image = None;
    if let Some(bg) = theme.overrides.background.take() {
        // A stored file that is gone leaves the background out rather than name nothing.
        if let Some(bytes) = background::read(data_dir, &bg.image) {
            image = Some(bytes);
            theme.overrides.background = Some(Background {
                image: format!("background.{}", extension_of(&bg.image)),
                ..bg
            });
        }
    }
    Package {
        name: name.to_owned(),
        theme,
        image,
        preview,
    }
}

/// Keeps a package's image in the store and names it there. Returns the app's theme.
pub fn adopt(data_dir: &Path, pkg: Package) -> Result<SpaceTheme, String> {
    let mut theme = pkg.theme;
    if let (Some(bg), Some(bytes)) = (theme.overrides.background.take(), pkg.image) {
        let stored = background::store(data_dir, &bytes)?;
        theme.overrides.background = Some(Background { image: stored, ..bg });
    }
    Ok(theme)
}

/// Writes (or rewrites) the space's theme folder and the schema beside it.
pub fn write_dev_folder(data_dir: &Path, space: Uuid, name: &str, theme: &SpaceTheme) -> std::io::Result<PathBuf> {
    let dir = dev_dir(data_dir, space);
    let pkg = package_of(data_dir, name, theme, None);
    package::write_folder(&pkg, &dir)?;
    std::fs::write(dir.join(SCHEMA_FILE), SCHEMA)?;
    Ok(dir)
}

/// Reads the space's theme folder.
pub fn read_dev_folder(data_dir: &Path, space: Uuid) -> Result<SpaceTheme, Vec<Problem>> {
    let pkg = package::read_folder(&dev_dir(data_dir, space))?;
    adopt(data_dir, pkg).map_err(|m| {
        vec![Problem {
            line: 0,
            column: 0,
            message: m,
        }]
    })
}

/// A file the user chose to import: a `.onyxtheme` zip or folder, a bare `theme.json`, or an
/// older `.theme` file.
pub fn import_file(data_dir: &Path, path: &Path) -> Result<(String, SpaceTheme), Vec<Problem>> {
    let plain = |m: &str| {
        vec![Problem {
            line: 0,
            column: 0,
            message: m.to_owned(),
        }]
    };
    let is_old = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("theme"));
    if is_old && path.is_file() {
        let file = super::store::read_theme(path).map_err(|e| plain(super::store::error_text(&e)))?;
        let mut theme = file.gradient;
        if let Some(r) = file.radius {
            theme.overrides.corner_radius = Some(r.clamp(0.0, onyx_core::theme::overrides::RADIUS_MAX));
        }
        return Ok((file.name, theme));
    }
    let pkg = package::read_path(path)?;
    let name = pkg.name.clone();
    adopt(data_dir, pkg).map(|t| (name, t)).map_err(|m| plain(&m))
}

/// One line for each problem, for the inline error label.
pub fn describe(problems: &[Problem]) -> String {
    problems
        .iter()
        .take(4)
        .map(Problem::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

// MARK: - Opening files

/// What the self-test saw asked of other apps: ("open" or "reveal", path).
pub type Requests = Vec<(&'static str, PathBuf)>;

thread_local! {
    static REQUESTS: RefCell<Requests> = const { RefCell::new(Vec::new()) };
}

/// The requests recorded instead of made (under `--self-test`, nothing may open another app).
pub fn recorded() -> Requests {
    REQUESTS.with(|r| r.borrow().clone())
}

fn recording() -> bool {
    crate::features::self_test::instant()
}

/// Opens `file` in the user's editor. Under the self-test the request is recorded and
/// nothing is opened.
pub fn open_in_editor(file: &Path) -> bool {
    if recording() {
        REQUESTS.with(|r| r.borrow_mut().push(("open", file.to_path_buf())));
        return true;
    }
    let url = objc2_foundation::NSURL::fileURLWithPath(&objc2_foundation::NSString::from_str(
        &file.to_string_lossy(),
    ));
    objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url)
}

/// Selects `file` in Finder. Recorded, not done, under the self-test.
pub fn reveal_in_finder(file: &Path) {
    if recording() {
        REQUESTS.with(|r| r.borrow_mut().push(("reveal", file.to_path_buf())));
        return;
    }
    let url = objc2_foundation::NSURL::fileURLWithPath(&objc2_foundation::NSString::from_str(
        &file.to_string_lossy(),
    ));
    objc2_app_kit::NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&objc2_foundation::NSArray::from_retained_slice(&[url]));
}

// MARK: - Watching

const O_EVTONLY: i32 = 0x8000;
const VNODE_ALL: usize = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40;

/// A vnode source on `path` that runs `f` on the main queue and closes its descriptor when
/// cancelled.
fn vnode_source(path: &Path, f: impl Fn() + 'static) -> Option<DispatchRetained<DispatchSource>> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c` is a valid C string for the call.
    let fd = unsafe { libc::open(c.as_ptr(), O_EVTONLY) };
    if fd < 0 {
        return None;
    }
    // SAFETY: the type is an immutable extern static; `fd` is open and closed by the cancel
    // handler; the handlers are retained blocks that run on the main queue.
    unsafe {
        let ty = &raw const dispatch2::_dispatch_source_type_vnode as *mut _;
        let source = DispatchSource::new(ty, fd as usize, VNODE_ALL, Some(DispatchQueue::main()));
        let handler = RcBlock::new(f);
        source.set_event_handler_with_block(&*handler as *const _ as *mut _);
        let cancel = RcBlock::new(move || {
            libc::close(fd);
        });
        source.set_cancel_handler_with_block(&*cancel as *const _ as *mut _);
        dispatch2::DispatchObject::resume(&*source);
        Some(source)
    }
}

struct Inner {
    dir: PathBuf,
    on_change: Box<dyn Fn()>,
    generation: std::cell::Cell<u64>,
    dir_source: RefCell<Option<DispatchRetained<DispatchSource>>>,
    file_source: RefCell<Option<DispatchRetained<DispatchSource>>>,
}

thread_local! {
    /// The folder being watched (one at a time: the space whose text is being edited).
    static ACTIVE: RefCell<Option<Rc<Inner>>> = const { RefCell::new(None) };
}

fn active() -> Option<Rc<Inner>> {
    ACTIVE.with(|a| a.borrow().clone())
}

impl Inner {
    /// The file's own source: an editor's atomic save swaps the file, so it is re-armed after
    /// every event.
    fn arm_file(&self) {
        let src = vnode_source(&self.dir.join(package::THEME_JSON), event);
        if let Some(old) = self.file_source.replace(src) {
            old.cancel();
        }
    }

    fn cancel(&self) {
        // A late debounce does nothing once the generation moves on.
        self.generation.set(self.generation.get() + 1);
        for s in [&self.dir_source, &self.file_source] {
            if let Some(src) = s.borrow_mut().take() {
                src.cancel();
            }
        }
    }
}

/// A write to the file, or a file created or renamed in the folder.
fn event() {
    let Some(inner) = active() else { return };
    let generation = inner.generation.get() + 1;
    inner.generation.set(generation);
    let when = DispatchTime::try_from(DEBOUNCE).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || {
        if let Some(i) = active()
            && i.generation.get() == generation
        {
            i.arm_file();
            (i.on_change)();
        }
    });
}

/// Watches a theme folder and calls `on_change` once, 250 ms after the last write, replacing
/// any earlier watch.
pub fn watch(dir: &Path, on_change: impl Fn() + 'static) {
    stop_watching();
    let inner = Rc::new(Inner {
        dir: dir.to_path_buf(),
        on_change: Box::new(on_change),
        generation: std::cell::Cell::new(0),
        dir_source: RefCell::new(None),
        file_source: RefCell::new(None),
    });
    *inner.dir_source.borrow_mut() = vnode_source(dir, event);
    inner.arm_file();
    ACTIVE.with(|a| *a.borrow_mut() = Some(inner));
}

pub fn stop_watching() {
    if let Some(old) = ACTIVE.with(|a| a.borrow_mut().take()) {
        old.cancel();
    }
}

/// Whether a folder is being watched.
pub fn is_watching() -> bool {
    active().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::theme::overrides::Fit;
    use onyx_core::theme::presets::PRESETS;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    fn themed(data: &Path) -> SpaceTheme {
        let mut t = PRESETS[1].theme();
        t.overrides.accent = onyx_core::theme::Rgb::from_hex("#2a9d8f");
        t.overrides.background = Some(Background {
            image: background::store(data, &png(8, 8)).unwrap(),
            fit: Fit::Center,
            blur: 3.0,
            dim: 0.1,
        });
        t
    }

    #[test]
    fn a_theme_survives_the_dev_folder_and_a_zip() {
        let dir = tempfile::tempdir().unwrap();
        let space = Uuid::new_v4();
        let theme = themed(dir.path());
        let folder = write_dev_folder(dir.path(), space, "Mine", &theme).unwrap();
        assert!(folder.join("theme.json").is_file());
        assert!(folder.join(SCHEMA_FILE).is_file());
        assert!(folder.join("background.png").is_file());
        let back = read_dev_folder(dir.path(), space).unwrap();
        assert_eq!(back.overrides, theme.overrides);

        let pkg = package_of(dir.path(), "Mine", &theme, Some(png(4, 4)));
        let zip = package::write_zip(&pkg).unwrap();
        let other = tempfile::tempdir().unwrap();
        let file = other.path().join("Mine.onyxtheme");
        std::fs::write(&file, zip).unwrap();
        let (name, imported) = import_file(other.path(), &file).unwrap();
        assert_eq!(name, "Mine");
        assert_eq!(imported.overrides, theme.overrides);
        assert!(background::read(other.path(), &imported.overrides.background.unwrap().image).is_some());
    }

    #[test]
    fn bad_json_reports_a_line_and_leaves_the_theme_alone() {
        let dir = tempfile::tempdir().unwrap();
        let space = Uuid::new_v4();
        let folder = write_dev_folder(dir.path(), space, "Mine", &PRESETS[0].theme()).unwrap();
        std::fs::write(folder.join("theme.json"), "{\n  \"version\": 1,\n  \"accent\": 5\n}").unwrap();
        let e = read_dev_folder(dir.path(), space).unwrap_err();
        assert_eq!(e[0].line, 3);
        assert!(describe(&e).starts_with("Line 3, column 3"));
    }

    #[test]
    fn old_theme_files_still_import_with_their_radius() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = super::super::store::theme_file("Old", PRESETS[3].theme());
        file.radius = Some(14.0);
        let path = dir.path().join("Old.theme");
        std::fs::write(&path, file.to_bytes()).unwrap();
        let (name, t) = import_file(dir.path(), &path).unwrap();
        assert_eq!(name, "Old");
        assert_eq!(t.overrides.corner_radius, Some(14.0));
        assert!(import_file(dir.path(), &dir.path().join("missing.onyxtheme")).is_err());
    }

    #[test]
    fn a_missing_stored_image_leaves_the_background_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = PRESETS[0].theme();
        t.overrides.background = Some(Background {
            image: "0000000000000000.png".into(),
            fit: Fit::Cover,
            blur: 0.0,
            dim: 0.0,
        });
        let p = package_of(dir.path(), "x", &t, None);
        assert!(p.theme.overrides.background.is_none() && p.image.is_none());
    }

    #[test]
    fn the_shipped_schema_lists_every_property_the_format_writes() {
        let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        let props = schema["properties"].as_object().unwrap();
        let mut t = PRESETS[0].theme();
        t.overrides = onyx_core::theme::Overrides {
            accent: Some(onyx_core::theme::Rgb(1.0, 2.0, 3.0)),
            sidebar_tint: Some(onyx_core::theme::Rgb(1.0, 2.0, 3.0)),
            sidebar_opacity: Some(0.5),
            text_primary: Some(onyx_core::theme::Rgb(1.0, 2.0, 3.0)),
            text_secondary: Some(onyx_core::theme::Rgb(1.0, 2.0, 3.0)),
            selected_row: Some(onyx_core::theme::Rgb(1.0, 2.0, 3.0)),
            hover_row: Some(onyx_core::theme::Rgb(1.0, 2.0, 3.0)),
            corner_radius: Some(4.0),
            row_height: Some(30.0),
            density: Some(onyx_core::theme::overrides::Density::Compact),
            font: Some("Inter".into()),
            background: Some(Background {
                image: "a.png".into(),
                fit: Fit::Cover,
                blur: 0.0,
                dim: 0.0,
            }),
        };
        let json: serde_json::Value = serde_json::from_str(&package::theme_json("x", &t)).unwrap();
        for key in json.as_object().unwrap().keys() {
            assert!(props.contains_key(key), "schema lacks {key}");
        }
    }

    #[test]
    fn a_watcher_can_be_started_and_stopped() {
        // The debounce and the vnode source run on the main queue, which a unit test never
        // drives; this checks only that a watcher can be made and stopped on a real folder.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("theme.json"), "{}").unwrap();
        watch(dir.path(), || {});
        assert!(is_watching());
        stop_watching();
        assert!(!is_watching());
    }
}
