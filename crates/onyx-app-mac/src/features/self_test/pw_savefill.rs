//! Section "passwords save fill": a submitted sign-in is offered for saving (and lands in the
//! vault), a revisit fills through the menu, an update is offered when the password changed, a
//! private window and an excluded site get no sheet, and a form that posts to another site asks
//! before it is filled. Only made-up values; the in-memory key store.

use std::cell::{Cell, RefCell};

use onyx_passwords::origin::Origin;
use secrecy::ExposeSecret;
use uuid::Uuid;

use super::steps::{b, eval, got, open};
use super::*;
use crate::features::passwords::gate::{self, Action};
use crate::features::passwords::save_bar::{self, Answer};
use crate::features::passwords::{AutofillAuth, fill_menu, keychain, lock, service};

const F: &str = "passwords save fill";

thread_local! {
    static TAB: Cell<Option<Uuid>> = const { Cell::new(None) };
    static PID: Cell<Option<i32>> = const { Cell::new(None) };
    static N: Cell<usize> = const { Cell::new(0) };
    static PROMPTS: Cell<u32> = const { Cell::new(0) };
    static OK: RefCell<Option<bool>> = const { RefCell::new(None) };
}

fn tab() -> Uuid {
    TAB.with(|t| t.get()).expect("tab")
}

fn vault_file() -> std::path::PathBuf {
    service::vault_path(&crate::context::context().expect("context").data_dir)
}

fn origin() -> Origin {
    Origin::parse(&format!("http://127.0.0.1:{}", with(|r| r.port))).expect("origin")
}

/// The vault may have locked since the last step (a screen lock or sleep notification, or an idle
/// limit another section left short): open it again, as the first step did, before using it.
fn unlock() {
    if !lock::is_unlocked() {
        gate::set_test_answer(true);
        service::ensure_unlocked(Action::Show, AutofillAuth::EveryTime, |_| {});
    }
}

fn saved() -> Vec<(String, String)> {
    unlock();
    service::with_vault(|v| {
        v.find_by_origin(&origin())
            .unwrap_or_default()
            .into_iter()
            .map(|(l, _)| (l.username, l.password.expose_secret().to_owned()))
            .collect()
    })
    .unwrap_or_default()
}

fn open_form() {
    unlock();
    TAB.with(|t| t.set(Some(open("/login-form", "Sign in"))));
}

/// Types into the form and clicks Sign in like a person.
fn submit(user: &str, pass: &str) {
    unlock();
    let page = b().shown_page().expect("page");
    if let Some(f) = fill_menu::test_main_frame(tab()) {
        super::pw_fix::touch(&page, &f.info);
    }
    eval(
        "pwsf-submit",
        &format!(
            "document.querySelector('[name=username]').value='{user}'; document.querySelector('[name=password]').value='{pass}'; document.querySelector('button').click(); 'ok'"
        ),
    );
}

fn sheets() -> usize {
    save_bar::test_sheets().len()
}

fn last_title() -> String {
    save_bar::test_sheets().last().map(|s| s.0.clone()).unwrap_or_default()
}

fn pic(v: &objc2_app_kit::NSView, name: &str) {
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
    snap::view(&b, &dir.join(format!("{name}.png")));
}

/// The bubble on a card like the popover's, in the light or dark appearance (it was never on
/// screen, so there is no popover material behind it).
fn bubble_pic(v: &objc2_app_kit::NSView, name: &str, dark: bool) {
    use objc2_app_kit::{NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAppearanceNameDarkAqua};
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let b = objc2_app_kit::NSBox::new(mtm);
    b.setBoxType(objc2_app_kit::NSBoxType::Custom);
    b.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setCornerRadius(10.0);
    b.setFillColor(&objc2_app_kit::NSColor::controlBackgroundColor());
    b.setContentViewMargins(objc2_foundation::NSSize::ZERO);
    let size = v.frame().size;
    b.setContentView(Some(v));
    b.setFrameSize(size);
    // SAFETY: immutable extern statics.
    let name_ap = unsafe { if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
    b.setAppearance(NSAppearance::appearanceNamed(name_ap).as_deref());
    let dir = with(|r| r.dir.clone());
    snap::view(&b, &dir.join(format!("{name}.png")));
    b.setAppearance(None);
}

fn fields() -> &'static str {
    "document.querySelector('[name=username]').value + '|' + document.querySelector('[name=password]').value"
}

