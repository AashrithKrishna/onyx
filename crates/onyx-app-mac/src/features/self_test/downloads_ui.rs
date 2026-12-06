//! The downloads button and list: a slow download from the local server, into the test
//! downloads folder (never the real ~/Downloads). The ring on the sidebar's button must show
//! and rise, a click on the button must open the list (not Finder), its row must move in place
//! and end "Done", and the footer must be there. Pictures of both are saved.

use objc2::Message;
use objc2::rc::Retained;
use objc2_app_kit::{NSAccessibility as _, NSProgressIndicator, NSView};

use super::steps::{b, cx, open};
use super::ui;
use super::*;
use crate::features::downloads::{bar, popover_open, popover_view};

const NAME: &str = "qa-slow-download.bin";

fn ring() -> Option<(bool, f64, bool, Option<String>)> {
    bar::button_for(&b().sidebar.bottom_row()).map(|x| x.state())
}

fn bounces() -> u32 {
    bar::button_for(&b().sidebar.bottom_row()).map_or(0, |x| x.bounces.get())
}

fn button() -> Option<Retained<objc2_app_kit::NSControl>> {
    ui::find(&b().sidebar.bottom_row(), "Downloads")
}

/// The popover's progress bar (determinate), with its address so a rebuild would show.
fn row_bar() -> Option<(f64, usize)> {
    fn walk(v: &NSView, out: &mut Option<Retained<NSProgressIndicator>>) {
        if out.is_none()
            && let Some(p) = v.downcast_ref::<NSProgressIndicator>()
            && p.accessibilityLabel().is_some_and(|l| l.to_string().contains(NAME))
        {
            *out = Some(p.retain());
        }
        for s in v.subviews().iter() {
            walk(&s, out);
        }
    }
    let mut found = None;
    let root = popover_view()?;
    walk(&root, &mut found);
    found.map(|p| (p.doubleValue() / p.maxValue().max(1.0), Retained::as_ptr(&p) as usize))
}

fn popover_texts() -> Vec<String> {
    popover_view().map(|v| super::steps::texts(&v)).unwrap_or_default()
}

fn note(key: &'static str, v: impl ToString) {
    with(|r| r.strs.insert(key, v.to_string()));
}

fn noted(key: &'static str) -> f64 {
    with(|r| r.strs.get(key).and_then(|s| s.parse().ok())).unwrap_or(-1.0)
}

/// A picture of the list, drawn in the light appearance so its text shows on the picture's
/// plain background (a popover that was never on screen has no material behind it).
fn png(name: &str, v: &NSView) -> bool {
    use objc2_app_kit::{NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua};
    let dir = with(|r| r.dir.clone());
    // SAFETY: an immutable extern static.
    v.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }).as_deref());
    let ok = snap::view(v, &dir.join(format!("{name}.png")));
    v.setAppearance(None);
    ok
}

