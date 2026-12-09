//! One-click Firefox-family import: a fake Zen profile (made-up logins) in the test data folder
//! is found through its profiles.ini and decrypts to its rows. Never reads real browser data.

use super::*;
use crate::features::passwords::direct_import_firefox as ff;

const F: &str = "passwords firefox import";

pub fn steps() -> Vec<Step> {
    vec![step(F, "a fake Zen profile is found and imports its 3 logins", 300, || {
        let support = with(|r| r.dir.clone()).join("fake-app-support");
        ff::write_fake_zen(&support);
        let found = ff::test_detect_in(&support);
        let r = found.iter().find(|b| b.name == "Zen").map(|b| ff::import_firefox(b, None));
        let _ = std::fs::remove_dir_all(&support);
        match r {
            Some(Ok(i)) => expect(i.rows.len() == 3 && i.skipped == 1, "3 rows, 1 skipped", format!("{} rows, {} skipped", i.rows.len(), i.skipped)),
            Some(Err(e)) => fail(format!("{e}")),
            None => fail("Zen not detected"),
        }
    })]
}
