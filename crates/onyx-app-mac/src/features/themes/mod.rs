//! Step 5a: space themes in Zen's model.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-5a.md`.
//!
//! Paints the current space's theme behind the sidebar and page (through the window's
//! backdrop), keeps the sidebar's text readable on it (light or dark appearance, plus a scrim
//! when the gradient alone can't reach 4.5:1, or 7:1 with Increase Contrast), and opens the
//! theme editor from the View menu and each space's context menu. A `.theme` file dropped on the
//! sidebar applies to the current space.

pub(crate) mod advanced;
pub(crate) mod background;
pub(crate) mod browse;
pub(crate) mod dev;
pub(crate) mod editor;
pub(crate) mod model;
pub(crate) mod preview;
pub(crate) mod schedule;
pub(crate) mod store;
mod views;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBox, NSColor, NSDragOperation, NSDraggingInfo,
    NSEventModifierFlags, NSMenu, NSMenuItem, NSPasteboardTypeFileURL, NSView,
    NSWindowDelegate, NSWindowOrderingMode, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_foundation::{NSArray, NSSize, NSString};
use onyx_browser::Event;
use onyx_core::theme::contrast::{WCAG_AA, WCAG_AAA};
use onyx_core::theme::SpaceTheme;
use onyx_core::theme::gradient::{Env, Resolved};
use onyx_settings::{Key, Registry as Settings};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::look::{round_corners, rounded_box};
use crate::features::window::theme_look::{
    Look, look, scrim, set_increase_contrast, set_look, text_warnings,
};
use crate::features::window::browser;
use crate::features::{Feature, MenuItem};

pub struct Themes;

pub static FEATURE: Themes = Themes;

const EDIT: &str = "themes.edit";
const ADVANCED: &str = "themes.advanced";
const BROWSE: &str = "themes.browse";
/// The sidebar's widest (its split item's maximum): the scrim check covers it at any width.
const SIDEBAR_MAX: f64 = 420.0;

struct Keys {
    dark_style: Key<String>,
    dark_mode_bias: Key<f64>,
    use_system_colors: Key<bool>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

fn keys() -> &'static Keys {
    KEYS.get().expect("theme settings are registered before install")
}

struct State {
    /// The theme's sidebar tint, under the scrim.
    tint: Retained<NSBox>,
    /// Under the sidebar's text when the gradient needs it.
    scrim: Retained<NSBox>,
    target: Retained<Target>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

impl Feature for Themes {
    fn register_settings(&self, settings: &mut Settings) {
        let _ = KEYS.set(Keys {
            dark_style: settings.register(
                "theme.dark_style",
                "default".to_string(),
                "Dark theme style",
                &["theme", "dark", "night", "colourful", "colorful", "oled"],
            ),
            dark_mode_bias: settings.register(
                "theme.dark_mode_bias",
                0.3,
                "Dark mode bias for automatic themes",
                &["theme", "dark", "light", "auto"],
            ),
            use_system_colors: settings.register(
                "theme.use_system_colors",
                false,
                "Automatic themes follow the system's light or dark",
                &["theme", "system", "appearance", "dark", "light"],
            ),
        });
    }

