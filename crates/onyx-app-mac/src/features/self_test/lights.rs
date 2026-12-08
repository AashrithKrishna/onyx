//! The window buttons (red, yellow, green) must never sit on a toolbar control: in each layout
//! mode, with the sidebar on either side, in a narrow window, and with the buttons laid out
//! wider than this Mac's (as another macOS version or display scaling makes them).

use objc2::{AnyThread, Message};
use objc2_app_kit::{NSControl, NSUserInterfaceItemIdentification as _, NSView, NSWindowButton};
use objc2_foundation::{NSRect, NSSize};

use super::steps::{b, cx};
use super::*;

const MODES: [&str; 3] = ["sidebar_toolbar", "only_sidebar", "collapsed_sidebar"];

fn rect_in_window(v: &NSView) -> NSRect {
    v.convertRect_toView(v.bounds(), None)
}

fn buttons() -> Vec<(&'static str, objc2::rc::Retained<objc2_app_kit::NSButton>)> {
    let w = b().window.clone();
    [
        ("close", NSWindowButton::CloseButton),
        ("minimise", NSWindowButton::MiniaturizeButton),
        ("zoom", NSWindowButton::ZoomButton),
    ]
    .into_iter()
    .filter_map(|(n, k)| w.standardWindowButton(k).map(|x| (n, x)))
    .collect()
}

/// Every visible control in the window's top strip (toolbar or sidebar row, and the address pill).
fn top_controls() -> Vec<(String, NSRect)> {
    fn walk(v: &NSView, out: &mut Vec<(String, NSRect)>) {
        if v.isHiddenOrHasHiddenAncestor() {
            return;
        }
        if let Some(c) = v.downcast_ref::<NSControl>() {
            let r = rect_in_window(c);
            if r.size.width > 0.5 && r.size.height > 0.5 {
                let name = objc2_app_kit::NSAccessibility::accessibilityLabel(c)
                    .map_or_else(|| "control".to_string(), |s| s.to_string());
                out.push((name, r));
            }
        }
        for s in v.subviews().iter() {
            walk(&s, out);
        }
    }
    let br = b();
    let mut out = Vec::new();
    let in_toolbar = unsafe { br.toolbar.superview() }.is_some();
    if in_toolbar {
        walk(&br.toolbar, &mut out);
    } else {
        walk(&br.sidebar.top_row(), &mut out);
        walk(&br.pill, &mut out);
    }
    out
}

fn overlaps(a: NSRect, b: NSRect) -> bool {
    // A point of slack: touching edges are not an overlap.
    a.origin.x + 1.0 < b.origin.x + b.size.width
        && b.origin.x + 1.0 < a.origin.x + a.size.width
        && a.origin.y + 1.0 < b.origin.y + b.size.height
        && b.origin.y + 1.0 < a.origin.y + a.size.height
}

fn set(key: &str, v: serde_json::Value) {
    cx().settings.borrow_mut().set_json(key, v).expect("layout setting");
}

fn apply(mode: &str, right: bool, size: (f64, f64)) {
    set("layout.mode", mode.into());
    set("layout.sidebar_right", right.into());
    set("layout.sidebar_width", 180.into());
    let br = b();
    br.window.setContentSize(NSSize::new(size.0, size.1));
    br.apply_layout(&cx().settings.borrow());
    if let Some(v) = br.window.contentView() {
        v.layoutSubtreeIfNeeded();
    }
    br.update_insets();
    if let Some(v) = br.window.contentView() {
        v.layoutSubtreeIfNeeded();
    }
}

