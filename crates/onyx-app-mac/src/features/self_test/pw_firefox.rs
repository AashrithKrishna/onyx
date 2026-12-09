//! One-click Firefox-family import: a fake Zen profile (made-up logins) in the test data folder
//! imports through the guide's Import click; a fake Firefox profile with a primary password asks
//! for it and takes the right one. Never reads real browser data or the Keychain.

use super::*;
use crate::features::passwords::direct_import::{self, Outcome};
use crate::features::passwords::direct_import_firefox as ff;
use crate::features::passwords::gate::{self, Action};
use crate::features::passwords::import_guide as guide;
use crate::features::passwords::{AutofillAuth, service};

const F: &str = "passwords firefox import";

fn root() -> std::path::PathBuf {
    with(|r| r.dir.clone()).join("pw-firefox-fake-support")
}

fn has(origin: &str, user: &str, pw: &str) -> bool {
    use secrecy::ExposeSecret;
    service::saved_logins().unwrap_or_default().iter().any(|l| l.origin == origin && l.username == user && l.password.expose_secret() == pw)
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "the vault is unlocked and a fake Zen profile is written", 200, || {
            gate::set_test_answer(true);
            service::ensure_unlocked(Action::Show, AutofillAuth::EveryTime, |_| {});
            let r = root();
            let _ = std::fs::remove_dir_all(&r);
            ff::write_fake_zen(&r);
            direct_import::test_fake(Some(r.clone()), None);
            expect(service::with_vault(|_| ()).is_some() && ff::test_detect_in(&r).len() == 1, "unlocked, Zen found", "locked or not found")
        }),
        step(F, "Import on Zen adds its 3 saved passwords", 300, || {
            guide::test_import_direct("app.zen-browser.zen");
            expect(
                has("https://zen-one.example", "ann", "zen-pw-1") && has("https://zen-two.example", "bob", "zen-pw-2") && has("https://zen-three.example", "cy", "zen-pw-3"),
                "3 rows imported",
                "missing",
            )
        }),
        step(F, "a primary password is asked for, a wrong one refused, the right one imports", 300, || {
            let r = root();
            let prof = r.join("Firefox/Profiles/x.default");
            let _ = std::fs::create_dir_all(&prof);
            let _ = std::fs::write(r.join("Firefox/profiles.ini"), "[Profile0]\nIsRelative=1\nPath=Profiles/x.default\n");
            onyx_passwords::firefox::fixture::write_profile(&prof, true, "s3cret", &[("https://ff-one.example", "dee", "ff-pw-1")]);
            let d = direct_import::for_bundle("org.mozilla.firefox").expect("firefox entry");
            let asked = matches!(direct_import::read_with(d, None), Outcome::PrimaryNeeded { wrong: false });
            let wrong = matches!(direct_import::read_with(d, Some("nope")), Outcome::PrimaryNeeded { wrong: true });
            let ok = matches!(direct_import::read_with(d, Some("s3cret")), Outcome::Rows(rows, 1) if rows.len() == 1);
            direct_import::test_fake(None, None);
            let _ = std::fs::remove_dir_all(&r);
            expect(asked && wrong && ok, "asked, refused, imported", format!("asked {asked}, wrong {wrong}, ok {ok}"))
        }),
    ]
}