    fn install(&self, cx: &AppContext) {
        let mtm = cx.mtm;
        if let Some(style) = store::Saved::load(&cx.data_dir).dark_style {
            cx.settings.borrow_mut().set(&keys().dark_style, style);
        }
        // SAFETY: NSObject's `init`.
        let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
        let scrim = rounded_box(mtm, &NSColor::clearColor(), 0.0, NSSize::ZERO);
        scrim.setHidden(true);
        let tint = rounded_box(mtm, &NSColor::clearColor(), 0.0, NSSize::ZERO);
        tint.setHidden(true);
        if let Some(b) = browser() {
            let sidebar = b.sidebar.view();
            // Pinned to the sidebar's edges, not given a frame: a frame in a constraint-based
            // stack becomes required width and height constants, which held the sidebar at the
            // width it had when this was added (268 pt) however narrow it was set.
            // Below everything: the tint first, then the scrim over it.
            sidebar.addSubview_positioned_relativeTo(&tint, NSWindowOrderingMode::Below, None);
            sidebar.addSubview_positioned_relativeTo(&scrim, NSWindowOrderingMode::Above, Some(&tint));
            for v in [&tint, &scrim] {
                v.setTranslatesAutoresizingMaskIntoConstraints(false);
                v.leadingAnchor().constraintEqualToAnchor(&sidebar.leadingAnchor()).setActive(true);
                v.trailingAnchor().constraintEqualToAnchor(&sidebar.trailingAnchor()).setActive(true);
                v.topAnchor().constraintEqualToAnchor(&sidebar.topAnchor()).setActive(true);
                v.bottomAnchor().constraintEqualToAnchor(&sidebar.bottomAnchor()).setActive(true);
            }
            b.backdrop.set_on_resolved(Box::new(on_resolved));
        }
        // A `.theme` file dropped on the sidebar (the page's web view takes its own drops).
        // SAFETY: the pasteboard type is an immutable extern static.
        let types = NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]);
        cx.window.registerForDraggedTypes(&types);
        // The window's delegate stays `Actions` (it handles closing and key changes); it
        // forwards `.theme` drops to `drag_entered` and `perform_drop` below.
        // SAFETY: `Target` implements `accessibilityChanged:` and lives for the app's life;
        // the notification name is an immutable extern static.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .addObserver_selector_name_object(
                    &target,
                    sel!(accessibilityChanged:),
                    Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                    None,
                );
        }
        STATE.with(|s| *s.borrow_mut() = Some(State { tint, scrim, target }));
        apply_current(cx);
        #[cfg(debug_assertions)]
        debug_hooks(cx);
        if crate::features::settings_ui::is_main(cx) {
            schedule::start();
            schedule::evaluate(cx);
            prune_images(cx, std::time::Duration::ZERO);
            crate::features::settings_ui::contribute(
                onyx_settings::Tab::Appearance,
                Box::new(settings_body),
            );
        }
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![
            MenuItem {
                menu: "View",
                title: "Edit space theme…".into(),
                key: String::new(),
                modifiers: NSEventModifierFlags::empty(),
                action: EDIT,
            },
            MenuItem {
                menu: "View",
                title: "Theme editor…".into(),
                key: String::new(),
                modifiers: NSEventModifierFlags::empty(),
                action: ADVANCED,
            },
            MenuItem {
                menu: "View",
                title: "Browse themes…".into(),
                key: String::new(),
                modifiers: NSEventModifierFlags::empty(),
                action: BROWSE,
            },
        ]
    }

    fn space_menu(&self, cx: &AppContext, space: Uuid, menu: &NSMenu) {
        let Some(target) = STATE.with(|s| s.borrow().as_ref().map(|s| s.target.clone())) else {
            return;
        };
        // SAFETY: `Target` implements `editTheme:`.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(cx.mtm),
                &NSString::from_str("Edit theme…"),
                Some(sel!(editTheme:)),
                &NSString::from_str(""),
            )
        };
        let id = NSString::from_str(&space.to_string());
        // SAFETY: `editTheme:` reads the represented object back as an NSString; the target
        // lives for the app's life.
        unsafe {
            item.setTarget(Some(&*target as &AnyObject));
            item.setRepresentedObject(Some(&id as &AnyObject));
        }
        menu.addItem(&item);
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if matches!(action, "settings.changed:ui.accent" | "settings.changed:layout.tab_density") {
            apply_current(cx);
            return false;
        }
        let space = cx.controller.borrow().current_space();
        match action {
            EDIT => editor::show(cx, space, None),
            ADVANCED => open_full_editor(cx),
            BROWSE => browse::open(cx),
            _ => return false,
        }
        true
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        match event {
            Event::SpaceChanged(space) => {
                if let Some(e) = editor::current()
                    && e.space != *space
                {
                    e.close();
                }
                if let Some(a) = advanced::current()
                    && a.space != *space
                {
                    a.window.close();
                }
                apply_current_with(cx, true);
            }
            Event::TreeChanged => apply_current(cx),
            _ => {}
        }
    }
}

/// Opens the full theme editor on the current space.
pub(crate) fn open_full_editor(cx: &AppContext) {
    let space = cx.controller.borrow().current_space();
    if let Some(e) = editor::current() {
        e.close();
    }
    advanced::show(cx, space);
}