/// A picture of the window's top strip drawn from the frames themselves (the hidden window's own
/// pixels come out flat): the three buttons as red, yellow and green discs, each toolbar control
/// as a blue box; a control touching a button is drawn red-outlined.
fn diagram(path: &std::path::Path, window_height: f64, lights: &[(String, NSRect)], controls: &[(String, NSRect)]) {
    use objc2_app_kit::{NSBezierPath, NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSGraphicsContext};
    use objc2_foundation::{NSDictionary, NSPoint};
    const SCALE: f64 = 3.0;
    let (w, h) = (440.0, 64.0);
    let (px_w, px_h) = ((w * SCALE) as isize, (h * SCALE) as isize);
    // SAFETY: null planes ask AppKit to allocate the buffer; 8-bit RGBA.
    let Some(rep) = (unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), px_w, px_h, 8, 4, true, false, NSDeviceRGBColorSpace, px_w * 4, 32)
    }) else { return };
    let Some(ctx) = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep) else { return };
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    NSColor::colorWithSRGBRed_green_blue_alpha(0.12, 0.12, 0.12, 1.0).setFill();
    NSBezierPath::fillRect(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(px_w as f64, px_h as f64)));
    // Window y (up) to picture y: the strip is the window's top `h` points.
    let to = |r: NSRect| NSRect::new(NSPoint::new(r.origin.x * SCALE, (r.origin.y - (window_height - h)) * SCALE), NSSize::new(r.size.width * SCALE, r.size.height * SCALE));
    for (name, r) in controls {
        let hit = lights.iter().any(|(_, l)| overlaps(*r, *l));
        let rect = to(*r);
        NSColor::colorWithSRGBRed_green_blue_alpha(0.25, 0.5, 0.95, 0.55).setFill();
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, 6.0, 6.0);
        path.fill();
        if hit {
            NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.0, 0.0, 1.0).setStroke();
            path.setLineWidth(3.0);
            path.stroke();
        }
        let _ = name;
    }
    for (name, r) in lights {
        let (red, green, blue) = match name.as_str() {
            "close" => (1.0, 0.37, 0.34),
            "minimise" => (1.0, 0.74, 0.18),
            _ => (0.16, 0.79, 0.25),
        };
        NSColor::colorWithSRGBRed_green_blue_alpha(red, green, blue, 1.0).setFill();
        NSBezierPath::bezierPathWithOvalInRect(to(*r)).fill();
    }
    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: a plain PNG encode of a finished bitmap.
    if let Some(png) = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) } {
        let _ = std::fs::write(path, png.to_vec());
    }
}

fn describe(rects: &[(String, NSRect)]) -> String {
    rects
        .iter()
        .map(|(n, r)| format!("{n} x {:.0}..{:.0} y {:.0}..{:.0}", r.origin.x, r.origin.x + r.size.width, r.origin.y, r.origin.y + r.size.height))
        .collect::<Vec<_>>()
        .join("; ")
}

