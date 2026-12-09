//! The guided import: the sheet lists the (faked) installed browsers, a made-up CSV imports,
//! the Trash question appears and "Keep it" leaves the file, and the one-time card shows once.
//! Needs the vault the "passwords page" section sets up; unlocks it itself if need be.

use super::*;
use crate::features::passwords::gate::{self, Action};
use crate::features::passwords::import_guide as guide;
use crate::features::passwords::{AutofillAuth, keys, service};

const F: &str = "passwords import";

/// A sheet's accessory view on the window background (it is not in a window here).
fn pic_sheet(v: &objc2_app_kit::NSView, name: &str) {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let b = objc2_app_kit::NSBox::new(mtm);
    b.setBoxType(objc2_app_kit::NSBoxType::Custom);
    b.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setFillColor(&objc2_app_kit::NSColor::windowBackgroundColor());
    let size = v.frame().size;
    b.setContentViewMargins(objc2_foundation::NSSize::new(12.0, 12.0));
    b.setContentView(Some(v));
    b.setFrameSize(objc2_foundation::NSSize::new(size.width + 24.0, size.height + 24.0));
    let dir = with(|r| r.dir.clone());
    super::snap::view(&b, &dir.join(format!("{name}.png")));
}

fn csv_path() -> std::path::PathBuf {
    with(|r| r.dir.clone()).join("pw-import-guide-test.csv")
}

fn count() -> usize {
    service::with_vault(|v| v.logins().map_or(0, |l| l.len())).unwrap_or(0)
}

thread_local! {
    static BEFORE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "the vault is unlocked for the import", 100, || {
            gate::set_test_answer(true);
            crate::features::passwords::page::test_queue(vec!["<last group>".into()], vec![]);
            service::ensure_unlocked(Action::Show, AutofillAuth::EveryTime, |_| {});
            BEFORE.with(|b| b.set(count()));
            expect(service::with_vault(|_| ()).is_some(), "unlocked", "locked")
        }),
        step(F, "the guide lists the browsers the hook fakes as installed", 300, || {
            guide::test_fake_installed(Some(vec!["com.google.Chrome".into(), "org.mozilla.firefox".into(), "com.apple.Passwords".into(), "com.apple.Safari".into()]));
            let cx = crate::context::context().expect("context");
            let Some((view, names)) = guide::test_guide(&cx) else { return fail("no sheet") };
            pic_sheet(&view, "pw-import-guide");
            expect(names == ["Chrome", "Firefox", "Apple Passwords"], "Chrome, Firefox, Apple Passwords (no Safari beside Passwords)", format!("{names:?}"))
        }),
        step(F, "Open export is recorded for a browser", 100, || {
            let opened = guide::test_open("Chrome");
            expect(opened == ["Chrome"], "Chrome", format!("{opened:?}"))
        }),
        step(F, "a made-up CSV imports its rows and then asks about the Trash", 300, || {
            let csv = "name,url,username,password,note\nx,https://import-one.example,ann,imp-pw-1,\ny,https://import-two.example,bob,imp-pw-2,\n";
            let path = csv_path();
            let _ = std::fs::write(&path, csv);
            guide::test_import(path.clone());
            let added = count() - BEFORE.with(|b| b.get());
            expect(added == 2 && guide::test_pending_trash() == Some(path), "2 added and the Trash question open", format!("added {added}"))
        }),
        step(F, "Keep it leaves the file where it is", 100, || {
            guide::test_answer_trash(false);
            expect(csv_path().exists() && guide::test_pending_trash().is_none(), "file kept", "gone")
        }),
        step(F, "a second import asks again and Move to Trash removes the file", 300, || {
            guide::test_import(csv_path());
            let asked = guide::test_pending_trash().is_some();
            guide::test_answer_trash(true);
            let gone = !csv_path().exists();
            let _ = std::fs::remove_file(csv_path());
            expect(asked && gone, "asked and moved", format!("asked {asked}, gone {gone}"))
        }),
        step(F, "a file that is not a password file is refused without asking", 100, || {
            let path = csv_path();
            let _ = std::fs::write(&path, "hello\nworld\n");
            guide::test_import(path.clone());
            let none = guide::test_pending_trash().is_none();
            let _ = std::fs::remove_file(&path);
            expect(none, "no Trash question", "asked")
        }),
        step(F, "the one-time card shows once and never again", 100, || {
            let cx = crate::context::context().expect("context");
            // Pretend this is the first launch with an empty vault.
            let _ = service::with_vault(|v| {
                for l in v.logins().unwrap_or_default() {
                    let _ = v.delete_login(l.id);
                }
            });
            cx.settings.borrow_mut().set(&keys().offer_import, true);
            let before = guide::test_offers();
            guide::offer(&cx);
            guide::offer(&cx);
            let shown = guide::test_offers() - before;
            let flag = cx.settings.borrow().get(&keys().offer_import);
            guide::test_fake_installed(None);
            expect(shown == 1 && !flag, "offered once, flag off", format!("offered {shown}, flag {flag}"))
        }),
    ]
}