/// Settings, Appearance: a way into the full theme editor, as a card like the others.
fn settings_body(cx: &AppContext) -> Retained<NSView> {
    use objc2_app_kit::NSButton;
    let mtm = cx.mtm;
    let target = STATE.with(|s| s.borrow().as_ref().map(|s| s.target.clone()));
    // SAFETY: `Target` implements `openThemeEditor:` and lives for the app's life.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str("Open the theme editor…"),
            target.as_deref().map(|t| t as &AnyObject),
            Some(sel!(openThemeEditor:)),
            mtm,
        )
    };
    objc2_app_kit::NSAccessibility::setAccessibilityLabel(
        &*button,
        Some(&NSString::from_str("Open the theme editor")),
    );
    // SAFETY: `Target` implements `browseThemes:` and lives for the app's life.
    let browse = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str("Browse themes…"),
            target.as_deref().map(|t| t as &AnyObject),
            Some(sel!(browseThemes:)),
            mtm,
        )
    };
    objc2_app_kit::NSAccessibility::setAccessibilityLabel(&*browse, Some(&NSString::from_str("Browse themes")));
    let store_row = crate::features::settings_ui::window::simple_row(
        mtm,
        "Theme store",
        "Free themes to install, and apply to this space.",
        &[&browse],
    );
    let row = crate::features::settings_ui::window::simple_row(
        mtm,
        "Theme editor",
        "Colours, text, rows, a background image, schedules and a theme file for each space.",
        &[&button],
    );
    crate::features::settings_ui::window::titled_card(mtm, "Themes", &[store_row, row])
}

/// For checking the paint and the editor without sending input: `ONYX_DEBUG_THEME=<file>`
/// loads a `.theme` onto the current space; `ONYX_DEBUG_THEME_EDITOR=1` opens the editor.
/// Debug builds only: a stray variable must not write a theme onto a user's space.
#[cfg(debug_assertions)]
fn debug_hooks(cx: &AppContext) {
    if let Some(path) = std::env::var_os("ONYX_DEBUG_THEME") {
        let space = cx.controller.borrow().current_space();
        editor::load_into(cx.mtm, space, std::path::Path::new(&path));
        apply_current(cx);
    }
    if std::env::var_os("ONYX_DEBUG_THEME_EDITOR").is_some() {
        let when = dispatch2::DispatchTime::try_from(std::time::Duration::from_millis(1500))
            .unwrap_or(dispatch2::DispatchTime::NOW);
        let _ = dispatch2::DispatchQueue::main().after(when, || {
            if let Some(cx) = crate::context::context() {
                let space = cx.controller.borrow().current_space();
                editor::show(&cx, space, None);
            }
        });
    }
}

/// Every stored background image some theme still names: the spaces' themes (deleted ones
/// too, until the tree drops them), what Undo and Redo would restore, schedules, your presets,
/// and what an open editor holds (its current theme and the one it opened with). `None` when
/// a sidecar exists but can't be read, so nothing is pruned on a guess.
fn referenced_images(cx: &AppContext) -> Option<std::collections::HashSet<String>> {
    let mut themes: Vec<SpaceTheme> = {
        let c = cx.controller.borrow();
        let mut t: Vec<SpaceTheme> = c.tree().spaces.iter().filter_map(|s| s.theme.clone()).collect();
        t.extend(c.stack_themes());
        t
    };
    if let Some(a) = advanced::current() {
        themes.push(a.theme.borrow().clone());
        themes.extend(a.original_theme());
    }
    if let Some(e) = editor::current() {
        themes.push(e.theme.borrow().clone());
        themes.extend(e.original_theme());
    }
    named_images(&cx.data_dir, themes)
}

/// The images named by `themes` plus every schedule and preset in `data_dir`; `None` when
/// either file is there but unreadable.
fn named_images(
    data_dir: &std::path::Path,
    mut themes: Vec<SpaceTheme>,
) -> Option<std::collections::HashSet<String>> {
    let schedules = schedule::try_load(data_dir)
        .inspect_err(|e| eprintln!("onyx: theme images kept, schedules unreadable: {e}"))
        .ok()?;
    let saved = store::Saved::try_load(data_dir)
        .inspect_err(|e| eprintln!("onyx: theme images kept, presets unreadable: {e}"))
        .ok()?;
    for s in schedules.into_values() {
        themes.extend(s.first);
        themes.extend(s.second);
    }
    themes.extend(saved.presets.into_iter().map(|p| p.theme));
    Some(
        themes
            .into_iter()
            .filter_map(|t| t.overrides.background.map(|b| b.image))
            .collect(),
    )
}

