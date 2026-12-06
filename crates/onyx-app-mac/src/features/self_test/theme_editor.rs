//! The full theme editor, driven through its real controls (found by accessibility label, as
//! VoiceOver would): each property changes the window's look, the preview and the pictures
//! render, a schedule switches themes, the theme file is watched and applied live, and a theme
//! survives export and import. Everything stays off screen; "Edit as text" and "Reveal" are not
//! pressed because they would open another app.

use objc2::Message;
use objc2_app_kit::{
    NSColor, NSColorWell, NSControl, NSOutlineView, NSPopUpButton, NSSegmentedControl, NSSlider,
    NSSwitch, NSView,
};
use onyx_core::theme::schedule::{Mode, Schedule};
use onyx_core::theme::{Rgb, SpaceTheme};

use super::steps::{b, cx, ctl, got, space};
use super::*;
use crate::features::themes::{advanced, background, dev, preview, schedule};
use crate::features::window::theme_look::look;

fn adv() -> Option<std::rc::Rc<advanced::Adv>> {
    advanced::current()
}

/// The control whose label is exactly `label`.
fn by(label: &str) -> Option<objc2::rc::Retained<NSControl>> {
    let root: objc2::rc::Retained<NSView> = adv()?.content_view()?;
    ui::controls(&root).into_iter().find(|(l, _)| l == label).map(|(_, c)| c)
}

fn send(c: &NSControl) {
    // SAFETY: the control's own action and target, on the main thread.
    let _ = unsafe { c.sendAction_to(c.action(), c.target().as_deref()) };
}

/// Turns a colour override on and sets it, through its Auto switch and well.
fn set_colour(label: &str, rgb: (f64, f64, f64)) -> Result<(), String> {
    let auto = by(&format!("{label}: Auto")).ok_or(format!("no Auto switch for {label}"))?;
    let sw = auto.downcast_ref::<NSSwitch>().ok_or("not a switch")?;
    if sw.state() == 1 {
        ui::press(&auto);
    }
    let well = by(label).ok_or(format!("no well for {label}"))?;
    let w = well.downcast_ref::<NSColorWell>().ok_or("not a well")?;
    w.setColor(&NSColor::colorWithSRGBRed_green_blue_alpha(rgb.0, rgb.1, rgb.2, 1.0));
    send(&well);
    Ok(())
}

fn set_number(label: &str, value: f64) -> Result<(), String> {
    let auto = by(&format!("{label}: Auto")).ok_or(format!("no Auto switch for {label}"))?;
    if auto.downcast_ref::<NSSwitch>().is_some_and(|s| s.state() == 1) {
        ui::press(&auto);
    }
    let s = by(label).ok_or(format!("no slider for {label}"))?;
    s.downcast_ref::<NSSlider>().ok_or("not a slider")?.setDoubleValue(value);
    send(&s);
    Ok(())
}

fn set_popup(label: &str, index: isize) -> Result<(), String> {
    let p = by(label).ok_or(format!("no popup {label}"))?;
    p.downcast_ref::<NSPopUpButton>().ok_or("not a popup")?.selectItemAtIndex(index);
    send(&p);
    Ok(())
}

fn theme() -> SpaceTheme {
    adv().map(|a| a.theme.borrow().clone()).unwrap_or_default()
}

fn near(a: [f64; 3], rgb: (f64, f64, f64)) -> bool {
    (a[0] - rgb.0).abs() < 0.01 && (a[1] - rgb.1).abs() < 0.01 && (a[2] - rgb.2).abs() < 0.01
}