fn lbl(name: &str, what: &str) -> &'static str {
    Box::leak(format!("{name}: {what}").into_boxed_str())
}

/// A sign-in whose page script does the request and then navigates (or shows an error): the
/// save offer must come before the page unloads, and never after a visible error.
fn nav_steps(name: &'static str, path: String, user: &'static str, formless: bool, offered: bool) -> Vec<Step> {
    vec![
        step(F, lbl(name, "the page opens"), 100, move || {
            TAB.with(|t| t.set(Some(open(&path.replace("PORT2", &with(|r| r.port2).to_string()), "Sign in"))));
            pass("opened")
        }),
        step(F, lbl(name, "its fields are reported"), 2500, || {
            expect(!fill_menu::test_forms(tab()).is_empty(), "fields seen", "none reported")
        }),
        step(F, lbl(name, "sign in"), 100, move || {
            save_bar::test_answers(vec![Answer::default()]);
            N.with(|n| n.set(sheets()));
            let page = b().shown_page().expect("page");
            PID.with(|p| p.set(page.web_process_id()));
            unlock();
            let f = fill_menu::test_main_frame(tab()).expect("frame");
            super::pw_fix::touch(&page, &f.info);
            eval("pwsf-nav", &format!("document.querySelector('[name=username]').value='{user}'; document.querySelector('[name=password]').value='pw-nav-1'; 'ok'"));
            if formless {
                let js = "return globalThis.__onyxPw.formless({ isTrusted: true, type: 'click', target: document.querySelector('button') }) ?? 1;";
                page.call_async_js_in_frame(&f.info, crate::features::passwords::script::WORLD, js, &[], Box::new(|_| {}));
            }
            eval("pwsf-nav-go", "document.querySelector('button').click(); 'ok'");
            pass("submitted")
        }),
        step(F, lbl(name, if offered { "the save offer appears" } else { "no offer" }), 2500, move || {
            let n = sheets() - N.with(|n| n.get());
            let ok = if offered { n == 1 && last_title() == "Save password?" && saved().iter().any(|(u, _)| u == user) } else { n == 0 };
            expect(ok, "as expected", format!("{n} new sheets, title {:?}", last_title()))
        }),
    ]
}

pub fn steps() -> Vec<Step> {
    let mut v = steps_base();
    v.extend(nav_steps("xhr then location.assign", "/login-xhr".into(), "nav-a", false, true));
    v.extend(nav_steps("formless then location.replace", "/login-formless".into(), "nav-b", true, true));
    v.extend(nav_steps("visible error, no navigation", "/login-xhr-error".into(), "nav-c", false, false));
    v.extend(nav_steps("empty error container", "/login-empty-error".into(), "nav-d", false, true));
    let cross = "/login-xhr-cross?p=PORT2".to_owned();
    v.extend(nav_steps("xhr then location.assign to another site", cross, "nav-e", false, true));
    v.push(step(F, "the cross-site sign-in swapped the web process", 100, || {
        let (before, after) = (PID.with(|p| p.get()), b().shown_page().and_then(|p| p.web_process_id()));
        expect(before.is_some() && before != after, "process changed", format!("before {before:?}, after {after:?}"))
    }));
    v.push(step(F, "its test logins are removed again", 100, || {
        unlock();
        crate::features::command_bar::forget_signed_in_for_test();
        let left = service::with_vault(|v| {
            for l in v.logins().unwrap_or_default() {
                if l.origin.starts_with("http://127.0.0.1") {
                    let _ = v.delete_login(l.id);
                }
            }
            v.logins().unwrap_or_default().iter().filter(|l| l.origin.starts_with("http://127.0.0.1")).count()
        });
        expect(left == Some(0), "no test logins left", format!("{left:?}"))
    }));
    v
}