/// Deletes stored images no theme names any more (older than `min_age`).
pub(crate) fn prune_images(cx: &AppContext, min_age: std::time::Duration) -> usize {
    referenced_images(cx).map_or(0, |named| background::prune(&cx.data_dir, &named, min_age))
}

/// The space an editor (the popover or the full window) is editing, if one is open.
pub(crate) fn editing_space() -> Option<Uuid> {
    editor::current()
        .map(|e| e.space)
        .or_else(|| advanced::current().map(|a| a.space))
}

pub(crate) fn env(cx: &AppContext) -> Env {
    let s = cx.settings.borrow();
    let k = keys();
    Env {
        dark_style: editor::dark_style_of(&s.get(&k.dark_style)),
        dark_mode_bias: s.get(&k.dark_mode_bias),
        use_system_colors: s.get(&k.use_system_colors),
        ..Env::default()
    }
}

/// Paints the current space: the editor's live theme while it edits this space, else the
/// space's own theme (or one made from its accent).
fn apply_current(cx: &AppContext) {
    apply_current_with(cx, false);
}

/// With `switching`, a background image that isn't decoded yet is decoded off the main thread
/// and appears when ready, so a space switch never stalls on it.
fn apply_current_with(cx: &AppContext, switching: bool) {
    let Some(b) = browser() else { return };
    let space = cx.controller.borrow().current_space();
    let theme = match (editor::current(), advanced::current()) {
        (_, Some(a)) if a.space == space => a.theme.borrow().clone(),
        (Some(e), _) if e.space == space => e.theme.borrow().clone(),
        _ => {
            let c = cx.controller.borrow();
            match c.tree().space(space) {
                Some(s) => onyx_browser::tint::space_theme(s),
                None => return,
            }
        }
    };
    // The overrides first: the backdrop's resolve reads them for the sidebar's scrim.
    apply_look(cx, &b, &theme, switching);
    b.backdrop.set_theme(theme, env(cx));
    if let Some(r) = b.backdrop.resolved() {
        on_resolved(&r);
    }
    warm_ring(cx);
}

/// Decodes the images of the spaces within two places of the current one, off the main thread,
/// so swiping to them finds the picture ready.
fn warm_ring(cx: &AppContext) {
    let c = cx.controller.borrow();
    let ordered = c.tree().ordered_spaces();
    let Some(at) = ordered.iter().position(|s| s.id == c.current_space()) else {
        return;
    };
    for s in &ordered[at.saturating_sub(2)..(at + 3).min(ordered.len())] {
        if let Some(bg) = s.theme.as_ref().and_then(|t| t.overrides.background.as_ref()) {
            background::warm(&cx.data_dir, bg, image_ready);
        }
    }
}

/// A warmed image landed: shows it if it is the current space's and isn't up yet.
fn image_ready() {
    let (Some(cx), Some(b)) = (crate::context::context(), browser()) else {
        return;
    };
    let wanted = {
        let c = cx.controller.borrow();
        c.tree()
            .space(c.current_space())
            .and_then(|s| s.theme.as_ref()?.overrides.background.clone())
    };
    if wanted.is_some_and(|bg| background::is_cached(&bg)) && !b.backdrop.has_background() {
        apply_current_with(&cx, true);
    }
}

/// Everything a theme's overrides change besides the gradient: tones, row height, radius,
/// the sidebar tint, the background image and the interface font.
fn apply_look(
    cx: &AppContext,
    b: &crate::features::window::Browser,
    theme: &SpaceTheme,
    switching: bool,
) {
    let text = |k: &str| {
        cx.settings
            .borrow()
            .value_json(k)
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    };
    let next = Look::from(&theme.overrides).with_globals(&text("ui.accent"), &text("layout.tab_density"));
    let changed = next != look();
    set_look(next);
    round_corners(&b.content, next.radius);
    let paint = theme
        .overrides
        .background
        .as_ref()
        .and_then(|bg| {
            if switching {
                background::cached_or_warm(&cx.data_dir, bg, image_ready)
            } else {
                background::load(cx.mtm, &cx.data_dir, bg)
            }
        });
    b.backdrop.set_background(paint);
    STATE.with(|st| {
        if let Some(st) = &*st.borrow() {
            match next.tint {
                Some(t) => {
                    st.tint.setFillColor(&NSColor::colorWithSRGBRed_green_blue_alpha(
                        t[0],
                        t[1],
                        t[2],
                        next.tint_alpha,
                    ));
                    st.tint.setHidden(false);
                }
                None => st.tint.setHidden(true),
            }
        }
    });
    crate::features::ai::follow_theme();
    crate::context::set_theme_font(theme.overrides.font.clone());
    crate::features::fonts::apply(cx);
    if changed {
        b.refresh_strip_height();
        b.sidebar.reload();
        redraw(&b.sidebar.view());
    }
}