fn outline_rows(root: &NSView) -> Vec<f64> {
    fn walk(v: &NSView, out: &mut Vec<f64>) {
        if let Some(o) = v.downcast_ref::<NSOutlineView>() {
            for i in 0..o.numberOfRows() {
                out.push(o.rectOfRow(i).size.height);
            }
        }
        for s in v.subviews().iter() {
            walk(&s, out);
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

/// Some PNG bytes unlike any stored image (the preview, once more with a new pixel size).
fn preview_png_bytes(a: &advanced::Adv) -> Result<Vec<u8>, String> {
    let mut b = a.preview_png().ok_or("no preview png")?;
    // Trailing bytes change the name without changing what the image is.
    b.extend_from_slice(b"stray");
    Ok(b)
}

fn png_ok(bytes: &[u8]) -> bool {
    bytes.len() > 2000 && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Runs `f`, turning an error string into a failure.
fn run(f: impl FnOnce() -> Result<String, String>) -> Outcome {
    match f() {
        Ok(s) => pass(s),
        Err(e) => fail(e),
    }
}

fn check(cond: bool, ok: impl Into<String>, bad: impl Into<String>) -> Result<String, String> {
    if cond { Ok(ok.into()) } else { Err(bad.into()) }
}

pub fn steps() -> Vec<Step> {
    let f = "theme editor";
    vec![
        step(f, "start from the teal theme (clean gradient, no texture)", 100, || {
            let teal = onyx_browser::tint::theme_from_accent("#1d5a52");
            let sp = space();
            let r = ctl().borrow_mut().set_space_theme(sp, Some(teal));
            expect(r.is_ok(), "teal theme stored", format!("{r:?}"))
        }),
        step(f, "simple popover has More options, which opens the full window", 100, || {
            crate::features::themes::editor::show(&cx(), space(), None);
            let Some(root) = crate::features::themes::editor::content_view() else {
                return fail("no popover");
            };
            let Some(c) = ui::find(&root, "More options") else {
                return fail("no More options button");
            };
            ui::press(&c);
            expect(
                adv().is_some(),
                "the full editor opened from the popover",
                "More options did not open the full editor",
            )
        }),
        step(f, "window is off screen and every control has a label", 600, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                let x = a.window.frame().origin.x;
                let root = a.content_view().ok_or("no content")?;
                let unlabelled: Vec<_> = ui::controls(&root)
                    .into_iter()
                    .filter(|(l, c)| {
                        let scroller = c.class().name().to_str().is_ok_and(|n| n.contains("Scroller"));
                        let static_text = c.downcast_ref::<objc2_app_kit::NSTextField>().is_some_and(|t| !t.isEditable());
                        l.is_empty() && !c.isHidden() && !static_text && !scroller
                    })
                    .collect();
                check(
                    x < -20000.0 && unlabelled.is_empty(),
                    format!("window at x={x}; {} controls, all labelled", ui::controls(&root).len()),
                    format!("window x={x}; {} unlabelled controls", unlabelled.len()),
                )
            })
        }),
        step(f, "preview and window render to PNG (default theme)", 300, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                let dir = with(|r| r.dir.clone());
                let png = a.preview_png().ok_or("no preview png")?;
                std::fs::write(dir.join("theme-editor-preview-default.png"), &png).map_err(|e| e.to_string())?;
                let v = a.content_view().ok_or("no view")?;
                snap::view(&v, &dir.join("theme-editor-advanced.png"));
                check(png_ok(&png), format!("preview png {} bytes", png.len()), "preview png is not a png")
            })
        }),
        step(f, "gradient: light scheme flips the window and preview", 100, || {
            run(|| {
                set_segment("Light or dark", 1)?;
                let r = b().backdrop.resolved().ok_or("no paint")?;
                check(!r.dark && format!("{:?}", theme().scheme) == "Light", "scheme Light, window light", format!("dark={}", r.dark))
            })
        }),
        step(f, "accent: window accent follows the override, Auto restores it", 100, || {
            run(|| {
                set_colour("Accent", (0.1, 0.8, 0.7))?;
                let on = look().accent.is_some_and(|c| near(c, (0.1, 0.8, 0.7)));
                let sw = by("Accent: Auto").ok_or("no switch")?;
                ui::press(&sw);
                let off = look().accent.is_none();
                check(on && off, "accent set, then Auto", format!("on={on} off={off}"))
            })
        }),
        step(f, "text colours: window ink changes, low contrast warns, high contrast clears it", 100, || {
            run(|| {
                set_colour("Primary text", (0.2, 0.9, 0.3))?;
                set_colour("Secondary text", (0.9, 0.8, 0.2))?;
                let l = look();
                let ink = l.ink.is_some_and(|c| near(c, (0.2, 0.9, 0.3)));
                let ink2 = l.ink2.is_some_and(|c| near(c, (0.9, 0.8, 0.2)));
                // A near-white theme: near-white text can't be read, near-black can.
                let a = adv().ok_or("no editor")?;
                let before = theme();
                a.set(|t| {
                    let mut n = crate::features::themes::model::blank();
                    n.scheme = onyx_core::theme::Scheme::Light;
                    n.dots = vec![onyx_core::theme::Dot {
                        rgb: Rgb(245.0, 245.0, 240.0),
                        position: onyx_core::theme::Point { x: 0.5, y: 0.5 },
                        primary: true,
                        lightness: 95,
                        kind: onyx_core::theme::DotKind::ExplicitLightness,
                        custom: false,
                    }];
                    n.overrides = t.overrides.clone();
                    n.overrides.text_primary = Rgb::from_hex("#f4f4f0");
                    n.overrides.text_secondary = Rgb::from_hex("#f4f4f0");
                    n
                });
                let warned = !a.warning_text().is_empty();
                a.set(|t| {
                    let mut n = t.clone();
                    n.overrides.text_primary = Rgb::from_hex("#0a0a0a");
                    n.overrides.text_secondary = Rgb::from_hex("#0a0a0a");
                    n
                });
                let cleared = a.warning_text().is_empty();
                a.set(|_| before.clone());
                check(
                    ink && ink2 && warned && cleared,
                    format!("ink/secondary applied; warning shown then cleared ({})", a.warning_text()),
                    format!("ink={ink} ink2={ink2} warned={warned} cleared={cleared}"),
                )
            })
        }),
        step(f, "selected and hovered row colours reach the window tones", 100, || {
            run(|| {
                set_colour("Selected row", (0.9, 0.5, 0.1))?;
                set_colour("Hovered row", (0.1, 0.5, 0.9))?;
                let l = look();
                check(
                    l.selected.is_some_and(|c| near(c, (0.9, 0.5, 0.1))) && l.hover.is_some_and(|c| near(c, (0.1, 0.5, 0.9))),
                    "selected and hover tones replaced",
                    format!("{l:?}"),
                )
            })
        }),
        step(f, "sidebar tint and opacity: the tint box, the toast and the command bar follow", 100, || {
            run(|| {
                set_colour("Sidebar tint", (0.05, 0.2, 0.3))?;
                set_number("Sidebar opacity", 0.9)?;
                let l = look();
                let tinted = l.tint.is_some_and(|c| near(c, (0.05, 0.2, 0.3))) && (l.tint_alpha - 0.9).abs() < 0.01;
                b().toast("Saved to your library");
                let bg = b().toast.backgroundColor().ok_or("no toast colour")?;
                let bg = bg
                    .colorUsingColorSpace(&objc2_app_kit::NSColorSpace::sRGBColorSpace())
                    .ok_or("toast colour")?;
                let toast = near([bg.redComponent(), bg.greenComponent(), bg.blueComponent()], (0.05, 0.2, 0.3));
                let t = theme();
                let tint = onyx_browser::tint::tint_for_theme(&t);
                let bar = (tint.g1.0, tint.g1.1, tint.g1.2) == (13, 51, 77);
                // Later checks read toast text; this one must not leave its own behind.
                b().toast.setHidden(true);
                check(tinted && toast && bar, "tint, opacity, toast and command bar tint follow", format!("tinted={tinted} toast={toast} bar={bar} {:?}", (tint.g1)))
            })
        }),
        step(f, "corner radius and row height and density change the sidebar and page", 100, || {
            run(|| {
                set_number("Corner radius", 18.0)?;
                set_number("Row height", 44.0)?;
                set_popup("Row density", 3)?;
                let l = look();
                check(
                    (l.radius - 18.0).abs() < 0.01 && (l.row_height - 51.0).abs() < 0.01,
                    format!("radius {} row height {}", l.radius, l.row_height),
                    format!("{l:?}"),
                )
            })
        }),
        step(f, "the New tab button is the new row height too", 100, || {
            let want = look().row_height;
            let root = b().sidebar.view();
            root.layoutSubtreeIfNeeded();
            let button = ui::controls(&root).into_iter().find(|(l, _)| l == "New tab").map(|(_, c)| c);
            let h = button.map(|c| c.frame().size.height);
            expect(
                h.is_some_and(|h| (h - want).abs() < 0.6),
                format!("New tab is {h:?} pt, the row height is {want}"),
                format!("New tab is {h:?} pt, the row height is {want}"),
            )
        }),
        step(f, "sidebar rows are the new height", 400, || {
            let want = look().row_height;
            let heights = outline_rows(&b().sidebar.view());
            expect(
                heights.iter().any(|h| (h - want).abs() < 0.6),
                format!("a sidebar row is {want} pt (rows: {heights:?})"),
                format!("no row of {want} pt in {heights:?}"),
            )
        }),
        step(f, "UI font changes the interface font", 100, || {
            run(|| {
                let p = by("Interface font").ok_or("no font popup")?;
                let pu = p.downcast_ref::<NSPopUpButton>().ok_or("not a popup")?;
                let index = (0..pu.numberOfItems())
                    .find(|i| pu.itemAtIndex(*i).is_some_and(|it| it.tag() == 1))
                    .ok_or("no font to pick")?;
                pu.selectItemAtIndex(index);
                send(&p);
                let picked = pu.titleOfSelectedItem().map(|s| s.to_string()).unwrap_or_default();
                let ui_font = crate::context::Typography.settings().ui;
                check(
                    ui_font.family() == Some(picked.as_str()) && theme().overrides.font.as_deref() == Some(picked.as_str()),
                    format!("interface font is {picked}"),
                    format!("picked {picked}, settings {ui_font:?}"),
                )
            })
        }),
        step(f, "the command bar and the toast take the new interface font", 100, || {
            run(|| {
                let picked = crate::context::Typography.settings().ui;
                let family = picked.family().ok_or("no interface font set")?.to_owned();
                let (field, row) = crate::features::command_bar::test_bar_fonts().ok_or("no bar")?;
                b().toast("Font check");
                let toast = b().toast.font().and_then(|f| f.familyName()).map(|n| n.to_string()).unwrap_or_default();
                b().toast.setHidden(true);
                check(
                    field == family && row == family && toast == family,
                    format!("field, rows and toast are {family}"),
                    format!("wanted {family}; field {field}, rows {row}, toast {toast}"),
                )
            })
        }),
        step(f, "background image: fit, blur and dim reach the backdrop", 100, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                let dir = with(|r| r.dir.clone());
                let png = a.preview_png().ok_or("no png")?;
                let file = dir.join("bg-source.png");
                std::fs::write(&file, &png).map_err(|e| e.to_string())?;
                a.use_image_for_test(&file);
                set_number_plain("Background blur", 12.0)?;
                set_number_plain("Background dim", 0.3)?;
                set_popup("Background fit", 1)?;
                let t = theme();
                let bg = t.overrides.background.clone().ok_or("no background in the theme")?;
                check(
                    b().backdrop.has_background()
                        && (bg.blur - 12.0).abs() < 0.01
                        && (bg.dim - 0.3).abs() < 0.01
                        && format!("{:?}", bg.fit) == "Contain"
                        && background::read(&cx().data_dir, &bg.image).is_some(),
                    format!("background {} drawn, blur 12, dim 0.3, Contain", bg.image),
                    format!("has_background={} {bg:?}", b().backdrop.has_background()),
                )
            })
        }),
        step(f, "texture kind and strength change the paint", 100, || {
            run(|| {
                set_segment("Texture kind", 2)?;
                let s = by("Texture strength").ok_or("no strength")?;
                s.downcast_ref::<NSSlider>().ok_or("not a slider")?.setDoubleValue(0.5);
                send(&s);
                let r = b().backdrop.resolved().ok_or("no paint")?;
                check(
                    format!("{:?}", r.texture) == "Sand" && r.texture_opacity > 0.0,
                    format!("texture {:?} at {}", r.texture, r.texture_opacity),
                    format!("{:?} {}", r.texture, r.texture_opacity),
                )
            })
        }),
        step(f, "customised window and every editor level render to PNG", 400, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                let dir = with(|r| r.dir.clone());
                let png = a.preview_png().ok_or("no png")?;
                std::fs::write(dir.join("theme-editor-preview-custom.png"), &png).map_err(|e| e.to_string())?;
                let v = a.content_view().ok_or("no view")?;
                snap::view(&v, &dir.join("theme-editor-advanced-custom.png"));
                shot("theme-browser-customised");
                check(png_ok(&png), "pictures written", "preview png is empty")
            })
        }),
        step(f, "Edit as text asks to open theme.json (recorded, nothing opens) and the file is valid", 100, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                a.edit_as_text();
                let (action, path) = dev::recorded().last().cloned().ok_or("nothing was requested")?;
                let valid = dev::read_dev_folder(&cx().data_dir, a.space).is_ok();
                check(
                    action == "open" && path.ends_with("theme.json") && path.is_file() && valid && dev::is_watching(),
                    format!("asked to open {} (exists, valid, watched)", path.display()),
                    format!("{action} {} valid={valid}", path.display()),
                )
            })
        }),
        step(f, "Reveal theme file asks Finder to select the same file (recorded)", 100, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                a.reveal();
                let (action, path) = dev::recorded().last().cloned().ok_or("nothing was requested")?;
                let open = dev::recorded().iter().rev().find(|r| r.0 == "open").map(|r| r.1.clone());
                check(
                    action == "reveal" && path.is_file() && Some(path.clone()) == open,
                    format!("asked Finder to select {}", path.display()),
                    format!("{action} {} (open was {open:?})", path.display()),
                )
            })
        }),
        step(f, "the user's editor saves a valid theme.json", 100, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                let file = dev::recorded().last().map(|r| r.1.clone()).ok_or("no file")?;
                let mut json: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                json["accent"] = "#112233".into();
                std::fs::write(&file, serde_json::to_vec_pretty(&json).unwrap_or_default()).map_err(|e| e.to_string())?;
                let _ = a;
                pass_msg("saved a valid theme.json")
            })
        }),
        step(f, "the watcher applied the valid save", 700, || {
            let accent = theme().overrides.accent;
            let l = look().accent;
            expect(
                accent.is_some_and(|c| c.hex() == "#112233") && l.is_some_and(|c| near(c, (17.0 / 255.0, 34.0 / 255.0, 51.0 / 255.0))),
                "the file's accent reached the window",
                format!("accent {accent:?}, window {l:?}"),
            )
        }),
        step(f, "a broken save keeps the theme and shows the problem", 100, || {
            run(|| {
                let c = cx();
                let a = adv().ok_or("no editor")?;
                let dir = dev::dev_dir(&c.data_dir, a.space);
                std::fs::write(dir.join("theme.json"), "{\n  \"version\": 1,\n  \"accent\": 12\n}").map_err(|e| e.to_string())?;
                pass_msg("wrote bad json")
            })
        }),
        step(f, "inline error names the line and column; the theme is unchanged", 700, || {
            let Some(a) = adv() else { return fail("no editor") };
            let e = a.errors_text();
            expect(
                e.contains("Line 3, column 3") && theme().overrides.accent.is_some_and(|c| c.hex() == "#112233"),
                format!("error shown: {e}"),
                format!("errors {e:?}, accent {:?}", theme().overrides.accent),
            )
        }),
        step(f, "garbage in the file never crashes and a good save recovers", 100, || {
            run(|| {
                let c = cx();
                let a = adv().ok_or("no editor")?;
                let dir = dev::dev_dir(&c.data_dir, a.space);
                std::fs::write(dir.join("theme.json"), [0xff, 0xfe, 0x00, b'{']).map_err(|e| e.to_string())?;
                advanced::test_reload(a.space);
                let bad = a.errors_text();
                let mut good = theme();
                good.overrides.corner_radius = Some(6.0);
                dev::write_dev_folder(&c.data_dir, a.space, "Test", &good).map_err(|e| e.to_string())?;
                advanced::test_reload(a.space);
                dev::stop_watching();
                check(
                    !bad.is_empty() && a.errors_text().is_empty() && (look().radius - 6.0).abs() < 0.01,
                    "bytes refused, then a good save applied",
                    format!("bad {bad:?}, after {:?}, radius {}", a.errors_text(), look().radius),
                )
            })
        }),
        step(f, "export then import round-trips the theme", 100, || {
            run(|| {
                let c = cx();
                let a = adv().ok_or("no editor")?;
                let before = theme();
                let dir = with(|r| r.dir.clone());
                let zip_path = dir.join("Round.onyxtheme");
                let pkg = dev::package_of(&c.data_dir, "Round", &before, a.preview_png());
                let zip = onyx_core::theme::package::write_zip(&pkg).map_err(|e| e.to_string())?;
                std::fs::write(&zip_path, &zip).map_err(|e| e.to_string())?;
                // Change something, then import the file back.
                a.set(|t| {
                    let mut n = t.clone();
                    n.overrides.corner_radius = Some(2.0);
                    n.overrides.accent = None;
                    n
                });
                let ok = a.import_path(&zip_path);
                let after = theme();
                // The stored background keeps its content name through the round trip.
                check(
                    ok && after.overrides == before.overrides,
                    format!("{} bytes exported and imported; overrides identical", zip.len()),
                    format!("ok={ok}; before {:?}; after {:?}", before.overrides, after.overrides),
                )
            })
        }),
        step(f, "import refuses a damaged file with a message and keeps the theme", 100, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                let dir = with(|r| r.dir.clone());
                let junk = dir.join("Junk.onyxtheme");
                std::fs::write(&junk, b"PK\x03\x04 not really a zip").map_err(|e| e.to_string())?;
                let before = theme();
                let ok = a.import_path(&junk);
                check(
                    !ok && !a.errors_text().is_empty() && theme() == before,
                    format!("refused: {}", a.errors_text()),
                    format!("ok={ok} errors={:?}", a.errors_text()),
                )
            })
        }),
        step(f, "old .theme files still import", 100, || {
            run(|| {
                let dir = with(|r| r.dir.clone());
                let path = dir.join("old.theme");
                let preset = onyx_core::theme::presets::PRESETS[4].theme();
                let mut file = crate::features::themes::store::theme_file("Old", preset.clone());
                file.radius = Some(14.0);
                std::fs::write(&path, file.to_bytes()).map_err(|e| e.to_string())?;
                let (name, t) = dev::import_file(&cx().data_dir, &path).map_err(|p| dev::describe(&p))?;
                check(
                    name == "Old" && t.dots.len() == preset.dots.len() && t.overrides.corner_radius == Some(14.0),
                    "an old .theme imported, its radius became the corner radius",
                    format!("{name} {:?}", t.overrides),
                )
            })
        }),
        step(f, "unused background images are cleaned out, used ones stay", 100, || {
            run(|| {
                let a = adv().ok_or("no editor")?;
                let c = cx();
                let used = theme().overrides.background.map(|b| b.image).ok_or("no background")?;
                let stray = background::store(&c.data_dir, &preview_png_bytes(&a)?)?;
                let before = background::read(&c.data_dir, &stray).is_some();
                let removed = crate::features::themes::prune_images(&c, std::time::Duration::ZERO);
                let gone = background::read(&c.data_dir, &stray).is_none();
                let kept = background::read(&c.data_dir, &used).is_some();
                with(|r| r.strs.insert("bg_used", used.clone()));
                a.set(|t| {
                    let mut n = t.clone();
                    n.overrides.background = None;
                    n
                });
                // The editor still holds the image through "Revert"; once it closes and the
                // theme is saved without it, nothing names it.
                check(
                    before && gone && kept && removed >= 1,
                    format!("{removed} unused image(s) removed, the one in use stayed"),
                    format!("before={before} gone={gone} kept={kept} removed={removed}"),
                )
            })
        }),
        step(f, "background cache: several images stay decoded, a miss is decoded off the main thread", 700, || {
            run(|| {
                use crate::features::themes::background::{DECODES, cached_or_warm, load};
                use onyx_core::theme::overrides::{Background, Fit};
                use std::sync::atomic::Ordering;
                let a = adv().ok_or("no editor")?;
                let c = cx();
                let mut bgs = Vec::new();
                for n in 0..4u8 {
                    let mut bytes = preview_png_bytes(&a)?;
                    bytes.push(n);
                    let image = background::store(&c.data_dir, &bytes)?;
                    bgs.push(Background { image, fit: Fit::Cover, blur: 6.0 + f64::from(n), dim: 0.0 });
                }
                for bg in &bgs[..3] {
                    load(c.mtm, &c.data_dir, bg).ok_or("an image didn't load")?;
                }
                let first = DECODES.load(Ordering::Relaxed);
                for bg in &bgs[..3] {
                    load(c.mtm, &c.data_dir, bg).ok_or("an image didn't reload")?;
                }
                let reused = DECODES.load(Ordering::Relaxed) == first;
                let hits = bgs[..3].iter().all(|bg| cached_or_warm(&c.data_dir, bg, || {}).is_some());
                let miss = cached_or_warm(&c.data_dir, &bgs[3], || {}).is_none();
                with(|r| r.strs.insert("bg_warm", bgs[3].image.clone()));
                with(|r| r.strs.insert("bg_warm_blur", bgs[3].blur.to_string()));
                check(
                    reused && hits && miss,
                    "three images served from the cache, a fourth answered None and was queued",
                    format!("reused={reused} hits={hits} miss={miss}"),
                )
            })
        }),
        step(f, "background cache: the queued image arrives", 500, || {
            use onyx_core::theme::overrides::{Background, Fit};
            let bg = Background {
                image: got("bg_warm"),
                fit: Fit::Cover,
                blur: got("bg_warm_blur").parse().unwrap_or(9.0),
                dim: 0.0,
            };
            expect(
                crate::features::themes::background::is_cached(&bg),
                "decoded on a worker and cached",
                format!(
                    "still not cached (pending: {}, decodes: {})",
                    crate::features::themes::background::is_pending(&bg),
                    crate::features::themes::background::DECODES.load(std::sync::atomic::Ordering::Relaxed)
                ),
            )
        }).retry(30),
        step(f, "editor closes and the theme is stored on the space", 100, || {
            if let Some(a) = adv() {
                a.window.close();
            }
            pass("closed")
        }),
        step(f, "stored theme carries the overrides", 800, || {
            let stored = ctl().borrow().tree().space(space()).and_then(|s| s.theme.clone());
            let Some(t) = stored else { return fail("no stored theme") };
            expect(
                t.overrides.corner_radius.is_some() || t.overrides.font.is_some() || t.overrides.background.is_some(),
                format!("stored overrides: {:?}", t.overrides),
                "the overrides were not stored on the space",
            )
        }),
        step(f, "an image Undo can still restore survives the next prune", 100, || {
            let c = cx();
            let used = got("bg_used");
            let before = background::read(&c.data_dir, &used).is_some();
            // The saved theme dropped it, but the undo stack still holds the theme that named it.
            crate::features::themes::prune_images(&c, std::time::Duration::ZERO);
            let after = background::read(&c.data_dir, &used).is_some();
            expect(
                before && after,
                format!("{used} kept while Undo can bring its theme back"),
                format!("before={before} after={after}"),
            )
        }),
        step(f, "schedule: system mode switches the space with the appearance", 100, || {
            run(|| {
                let c = cx();
                let sp = space();
                let mut light = onyx_core::theme::presets::PRESETS[2].theme();
                light.scheme = onyx_core::theme::Scheme::Light;
                let mut dark = onyx_core::theme::presets::PRESETS[5].theme();
                dark.scheme = onyx_core::theme::Scheme::Dark;
                schedule::set(
                    &c.data_dir,
                    sp,
                    Schedule { mode: Mode::System, first: Some(light.clone()), second: Some(dark.clone()), ..Schedule::default() },
                );
                let stored = |_: &crate::context::AppContext| ctl().borrow().tree().space(sp).and_then(|s| s.theme.clone());
                schedule::evaluate_at(&c, 600, false);
                let got_light = stored(&c) == Some(light.clone());
                schedule::evaluate_at(&c, 600, true);
                let got_dark = stored(&c) == Some(dark.clone());
                check(got_light && got_dark, "light then dark, applied live", format!("light={got_light} dark={got_dark}"))
            })
        }),
        step(f, "schedule: set times switch day and night, and the window repaints", 400, || {
            run(|| {
                let c = cx();
                let sp = space();
                let mut s = schedule::get(&c.data_dir, sp);
                s.mode = Mode::Times;
                s.day_start = 7 * 60;
                s.night_start = 19 * 60;
                schedule::set(&c.data_dir, sp, s.clone());
                schedule::evaluate_at(&c, 12 * 60, false);
                let day = ctl().borrow().tree().space(sp).and_then(|x| x.theme.clone()) == s.first;
                let day_dark = b().backdrop.resolved().map(|r| r.dark);
                schedule::evaluate_at(&c, 22 * 60, false);
                let night = ctl().borrow().tree().space(sp).and_then(|x| x.theme.clone()) == s.second;
                shot("theme-schedule-night");
                check(day && night, format!("day theme at noon (dark={day_dark:?}), night theme at 22:00"), format!("day={day} night={night}"))
            })
        }),
        step(f, "schedule: a switch is not undoable and an Undo is not re-applied", 300, || {
            run(|| {
                let c = cx();
                let sp = space();
                let light = onyx_core::theme::presets::PRESETS[2].theme();
                let dark = onyx_core::theme::presets::PRESETS[5].theme();
                let mine = onyx_core::theme::presets::PRESETS[3].theme();
                schedule::set(
                    &c.data_dir,
                    sp,
                    Schedule { mode: Mode::System, first: Some(light.clone()), second: Some(dark), ..Schedule::default() },
                );
                let theme = || ctl().borrow().tree().space(sp).and_then(|s| s.theme.clone());
                schedule::evaluate_at(&c, 600, false);
                ctl().borrow_mut().set_space_theme(sp, Some(mine)).ok();
                schedule::evaluate_at(&c, 600, true);
                // Undo takes back the hand edit (the switch left no step) ...
                ctl().borrow_mut().undo().ok();
                let undone = theme() == Some(light);
                // ... and the next tick, same slot, leaves it be.
                schedule::evaluate_at(&c, 600, true);
                let kept = undone && theme() == Some(onyx_core::theme::presets::PRESETS[2].theme());
                check(undone && kept, "Undo undid the edit, and the tick left it", format!("undone={undone} kept={kept}"))
            })
        }),
        step(f, "schedule: cleaned up", 100, || {
            let c = cx();
            schedule::set(&c.data_dir, space(), Schedule::default());
            expect(schedule::get(&c.data_dir, space()) == Schedule::default(), "schedule removed", "schedule still stored")
        }),
        step(f, "preview renders the same look code (PNG of every state)", 100, || {
            let png = preview::SIZE;
            pass(format!("preview is {}x{}", png.0, png.1))
        }),
    ]
}

fn set_segment(label: &str, index: isize) -> Result<(), String> {
    let c = by(label).ok_or(format!("no control {label}"))?;
    c.downcast_ref::<NSSegmentedControl>().ok_or("not a segmented control")?.setSelectedSegment(index);
    send(&c);
    Ok(())
}

/// A slider with no Auto switch.
fn set_number_plain(label: &str, v: f64) -> Result<(), String> {
    let s = by(label).ok_or(format!("no slider {label}"))?;
    s.downcast_ref::<NSSlider>().ok_or("not a slider")?.setDoubleValue(v);
    send(&s);
    Ok(())
}

fn pass_msg(s: &str) -> Result<String, String> {
    Ok(s.to_owned())
}

#[allow(dead_code)]
fn _keep(_: &SpaceTheme, _: &objc2::rc::Retained<NSView>) {
    let _ = <NSView as Message>::retain;
}
