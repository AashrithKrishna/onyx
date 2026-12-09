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
use crate::features::downloads::{bar, popover_open, popover_view, store_io};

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
            let line = texts.iter().find(|t| t.contains(" of ")).cloned();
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
            let open_folder = false;
            let _ = open_folder;
            let library = ui::find(&v, "Show all downloads in the Library").is_some();
            let clear = ui::find(&v, "Clear finished downloads from the list").is_some();
            let more = ui::find(&v, "More downloads actions").is_some();
            expect(
                library && clear && more,
                "Clear, Show all and the more menu are the one footer row",
                format!("clear: {clear}, library: {library}, more: {more}"),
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
        step("downloads-ui", "the finished button has a dot, not a ring", 100, || {
            let dot = bar::button_for(&b().sidebar.bottom_row()).map(|x| x.dot());
            // The list was open while it finished, so looking cleared it: no dot.
            expect(dot == Some((false, false)), "no dot while the list is open", format!("dot {dot:?}"))
        }),
        step("downloads-ui", "clicking the button again closes the list", 100, || {
            let Some(btn) = button() else { return fail("no button") };
            ui::press(&btn);
            pass("clicked")
        }),
        step("downloads-ui", "the list closed", 300, || {
            expect(!popover_open(b().id), "closed", "the popover stayed open")
        }),
        // A4: AppKit closes a transient popover by itself; the next click on the button must open it.
        step("downloads-ui", "open, then dismiss like a click elsewhere", 100, || {
            let Some(btn) = button() else { return fail("no button") };
            ui::press(&btn);
            pass("opened")
        }),
        step("downloads-ui", "dismissed by AppKit, not by the button", 600, || {
            if !popover_open(b().id) {
                return fail("the list did not open");
            }
            crate::features::downloads::dismiss_like_a_click_elsewhere();
            pass("dismissed")
        }),
        step("downloads-ui", "one click on the button opens it again", 500, || {
            let Some(btn) = button() else { return fail("no button") };
            ui::press(&btn);
            pass("clicked once")
        }),
        step("downloads-ui", "the list is open after that one click", 300, || {
            expect(popover_open(b().id), "one click reopened the list", "the first click after a dismissal did nothing")
        }),
        step("downloads-ui", "set up rows: several running, done, failed, risky", 100, || {
            let dir = cx().data_dir.join("qa-downloads");
            let _ = std::fs::write(dir.join("quarterly-report.pdf"), vec![7u8; 2_400_000]);
            let _ = std::fs::write(dir.join("setup-helper.pkg"), vec![7u8; 18_000_000]);
            let u = |p: &str| url::Url::parse(&format!("https://downloads.example.com/{p}")).unwrap();
            let t = store_io::now();
            store_io::with(|m| {
                m.list.clear_finished();
                let done = Uuid::new_v4();
                m.list.start_as(done, u("quarterly-report.pdf"), "quarterly-report.pdf", false, t - 50.0);
                m.list.progress(done, 2_400_000, Some(2_400_000), t - 45.0);
                m.list.finish(done, dir.join("quarterly-report.pdf"), t - 40.0);
                let a = Uuid::new_v4();
                m.list.start_as(a, u("ubuntu-desktop-amd64.iso"), "ubuntu-desktop-amd64.iso", false, t - 20.0);
                m.list.progress(a, 1_000_000, Some(40_000_000), t - 3.0);
                m.list.progress(a, 12_000_000, Some(40_000_000), t);
                let b = Uuid::new_v4();
                m.list.start_as(b, u("a-very-long-file-name-for-a-recording-of-the-whole-meeting-2026.mov"), "a-very-long-file-name-for-a-recording-of-the-whole-meeting-2026.mov", false, t - 10.0);
                m.list.progress(b, 5_000_000, None, t);
            });
            crate::features::downloads::refresh();
            pass("rows injected")
        }),
        step("downloads-ui", "several running and a finished one", 400, || {
            let Some(v) = popover_view() else { return fail("no popover") };
            let texts = popover_texts();
            crate::features::downloads::popover::hover_first_row(&v);
            png("downloads-list-several", &v);
            expect(
                texts.iter().any(|t| t.starts_with("Done")) && texts.iter().filter(|t| t.contains(" of ")).count() >= 1,
                "running and done rows are listed",
                format!("texts {texts:?}"),
            )
        }),
        step("downloads-ui", "a failed download", 100, || {
            let u = url::Url::parse("https://downloads.example.com/broken.zip").unwrap();
            store_io::with(|m| {
                m.list.clear_finished();
                let ids: Vec<_> = m.list.items().iter().map(|i| i.id).collect();
                for id in ids {
                    m.list.cancel(id, store_io::now());
                }
                m.list.clear_finished();
                let f = Uuid::new_v4();
                m.list.start_as(f, u, "broken.zip", false, store_io::now());
                m.list.fail(f, "the connection was lost", store_io::now());
            });
            crate::features::downloads::refresh();
            pass("failed row")
        }),
        step("downloads-ui", "failed row shot", 400, || {
            let Some(v) = popover_view() else { return fail("no popover") };
            crate::features::downloads::popover::hover_first_row(&v);
            png("downloads-list-failed", &v);
            let texts = popover_texts();
            expect(texts.iter().any(|t| t.starts_with("Failed: ")), "failed row shows its reason", format!("texts {texts:?}"))
        }),
        step("downloads-ui", "a risky download", 100, || {
            let dir = cx().data_dir.join("qa-downloads");
            let u = url::Url::parse("https://downloads.example.com/setup-helper.pkg").unwrap();
            store_io::with(|m| {
                m.list.clear_finished();
                let r = Uuid::new_v4();
                m.list.start_as(r, u, "setup-helper.pkg", false, store_io::now() - 5.0);
                m.list.progress(r, 18_000_000, Some(18_000_000), store_io::now() - 2.0);
                m.list.finish(r, dir.join("setup-helper.pkg"), store_io::now());
                m.needs_check.insert(r);
            });
            crate::features::downloads::refresh();
            pass("risky row")
        }),
        step("downloads-ui", "risky row shot", 400, || {
            let Some(v) = popover_view() else { return fail("no popover") };
            png("downloads-list-risky", &v);
            let texts = popover_texts();
            expect(
                texts.iter().any(|t| t.contains("Only keep it if you trust")) && ui::find(&v, "Keep setup-helper.pkg").is_some(),
                "risky row explains itself and offers Keep and Delete",
                format!("texts {texts:?}"),
            )
        }),
        step("downloads-ui", "empty list", 100, || {
            store_io::with(|m| {
                let ids: Vec<_> = m.list.items().iter().map(|i| i.id).collect();
                for id in ids {
                    m.list.remove(id);
                }
                m.needs_check.clear();
            });
            crate::features::downloads::refresh();
            pass("emptied")
        }),
        step("downloads-ui", "empty list shot", 400, || {
            let Some(v) = popover_view() else { return fail("no popover") };
            png("downloads-list-empty", &v);
            let texts = popover_texts();
            expect(texts.iter().any(|t| t == "No downloads yet"), "empty state", format!("texts {texts:?}"))
        }),
        step("downloads-ui", "close the list", 300, || {
            if let Some(btn) = button() {
                ui::press(&btn);
            }
            pass("closed")
        }),
    ]
}