/// Warnings about text colours the user picked: (what, worst ratio) under 4.5:1.
pub(crate) fn contrast_warnings() -> Vec<(&'static str, f64)> {
    let Some(b) = browser() else { return Vec::new() };
    let Some(r) = b.backdrop.resolved() else {
        return Vec::new();
    };
    let width = b.window.frame().size.width.max(1.0);
    text_warnings(&r, (SIDEBAR_MAX / width).min(1.0), &look())
}

fn set_dark_style(key: &str) {
    let Some(cx) = crate::context::context() else {
        return;
    };
    cx.settings
        .borrow_mut()
        .set(&keys().dark_style, key.to_string());
    let mut saved = store::Saved::load(&cx.data_dir);
    saved.dark_style = Some(key.to_string());
    if let Err(err) = saved.save(&cx.data_dir) {
        eprintln!("onyx: couldn't save the dark style: {err}");
    }
    apply_current(&cx);
}

fn increase_contrast() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast()
}

/// The sidebar follows the theme: light or dark appearance, and a scrim under its text when
/// the gradient needs one.
fn on_resolved(resolved: &Resolved) {
    let Some(b) = browser() else { return };
    let sidebar = b.sidebar.view();
    // SAFETY: the appearance names are immutable extern statics.
    let name = unsafe {
        if resolved.dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    sidebar.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    let high = increase_contrast();
    set_increase_contrast(high);
    let width = b.window.frame().size.width.max(1.0);
    let target = if high { WCAG_AAA } else { WCAG_AA };
    let s = scrim(resolved, (SIDEBAR_MAX / width).min(1.0), target, &look());
    STATE.with(|st| {
        if let Some(st) = &*st.borrow() {
            match s {
                Some(s) => {
                    st.scrim.setFillColor(&NSColor::colorWithSRGBRed_green_blue_alpha(
                        s.rgb.0 / 255.0,
                        s.rgb.1 / 255.0,
                        s.rgb.2 / 255.0,
                        s.alpha,
                    ));
                    st.scrim.setHidden(false);
                }
                None => st.scrim.setHidden(true),
            }
        }
    });
    set_warning(s.is_some());
    redraw(&sidebar);
    crate::features::ai::follow_theme();
}

/// What the sidebar paints under its text, bottom first (the theme's tint, then the scrim when
/// the gradient needs one), and its light or dark appearance: a column beside the page (the
/// assistant) paints the same, so it reads as the sidebar's twin.
pub(crate) fn sidebar_backing() -> (Vec<Retained<NSColor>>, Option<Retained<NSAppearance>>) {
    let fills = STATE.with(|st| {
        st.borrow().as_ref().map_or_else(Vec::new, |st| {
            [&st.tint, &st.scrim]
                .into_iter()
                .filter(|b| !b.isHidden())
                .map(|b| b.fillColor())
                .collect()
        })
    });
    let appearance = browser().and_then(|b| b.sidebar.view().appearance());
    (fills, appearance)
}

fn set_warning(on: bool) {
    if let Some(e) = editor::current() {
        e.set_warning(on);
    }
}

/// Whether the current paint needs the scrim (for the editor's note).
fn scrim_needed() -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|s| !s.scrim.isHidden()))
}

/// Dynamic colours re-resolve on draw; Increase Contrast changes them without an appearance
/// change, so mark the whole sidebar.
fn redraw(view: &NSView) {
    view.setNeedsDisplay(true);
    for v in view.subviews().iter() {
        redraw(&v);
    }
}

/// File URLs on a drag's pasteboard.
fn dropped_paths(info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
    let pb = info.draggingPasteboard();
    let Some(items) = pb.pasteboardItems() else {
        return Vec::new();
    };
    items
        .iter()
        // SAFETY: the pasteboard type is an immutable extern static.
        .filter_map(|i| i.stringForType(unsafe { NSPasteboardTypeFileURL }))
        .filter_map(|s| url::Url::parse(&s.to_string()).ok())
        .filter_map(|u| u.to_file_path().ok())
        .collect()
}

