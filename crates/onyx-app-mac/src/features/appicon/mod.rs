//! Step 10: the app icon. The Kintsugi O in ten finishes (`resources/icons/<slug>.png`): a
//! picker grid on the Appearance page sets the Dock icon (`NSApp.applicationIconImage`), and
//! "follow the space" picks the finish nearest the current space's colour. The signed bundle's
//! own icon is never changed; the Dock tile plug-in reads the record written here.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBox, NSBoxType, NSButton, NSButtonType, NSColor, NSImage,
    NSImageScaling, NSTitlePosition,
    NSLayoutAttribute, NSStackView, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::NSString;
use onyx_browser::Event;
use onyx_core::app_icon::{self, DockRecord, FINISHES};
use onyx_core::theme::gradient::Env;
use onyx_settings::Tab;
use serde_json::Value;

use crate::context::{AppContext, context};
use crate::features::Feature;

pub struct AppIcon;

pub static FEATURE: AppIcon = AppIcon;

/// A swipe through several spaces renders only the last one.
const FOLLOW_DEBOUNCE: Duration = Duration::from_millis(250);
const PER_ROW: usize = 5;
const TILE: f64 = 64.0;

/// The PNGs' folder: inside Onyx.app, or the source tree in a `cargo run` build.
pub fn icons_dir() -> PathBuf {
    crate::features::settings_ui::resource("icons", "icons")
}

pub fn png_path(dir: &Path, slug: &str) -> PathBuf {
    dir.join(format!("{}.png", app_icon::finish(slug).slug))
}

/// Where the Dock tile plug-in's record goes: the data directory, never the bundle.
pub fn record_path(data: &Path) -> PathBuf {
    data.join("dock-icon.json")
}

/// The finish to show: the space's when following it, else the chosen style.
pub fn chosen(style: &str, follow: bool, space: Option<&'static str>) -> &'static str {
    match (follow, space) {
        (true, Some(s)) => s,
        _ => app_icon::finish(style).slug,
    }
}

/// A finish's slug, its button and the frame drawn round it when chosen.
type Tile = (&'static str, Retained<NSButton>, Retained<NSBox>);

thread_local! {
    static IMAGES: RefCell<HashMap<&'static str, Retained<NSImage>>> = RefCell::new(HashMap::new());
    static SHOWN: Cell<Option<&'static str>> = const { Cell::new(None) };
    static GENERATION: Cell<u64> = const { Cell::new(0) };
    /// Each finish's button and the frame drawn round it when chosen.
    static BUTTONS: RefCell<Vec<Tile>> =
        const { RefCell::new(Vec::new()) };
    static TARGET: std::cell::OnceCell<Retained<Target>> = const { std::cell::OnceCell::new() };
}

fn image(slug: &'static str) -> Option<Retained<NSImage>> {
    if let Some(i) = IMAGES.with(|m| m.borrow().get(slug).cloned()) {
        return Some(i);
    }
    let path = png_path(&icons_dir(), slug);
    let img = NSImage::initWithContentsOfFile(
        NSImage::alloc(),
        &NSString::from_str(&path.to_string_lossy()),
    )?;
    IMAGES.with(|m| m.borrow_mut().insert(slug, img.clone()));
    Some(img)
}

fn setting(cx: &AppContext) -> (String, bool) {
    let s = cx.settings.borrow();
    let style = s
        .value_json("app_icon.style")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let follow = s
        .value_json("app_icon.follow_space")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    (style, follow)
}

fn space_finish(cx: &AppContext) -> Option<&'static str> {
    let c = cx.controller.borrow();
    let space = c.tree().space(c.current_space())?;
    let theme = onyx_browser::tint::space_theme(space);
    Some(app_icon::for_space(&theme, &Env::default()).slug)
}

/// Shows the right finish in the Dock and records it for the Dock tile plug-in.
pub fn apply(cx: &AppContext) {
    let (style, follow) = setting(cx);
    let slug = chosen(&style, follow, follow.then(|| space_finish(cx)).flatten());
    if SHOWN.get() == Some(slug) {
        return;
    }
    SHOWN.set(Some(slug));
    let app = NSApplication::sharedApplication(cx.mtm);
    // The default finish is the bundle's own icon: nil restores it exactly.
    let img = (slug != app_icon::DEFAULT).then(|| image(slug)).flatten();
    // SAFETY: a setter on the main thread; the image is retained by AppKit.
    unsafe { app.setApplicationIconImage(img.as_deref()) };
    write_record(cx, slug);
    refresh_buttons(cx);
}

fn write_record(cx: &AppContext, slug: &'static str) {
    let png = png_path(&icons_dir(), slug);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let record = DockRecord {
        png: png.to_string_lossy().into_owned(),
        spec_key: slug.to_string(),
        updated: now,
    };
    let bytes = serde_json::to_vec_pretty(&record).unwrap_or_default();
    if let Err(e) = onyx_store::atomic::write(&record_path(&cx.data_dir), &bytes) {
        eprintln!("onyx: couldn't save the Dock icon record: {e}");
    }
    // The Dock tile plug-in runs in the Dock and reads Onyx's preferences domain. A sandbox run
    // (`ONYX_DATA_DIR`) leaves the user's preferences alone.
    if !crate::data_dir_overridden() {
        prefs::set("pngPath", &record.png);
        prefs::set("specKey", &record.spec_key);
    }
}

/// `CFPreferences` for the app's domain (the Dock tile plug-in reads the same keys).
mod prefs {
    use std::ffi::c_void;

    use objc2_foundation::NSString;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFPreferencesSetAppValue(key: *const c_void, value: *const c_void, app: *const c_void);
        fn CFPreferencesAppSynchronize(app: *const c_void) -> u8;
    }

    pub fn set(key: &str, value: &str) {
        let (k, v) = (NSString::from_str(key), NSString::from_str(value));
        let app = NSString::from_str("io.github.aashrithkrishna.onyx");
        let ptr = |s: &NSString| (s as *const NSString).cast::<c_void>();
        // SAFETY: NSString is toll-free bridged to CFStringRef; the call copies the value.
        unsafe {
            CFPreferencesSetAppValue(ptr(&k), ptr(&v), ptr(&app));
            CFPreferencesAppSynchronize(ptr(&app));
        }
    }
}

