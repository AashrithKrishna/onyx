//! What every feature gets: the shared state of the running app, built once the window exists.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSFont, NSFontManager, NSFontTraitMask, NSView, NSWindow};
use objc2_foundation::NSString;
use onyx_browser::Controller;
use onyx_settings::Registry as Settings;

/// Interface fonts, from the `ui.font` setting. Step 10's font picker changes this setting.
pub struct Typography {
    family: String,
}

impl Typography {
    /// Registers `ui.font`, then reads it from the saved settings `json`.
    pub fn from_settings(settings: &mut Settings, json: &serde_json::Value) -> Self {
        let key = settings.register(
            "ui.font",
            "system".to_string(),
            "Interface font",
            &["font", "typeface"],
        );
        settings.load_json(json);
        Self {
            family: settings.get(&key),
        }
    }

    pub fn font(&self, size: f64, bold: bool) -> Retained<NSFont> {
        let custom = (self.family != "system")
            .then(|| NSFont::fontWithName_size(&NSString::from_str(&self.family), size))
            .flatten();
        match (custom, bold) {
            (Some(f), false) => f,
            (Some(f), true) => {
                NSFontManager::sharedFontManager(MainThreadMarker::new().expect("main thread"))
                    .convertFont_toHaveTrait(&f, NSFontTraitMask::BoldFontMask)
            }
            (None, false) => NSFont::systemFontOfSize(size),
            (None, true) => NSFont::boldSystemFontOfSize(size),
        }
    }

    /// Medium weight (headings); a custom family falls back to its regular face.
    pub fn medium(&self, size: f64) -> Retained<NSFont> {
        if self.family == "system" {
            // SAFETY: NSFontWeightMedium is an immutable extern static.
            NSFont::systemFontOfSize_weight(size, unsafe { objc2_app_kit::NSFontWeightMedium })
        } else {
            self.font(size, false)
        }
    }
}

/// Handed to every [`crate::features::Feature`] hook. Lives as long as the browser window.
#[allow(dead_code, reason = "the fields are for the step 4–13 features")]
pub struct AppContext {
    pub mtm: MainThreadMarker,
    pub controller: Rc<RefCell<Controller>>,
    pub typography: Typography,
    /// `ONYX_DATA_DIR`, else `~/Library/Application Support/Onyx`.
    pub data_dir: PathBuf,
    /// Every registered setting, loaded from the saved file.
    pub settings: RefCell<Settings>,
    pub window: Retained<NSWindow>,
    /// The page area: web views, the snapshot cover, then overlays on top.
    pub content: Retained<NSView>,
}

thread_local! {
    static CONTEXT: RefCell<Option<Rc<AppContext>>> = const { RefCell::new(None) };
}

/// The running app's context, once the window exists.
pub fn context() -> Option<Rc<AppContext>> {
    CONTEXT.with(|c| c.borrow().clone())
}

pub(crate) fn set_context(cx: Rc<AppContext>) {
    CONTEXT.with(|c| *c.borrow_mut() = Some(cx));
}