fn steps_base() -> Vec<Step> {
    vec![
        step(F, "start clean with an open vault", 100, || {
            lock::lock();
            let _ = keychain::store().delete();
            let _ = std::fs::remove_file(vault_file());
            gate::set_test_answer(true);
            OK.with(|o| *o.borrow_mut() = None);
            service::ensure_unlocked(Action::Show, AutofillAuth::EveryTime, |ok| OK.with(|o| *o.borrow_mut() = Some(ok)));
            let ok = OK.with(|o| o.borrow().unwrap_or(false));
            expect(ok && lock::is_unlocked(), "unlocked", format!("ok {ok}"))
        }),
        step(F, "the sign-in page opens", 100, || {
            open_form();
            pass("opened")
        }),
        step(F, "its form is reported", 2500, || {
            let f = fill_menu::test_forms(tab());
            expect(!f.is_empty(), "form seen", "no form reported")
        }),
        step(F, "signing in offers to save", 100, || {
            save_bar::test_answers(vec![Answer::default()]);
            N.with(|n| n.set(sheets()));
            submit("ash", "pw-test-1");
            pass("submitted")
        }),
        step(F, "the bubble said Save password? and the vault has the login", 2000, || {
            let ok = sheets() == N.with(|n| n.get()) + 1 && last_title() == "Save password?" && saved() == [("ash".to_owned(), "pw-test-1".to_owned())];
            if let Some((_, v)) = save_bar::test_sheets().last() {
                bubble_pic(v, "pw-save-bubble", false);
                bubble_pic(v, "pw-save-bubble-dark", true);
            }
            expect(ok, "saved", format!("sheets {}, title {:?}, saved {}", sheets(), last_title(), saved().len()))
        }),
        step(F, "a site with a saved login: what is read there is reported", 100, || {
            super::read_memory::report("zebrapassageSignedIn", None)
        }),
        step(F, "a site with a saved login posts no reads: nothing was kept", 1500, || {
            match super::read_memory::found("zebrapassageSignedIn") {
                Ok(m) => expect(m.is_empty(), "nothing kept for a signed-in site", format!("{} hit(s)", m.len())),
                Err(o) => o,
            }
        }),
        step(F, "revisiting the sign-in page", 100, || {
            open_form();
            pass("opened")
        }),
        step(F, "the form is reported again", 2500, || {
            expect(!fill_menu::test_forms(tab()).is_empty(), "form seen", "no form reported")
        }),
        step(F, "the fill action opens the menu with the saved login", 100, || {
            unlock();
            let cx = crate::context::context().expect("context");
            let opened = fill_menu::fill(&cx);
            let rows = fill_menu::test_rows();
            let want = format!("ash · http://127.0.0.1:{}", with(|r| r.port));
            if let Some(v) = fill_menu::test_view() {
                pic(&v, "pw-fill-menu");
            }
            expect(opened && rows == [want.clone()], format!("one row {want}"), format!("opened {opened}, rows {rows:?}"))
        }),
        step(F, "choosing it fills the form", 100, || {
            fill_menu::test_pick(0);
            pass("picked")
        }),
        step(F, "the page has the values", 1000, || {
            eval("pwsf-vals", fields());
            pass("asked")
        }),
        step(F, "username and password are in", 600, || {
            let g = got("pwsf-vals");
            expect(g == "ash|pw-test-1", "filled", format!("got {g:?}"))
        }),
        step(F, "a changed password offers an update", 100, || {
            open_form();
            pass("opened")
        }),
        step(F, "form reported before the update", 2500, || {
            save_bar::test_answers(vec![Answer::default()]);
            N.with(|n| n.set(sheets()));
            expect(!fill_menu::test_forms(tab()).is_empty(), "form seen", "no form reported")
        }),
        step(F, "sign in with a new password", 100, || {
            submit("ash", "pw-test-2");
            pass("submitted")
        }),
        step(F, "the bubble said update and the vault has the new password, once", 2000, || {
            let s = saved();
            if let Some((_, v)) = save_bar::test_sheets().last() {
                bubble_pic(v, "pw-update-bubble", false);
            }
            let ok = sheets() == N.with(|n| n.get()) + 1 && last_title() == "Update password?" && s == [("ash".to_owned(), "pw-test-2".to_owned())];
            expect(ok, "updated", format!("title {:?}, saved {s:?}", last_title()).replace("pw-test-2", "<new>"))
        }),
        step(F, "the same password again offers nothing", 100, || {
            open_form();
            pass("opened")
        }),
        step(F, "form reported before the repeat", 2500, || {
            N.with(|n| n.set(sheets()));
            expect(!fill_menu::test_forms(tab()).is_empty(), "form seen", "no form reported")
        }),
        step(F, "sign in with the saved password", 100, || {
            submit("ash", "pw-test-2");
            pass("submitted")
        }),
        step(F, "no sheet", 1500, || expect(sheets() == N.with(|n| n.get()), "no sheet", format!("{} sheets", sheets()))),
        // With the vault locked, as it is most of the day.
        step(F, "locked: the sign-in page opens", 100, || {
            open_form();
            fill_menu::test_dismiss();
            lock::lock();
            gate::set_test_answer(true);
            PROMPTS.with(|p| p.set(gate::test_prompts()));
            expect(!lock::is_unlocked(), "locked", "still unlocked")
        }),
        step(F, "locked: its form is reported", 2500, || {
            if let Some((_, page)) = fill_menu::browser_of(tab()) {
                let js = "__onyxPw.evenHidden = true; __onyxPw.report(); 'ok'";
                page.eval_in_world(js, Some(crate::features::passwords::script::WORLD), Box::new(|_| {}));
            }
            expect(!fill_menu::test_forms(tab()).is_empty(), "form seen", "no form reported")
        }),
        step(F, "locked: the saved account is offered without a click or Touch ID", 800, || {
            let rows = fill_menu::test_rows();
            let want = format!("ash · http://127.0.0.1:{}", with(|r| r.port));
            let asked = gate::test_prompts() - PROMPTS.with(|p| p.get());
            let ok = rows == [want] && asked == 0 && !lock::is_unlocked();
            fill_menu::test_pick(0);
            expect(ok, "offered", format!("rows {rows:?}, asked {asked}, unlocked {}", lock::is_unlocked()))
        }),
        step(F, "locked: choosing it asked once and filled both boxes", 1000, || {
            eval("pwsf-lock", fields());
            let asked = gate::test_prompts() - PROMPTS.with(|p| p.get());
            expect(asked == 1, "asked once", format!("asked {asked}"))
        }),
        step(F, "locked: both are in", 600, || {
            let g = got("pwsf-lock");
            expect(g == "ash|pw-test-2", "filled", format!("got {g:?}").replace("pw-test-2", "<saved>"))
        }),
        step(F, "locked: the same password asks nothing", 100, || {
            N.with(|n| n.set(sheets()));
            submit("ash", "pw-test-2");
            lock::lock();
            pass("submitted")
        }),
        step(F, "locked: no sheet, then the page opens again", 1500, || {
            let same = sheets() == N.with(|n| n.get());
            open_form();
            expect(same, "no sheet", format!("{} sheets", sheets()))
        }),
        step(F, "locked: the form is back", 2500, || {
            save_bar::test_answers(vec![Answer::default()]);
            N.with(|n| n.set(sheets()));
            expect(!fill_menu::test_forms(tab()).is_empty(), "form seen", "no form reported")
        }),
        step(F, "locked: sign in with a new password", 100, || {
            submit("ash", "pw-test-4");
            lock::lock();
            PROMPTS.with(|p| p.set(gate::test_prompts()));
            pass("submitted")
        }),
        step(F, "locked: it asks to update, and Update keeps it without Touch ID", 2000, || {
            let asked = gate::test_prompts() - PROMPTS.with(|p| p.get());
            let title = last_title();
            let new = service::peek(|v| v.logins().unwrap_or_default().iter().any(|l| l.username == "ash" && l.password.expose_secret() == "pw-test-4")) == Some(true);
            let hints = crate::context::context().is_some_and(|cx| {
                let vault = service::vault_path(&cx.data_dir);
                let file = onyx_passwords::site_hints::hints_path(&vault);
                // Saving while locked must write them too.
                let _ = std::fs::remove_file(&file);
                let _ = service::save_login(&onyx_passwords::vault::Login::new(&origin().to_string(), "ash", "pw-test-4"));
                onyx_passwords::site_hints::has_login(&vault, &origin())
            });
            let ok = hints && sheets() == N.with(|n| n.get()) + 1 && title == "Update password?" && new && asked == 0 && !lock::is_unlocked();
            // As the next steps expect it.
            unlock();
            let _ = service::save_login(&onyx_passwords::vault::Login::new(&origin().to_string(), "ash", "pw-test-2"));
            expect(ok, "updated", format!("title {title:?}, kept {new}, asked {asked}, hints {hints}"))
        }),
        step(F, "an excluded site gets no sheet", 100, || {
            let ok = matches!(service::add_exclusion(&origin()), Some(Ok(())));
            open_form();
            expect(ok, "excluded", "could not exclude")
        }),
        step(F, "form reported on the excluded site", 2500, || {
            N.with(|n| n.set(sheets()));
            expect(!fill_menu::test_forms(tab()).is_empty(), "form seen", "no form reported")
        }),
        step(F, "sign in there", 100, || {
            submit("zed", "pw-test-3");
            pass("submitted")
        }),
        step(F, "no sheet appeared and nothing was saved", 1500, || {
            let n = saved().len();
            service::with_vault(|v| {
                let _ = v.remove_exclusion(&origin());
            });
            expect(sheets() == N.with(|n| n.get()) && n == 1, "nothing", format!("{} sheets, {n} saved", sheets()))
        }),
        step(F, "a private window's candidate gets no sheet", 100, || {
            let before = sheets();
            if let Some(f) = fill_menu::test_main_frame(tab()) {
                save_bar::test_candidate(tab(), &f, true, "pat", "pw-test-4");
            }
            expect(sheets() == before && saved().len() == 1, "no sheet in private", format!("{} sheets", sheets()))
        }),
        step(F, "a form that posts to another site opens", 100, || {
            open_form();
            pass("opened")
        }),
        step(F, "its form is reported first", 2500, || expect(!fill_menu::test_forms(tab()).is_empty(), "form seen", "no form")),
        step(F, "the form's action is pointed at another port", 100, || {
            let port2 = with(|r| r.port2);
            eval("pwsf-act", &format!("document.querySelector('form').action='http://127.0.0.1:{port2}/login-post'; 'ok'"));
            pass("changed")
        }),
        step(F, "its other-site action is reported", 2500, || {
            let f = fill_menu::test_forms(tab());
            expect(f.iter().any(|x| !x.action_host.is_empty()), "action host seen", format!("{} forms", f.len()))
        }),
        step(F, "choosing the login asks first (answer no)", 100, || {
            fill_menu::test_confirms(vec![false]);
            unlock();
            let cx = crate::context::context().expect("context");
            fill_menu::fill(&cx);
            fill_menu::test_pick(0);
            pass("picked")
        }),
        step(F, "it asked and the form stayed empty", 1200, || {
            eval("pwsf-empty", fields());
            pass("asked")
        }),
        step(F, "empty", 600, || {
            let asked = fill_menu::test_asked();
            let g = got("pwsf-empty");
            let want = format!("This form sends to http://127.0.0.1:{}. Fill anyway?", with(|r| r.port2));
            expect(g == "|" && asked == [want], "asked, empty", format!("got {g:?}, asked {asked:?}"))
        }),
        step(F, "choosing it again and saying yes fills", 100, || {
            fill_menu::test_confirms(vec![true]);
            unlock();
            let cx = crate::context::context().expect("context");
            fill_menu::fill(&cx);
            fill_menu::test_pick(0);
            pass("picked")
        }),
        step(F, "the retry filled", 1200, || {
            eval("pwsf-yes", fields());
            pass("asked")
        }),
        step(F, "values are in", 600, || {
            let g = got("pwsf-yes");
            expect(g == "ash|pw-test-2", "filled", format!("got {g:?}").replace("pw-test-2", "<pw>"))
        }),
    ]
}