/// A space switch while following: show its finish after the switching settles.
fn on_space_changed() {
    let generation = GENERATION.get() + 1;
    GENERATION.set(generation);
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(FOLLOW_DEBOUNCE).expect("a short delay"),
        move || {
            if GENERATION.get() == generation
                && let Some(cx) = context()
            {
                apply(&cx);
            }
        },
    );
}

define_class!(
    /// The picker's buttons.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAppIconTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(pick:))]
        fn pick(&self, sender: &NSButton) {
            let Some(f) = usize::try_from(sender.tag()).ok().and_then(|i| FINISHES.get(i)) else {
                return;
            };
            if let Some(cx) = context() {
                crate::features::settings_ui::set(&cx, "app_icon.style", Value::from(f.slug));
                refresh_buttons(&cx);
            }
        }
    }
);

fn refresh_buttons(cx: &AppContext) {
    let (style, _) = setting(cx);
    let style = app_icon::finish(&style).slug;
    BUTTONS.with(|b| {
        for (slug, button, frame) in b.borrow().iter() {
            let on = *slug == style;
            button.setState(isize::from(on));
            frame.setBorderWidth(if on { 3.0 } else { 0.0 });
        }
    });
}

/// The picker: the ten finishes in two rows, the chosen one pressed.
fn picker(cx: &AppContext) -> Retained<NSView> {
    let mtm: MainThreadMarker = cx.mtm;
    let t = TARGET.with(|t| {
        t.get_or_init(|| {
            // SAFETY: NSObject's `init`.
            unsafe { msg_send![Target::alloc(mtm), init] }
        })
        .clone()
    });
    let grid = NSStackView::new(mtm);
    grid.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    grid.setAlignment(NSLayoutAttribute::Leading);
    grid.setSpacing(6.0);
    grid.setAccessibilityLabel(Some(&NSString::from_str("App icon choices")));
    let mut buttons = Vec::new();
    for (row_i, row_finishes) in FINISHES.chunks(PER_ROW).enumerate() {
        let row = NSStackView::new(mtm);
        row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        for (j, f) in row_finishes.iter().enumerate() {
            let Some(img) = image(f.slug) else { continue };
            // SAFETY: `Target` implements `pick:` and lives for the whole session.
            let b = unsafe {
                NSButton::buttonWithImage_target_action(
                    &img,
                    Some(&*t as &AnyObject),
                    Some(sel!(pick:)),
                    mtm,
                )
            };
            b.setButtonType(NSButtonType::PushOnPushOff);
            b.setBordered(false);
            b.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
            b.widthAnchor().constraintEqualToConstant(TILE).setActive(true);
            b.heightAnchor().constraintEqualToConstant(TILE).setActive(true);
            b.setTag((row_i * PER_ROW + j) as isize);
            b.setAccessibilityLabel(Some(&NSString::from_str(f.label)));
            b.setToolTip(Some(&NSString::from_str(f.label)));
            let frame = NSBox::new(mtm);
            frame.setBoxType(NSBoxType::Custom);
            frame.setTitlePosition(NSTitlePosition::NoTitle);
            frame.setCornerRadius(16.0);
            frame.setBorderColor(&crate::features::settings_ui::style::highlight());
            frame.setFillColor(&NSColor::clearColor());
            frame.setContentViewMargins(objc2_foundation::NSSize::new(4.0, 4.0));
            frame.setContentView(Some(&b));
            row.addArrangedSubview(&frame);
            buttons.push((f.slug, b, frame));
        }
        grid.addArrangedSubview(&row);
    }
    BUTTONS.with(|b| *b.borrow_mut() = buttons);
    refresh_buttons(cx);
    use crate::features::settings_ui::window as sw;
    let hint = sw::secondary(mtm, "The icon in the Dock and the app switcher.", 11.0);
    grid.addArrangedSubview(&hint);
    sw::titled_card(mtm, "Choose an app icon", &[sw::wide_row(mtm, &grid, 14.0, 14.0)])
}

