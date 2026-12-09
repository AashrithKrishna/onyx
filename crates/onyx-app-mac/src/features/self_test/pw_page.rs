//! The Passwords page and its service, with the in-memory key store and made-up logins only:
//! first-time setup and the recovery sheet, unlock and lock, add, edit and delete, the window's
//! list, import and export, the clipboard, and the recovery path (a wrong code changes nothing
//! and no new key is ever made).

use std::cell::RefCell;

use objc2_app_kit::NSPasteboard;
use objc2_foundation::NSString;
use onyx_passwords::vault::Login;
use secrecy::ExposeSecret;

use super::*;
use crate::features::passwords::gate::{self, Action};
use crate::features::passwords::page;
use crate::features::passwords::service;
use crate::features::passwords::{AutofillAuth, keychain, lock};

const F: &str = "passwords page";

thread_local! {
    static KEY: RefCell<Option<[u8; 32]>> = const { RefCell::new(None) };
    static CODE: RefCell<String> = const { RefCell::new(String::new()) };
    static RESULT: RefCell<Option<bool>> = const { RefCell::new(None) };
}

fn vault_file() -> std::path::PathBuf {
    service::vault_path(&crate::context::context().expect("context").data_dir)
}

fn unlock_flow() -> bool {
    RESULT.with(|r| *r.borrow_mut() = None);
    service::ensure_unlocked(Action::Show, AutofillAuth::EveryTime, |ok| {
        RESULT.with(|r| *r.borrow_mut() = Some(ok))
    });
    RESULT.with(|r| r.borrow().unwrap_or(false))
}

fn rows() -> Vec<(String, String)> {
    page::test_rows().unwrap_or_default()
}

/// A sheet's accessory view on the window background (it is not in a window here).
fn pic_sheet(v: &objc2_app_kit::NSView, name: &str) {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let b = objc2_app_kit::NSBox::new(mtm);
    b.setBoxType(objc2_app_kit::NSBoxType::Custom);
    b.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setFillColor(&objc2_app_kit::NSColor::windowBackgroundColor());
    let size = v.frame().size;
    b.setContentViewMargins(objc2_foundation::NSSize::new(12.0, 12.0));
    b.setContentView(Some(v));
    b.setFrameSize(objc2_foundation::NSSize::new(
        size.width + 24.0,
        size.height + 24.0,
    ));
    pic(&b, name);
}

