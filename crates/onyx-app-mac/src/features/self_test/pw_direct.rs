//! One-click import from other browsers: fake Chrome folder (made-up Login Data,
//! key4.db and logins.json) under the test data dir, a fake Safe Storage secret, then a click on
//! each browser's Import imports its rows. Never touches the real Keychain or any real browser.

use super::*;
use crate::features::passwords::direct_import;
use crate::features::passwords::import_guide as guide;
use crate::features::passwords::service;
use onyx_passwords::browser_import::fixtures;

const F: &str = "passwords direct import";

fn root() -> std::path::PathBuf {
    with(|r| r.dir.clone()).join("pw-direct-fake-support")
}

fn has(origin: &str, user: &str, pw: &str) -> bool {
    use secrecy::ExposeSecret;
    service::saved_logins().unwrap_or_default().iter().any(|l| l.origin == origin && l.username == user && l.password.expose_secret() == pw)
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "fake Chrome folder are written under the test folder", 200, || {
            let r = root();
            let _ = std::fs::remove_dir_all(&r);
            fixtures::chromium_login_data(&r.join("Google/Chrome/Default"), b"fake safe storage secret", &[("https://direct-one.example/login", "ann", "direct-pw-1"), ("https://direct-two.example/", "bob", "direct-pw-2")]);
            direct_import::test_fake(Some(r.clone()), Some(b"fake safe storage secret"));
            guide::test_fake_installed(Some(vec!["com.google.Chrome".into()]));
            pass("written")
        }),
        step(F, "the vault is unlocked", 100, || {
            crate::features::passwords::gate::set_test_answer(true);
            service::ensure_unlocked(crate::features::passwords::gate::Action::Show, crate::features::passwords::AutofillAuth::EveryTime, |_| {});
            expect(service::with_vault(|_| ()).is_some(), "unlocked", "locked")
        }),
        step(F, "Import on Chrome adds its two saved passwords", 300, || {
            guide::test_import_direct("com.google.Chrome");
            expect(has("https://direct-one.example", "ann", "direct-pw-1") && has("https://direct-two.example", "bob", "direct-pw-2"), "both rows imported", "missing")
        }),
        step(F, "the login-file copies were made inside Onyx's Import scratch folder and removed", 100, || {
            let scratch = onyx_importers::guard::scratch_dir();
            let inside = scratch.as_ref().is_some_and(|d| d.ends_with(onyx_importers::guard::SCRATCH_NAME));
            let left = scratch.as_ref().and_then(|d| std::fs::read_dir(d).ok()).map_or(0, |r| r.count());
            let in_tmp = std::fs::read_dir(std::env::temp_dir())
                .map(|r| r.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("onyx-import-")).count())
                .unwrap_or(0);
            expect(
                inside && left == 0 && in_tmp == 0,
                "scratch set, no copies left, none in the system temp folder",
                format!("scratch {scratch:?}, left {left}, in temp {in_tmp}"),
            )
        }),
        step(F, "the Keychain explanation and the refusal messages read clearly", 100, || {
            let mtm = objc2::MainThreadMarker::new().expect("main thread");
            let (t, b) = direct_import::explain_text("Chrome", "Chrome Safe Storage");
            let text = format!("{t}\n\n{b}\n\n{}\n\n{}", direct_import::denied_text("Chrome"), direct_import::missing_text("Chrome"));
            let label = objc2_app_kit::NSTextField::wrappingLabelWithString(&objc2_foundation::NSString::from_str(&text), mtm);
            label.setPreferredMaxLayoutWidth(340.0);
            label.setFrameSize(label.fittingSize());
            crate::features::self_test::shot_view("password-keychain-prompts", &label);
            expect(b.contains("click Allow"), "explains Allow", "missing")
        }),
        step(F, "a refused Keychain prompt imports nothing", 300, || {
            direct_import::test_fake(Some(root()), None);
            let before = service::saved_logins().map_or(0, |l| l.len());
            guide::test_import_direct("com.google.Chrome");
            let after = service::saved_logins().map_or(0, |l| l.len());
            direct_import::test_fake(None, None);
            guide::test_fake_installed(None);
            let _ = std::fs::remove_dir_all(root());
            expect(before == after, "unchanged", format!("{before} -> {after}"))
        }),
    ]
}