impl Feature for AppIcon {
    fn install(&self, cx: &AppContext) {
        if !crate::features::settings_ui::is_main(cx) {
            return;
        }
        crate::features::settings_ui::contribute(Tab::Appearance, Box::new(picker));
        // Next runloop turn, after the first frame: it decodes a PNG and writes the record.
        dispatch2::DispatchQueue::main().exec_async(|| {
            if let Some(cx) = crate::context::context() {
                apply(&cx);
            }
        });
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action.starts_with("settings.changed:app_icon.") {
            apply(cx);
        }
        false
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        if matches!(event, Event::SpaceChanged(_)) && setting(cx).1 {
            on_space_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_finish_has_its_png() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/icons");
        for f in FINISHES {
            assert!(png_path(&dir, f.slug).is_file(), "{}", f.slug);
        }
        // An unknown setting falls back to the default's file.
        assert!(png_path(&dir, "rainbow").ends_with("gold-onyx.png"));
    }

    #[test]
    fn follow_space_wins_only_when_on() {
        assert_eq!(chosen("gold-navy", false, Some("gold-emerald")), "gold-navy");
        assert_eq!(chosen("gold-navy", true, Some("gold-emerald")), "gold-emerald");
        assert_eq!(chosen("nope", true, None), "gold-onyx");
    }

    #[test]
    fn style_buttons_cover_all_ten() {
        assert_eq!(FINISHES.chunks(PER_ROW).map(<[_]>::len).sum::<usize>(), 10);
    }

    #[test]
    fn no_bundle_write() {
        let data = Path::new("/Users/x/Library/Application Support/Onyx");
        let rec = record_path(data);
        assert!(rec.starts_with(data));
        assert!(!rec.to_string_lossy().contains(".app/"));
    }

    #[test]
    fn settings_default_is_the_first_finish() {
        assert_eq!(onyx_settings::unowned::APP_ICON_DEFAULT, FINISHES[0].slug);
    }
}