define_class!(
    /// The space menu's "Edit theme…", the window's `.theme` drop, and accessibility changes.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxThemesTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSWindowDelegate for Target {}

    impl Target {
        #[unsafe(method(editTheme:))]
        fn edit_theme(&self, sender: Option<&NSMenuItem>) {
            let space = sender
                .and_then(|i| i.representedObject())
                .and_then(|o| o.downcast::<NSString>().ok())
                .and_then(|s| Uuid::parse_str(&s.to_string()).ok());
            let (Some(cx), Some(space)) = (crate::context::context(), space) else {
                return;
            };
            // Point at the sidebar's space buttons.
            editor::show(&cx, space, None);
        }

        #[unsafe(method(openThemeEditor:))]
        fn open_theme_editor(&self, _sender: Option<&AnyObject>) {
            if let Some(cx) = crate::context::context() {
                open_full_editor(&cx);
            }
        }

        #[unsafe(method(browseThemes:))]
        fn browse_themes(&self, _sender: Option<&AnyObject>) {
            if let Some(cx) = crate::context::context() {
                browse::open(&cx);
            }
        }

        #[unsafe(method(accessibilityChanged:))]
        fn accessibility_changed(&self, _n: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.backdrop.refresh();
                if let Some(r) = b.backdrop.resolved() {
                    on_resolved(&r);
                }
            }
        }

    }
);

/// A drag over the window: copy when it carries a `.theme` file or a PDF.
pub(crate) fn drag_entered(info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
    let paths = dropped_paths(info);
    let pdf = |p: &std::path::PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if store::theme_path(&paths).is_some() || paths.iter().any(pdf) || paths.iter().any(|p| crate::features::docs::ENABLED && crate::features::docs::import::is_doc_file(p)) {
        NSDragOperation::Copy
    } else {
        NSDragOperation::None
    }
}

/// A drop on the window: a `.theme` file opens in the editor for the current space.
pub(crate) fn perform_drop(mtm: MainThreadMarker, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
    let paths = dropped_paths(info);
    // PDFs dropped on the window open in the viewer, a tab each.
    let opened = paths.iter().filter(|p| crate::features::pdf::open_file(p)).count();
    if opened > 0 {
        return true;
    }
    // Word, Markdown and RTF files become new docs.
    let docs = paths.iter().filter(|p| crate::features::docs::ENABLED && crate::features::docs::word::open_file(p)).count();
    if docs > 0 {
        return true;
    }
    let found = store::theme_path(&paths).zip(crate::context::context());
    if let Some((path, cx)) = &found {
        let space = cx.controller.borrow().current_space();
        if let Some(e) = editor::current() {
            e.close();
        }
        editor::load_into(mtm, space, path);
    }
    found.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::theme::overrides::{Background, Fit};

    fn with_image(name: &str) -> SpaceTheme {
        let mut t = SpaceTheme::default();
        t.overrides.background = Some(Background {
            image: name.to_owned(),
            fit: Fit::Cover,
            blur: 0.0,
            dim: 0.0,
        });
        t
    }

    #[test]
    fn named_images_include_presets_and_schedules() {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = store::Saved::default();
        saved.add(with_image("preset.png"));
        saved.save(dir.path()).unwrap();
        let mut all = schedule::Schedules::new();
        all.insert(
            Uuid::new_v4().to_string(),
            onyx_core::theme::schedule::Schedule {
                first: Some(with_image("day.png")),
                ..Default::default()
            },
        );
        schedule::save(dir.path(), &all).unwrap();
        let named = named_images(dir.path(), vec![with_image("tree.png")]).unwrap();
        for n in ["preset.png", "day.png", "tree.png"] {
            assert!(named.contains(n), "{n}");
        }
    }

    #[test]
    fn an_unreadable_sidecar_means_no_prune() {
        let dir = tempfile::tempdir().unwrap();
        assert!(named_images(dir.path(), vec![]).is_some());
        std::fs::write(dir.path().join("theme-presets.json"), "{ truncated").unwrap();
        assert!(named_images(dir.path(), vec![]).is_none());
        std::fs::remove_file(dir.path().join("theme-presets.json")).unwrap();
        std::fs::write(dir.path().join("theme-schedules.json"), "[1,").unwrap();
        assert!(named_images(dir.path(), vec![]).is_none());
    }
}