pub fn steps() -> Vec<Step> {
    vec![
        step("downloads-ui", "set up: test folder, bottom-bar position, a page to download from", 100, || {
            let dir = cx().data_dir.join("qa-downloads");
            if std::fs::create_dir_all(&dir).is_err() {
                return fail("couldn't make the test downloads folder");
            }
            let folder = serde_json::Value::String(dir.to_string_lossy().into_owned());
            crate::features::settings_ui::set(&cx(), "downloads.folder", folder);
            crate::features::settings_ui::set(&cx(), "downloads.popup_position", "bottom_bar".into());
            open("/p?t=SlowDL", "SlowDL");
            pass("ready")
        }),
        step("downloads-ui", "idle: the button has no ring", 1500, || {
            match (button(), ring()) {
                (Some(_), Some((visible, _, spinning, badge))) => expect(
                    !visible && !spinning && badge.is_none(),
                    "the downloads button exists and shows nothing while idle",
                    "a ring shows with nothing downloading",
                ),
                _ => fail("no downloads button in the bottom bar"),
            }
        }),
        step("downloads-ui", "start a slow download", 100, || {
            note("bounces0", bounces());
            let Some(p) = b().shown_page() else { return fail("no page") };
            p.download_url(&url("/slowdl"));
            pass("download_url /slowdl")
        }),
        step("downloads-ui", "the ring appears with a fraction", 1500, || {
            let Some((visible, v, spinning, _)) = ring() else { return fail("no button") };
            note("ring1", v);
            if let Some(btn) = button() {
                let dir = with(|r| r.dir.clone());
                snap::view(&b().sidebar.bottom_row(), &dir.join("downloads-button-ring-mid.png"));
                let _ = btn;
            }
            expect(
                visible && !spinning && v > 0.0 && v < 1.0,
                format!("ring visible at {v:.2}"),
                format!("ring visible={visible} spinning={spinning} value={v}"),
            )
        }),
        step("downloads-ui", "the ring's value increases", 1500, || {
            let Some((visible, v, _, _)) = ring() else { return fail("no button") };
            let before = noted("ring1");
            expect(
                visible && v > before,
                format!("ring went {before:.2} -> {v:.2}"),
                format!("ring visible={visible}, {before:.2} -> {v:.2}"),
            )
        }),
        step("downloads-ui", "clicking the button opens the list (not Finder)", 100, || {
            let Some(btn) = button() else { return fail("no button") };
            ui::press(&btn);
            pass("clicked the bottom-bar button")
        }),
        step("downloads-ui", "the click opened the popover", 300, || {
            expect(
                popover_open(b().id),
                "the downloads popover opened from the bottom-bar button",
                "the click did not open the popover",
            )
        }),
        step("downloads-ui", "the list has a row whose bar moves in place", 200, || {
            let texts = popover_texts();
            let Some((v, at)) = row_bar() else {
                return fail(format!("no progress bar for the row; texts {texts:?}"));
            };
            note("row1", v);
            note("row1_at", at);
            if let Some(view) = popover_view() {
                png("downloads-list-running", &view);
            }
            let line = texts.iter().find(|t| t.contains(" of ") && t.contains("/s")).cloned();
            expect(
                texts.iter().any(|t| t == NAME) && v > 0.0 && line.is_some(),
                format!("row {NAME} at {v:.2}: {}", line.unwrap_or_default()),
                format!("row text/progress wrong ({v}); texts {texts:?}"),
            )
        }),
        step("downloads-ui", "the row's bar advanced without being rebuilt", 1500, || {
            let (Some((v, at)), before, was_at) = (row_bar(), noted("row1"), noted("row1_at")) else {
                return fail("the row's bar is gone");
            };
            expect(
                v > before && at as f64 == was_at,
                format!("bar {before:.2} -> {v:.2}, same view"),
                format!("bar {before:.2} -> {v:.2}, same view: {}", at as f64 == was_at),
            )
        }),
        step("downloads-ui", "the footer has its buttons", 100, || {
            let Some(v) = popover_view() else { return fail("no popover") };
            let open_folder = ui::find(&v, "Open Downloads folder").is_some();
            let library = ui::find(&v, "Show all downloads in Library").is_some();
            expect(
                open_folder && library,
                "Open Downloads folder and Show all in Library are there",
                format!("open folder: {open_folder}, library: {library}"),
            )
        }),
        step("downloads-ui", "the download finishes: the row says Done, the ring goes", 6500, || {
            let texts = popover_texts();
            let done = texts.iter().any(|t| t.starts_with("Done"));
            let gone = ring().is_some_and(|(visible, _, spinning, badge)| !visible && !spinning && badge.is_none());
            if let Some(view) = popover_view() {
                png("downloads-list-done", &view);
            }
            let size = std::fs::metadata(cx().data_dir.join("qa-downloads").join(NAME)).map_or(0, |m| m.len());
            expect(
                done && gone && size == 655_360,
                format!("row Done, ring hidden, {size} bytes in the test folder"),
                format!("done row: {done}, ring gone: {gone}, file {size} bytes; texts {texts:?}"),
            )
        }),
        step("downloads-ui", "finishing bounced the button", 100, || {
            expect(
                f64::from(bounces()) > noted("bounces0"),
                "the button was asked to bounce",
                "no bounce when the download finished",
            )
        }),
        step("downloads-ui", "clicking the button again closes the list", 100, || {
            let Some(btn) = button() else { return fail("no button") };
            ui::press(&btn);
            pass("clicked")
        }),
        step("downloads-ui", "the list closed", 300, || {
            expect(!popover_open(b().id), "closed", "the popover stayed open")
        }),
    ]
}