fn pic(v: &objc2_app_kit::NSView, name: &str) {
    let dir = with(|r| r.dir.clone());
    snap::view(v, &dir.join(format!("{name}.png")));
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "start clean: no vault, no key, locked", 100, || {
            lock::lock();
            let _ = keychain::store().delete();
            let _ = std::fs::remove_file(vault_file());
            gate::set_test_answer(true);
            expect(
                !vault_file().exists() && keychain::store().load() == Ok(None),
                "clean",
                "not clean",
            )
        }),
        step(
            F,
            "first setup is silent: vault, key and a stored recovery code, no sheet, a reminder is left",
            100,
            || {
                let sheets_before = page::test_sheets().len();
                let ok = unlock_flow();
                let key = keychain::store().load().ok().flatten();
                KEY.with(|k| *k.borrow_mut() = key);
                let code = service::recovery_code().unwrap_or_default();
                CODE.with(|c| *c.borrow_mut() = code.clone());
                let wraps_key = key.is_some()
                    && service::with_vault(|v| {
                        onyx_passwords::recovery::unwrap(&v.header().recovery_wrapped_key, &code).ok() == key
                    }) == Some(true);
                expect(
                    ok && vault_file().exists()
                        && key.is_some()
                        && lock::is_unlocked()
                        && page::test_sheets().len() == sheets_before
                        && service::reminder_pending()
                        && wraps_key,
                    "vault, key, no sheet, reminder, code opens the key",
                    format!(
                        "ok {ok}, vault {}, key {}, new sheets {}, reminder {}, wraps {wraps_key}",
                        vault_file().exists(),
                        key.is_some(),
                        page::test_sheets().len() - sheets_before,
                        service::reminder_pending()
                    ),
                )
            },
        ),
        step(F, "the recovery code is 8 groups of four", 100, || {
            let c = CODE.with(|c| c.borrow().clone());
            expect(
                c.split('-').count() == 8 && c.split('-').all(|g| g.len() == 4),
                "8 groups",
                format!("{} groups", c.split('-').count()),
            )
        }),
        step(
            F,
            "locking, then unlocking asks the gate: no keeps it locked, yes opens it",
            100,
            || {
                lock::lock();
                gate::set_test_answer(false);
                let denied = !unlock_flow() && !lock::is_unlocked();
                gate::set_test_answer(true);
                let allowed = unlock_flow() && lock::is_unlocked();
                expect(
                    denied && allowed,
                    "gate decides",
                    format!("denied {denied}, allowed {allowed}"),
                )
            },
        ),
        step(
            F,
            "the empty page opens (Touch ID asked first)",
            400,
            || {
                let Some(cx) = crate::context::context() else {
                    return fail("no context");
                };
                lock::lock();
                gate::set_test_answer(false);
                let _ = page::show(&cx);
                let closed_when_denied = !page::test_is_open();
                gate::set_test_answer(true);
                let _ = page::show(&cx);
                expect(
                    closed_when_denied && page::test_is_open() && rows().is_empty(),
                    "opens only after the gate",
                    format!("denied-closed {closed_when_denied}"),
                )
            },
        ),
        step(F, "shot: the empty state with the recovery reminder", 600, || {
            if let Some(v) = page::test_view() {
                pic(&v, "pw-page-empty");
            }
            expect(page::test_reminder_visible(), "card shows", "no reminder card")
        }),
        step(F, "the \"…\" menu has import, import from another browser, export and show recovery code", 100, || {
            let m = page::test_menu();
            expect(
                m == ["Import CSV…", "Import from another browser…", "Export…", "Show recovery code…"],
                "four items",
                format!("{m:?}"),
            )
        }),
        step(F, "show recovery code asks Touch ID first: no shows nothing, yes shows the stored code and drops the card", 100, || {
            let n = page::test_sheets().len();
            gate::set_test_answer(false);
            page::test_menu_pick(3);
            let denied = page::test_sheets().len() == n && page::test_reminder_visible();
            gate::set_test_answer(true);
            page::test_menu_pick(3);
            if let Some(v) = page::test_sheets().last() {
                pic_sheet(v, "pw-recovery-shown");
            }
            let shown = page::test_sheets().len() == n + 1 && page::test_last_code() == CODE.with(|c| c.borrow().clone());
            expect(
                denied && shown && !page::test_reminder_visible() && !service::reminder_pending(),
                "gated, shown, card gone",
                format!("denied {denied}, shown {shown}"),
            )
        }),
        step(F, "shot: the empty state after the card is gone", 400, || {
            if let Some(v) = page::test_view() {
                pic(&v, "pw-page-empty-2");
            }
            pass("shot")
        }),
        step(
            F,
            "add, edit and delete a login through the service",
            100,
            || {
                let mut a = Login::new("https://alpha.example", "ann", "password1");
                a.notes = "Made-up test login".into();
                let b = Login::new("https://beta.example", "bob", "password1");
                let mut c = Login::new("https://gamma.example", "cy", "k9#Vq!2mZr8$Lw4Tx");
                c.totp = Some(secrecy::SecretString::from("JBSWY3DPEHPK3PXP".to_owned()));
                let ok = service::with_vault(|v| {
                    v.add_login(&a).is_ok()
                        && v.add_login(&b).is_ok()
                        && v.add_login(&c).is_ok()
                        && {
                            let mut e = a.clone();
                            e.username = "ann.edited".into();
                            v.update_login(&e).is_ok()
                        }
                        && {
                            let tmp = Login::new("https://gone.example", "x", "y");
                            v.add_login(&tmp).is_ok() && v.delete_login(tmp.id).is_ok()
                        }
                        && v.logins().map(|l| l.len()) == Ok(3)
                        && v.logins().unwrap().iter().any(|l| {
                            l.username == "ann.edited" && l.password.expose_secret() == "password1"
                        })
                });
                expect(
                    ok == Some(true),
                    "3 logins, one edited, one deleted",
                    format!("{ok:?}"),
                )
            },
        ),
        step(
            F,
            "the list shows the three logins, sorted by site",
            300,
            || {
                page::test_set_mode(0);
                let r = rows();
                let titles: Vec<_> = r.iter().map(|x| x.0.as_str()).collect();
                expect(
                    titles == ["alpha.example", "beta.example", "gamma.example"]
                        && r[0].1 == "ann.edited",
                    "sorted",
                    format!("{r:?}"),
                )
            },
        ),
        step(F, "search narrows the list", 100, || {
            page::test_search("bob");
            let one = rows().len() == 1;
            page::test_search("");
            expect(
                one && rows().len() == 3,
                "1 then 3",
                "search did not filter",
            )
        }),
        step(F, "shot: three logins with one selected", 600, || {
            page::test_select(0);
            pass("selected")
        }),
        step(F, "capture the page with a login selected", 400, || {
            if let Some(v) = page::test_view() {
                pic(&v, "pw-page-3-logins");
            }
            pass("shot")
        }),
        step(
            F,
            "the security tab lists the weak and reused logins only",
            400,
            || {
                page::test_set_mode(1);
                let r = rows();
                let ok = r.len() == 2
                    && r.iter()
                        .all(|x| x.1.contains("Weak password") && x.1.contains("Used on 2"));
                if let Some(v) = page::test_view() {
                    pic(&v, "pw-page-security");
                }
                page::test_set_mode(0);
                expect(ok, "alpha and beta flagged", format!("{r:?}"))
            },
        ),
        step(
            F,
            "importing a made-up CSV adds new logins and merges duplicates",
            100,
            || {
                let csv = "name,url,username,password,note\nx,https://delta.example,dee,zz-pw-1,hi\ny,https://beta.example,bob,new-pw-2,\nz,android://nope,u,p,\nw,https://epsilon.example,e,,\n";
                let Ok((rows, skipped)) = onyx_passwords::csv_io::import_counted(csv.as_bytes())
                else {
                    return fail("parse");
                };
                let report = service::import_rows(&rows, true);
                page::test_set_mode(0);
                let titles: Vec<String> = self::rows().into_iter().map(|r| r.0).collect();
                let beta_pw = service::with_vault(|v| {
                    v.logins()
                        .unwrap()
                        .iter()
                        .find(|l| l.origin == "https://beta.example")
                        .map(|l| l.password.expose_secret().to_owned())
                })
                .flatten();
                expect(
                    skipped == 2
                        && report
                            == Some(Ok(service::ImportReport {
                                added: 1,
                                updated: 1,
                                unchanged: 0,
                            }))
                        && titles.len() == 4
                        && beta_pw.as_deref() == Some("new-pw-2"),
                    "1 added, 1 updated, 2 skipped",
                    format!("skipped {skipped}, report {report:?}, rows {titles:?}"),
                )
            },
        ),
        step(
            F,
            "export writes a CSV only the owner can read",
            100,
            || {
                let path = with(|r| r.dir.clone()).join("pw-export-test.csv");
                let ok = page::export_to(&path.to_string_lossy());
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let mode = std::fs::metadata(&path)
                    .map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777)
                    .unwrap_or(0);
                let _ = std::fs::remove_file(&path);
                expect(
                    ok && text.starts_with("name,url,username,password,note")
                        && text.contains("delta.example")
                        && mode == 0o600,
                    "csv, 0600",
                    format!("ok {ok}, mode {mode:o}"),
                )
            },
        ),
        step(
            F,
            "copying a password marks it concealed and transient, then clears it after the delay",
            100,
            || {
                page::copy_secret("pw-clip-test", 1);
                let pb = NSPasteboard::generalPasteboard();
                let has = |t: &str| pb.stringForType(&NSString::from_str(t)).is_some();
                expect(
                    has("org.nspasteboard.ConcealedType")
                        && has("org.nspasteboard.TransientType")
                        && has("public.utf8-plain-text"),
                    "concealed and transient",
                    "types missing",
                )
            },
        ),
        step(F, "the copy is cleared after the delay", 1700, || {
            let pb = NSPasteboard::generalPasteboard();
            let left = pb
                .stringForType(&NSString::from_str("public.utf8-plain-text"))
                .map(|s| s.to_string());
            expect(
                left.as_deref() != Some("pw-clip-test"),
                "cleared",
                "still on the clipboard",
            )
        }),
        step(
            F,
            "closing the page and locking drop the vault",
            100,
            || {
                page::test_close();
                lock::lock();
                expect(
                    !page::test_is_open() && service::with_vault(|_| ()).is_none(),
                    "closed and locked",
                    "still open",
                )
            },
        ),
        step(
            F,
            "a vault with no key: a wrong recovery code changes nothing and makes no key",
            100,
            || {
                let _ = keychain::store().delete();
                page::test_queue(
                    vec![],
                    vec![Some(onyx_passwords::recovery::generate().unwrap()), None],
                );
                let ok = unlock_flow();
                expect(
                    !ok && keychain::store().load() == Ok(None) && !lock::is_unlocked(),
                    "refused, no key",
                    format!("ok {ok}"),
                )
            },
        ),
        step(
            F,
            "the right recovery code unlocks and puts back the same key",
            100,
            || {
                let code = CODE.with(|c| c.borrow().clone());
                page::test_queue(vec![], vec![Some(code.to_lowercase().replace('-', " "))]);
                let ok = unlock_flow();
                let key = keychain::store().load().ok().flatten();
                let same = key.is_some() && key == KEY.with(|k| *k.borrow());
                expect(
                    ok && same && lock::is_unlocked(),
                    "same key back",
                    format!("ok {ok}, same {same}"),
                )
            },
        ),
        step(F, "the logins survived the recovery", 100, || {
            let n = service::with_vault(|v| v.logins().map(|l| l.len()).unwrap_or(0));
            expect(n == Some(4), "4 logins", format!("{n:?}"))
        }),
        step(F, "clean up", 100, || {
            lock::lock();
            let _ = keychain::store().delete();
            let _ = std::fs::remove_file(vault_file());
            page::test_queue(vec![], vec![]);
            pass("cleaned")
        }),
    ]
}