thread_local! {
    /// Points the layout pretends the yellow and green buttons sit further right (the red stays),
    /// as another macOS version or display scaling lays them out.
    static SPREAD: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// The buttons' rectangles with the pretend spread applied (yellow once, green twice).
fn lights_now() -> Vec<(String, NSRect)> {
    let spread = SPREAD.with(std::cell::Cell::get);
    buttons()
        .into_iter()
        .map(|(n, x)| {
            let mut r = rect_in_window(&x);
            r.origin.x += spread * match n { "minimise" => 1.0, "zoom" => 2.0, _ => 0.0 };
            (n.to_string(), r)
        })
        .collect()
}

/// One scenario in two steps (the layout needs a moment to settle between them).
fn scenario(mode: &'static str, right: bool, size: (f64, f64), spread: f64, name: &'static str) -> [Step; 2] {
    [
        step("window buttons", "lay out", 100, move || {
            crate::features::window::set_test_lights_spread(spread);
            SPREAD.with(|s| s.set(spread));
            apply(mode, right, size);
            pass(format!("{mode}, right {right}, {} wide, spread {spread}", size.0))
        }),
        step("window buttons", name, 400, move || {
            let lights = lights_now();
            let controls = top_controls();
            let dir = super::with(|r| r.dir.clone());
            diagram(
                &dir.join(format!("lights-{mode}-{}-{}-{}.png", if right { "right" } else { "left" }, size.0, spread)),
                b().window.contentView().map_or(size.1, |v| v.bounds().size.height),
                &lights,
                &controls,
            );
            let bad: Vec<String> = controls
                .iter()
                .flat_map(|(cn, cr)| lights.iter().filter(move |(_, lr)| overlaps(*cr, *lr)).map(move |(ln, _)| format!("{cn} under {ln}")))
                .collect();
            let br = b();
            let row = br.sidebar.top_row();
            let rr = rect_in_window(&row);
            let detail = format!(
                "sidebar {:.0} pt on the {:?}{} (least {:.0}); row x {:.0}..{:.0}, inset {:.0}; buttons: {}; controls: {}",
                br.sidebar_width(),
                br.sidebar_edge(),
                if br.side.isCollapsed() { ", hidden" } else { "" },
                br.min_sidebar_width(),
                rr.origin.x,
                rr.origin.x + rr.size.width,
                b().lights_inset_in(&row),
                describe(&lights),
                describe(&controls)
            );
            crate::features::window::set_test_lights_spread(0.0);
            SPREAD.with(|s| s.set(0.0));
            expect(lights.len() == 3 && bad.is_empty(), detail.clone(), format!("{bad:?}; {detail}"))
        }),
    ]
}

/// Hiding and showing the sidebar by hand (Cmd-S) moves the toolbar under the window buttons and
/// away again: no step of it may leave a control under one.
fn hide_show_steps() -> Vec<Step> {
    use crate::features::window::{ChromeMode, set_chrome};
    let mut v = Vec::new();
    v.push(step("window buttons", "toolbar layout, sidebar hidden by hand: lay out", 100, || {
        apply("sidebar_toolbar", false, (900.0, 600.0));
        set_chrome(&cx(), ChromeMode::Hidden, false);
        pass("hidden")
    }));
    v.push(step("window buttons", "toolbar layout, sidebar hidden by hand: nothing under the buttons", 400, || {
        let (lights, controls) = (lights_now(), top_controls());
        let bad: Vec<String> = controls
            .iter()
            .flat_map(|(cn, cr)| lights.iter().filter(move |(_, lr)| overlaps(*cr, *lr)).map(move |(ln, _)| format!("{cn} under {ln}")))
            .collect();
        let dir = super::with(|r| r.dir.clone());
        diagram(&dir.join("lights-toolbar-sidebar-hidden.png"), b().window.contentView().map_or(600.0, |v| v.bounds().size.height), &lights, &controls);
        let detail = format!("buttons: {}; controls: {}", describe(&lights), describe(&controls));
        expect(!controls.is_empty() && bad.is_empty(), detail.clone(), format!("{bad:?}; {detail}"))
    }));
    v.push(step("window buttons", "toolbar layout, sidebar shown again: lay out", 100, || {
        set_chrome(&cx(), ChromeMode::Docked, false);
        pass("shown")
    }));
    v.push(step("window buttons", "toolbar layout, sidebar shown again: nothing under the buttons", 400, || {
        let (lights, controls) = (lights_now(), top_controls());
        let bad: Vec<String> = controls
            .iter()
            .flat_map(|(cn, cr)| lights.iter().filter(move |(_, lr)| overlaps(*cr, *lr)).map(move |(ln, _)| format!("{cn} under {ln}")))
            .collect();
        let detail = format!("buttons: {}; controls: {}", describe(&lights), describe(&controls));
        expect(bad.is_empty(), detail.clone(), format!("{bad:?}; {detail}"))
    }));
    v
}

/// The Little window's address bar sits below the title bar, clear of its window buttons.
fn little_steps() -> Vec<Step> {
    vec![
        step("window buttons", "Little window: open", 100, || {
            match crate::features::little_window::open(&cx(), None) {
                Some(id) => {
                    super::set_id("lights_little", id);
                    pass("opened")
                }
                None => fail("no Little window"),
            }
        }),
        step("window buttons", "Little window: the bar is clear of its window buttons", 500, || {
            let Some(l) = super::id("lights_little").and_then(crate::features::little_window::window) else {
                return fail("no Little window");
            };
            let panel = l.panel.clone();
            if let Some(v) = panel.contentView() {
                v.layoutSubtreeIfNeeded();
            }
            let lights: Vec<(String, NSRect)> = [
                ("close", NSWindowButton::CloseButton),
                ("minimise", NSWindowButton::MiniaturizeButton),
                ("zoom", NSWindowButton::ZoomButton),
            ]
            .into_iter()
            .filter_map(|(n, k)| panel.standardWindowButton(k).map(|x| (n.to_string(), rect_in_window(&x))))
            .collect();
            let bar = rect_in_window(&l.bar.view);
            let bad: Vec<&String> = lights.iter().filter(|(_, r)| overlaps(*r, bar)).map(|(n, _)| n).collect();
            let detail = format!("buttons: {}; bar x {:.0}..{:.0} y {:.0}..{:.0}", describe(&lights), bar.origin.x, bar.origin.x + bar.size.width, bar.origin.y, bar.origin.y + bar.size.height);
            panel.close();
            expect(lights.len() == 3 && bad.is_empty(), detail.clone(), format!("{bad:?} under the bar; {detail}"))
        }),
    ]
}

/// The top row's buttons are Nook's 30 pt and light up under the pointer (not when disabled).
fn top_button_steps() -> Vec<Step> {
    use crate::features::sidebar::hover_box::{BUTTON, HoverBox};
    fn boxes() -> Vec<objc2::rc::Retained<HoverBox>> {
        fn walk(v: &NSView, out: &mut Vec<objc2::rc::Retained<HoverBox>>) {
            if let Some(h) = v.downcast_ref::<HoverBox>() {
                out.push(h.retain());
            }
            for s in v.subviews().iter() {
                walk(&s, out);
            }
        }
        let mut out = Vec::new();
        walk(&b().sidebar.top_row(), &mut out);
        out
    }
    /// The colour of one pixel just inside the box's left edge (outside the button's own drawing).
    fn corner(h: &HoverBox) -> Option<objc2::rc::Retained<objc2_app_kit::NSColor>> {
        let r = h.bounds();
        let rep = h.bitmapImageRepForCachingDisplayInRect(r)?;
        h.cacheDisplayInRect_toBitmapImageRep(r, &rep);
        rep.colorAtX_y(4, rep.pixelsHigh() / 2)
    }
    vec![
        step("window buttons", "top row buttons are Nook's size, at least 30 pt", 200, || {
            let all = boxes();
            let small: Vec<String> = all
                .iter()
                .map(|h| h.frame().size)
                .filter(|s| s.width < BUTTON - 0.5 || s.height < BUTTON - 0.5)
                .map(|s| format!("{:.0}x{:.0}", s.width, s.height))
                .collect();
            expect(
                all.len() >= 3 && small.is_empty(),
                format!("{} buttons, none under {BUTTON} pt", all.len()),
                format!("{} buttons; too small: {small:?}", all.len()),
            )
        }),
        step("window buttons", "a hovered top row button gets a highlight; leaving removes it", 200, || {
            let all = boxes();
            // Back is disabled in this window, reload is not.
            let Some(live) = all.iter().find(|h| h.highlighted_if_hovered()) else {
                return fail("no enabled button in the row");
            };
            live.set_hovered(false);
            let before = corner(live);
            live.set_hovered(true);
            let during = corner(live);
            live.set_hovered(false);
            let after = corner(live);
            let dead = all.iter().find(|h| !h.highlighted_if_hovered());
            let dead_ok = dead.is_none_or(|h| {
                let a = corner(h);
                h.set_hovered(true);
                let b2 = corner(h);
                h.set_hovered(false);
                a == b2
            });
            expect(
                before.is_some() && before != during && before == after && dead_ok,
                "the highlight appears on hover and goes away; a disabled button shows none",
                format!("before {before:?}, during {during:?}, after {after:?}, disabled ok {dead_ok}"),
            )
        }),
        step("window buttons", "every small icon button sits in a hover box", 300, || {
            let _ = super::steps::rows(); // makes the row views
            // A second tab, so there is an awake background tab with a moon.
            super::steps::open("/p?t=Other", "Other");
            let _ = super::steps::rows();
            let want = ["prev", "next", "downloads", "new-space", "more", "space:", "close:", "sleep:"];
            let mut seen: Vec<String> = Vec::new();
            let mut bare: Vec<String> = Vec::new();
            fn walk(v: &NSView, want: &[&str], seen: &mut Vec<String>, bare: &mut Vec<String>) {
                if let Some(bt) = v.downcast_ref::<objc2_app_kit::NSButton>()
                    && let Some(id) = bt.identifier().map(|i| i.to_string())
                    && let Some(kind) = want.iter().find(|w| id.starts_with(**w))
                {
                    // SAFETY: a getter on the main thread.
                    let mut up = unsafe { bt.superview() };
                    let mut boxed = false;
                    while let Some(p) = up {
                        if p.downcast_ref::<HoverBox>().is_some() {
                            boxed = true;
                            break;
                        }
                        // SAFETY: as above.
                        up = unsafe { p.superview() };
                    }
                    if boxed {
                        seen.push((*kind).to_string());
                    } else {
                        bare.push(id);
                    }
                }
                for s in v.subviews().iter() {
                    walk(&s, want, seen, bare);
                }
            }
            walk(&b().sidebar.view(), &want, &mut seen, &mut bare);
            // (Previous, next, space buttons and More exist only with several spaces or a narrow row.)
            let missing: Vec<&&str> = want
                .iter()
                .filter(|w| ["downloads", "new-space", "close:"].contains(*w) && !seen.iter().any(|s| s == **w))
                .collect();
            expect(
                bare.is_empty() && missing.is_empty(),
                format!("{} buttons in hover boxes: {}", seen.len(), want.join(", ")),
                format!("bare: {bare:?}; none found for {missing:?}"),
            )
        }),
        step("window buttons", "a page to load", 500, || {
            super::steps::open("/p?t=Reload", "Reload");
            pass("opened")
        }),
        step("window buttons", "the reload arrow turns while the shown page loads, and stops when it finishes", 200, || {
            use crate::features::window::reload_spin::active;
            let Some(tab) = b().shown() else { return fail("no shown tab") };
            let was = active(&b().reload);
            b().handle(tab, onyx_engine::PageEvent::LoadStarted);
            let on = active(&b().reload);
            let kind = b().reload.layer().and_then(|l| {
                // SAFETY: a plain lookup; the animation is a property animation we added.
                unsafe { l.animationForKey(&objc2_foundation::NSString::from_str("onyx.reload")) }
                    .and_then(|a| a.downcast::<objc2_quartz_core::CAPropertyAnimation>().ok())
                    .and_then(|a| a.keyPath())
                    .map(|k| k.to_string())
            });
            // Laying out while it turns must not move the button.
            if let Some(v) = b().window.contentView() {
                v.layoutSubtreeIfNeeded();
            }
            let moved = b().reload.layer().is_some_and(|l| {
                let (f, v) = (l.frame(), b().reload.frame());
                (f.origin.x - v.origin.x).abs() > 0.5 || (f.origin.y - v.origin.y).abs() > 0.5
            });
            b().handle(tab, onyx_engine::PageEvent::LoadStarted);
            b().handle(tab, onyx_engine::PageEvent::LoadFailed { url: None, reason: String::new() });
            let off = !active(&b().reload);
            expect(
                !was && on && !moved && off && kind.as_deref() == Some("transform.rotation.z"),
                "turns on LoadStarted, stays put, stops on LoadFailed",
                format!("before {was}, on {on}, kind {kind:?}, moved {moved}, stopped {off}"),
            )
        }),
        step("window buttons", "with Reduce Motion on, the reload button pulses instead of turning", 200, || {
            use crate::features::window::reload_spin::active;
            let Some(tab) = b().shown() else { return fail("no shown tab") };
            b().handle(tab, onyx_engine::PageEvent::LoadFinished);
            super::other_macs::set_accessibility(false, false, true);
            b().handle(tab, onyx_engine::PageEvent::LoadStarted);
            let kind = b().reload.layer().and_then(|l| {
                // SAFETY: as above.
                unsafe { l.animationForKey(&objc2_foundation::NSString::from_str("onyx.reload")) }
                    .and_then(|a| a.downcast::<objc2_quartz_core::CAPropertyAnimation>().ok())
                    .and_then(|a| a.keyPath())
                    .map(|k| k.to_string())
            });
            b().handle(tab, onyx_engine::PageEvent::LoadFinished);
            let off = !active(&b().reload);
            super::other_macs::set_accessibility(false, false, false);
            expect(
                off && kind.as_deref() == Some("opacity"),
                "an opacity pulse, gone when loading ends",
                format!("kind {kind:?}, stopped {off}"),
            )
        }),
    ]
}

/// The launch case: the room is measured before the buttons are placed (it comes out 0) and no
/// resize follows. The window coming to the front must measure it again, with no manual call.
fn launch_steps() -> Vec<Step> {
    vec![
        step("window buttons", "a bad first measure is fixed when the window comes to the front", 100, || {
            set("layout.mode", "only_sidebar".into());
            set("layout.sidebar_right", false.into());
            let br = b();
            br.apply_layout(&cx().settings.borrow());
            br.sidebar.set_lights_inset(0.0);
            // SAFETY: posting a standard AppKit notification for our own window.
            unsafe {
                objc2_foundation::NSNotificationCenter::defaultCenter().postNotificationName_object(
                    objc2_app_kit::NSWindowDidBecomeMainNotification,
                    Some(&br.window),
                )
            };
            pass("posted")
        }),
        step("window buttons", "no control sits under the window buttons after that", 500, || {
            if let Some(v) = b().window.contentView() {
                v.layoutSubtreeIfNeeded();
            }
            let (lights, controls) = (lights_now(), top_controls());
            let hits: Vec<_> = controls
                .iter()
                .filter(|(_, c)| lights.iter().any(|(_, l)| overlaps(*c, *l)))
                .map(|(n, _)| n.clone())
                .collect();
            let row = b().sidebar.top_row();
            let rf = rect_in_window(&row);
            let info = format!("inset now {:.0}, measured {:.0}, row x {:.0} w {:.0}, lights {}, controls {}", b().lights_inset_in(&row), b().lights_inset_in(&row), rf.origin.x, rf.size.width, describe(&lights), describe(&controls));
            expect(hits.is_empty(), format!("the top row clears the buttons ({info})"), format!("under the buttons: {hits:?} ({info})"))
        }),
    ]
}

pub fn steps() -> Vec<Step> {
    let mut v = launch_steps();
    v.extend(hide_show_steps());
    v.extend(top_button_steps());
    v.extend(little_steps());
    for mode in MODES {
        for right in [false, true] {
            for (size, label) in [((1280.0, 800.0), "wide"), ((520.0, 600.0), "narrow")] {
                let name: &'static str = Box::leak(format!("{mode}, sidebar {}, {label} window", if right { "right" } else { "left" }).into_boxed_str());
                v.extend(scenario(mode, right, size, 0.0, name));
            }
        }
        // As another macOS version lays them out: wider apart than here.
        let name: &'static str = Box::leak(format!("{mode}, buttons spread 16 pt wider, narrow window").into_boxed_str());
        v.extend(scenario(mode, false, (520.0, 600.0), 16.0, name));
        let name: &'static str = Box::leak(format!("{mode}, sidebar right, buttons spread 16 pt wider").into_boxed_str());
        v.extend(scenario(mode, true, (1280.0, 800.0), 16.0, name));
    }
    v.push(step("window buttons", "put the layout back", 200, || {
        set("layout.mode", "sidebar_toolbar".into());
        set("layout.sidebar_right", false.into());
        set("layout.sidebar_width", 260.into());
        let br = b();
        br.window.setContentSize(NSSize::new(1280.0, 800.0));
        br.apply_layout(&cx().settings.borrow());
        let _ = br.window.retain();
        pass("restored")
    }));
    v
}
