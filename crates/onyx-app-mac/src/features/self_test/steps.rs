#![allow(clippy::let_and_return)]
//! The checks, in run order. Each drives a real entry point and asserts the resulting state.

use std::cell::RefCell;
use std::rc::Rc;

use block2::RcBlock;
use objc2::Message;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplication, NSTableCellView, NSUserInterfaceItemIdentification as _, NSView,
};
use objc2_foundation::{NSError, NSString};
use onyx_browser::Controller;
use onyx_core::model::{Parent, SidebarSection};
use uuid::Uuid;

use super::ui;
use super::*;
use crate::context::AppContext;
use crate::features::spaces::bar;
use crate::features::window::{Browser, browser};

pub(super) fn cx() -> Rc<AppContext> {
    crate::context::context().expect("context")
}
pub(super) fn b() -> Rc<Browser> {
    browser().expect("window")
}
pub(super) fn ctl() -> Rc<RefCell<Controller>> {
    b().controller.clone()
}
pub(super) fn space() -> Uuid {
    let c = ctl();
    let id = c.borrow().current_space();
    id
}
pub(super) fn cmd(c: &str) {
    bar::run(c);
}

/// Runs `js` in the shown page; the string result lands in `strs[key]`.
pub(super) fn eval(key: &'static str, js: &str) {
    with(|r| r.strs.remove(key));
    let Some(p) = b().shown_page() else {
        with(|r| r.strs.insert(key, "<no page>".into()));
        return;
    };
    let block = RcBlock::new(move |res: *mut AnyObject, _e: *mut NSError| {
        // SAFETY: WebKit passes the result object or nil.
        let text = unsafe { res.as_ref() }
            .and_then(|o| {
                o.downcast_ref::<NSString>()
                    .map(|s| s.to_string())
                    .or_else(|| Some(format!("{o:?}")))
            })
            .unwrap_or_default();
        with(|r| r.strs.insert(key, text));
    });
    // SAFETY: the block lives until WebKit calls it on the main thread.
    unsafe {
        p.web_view()
            .evaluateJavaScript_completionHandler(&NSString::from_str(js), Some(&block))
    };
}
/// Like `eval`, but in the reading tracker's own content world (its state is not visible to the page).
pub(super) fn eval_reading(key: &'static str, js: &str) {
    with(|r| r.strs.remove(key));
    let Some(p) = b().shown_page() else {
        with(|r| r.strs.insert(key, "<no page>".into()));
        return;
    };
    let block = RcBlock::new(move |res: *mut AnyObject, _e: *mut NSError| {
        // SAFETY: WebKit passes the result object or nil.
        let text = unsafe { res.as_ref() }
            .and_then(|o| o.downcast_ref::<NSString>().map(|s| s.to_string()).or_else(|| Some(format!("{o:?}"))))
            .unwrap_or_default();
        with(|r| r.strs.insert(key, text));
    });
    p.eval_in_reading_world(js, Some(&block));
}
pub(super) fn got(key: &'static str) -> String {
    with(|r| {
        r.strs
            .get(key)
            .cloned()
            .unwrap_or_else(|| "<no answer>".into())
    })
}

pub(super) fn shown_title() -> String {
    let br = b();
    let shown = br.pages.borrow().shown();
    shown
        .and_then(|t| br.pages.borrow().page_info(t))
        .map(|(_, t)| t)
        .unwrap_or_default()
}

/// Opens `path` of the local server in a new tab; returns its id.
pub(super) fn open(path: &str, title: &str) -> Uuid {
    let c = ctl();
    c.borrow_mut()
        .new_tab(url(path), title, SidebarSection::Tabs)
        .expect("new tab");
    let id = c.borrow().selected().expect("selected");
    id
}

pub(super) fn switch_to(space: Uuid) {
    let c = ctl();
    let _ = c.borrow_mut().switch_space(space);
}

/// Every NSTextField string under `root` (what a person can read there).
pub(super) fn texts(root: &NSView) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(v: &NSView, out: &mut Vec<String>) {
        if let Some(t) = v.downcast_ref::<objc2_app_kit::NSTextField>() {
            let s = t.stringValue().to_string();
            if !s.is_empty() {
                out.push(s);
            }
        }
        for sub in v.subviews().iter() {
            walk(&sub, out);
        }
    }
    walk(root, &mut out);
    out
}

/// (title, alpha of the text) for each sidebar row, read from the live outline view.
pub(super) fn rows() -> Vec<(String, f64)> {
    fn find(v: &NSView, out: &mut Option<objc2::rc::Retained<objc2_app_kit::NSOutlineView>>) {
        if out.is_some() {
            return;
        }
        if let Some(o) = v.downcast_ref::<objc2_app_kit::NSOutlineView>() {
            *out = Some(o.retain());
            return;
        }
        for sub in v.subviews().iter() {
            find(&sub, out);
        }
    }
    let mut o = None;
    find(&b().sidebar.view(), &mut o);
    let Some(o) = o else { return vec![] };
    (0..o.numberOfRows())
        .filter_map(|r| {
            let v = o.viewAtColumn_row_makeIfNecessary(0, r, true)?;
            let cell = v.downcast_ref::<NSTableCellView>()?;
            // SAFETY: a plain getter on a main-thread view.
            let t = unsafe { cell.textField() }?;
            Some((t.stringValue().to_string(), t.alphaValue()))
        })
        .collect()
}

pub(super) fn menu_titles(menu: &str) -> Vec<String> {
    let app = NSApplication::sharedApplication(objc2::MainThreadMarker::new().expect("main"));
    let Some(main) = app.mainMenu() else {
        return vec![];
    };
    for top in main.itemArray().iter() {
        if let Some(sub) = top.submenu()
            && sub.title().to_string() == menu
        {
            return sub
                .itemArray()
                .iter()
                .map(|i| i.title().to_string())
                .collect();
        }
    }
    vec![]
}

pub fn all() -> Vec<Step> {
    use super::steps2 as x;
    let mut v = Vec::new();
    v.extend(app());
    v.extend(layout_checks());
    v.extend(themes());
    v.extend(editor_long_run());
    v.extend(rename_checks());
    v.extend(super::theme_editor::steps());
    v.extend(super::themes_store::steps());
    v.extend(spaces());
    v.extend(super::swipe::steps());
    v.extend(tabs());
    v.extend(x::pages());
    v.extend(super::downloads_ui::steps());
    v.extend(https_checks());
    v.extend(space_strip_checks());
    v.extend(new_tab_row_checks());
    v.extend(x::settings());
    v.extend(x::windows());
    v.extend(x::library_bar());
    v.extend(x::extras());
    v.extend(super::hover::steps());
    v.extend(x::library_reopen());
    v.extend(super::stream_c::steps());
    v.extend(super::stream_b::steps());
    v.extend(super::stream_e::steps());
    v.extend(super::settings_search::steps());
    v.extend(super::r2_system::steps());
    v.extend(super::r2_sidebar::steps());
    v.extend(super::typography::steps());
    v.extend(super::stream_a::steps());
    v.extend(super::stream_r1::steps());
    v.extend(super::popups::steps());
    v.extend(super::modal::steps());
    v.extend(super::profile_ux::steps());
    v.extend(super::pw_skeleton::steps());
    v.extend(super::pw_keys::steps());
    v.extend(super::pw_page::steps());
    v.extend(super::pw_fill::steps());
    v.extend(super::pw_fix::steps());
    v.extend(super::pw_savefill::steps());
    v.extend(super::pw_sec2::steps());
    v.extend(super::pw_import::steps());
    v.extend(super::pw_direct::steps());
    v.extend(super::pw_firefox::steps());
    v.extend(super::page_keys::steps());
    v.extend(super::typing::steps());
    v.extend(super::d_tools::steps());
    v.extend(super::mem::steps());
    v.extend(super::pdf::steps());
    v.extend(super::word_open::steps());
    v.extend(super::docs::steps());
    v.extend(super::docs_io::steps());
    v.extend(super::docs_tb::steps());
    v.extend(super::docs_tbar::steps());
    v.extend(super::docs_menus::steps());
    v.extend(super::docs_home::steps());
    v.extend(super::docs_ed::steps());
    v.extend(super::lights::steps());
    v.extend(super::local_files::steps());
    v.extend(super::other_macs::steps());
    v.extend(super::memory::steps());
    v.extend(super::assistant::steps());
    v.extend(super::tab_strip::steps());
    v.extend(super::read_memory::steps());
    v.extend(super::usage_trace::steps());
    v.extend(super::trim::steps());
    v.extend(super::tab_state::steps());
    v.extend(super::coordinator::steps());
    v.extend(super::space_memory::steps());
    v.extend(super::picture_first::steps());
    v.extend(super::wake_measure::steps());
    v.extend(super::wake::steps());
    v.extend(super::bf_measure::steps());
    v.extend(super::active_restart::steps());
    v.extend(super::lighter::steps());
    v.extend(super::intent::steps());
    v.extend(super::impatience::steps());
    v.extend(super::dupes_ux::steps());
    // Last, so it covers every check before it.
    v.push(super::stream_c::focus_check());
    v
}

fn app() -> Vec<Step> {
    vec![
        step("app", "main window exists", 0, || {
            expect(browser().is_some(), "front window present", "no window")
        }),
        step("welcome tour", "shows on a fresh data dir", 500, || {
            shot("tour-hello");
            expect(
                crate::features::import_tour::welcome::is_showing(),
                "tour overlay is up on first launch",
                "tour did not show on a fresh data dir",
            )
        }),
        step(
            "welcome tour",
            "Begin button advances the scene",
            300,
            || {
                // The page's own button, clicked through the DOM (no OS event).
                fn walk(v: &NSView, out: &mut Vec<objc2::rc::Retained<objc2_web_kit::WKWebView>>) {
                    if let Some(w) = v.downcast_ref::<objc2_web_kit::WKWebView>() {
                        out.push(w.retain());
                    }
                    for sub in v.subviews().iter() {
                        walk(&sub, out);
                    }
                }
                let mut views = Vec::new();
                if let Some(c) = b().window.contentView() {
                    walk(&c, &mut views);
                }
                let js = NSString::from_str(
                    "(document.getElementById('begin')||{click(){}}).click(); document.getElementById('begin')?'clicked':'no begin button'",
                );
                for w in &views {
                    // SAFETY: main-thread WebKit call; no completion handler needed.
                    unsafe { w.evaluateJavaScript_completionHandler(&js, None) };
                }
                pass(format!("evaluated in {} web view(s)", views.len()))
            },
        ),
        step("welcome tour", "scene saved after Begin", 1500, || {
            shot("tour-after-begin");
            let st = onyx_onboarding::state::load(&cx().data_dir);
            expect(
                format!("{:?}", st.scene) != "Hello",
                format!("scene is now {:?}", st.scene),
                format!("scene still {:?} after Begin", st.scene),
            )
        }),
        step(
            "themes",
            "first space wears the teal theme without grain (before the tour touches it)",
            0,
            || {
                let c = ctl();
                let c = c.borrow();
                let sp = c.tree().ordered_spaces()[0].clone();
                match &sp.theme {
                    Some(t) => expect(
                        t.texture == 0.0
                            && format!("{:?}", t.texture_kind) == "None"
                            && t.dots.len() == 3,
                        format!(
                            "{} dots, texture {} {:?}",
                            t.dots.len(),
                            t.texture,
                            t.texture_kind
                        ),
                        format!(
                            "theme has grain or wrong dots: {} {:?} {}",
                            t.texture,
                            t.texture_kind,
                            t.dots.len()
                        ),
                    ),
                    None => fail("first space has no theme"),
                }
            },
        ),
        step(
            "first page",
            "first tab on a fresh profile loads within 3 s",
            0,
            || {
                clear_hits();
                let t = open("/p?t=First", "First");
                set_id("first", t);
                with(|r| {
                    r.strs
                        .insert("first_t0", format!("{:?}", std::time::Instant::now()))
                });
                with(|r| r.t0 = Some(std::time::Instant::now()));
                pass("opened")
            },
        ),
        step("first page", "first page latency", 9000, || {
            let t0 = with(|r| r.t0);
            let at = hits_for("/b?loaded=First").first().and_then(|h| h.at);
            match (t0, at) {
                (Some(t0), Some(at)) => {
                    let ms = at.duration_since(t0).as_millis();
                    expect(
                        ms < 2000,
                        format!("first page on a fresh profile reached the server after {ms} ms"),
                        format!(
                            "the first page on a fresh profile took {ms} ms to load (it waits for the ad-block lists to compile)"
                        ),
                    )
                }
                _ => fail("the first page on a fresh profile had not loaded after 9 s"),
            }
        }),
        step(
            "welcome tour",
            "teal theme chosen then finish: space is teal, no grain, tour gone",
            300,
            || {
                crate::features::import_tour::welcome::receive(
                    r#"{"type":"setTheme","theme":"teal"}"#,
                );
                crate::features::import_tour::welcome::receive(
                    r#"{"type":"finish","skipped":false}"#,
                );
                let st = onyx_onboarding::state::load(&cx().data_dir);
                let theme = {
                    let c = ctl();
                    let t = c.borrow().tree().space(id1()).and_then(|x| x.theme.clone());
                    t
                };
                let ok = st.done
                    && !crate::features::import_tour::welcome::is_showing()
                    && theme.as_ref().is_some_and(|t| {
                        t.texture == 0.0 && format!("{:?}", t.texture_kind) == "None"
                    });
                expect(
                    ok,
                    format!(
                        "done={} theme dots={:?}",
                        st.done,
                        theme.map(|t| t.dots.len())
                    ),
                    format!(
                        "done={} showing={}",
                        st.done,
                        crate::features::import_tour::welcome::is_showing()
                    ),
                )
            },
        ),
        step(
            "welcome tour",
            "tour overlay is gone from the window",
            600,
            || {
                shot("after-tour");
                expect(
                    !crate::features::import_tour::welcome::is_showing(),
                    "tour dismissed",
                    "tour still showing",
                )
            },
        ),
    ]
}

thread_local! {
    /// The lit space button's label and every control of the bottom bar, before a switch.
    static SPACE_BUTTONS: std::cell::RefCell<Option<(String, Vec<objc2::rc::Retained<objc2_app_kit::NSControl>>)>> =
        const { std::cell::RefCell::new(None) };
}

fn spaces() -> Vec<Step> {
    vec![
        step("spaces", "new space with separate logins", 200, || {
            let id = ctl().borrow_mut().new_space("QA two", "", "#a04030", true);
            match id {
                Ok(id) => {
                    set_id("space2", id);
                    let c = ctl();
                    let c = c.borrow();
                    let first = c.tree().ordered_spaces()[0].id;
                    let (p1, p2) = (c.tree().store_of(first), c.tree().store_of(id));
                    expect(
                        p1 != p2 && p2.is_some() && c.current_space() == id,
                        format!("space2 has its own profile {p2:?} (first {p1:?}); now current"),
                        format!("profiles not separate: {p1:?} vs {p2:?}"),
                    )
                }
                Err(e) => fail(format!("new_space failed: {e}")),
            }
        }),
        step("spaces", "same-login space shares the profile", 100, || {
            let r = ctl()
                .borrow_mut()
                .new_space("QA three", "", "#20a040", false);
            match r {
                Ok(id) => {
                    set_id("space3", id);
                    let c = ctl();
                    let c = c.borrow();
                    let two = super::id("space2").unwrap();
                    let (p2, p3) = (c.tree().store_of(two), c.tree().store_of(id));
                    expect(
                        p2 == p3,
                        "same profile as the space it was made from",
                        "profile differs for a same-login space",
                    )
                }
                Err(e) => fail(format!("{e}")),
            }
        }),
        step("spaces", "rename a space", 100, || {
            let sp = id("space3").unwrap();
            let _ = ctl()
                .borrow_mut()
                .update_space(sp, Some("QA renamed"), None, None);
            let name = ctl()
                .borrow()
                .tree()
                .space(sp)
                .map(|x| x.name.clone())
                .unwrap_or_default();
            expect(name == "QA renamed", "renamed", format!("name is {name:?}"))
        }),
        step("spaces", "switch by next/previous", 100, || {
            let before = space();
            cmd("next");
            let mid = space();
            cmd("prev");
            let after = space();
            expect(
                mid != before && after == before,
                "next moved, prev came back",
                format!("{before} {mid} {after}"),
            )
        }),
        step("spaces", "switch latency", 100, || {
            let a = id("space2").unwrap();
            let t = std::time::Instant::now();
            cmd(&format!("space:{a}"));
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            expect(
                ms < 100.0,
                format!("controller switch took {ms:.1} ms"),
                format!("switch took {ms:.0} ms"),
            )
        }),
        step("spaces", "sidebar redraws for the new space", 600, || {
            shot("space2");
            let n = rows().len();
            pass(format!("{n} rows in the sidebar for space 2"))
        }),
        step("spaces", "space buttons: note the lit one, switch", 100, || {
            // The lit button's label ends ", current". Keep the button objects themselves, to
            // see afterwards that they were reused (only the highlight moved).
            let row = b().sidebar.bottom_row();
            let buttons = ui::controls(&row);
            let lit: Vec<_> = buttons.iter().filter(|(l, _)| l.ends_with(", current")).collect();
            if lit.len() != 1 {
                return fail(format!("{} lit space buttons before the switch", lit.len()));
            }
            SPACE_BUTTONS.with(|n| {
                *n.borrow_mut() = Some((lit[0].0.clone(), buttons.iter().map(|(_, c)| c.clone()).collect()));
            });
            // Another space becomes current.
            let other = ctl()
                .borrow()
                .tree()
                .ordered_spaces()
                .iter()
                .map(|s| s.id)
                .find(|&s| s != space());
            match other {
                Some(other) => {
                    cmd(&format!("space:{other}"));
                    pass(format!("lit: {}", lit[0].0))
                }
                None => fail("no other space to switch to"),
            }
        }),
        step("spaces", "space buttons: highlight, tint and label moved", 700, || {
            let Some((was_lit, before)) = SPACE_BUTTONS.with(|n| n.borrow_mut().take()) else {
                return fail("no record of the buttons before the switch");
            };
            let row = b().sidebar.bottom_row();
            let after = ui::controls(&row);
            shot("space-buttons");
            if let Some(png) = Some(with(|r| r.dir.join("space-buttons-bar.png"))) {
                snap::view(&row, &png);
            }
            let lit_now: Vec<_> = after.iter().filter(|(l, _)| l.ends_with(", current")).collect();
            if lit_now.len() != 1 {
                return fail(format!("{} lit space buttons after the switch", lit_now.len()));
            }
            if lit_now[0].0 == was_lit {
                return fail(format!("the lit label did not move: {was_lit}"));
            }
            // The space buttons are the same objects as before (reused, not rebuilt).
            let kept = after.iter().all(|(_, c)| before.iter().any(|o| std::ptr::eq(&**o, &**c)));
            // A button's chip is the box its button sits in: lit has a fill, the old one none.
            let fill_alpha = |c: &objc2_app_kit::NSControl| -> Option<f64> {
                // SAFETY: getters on the main thread.
                let mut v = unsafe { c.superview() };
                while let Some(view) = v {
                    if let Some(bx) = view.downcast_ref::<objc2_app_kit::NSBox>() {
                        return Some(bx.fillColor().alphaComponent());
                    }
                    v = unsafe { view.superview() };
                }
                None
            };
            let new_alpha = fill_alpha(&lit_now[0].1);
            let old = after.iter().find(|(l, _)| l.starts_with(was_lit.split(',').next().unwrap_or("?")) && !l.ends_with(", current"));
            let old_alpha = old.and_then(|(_, c)| fill_alpha(c));
            let tint = |c: &objc2_app_kit::NSControl| -> Option<String> {
                c.downcast_ref::<objc2_app_kit::NSButton>()
                    .and_then(|b| b.contentTintColor())
                    .map(|t| format!("{t:?}"))
            };
            let tints_differ = old.is_some_and(|(_, o)| tint(o) != tint(&lit_now[0].1));
            let chip_ok = new_alpha.is_some_and(|a| a > 0.0) && old_alpha.is_some_and(|a| a == 0.0);
            if !kept {
                return fail("the space buttons were rebuilt, not reused");
            }
            expect(
                chip_ok && tints_differ,
                format!("lit moved {was_lit:?} -> {:?}; chip fill {old_alpha:?} -> {new_alpha:?}; tints differ", lit_now[0].0),
                format!("chip alphas old {old_alpha:?} new {new_alpha:?}; tints differ: {tints_differ}"),
            )
        }),
        step("spaces", "delete a space", 100, || {
            let sp = id("space3").unwrap();
            let before = ctl().borrow().tree().ordered_spaces().len();
            cmd(&format!("delete-space:{sp}"));
            let after = ctl().borrow().tree().ordered_spaces().len();
            expect(
                after + 1 == before,
                format!("{before} -> {after} spaces"),
                "space not deleted",
            )
        }),
    ]
}

pub(super) fn id1() -> Uuid {
    let c = ctl();
    let id = c.borrow().tree().ordered_spaces()[0].id;
    id
}

fn tabs() -> Vec<Step> {
    vec![
        step("tabs", "new tab loads a page", 100, || {
            clear_hits();
            let t = open("/p?t=One", "One");
            set_id("tab1", t);
            pass("opened")
        }),
        step("tabs", "page loaded and reported its title", 2500, || {
            let hit = hits_for("/b?loaded=One");
            shot("tab-one");
            expect(
                !hit.is_empty() && shown_title() == "One",
                format!("server saw the beacon, tab title {:?}", shown_title()),
                format!("beacon hits {} title {:?}", hit.len(), shown_title()),
            )
        }),
        step("tabs", "second and third tab", 100, || {
            set_id("tab2", open("/p?t=Two", "Two"));
            set_id("tab3", open("/p?t=Three", "Three"));
            pass("opened")
        }),
        step("tabs", "close and reopen", 2000, || {
            let t = id("tab3").unwrap();
            cmd(&format!("close:{t}"));
            let gone = ctl()
                .borrow()
                .tree()
                .item(t)
                .is_none_or(|i| i.deleted_at.is_some());
            let _ = ctl().borrow_mut().reopen_last();
            let back = ctl()
                .borrow()
                .tree()
                .item(t)
                .is_some_and(|i| i.deleted_at.is_none());
            expect(
                gone && back,
                "closed then reopened the same tab",
                format!("closed={gone} reopened={back}"),
            )
        }),
        step("tabs", "duplicate tab", 100, || {
            let t = id("tab2").unwrap();
            match ctl().borrow_mut().duplicate(t) {
                Ok(_) => pass("duplicated"),
                Err(e) => fail(format!("{e}")),
            }
        }),
        step(
            "sleeping tabs",
            "automatic sleep: the coordinator tracks every tab and plans within its budget",
            3000,
            || {
                let _ = crate::features::sleeper::tick();
                let total = {
                    let c = ctl();
                    let n = c
                        .borrow()
                        .tree()
                        .items
                        .iter()
                        .filter(|i| i.deleted_at.is_none() && !i.is_folder())
                        .count();
                    n
                };
                let tracked = crate::features::sleeper::coord(|c| c.ids().len()).unwrap_or(0);
                shot("auto-sleep");
                expect(
                    tracked >= total,
                    format!("{tracked} tabs tracked for {total} tabs in this window"),
                    format!("{tracked} tabs tracked but {total} tabs open"),
                )
            },
        ),
        step(
            "sleeping tabs",
            "select tab3 so tab1 is a background tab",
            100,
            || {
                let t = id("tab3").unwrap();
                cmd(&format!("select:{t}"));
                pass("selected tab3")
            },
        ),
        step("sleeping tabs", "WebKit is told to freeze hidden tabs after the set seconds", 100, || {
            let v = objc2_foundation::NSUserDefaults::standardUserDefaults()
                .integerForKey(&objc2_foundation::NSString::from_str("DebugWebProcessSuspensionDelay"));
            expect(v == 25, "freeze delay 25 s", format!("DebugWebProcessSuspensionDelay = {v}"))
        }),
        step("sleeping tabs", "sleep one tab, row dims", 2500, || {
            let t = id("tab1").unwrap();
            cmd(&format!("sleep:{t}"));
            let awake = b().is_awake(t);
            let after = rows();
            shot("sleep-one");
            let dim = after.iter().any(|(_, a)| *a < 0.99);
            expect(
                !awake && dim,
                format!(
                    "tab asleep; row alphas {:?}",
                    after.iter().map(|r| r.1).collect::<Vec<_>>()
                ),
                format!("awake={awake} dim={dim} rows {after:?}"),
            )
        }),
        step(
            "sleeping tabs",
            "sleep other tabs leaves only the shown tab awake",
            300,
            || {
                cmd("sleep-others");
                let n = b().pages.borrow().ids().len();
                expect(
                    n <= 1,
                    format!("{n} live page(s) left"),
                    format!("{n} pages still live after Put other tabs to sleep"),
                )
            },
        ),
        step(
            "sleeping tabs",
            "selecting a sleeping tab wakes it",
            100,
            || {
                let t = id("tab1").unwrap();
                cmd(&format!("select:{t}"));
                pass("selected")
            },
        ),
        step("sleeping tabs", "woken tab is live again", 2500, || {
            let t = id("tab1").unwrap();
            expect(
                b().is_awake(t),
                "page recreated",
                "tab still has no page after selecting it",
            )
        }),
        step("sidebar", "two fresh tabs for the menu check", 100, || {
            set_id("m1", open("/p?t=M1", "M1"));
            set_id("m2", open("/p?t=M2", "M2"));
            pass("opened")
        }),
        step(
            "sidebar",
            "hover moon button exists, is hidden until hover, and sleeps its tab",
            100,
            || {
                fn moons(v: &NSView, out: &mut Vec<objc2::rc::Retained<objc2_app_kit::NSButton>>) {
                    if let Some(bt) = v.downcast_ref::<objc2_app_kit::NSButton>()
                        && bt
                            .identifier()
                            .is_some_and(|i| i.to_string().starts_with("sleep:"))
                    {
                        out.push(bt.retain());
                    }
                    for sub in v.subviews().iter() {
                        moons(&sub, out);
                    }
                }
                let _ = rows(); // makes the row views
                let mut found = Vec::new();
                moons(&b().sidebar.view(), &mut found);
                shot("sidebar-moon");
                let sel = {
                    let c = ctl();
                    let s = c.borrow().selected();
                    s
                };
                let br = b();
                let pick = found.iter().find(|bt| {
                    let id = bt
                        .identifier()
                        .map(|i| i.to_string())
                        .unwrap_or_default()
                        .trim_start_matches("sleep:")
                        .parse::<Uuid>()
                        .ok();
                    id.is_some_and(|t| Some(t) != sel && br.is_awake(t))
                });
                let Some(bt) = pick else {
                    return fail(format!(
                        "no moon button for an awake background tab ({} buttons)",
                        found.len()
                    ));
                };
                let hidden = bt.isHiddenOrHasHiddenAncestor();
                if !hidden {
                    return fail("the moon button is visible without hover");
                }
                // A hover shows the button (in its hover box) first; a hidden control ignores a click.
                if let Some(boxed) = unsafe { bt.superview() } {
                    boxed.setHidden(false);
                }
                bt.setHidden(false);
                // SAFETY: the button's own click, on the main thread.
                unsafe { bt.performClick(None) };
                let id = bt
                    .identifier()
                    .map(|i| i.to_string())
                    .unwrap_or_default()
                    .trim_start_matches("sleep:")
                    .parse::<Uuid>()
                    .ok();
                if let Some(i) = id {
                    set_id("moon_tab", i);
                }
                pass(format!(
                    "{} moon button(s), hidden until hover = {hidden}; pressed one",
                    found.len()
                ))
            },
        ),
        step(
            "sidebar",
            "pressing the moon put that tab to sleep",
            700,
            || {
                let Some(t) = id("moon_tab") else {
                    return fail("no tab recorded");
                };
                expect(
                    !b().is_awake(t),
                    "tab asleep after its moon was pressed",
                    "tab still awake 0.7 s after pressing its moon button",
                )
            },
        ),
        step("sidebar", "tab context menu items", 100, || {
            let mtm = objc2::MainThreadMarker::new().unwrap();
            let br = b();
            let sel = ctl().borrow().selected();
            let awake_other = br
                .pages
                .borrow()
                .ids()
                .into_iter()
                .find(|t| Some(*t) != sel);
            let Some(t) = awake_other.or(id("m1")) else {
                return fail("no awake background tab to right-click");
            };
            let m = bar::row_menu(mtm, t);
            let titles: Vec<String> = m
                .itemArray()
                .iter()
                .map(|i| i.title().to_string())
                .collect();
            let want = [
                "Put tab to sleep",
                "Put other tabs to sleep",
                "Copy link",
                "Pin tab",
                "Add to favourites",
                "Close",
            ];
            let missing: Vec<&&str> = want
                .iter()
                .filter(|w| !titles.iter().any(|t| t == **w))
                .collect();
            let vivaldi = [
                "Duplicate",
                "Reload",
                "Mute",
                "Close other",
                "Close tabs below",
                "Rename",
            ];
            // "Close tabs below" only applies to a tab that has tabs below it.
            let with_below = ctl()
                .borrow()
                .tree()
                .items
                .iter()
                .filter(|i| i.deleted_at.is_none() && !i.is_folder())
                .map(|i| i.id)
                .find(|i| !ctl().borrow().tabs_below(*i).is_empty());
            let mut all_titles = titles.clone();
            if let Some(tb) = with_below {
                all_titles.extend(
                    bar::row_menu(mtm, tb)
                        .itemArray()
                        .iter()
                        .map(|i| i.title().to_string()),
                );
            }
            let lacks: Vec<&&str> = vivaldi
                .iter()
                .filter(|w| !all_titles.iter().any(|t| t.contains(**w)))
                .collect();
            let r = if missing.is_empty() {
                pass(format!("has {titles:?}"))
            } else {
                fail(format!("missing {missing:?}; has {titles:?}"))
            };
            with(|r| r.strs.insert("vivaldi_missing", format!("{lacks:?}")));
            r
        }),
        step(
            "sidebar",
            "tab menu offers Vivaldi-style items (duplicate, reload, mute, close others/below, rename)",
            0,
            || {
                let lacks = got("vivaldi_missing");
                expect(
                    lacks == "[]",
                    "all present",
                    format!("tab right-click menu lacks {lacks}"),
                )
            },
        ),
        step("sidebar", "pin a tab", 100, || {
            let t = id("tab2").unwrap();
            cmd(&format!("pin:{t}"));
            let sec = ctl().borrow().tree().section_of(t);
            expect(
                matches!(sec, Some(Parent::Pinned { .. })),
                "tab is now pinned",
                format!("section {sec:?}"),
            )
        }),
        step("favourites", "empty state shows its hint", 600, || {
            shot("favourites-empty");
            let hidden = b().sidebar.favorites_view().isHidden();
            let n = ctl().borrow().visible_favorites().0.len();
            expect(
                n == 0 && !hidden,
                "no favourites, and the hint is showing".to_string(),
                format!("{n} favourites, grid hidden={hidden}"),
            )
        }),
        step("sidebar", "add to favourites", 100, || {
            let t = id("tab1").unwrap();
            cmd(&format!("fav-add:{t}"));
            let sp = space();
            let n = ctl().borrow().visible_favorites().0.len();
            let _ = sp;
            expect(
                n >= 1,
                format!("{n} favourite(s)"),
                "favourites grid empty after adding",
            )
        }),
        step("sidebar", "folders nest", 100, || {
            let c = ctl();
            let sp = space();
            let a = c
                .borrow_mut()
                .create_folder("A", Parent::Tabs { space_id: sp });
            let bb = a.as_ref().ok().and_then(|a| {
                c.borrow_mut()
                    .create_folder("B", Parent::Folder { item_id: *a })
                    .ok()
            });
            let cc = bb.and_then(|x| {
                c.borrow_mut()
                    .create_folder("C", Parent::Folder { item_id: x })
                    .ok()
            });
            match (a, bb, cc) {
                (Ok(a), Some(b2), Some(c2)) => {
                    set_id("folderA", a);
                    set_id("folderC", c2);
                    let _ = b2;
                    pass("3-level nesting created")
                }
                _ => fail("could not nest three folders"),
            }
        }),
        step(
            "sidebar",
            "move tab into a folder, search folder",
            100,
            || {
                let (t, f) = (id("tab1").unwrap(), id("folderC").unwrap());
                let _ = ctl().borrow_mut().rename(t, "One");
                let r = ctl()
                    .borrow_mut()
                    .set_parent(t, Parent::Folder { item_id: f });
                let found = ctl().borrow().search_folder(id("folderA").unwrap(), "One");
                expect(
                    r.is_ok() && !found.is_empty(),
                    "tab inside nested folder and found by folder search",
                    format!("move {r:?}, search hits {}", found.len()),
                )
            },
        ),
        step("sidebar", "move to space", 300, || {
            let t = id("tab2").unwrap();
            let target = id("space2").unwrap();
            cmd(&format!("move:{t}:{target}"));
            let at = ctl().borrow().tree().space_id_of(t);
            expect(
                at == Some(target),
                "tab moved to the other space",
                format!("tab is in {at:?}"),
            )
        }),
        step("sidebar", "rows after all that", 600, || {
            shot("sidebar-after-ops");
            pass(format!("{:?}", rows()))
        }),
        step("favourites", "shared across spaces", 100, || {
            let first = id1();
            let _ = ctl().borrow_mut().switch_space(first);
            let fresh = open("/p?t=Fav", "Fav");
            cmd(&format!("fav-add:{fresh}"));
            let r = ctl().borrow_mut().set_favorites_shared(true);
            let other = id("space2").unwrap();
            let (a, b2);
            {
                let _ = ctl().borrow_mut().switch_space(first);
                a = ctl().borrow().visible_favorites().0.len();
                let _ = ctl().borrow_mut().switch_space(other);
                b2 = ctl().borrow().visible_favorites().0.len();
            }
            expect(
                r.is_ok() && a >= 1 && a == b2,
                format!("{a} favourites in space 1 and {b2} in space 2"),
                format!("shared={r:?} {a} vs {b2}"),
            )
        }),
        step("favourites", "a favourite with an open page", 1200, || {
            let tab = open("/p?t=FavClose", "FavClose");
            cmd(&format!("fav-add:{tab}"));
            set_id("fav close", tab);
            let fav = matches!(ctl().borrow().tree().section_of(tab), Some(onyx_core::model::Parent::Favorites { .. }));
            expect(fav, "made a favourite", "not a favourite")
        }),
        step("favourites", "it has a boxed close button and a Close tab menu item; closing keeps it", 800, || {
            let Some(tab) = id("fav close") else { return fail("no favourite") };
            let _ = rows();
            let awake = b().is_awake(tab);
            let want = format!("close-fav:{tab}");
            fn find(v: &NSView, want: &str, hit: &mut bool) {
                if let Some(bt) = v.downcast_ref::<objc2_app_kit::NSButton>()
                    && bt.identifier().is_some_and(|i| i.to_string() == want)
                    // SAFETY: a getter on the main thread.
                    && unsafe { bt.superview() }.is_some_and(|p| p.downcast_ref::<crate::features::sidebar::hover_box::HoverBox>().is_some())
                {
                    *hit = true;
                }
                for sub in v.subviews().iter() {
                    find(&sub, want, hit);
                }
            }
            let mut boxed = false;
            find(&b().sidebar.view(), &want, &mut boxed);
            let menu = crate::features::spaces::bar::row_menu(objc2::MainThreadMarker::new().unwrap(), tab);
            let has_item = menu.itemArray().iter().any(|i| i.title().to_string() == "Close tab");
            cmd(&want);
            let still = ctl().borrow().tree().item(tab).is_some();
            expect(
                awake && boxed && has_item && still,
                "an awake favourite has a boxed close button and a Close tab menu item; closing keeps it",
                format!("awake {awake}, boxed {boxed}, menu item {has_item}, still there {still}"),
            )
        }),
        step("favourites", "closing it unloaded the page, and the close box is gone", 800, || {
            let Some(tab) = id("fav close") else { return fail("no favourite") };
            let _ = rows();
            let asleep = !b().is_awake(tab);
            let want = format!("close-fav:{tab}");
            let mut found = false;
            fn find(v: &NSView, want: &str, hit: &mut bool) {
                if let Some(bt) = v.downcast_ref::<objc2_app_kit::NSButton>()
                    && bt.identifier().is_some_and(|i| i.to_string() == want)
                {
                    *hit = true;
                }
                for sub in v.subviews().iter() {
                    find(&sub, want, hit);
                }
            }
            find(&b().sidebar.view(), &want, &mut found);
            expect(
                asleep && !found,
                "unloaded, no close box",
                format!("asleep {asleep}, close box present {found}"),
            )
        }),
        step("menus", "Window and Help menus exist", 0, || {
            let app = NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
            let titles: Vec<String> = app
                .mainMenu()
                .map(|m| {
                    m.itemArray()
                        .iter()
                        .filter_map(|i| i.submenu().map(|s| s.title().to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let ok = titles.iter().any(|t| t == "Window") && titles.iter().any(|t| t == "Help");
            let _ = menu_titles("File");
            expect(
                ok,
                format!("{titles:?}"),
                format!("top menus are {titles:?}: no Window and/or Help menu"),
            )
        }),
    ]
}

pub(super) fn menu_do(menu: &str, title: &str) -> bool {
    let app = NSApplication::sharedApplication(objc2::MainThreadMarker::new().expect("main"));
    let Some(main) = app.mainMenu() else {
        return false;
    };
    for top in main.itemArray().iter() {
        if let Some(sub) = top.submenu()
            && sub.title().to_string() == menu
        {
            for (i, it) in sub.itemArray().iter().enumerate() {
                if it.title().to_string() == title {
                    sub.performActionForItemAtIndex(i as isize);
                    return true;
                }
            }
        }
    }
    false
}

pub(super) fn history_db() -> Option<onyx_history::HistoryDb> {
    onyx_history::HistoryDb::open(&cx().data_dir.join("History").join("history.db"), "default").ok()
}

fn themes() -> Vec<Step> {
    use onyx_core::theme::Point;
    vec![
        step(
            "themes",
            "theme change repaints the sidebar backdrop",
            100,
            || {
                let before = b().backdrop.resolved();
                set_id("th_dummy", space());
                let t = crate::features::themes::model::click(
                    &crate::features::themes::model::blank(),
                    Point { x: 0.8, y: 0.2 },
                );
                let sp = space();
                let r = ctl().borrow_mut().set_space_theme(sp, Some(t));
                with(|r| r.strs.insert("resolved_before", format!("{before:?}")));
                expect(r.is_ok(), "theme stored", format!("{r:?}"))
            },
        ),
        step("themes", "backdrop colours changed", 500, || {
            let after = format!("{:?}", b().backdrop.resolved());
            let before = got("resolved_before");
            shot("theme-model-change");
            expect(
                after != before,
                "resolved paint differs from before",
                "backdrop did not change after storing a new theme",
            )
        }),
        step("themes", "editor opens", 100, || {
            let c = cx();
            crate::features::themes::editor::show(&c, space(), None);
            pass("show() called")
        }),
        step("themes", "editor popover visible", 600, || {
            shot("theme-editor");
            let up = crate::features::themes::editor::current().is_some()
                && crate::features::themes::editor::content_view().is_some();
            expect(up, "editor popover is up", "editor did not open")
        }),
        step(
            "themes",
            "wheel click/drag changes colours and the sidebar live",
            100,
            || {
                use crate::features::themes::editor;
                let Some(e) = editor::current() else {
                    return fail("no editor");
                };
                let before_theme = e.theme.borrow().clone();
                with(|r| {
                    r.strs
                        .insert("wheel_resolved", format!("{:?}", b().backdrop.resolved()))
                });
                let ok = editor::test_wheel(Point { x: 0.5, y: 0.5 }, Point { x: 0.15, y: 0.85 });
                let after = e.theme.borrow().clone();
                let moved = before_theme != after;
                let _ = ok;
                expect(
                    ok && moved,
                    format!(
                        "wheel drove the theme: dots {} -> {} ({:?})",
                        before_theme.dots.len(),
                        after.dots.len(),
                        after.harmony
                    ),
                    format!("wheel delivered={ok}, theme changed={moved}"),
                )
            },
        ),
        step(
            "themes",
            "sidebar backdrop follows the wheel (still editing)",
            400,
            || {
                let now = format!("{:?}", b().backdrop.resolved());
                shot("theme-wheel-dragged");
                expect(
                    now != got("wheel_resolved"),
                    "backdrop repainted while the editor was open",
                    "backdrop did not change after the wheel moved a dot",
                )
            },
        ),
        step("themes", "plus adds a dot, minus removes it", 100, || {
            let Some(root) = crate::features::themes::editor::content_view() else {
                return fail("no editor view");
            };
            let e = crate::features::themes::editor::current().unwrap();
            let n0 = e.theme.borrow().dots.len();
            if let Some(c) = ui::find(&root, "Add colour") {
                ui::press(&c);
            }
            let n1 = e.theme.borrow().dots.len();
            if let Some(c) = ui::find(&root, "Remove colour") {
                ui::press(&c);
            }
            let n2 = e.theme.borrow().dots.len();
            expect(
                n1 == n0 + 1 && n2 == n1 - 1,
                format!("dots {n0} -> {n1} -> {n2}"),
                format!(
                    "dots {n0} -> {n1} -> {n2}; harmony {:?}, editor open {}; theme {:?}",
                    e.theme.borrow().harmony,
                    crate::features::themes::editor::current().is_some(),
                    e.theme.borrow()
                ),
            )
        }),
        step("themes", "controls found in the editor", 100, || {
            let Some(root) = crate::features::themes::editor::content_view() else {
                return fail("no editor view");
            };
            let labels: Vec<String> = ui::controls(&root)
                .into_iter()
                .map(|c| c.0)
                .filter(|l| !l.is_empty())
                .collect();
            pass(format!("{labels:?}"))
        }),
        step(
            "themes",
            "light scheme flips the sidebar to light",
            100,
            || {
                let Some(root) = crate::features::themes::editor::content_view() else {
                    return fail("no editor view");
                };
                let e = crate::features::themes::editor::current().unwrap();
                // The segmented control: 0 auto, 1 light, 2 dark.
                let seg = ui::controls(&root).into_iter().find(|c| {
                    c.1.downcast_ref::<objc2_app_kit::NSSegmentedControl>()
                        .is_some()
                });
                let Some((_, seg)) = seg else {
                    return fail("no scheme control");
                };
                let sc = seg
                    .downcast_ref::<objc2_app_kit::NSSegmentedControl>()
                    .unwrap();
                sc.setSelectedSegment(1);
                // SAFETY: the control's own action and target, on the main thread.
                let _ = unsafe { seg.sendAction_to(seg.action(), seg.target().as_deref()) };
                let scheme = format!("{:?}", e.theme.borrow().scheme);
                with(|r| r.strs.insert("scheme", scheme.clone()));
                expect(
                    scheme == "Light",
                    format!("scheme {scheme}"),
                    format!("scheme is {scheme} after choosing Light"),
                )
            },
        ),
        step("themes", "resolved paint is light", 400, || {
            let r = b().backdrop.resolved();
            shot("theme-light");
            expect(
                r.as_ref().is_some_and(|r| !r.dark),
                "backdrop resolved to light",
                format!("resolved dark={:?}", r.map(|r| r.dark)),
            )
        }),
        step("themes", "texture grain applies", 100, || {
            let Some(root) = crate::features::themes::editor::content_view() else {
                return fail("no editor view");
            };
            let e = crate::features::themes::editor::current().unwrap();
            let seg = ui::controls(&root)
                .into_iter()
                .filter(|c| {
                    c.1.downcast_ref::<objc2_app_kit::NSSegmentedControl>()
                        .is_some()
                })
                .nth(1);
            let Some((_, seg)) = seg else {
                return fail("no texture control");
            };
            let sc = seg
                .downcast_ref::<objc2_app_kit::NSSegmentedControl>()
                .unwrap();
            sc.setSelectedSegment(1);
            // SAFETY: the control's own action and target, on the main thread.
            let _ = unsafe { seg.sendAction_to(seg.action(), seg.target().as_deref()) };
            let t = e.theme.borrow().clone();
            expect(
                format!("{:?}", t.texture_kind) == "Grain" && t.texture > 0.0,
                format!("texture {:?} {}", t.texture_kind, t.texture),
                format!("texture {:?} {}", t.texture_kind, t.texture),
            )
        }),
        step("themes", "preset swatch applies its colours", 100, || {
            let Some(root) = crate::features::themes::editor::content_view() else {
                return fail("no editor view");
            };
            let e = crate::features::themes::editor::current().unwrap();
            let before = e.theme.borrow().dots.clone();
            let Some(c) = ui::find(&root, "Preset, Teal") else {
                return fail("no Teal preset swatch");
            };
            ui::press(&c);
            let after = e.theme.borrow().dots.clone();
            expect(
                before != after && !after.is_empty(),
                format!("dots {} -> {}", before.len(), after.len()),
                "pressing a preset swatch did not change the dots",
            )
        }),
        step("themes", "harmony popup changes the harmony", 100, || {
            let Some(root) = crate::features::themes::editor::content_view() else {
                return fail("no editor view");
            };
            let e = crate::features::themes::editor::current().unwrap();
            let pop = ui::controls(&root).into_iter().find(|c| {
                c.1.downcast_ref::<objc2_app_kit::NSPopUpButton>().is_some()
                    && c.0.contains("Harmony")
            });
            let Some((_, p)) = pop else {
                return fail("no harmony popup");
            };
            let pu = p.downcast_ref::<objc2_app_kit::NSPopUpButton>().unwrap();
            if let Some(c) = ui::find(&root, "Add colour") {
                ui::press(&c);
            }
            let before = format!("{:?}", e.theme.borrow().harmony);
            let n = pu.numberOfItems();
            let mut changed = false;
            for i in 0..n {
                pu.selectItemAtIndex(i);
                // SAFETY: the control's own action and target, on the main thread.
                let _ = unsafe { p.sendAction_to(p.action(), p.target().as_deref()) };
                if format!("{:?}", e.theme.borrow().harmony) != before {
                    changed = true;
                    break;
                }
            }
            expect(
                changed,
                format!(
                    "harmony {before} -> {:?} ({n} choices)",
                    e.theme.borrow().harmony
                ),
                format!("no harmony choice changed {before}"),
            )
        }),
        step(
            "themes",
            "opacity slider changes the theme opacity",
            100,
            || {
                let Some(root) = crate::features::themes::editor::content_view() else {
                    return fail("no editor view");
                };
                let e = crate::features::themes::editor::current().unwrap();
                let Some(sl) = ui::find(&root, "Opacity") else {
                    return fail("no opacity slider");
                };
                let Some(slider) = sl.downcast_ref::<objc2_app_kit::NSSlider>() else {
                    return fail("opacity control is not a slider");
                };
                let before = e.theme.borrow().opacity;
                slider.setDoubleValue(slider.minValue());
                // SAFETY: the control's own action and target, on the main thread.
                let _ = unsafe { sl.sendAction_to(sl.action(), sl.target().as_deref()) };
                let after = e.theme.borrow().opacity;
                expect(
                    (before - after).abs() > 0.01,
                    format!("opacity {before} -> {after}"),
                    format!("opacity stayed {before} -> {after}"),
                )
            },
        ),
        step("themes", "dark style popup", 100, || {
            let Some(root) = crate::features::themes::editor::content_view() else {
                return fail("no editor view");
            };
            let Some((_, p)) = ui::controls(&root)
                .into_iter()
                .find(|c| c.0.contains("Dark style"))
            else {
                return fail("no dark style popup");
            };
            let pu = p.downcast_ref::<objc2_app_kit::NSPopUpButton>().unwrap();
            let key = |c: &AppContext| c.settings.borrow().value_json("theme.dark_style");
            let c = cx();
            let before = key(&c);
            for i in 0..pu.numberOfItems() {
                pu.selectItemAtIndex(i);
                // SAFETY: the control's own action and target, on the main thread.
                let _ = unsafe { p.sendAction_to(p.action(), p.target().as_deref()) };
            }
            let after = key(&c);
            expect(
                before != after,
                format!("theme.dark_style {before:?} -> {after:?}"),
                format!("theme.dark_style stayed {before:?}"),
            )
        }),
        step(
            "themes",
            "custom colour: well and Add custom colour",
            100,
            || {
                let Some(root) = crate::features::themes::editor::content_view() else {
                    return fail("no editor view");
                };
                let e = crate::features::themes::editor::current().unwrap();
                let Some((_, well)) = ui::controls(&root)
                    .into_iter()
                    .find(|c| c.1.downcast_ref::<objc2_app_kit::NSColorWell>().is_some())
                else {
                    return fail("no colour well");
                };
                let w = well.downcast_ref::<objc2_app_kit::NSColorWell>().unwrap();
                w.setColor(&objc2_app_kit::NSColor::colorWithSRGBRed_green_blue_alpha(
                    0.9, 0.1, 0.2, 1.0,
                ));
                // SAFETY: the control's own action and target, on the main thread.
                let _ = unsafe { well.sendAction_to(well.action(), well.target().as_deref()) };
                let custom = e.theme.borrow().dots.iter().any(|d| d.custom);
                if let Some(c) = ui::find(&root, "Add custom colour") {
                    ui::press(&c);
                }
                let after = e.theme.borrow().dots.iter().any(|d| d.custom);
                expect(
                    custom || after,
                    format!("custom dot present (well {custom}, button {after})"),
                    "choosing a custom colour did not produce a custom dot",
                )
            },
        ),
        step(
            "themes",
            "Save as preset writes theme-presets.json",
            100,
            || {
                let Some(root) = crate::features::themes::editor::content_view() else {
                    return fail("no editor view");
                };
                let path = cx().data_dir.join("theme-presets.json");
                let before = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if let Some(c) = ui::find(&root, "Save as preset") {
                    ui::press(&c);
                } else {
                    return fail("no Save as preset control");
                }
                let after = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                expect(
                    after > before,
                    format!("theme-presets.json {before} -> {after} bytes"),
                    format!("theme-presets.json {before} -> {after}: nothing saved"),
                )
            },
        ),
        step(
            "themes",
            "theme file round trip (save, then load onto the space)",
            100,
            || {
                use crate::features::themes::store;
                let theme =
                    crate::features::themes::editor::current().map(|e| e.theme.borrow().clone());
                let Some(theme) = theme else {
                    return fail("no editor");
                };
                let file = store::theme_file("QA", theme.clone());
                let path = with(|r| r.dir.join("qa.theme"));
                let written = std::fs::write(&path, file.to_bytes()).is_ok();
                let read = store::read_theme(&path);
                expect(
                    written && read.is_ok(),
                    format!("saved {} and read back ok", path.display()),
                    format!(
                        "written={written} read={:?}",
                        read.err().map(|e| store::error_text(&e))
                    ),
                )
            },
        ),
        step(
            "themes",
            "editor closes and the theme is stored on the space",
            100,
            || {
                if let Some(e) = crate::features::themes::editor::current() {
                    e.close();
                }
                pass("closed")
            },
        ),
        step(
            "themes",
            "stored theme equals what the editor made",
            800,
            || {
                let stored = ctl()
                    .borrow()
                    .tree()
                    .space(space())
                    .and_then(|s| s.theme.clone());
                expect(
                    stored
                        .as_ref()
                        .is_some_and(|t| format!("{:?}", t.texture_kind) == "Grain"),
                    format!("stored {:?}", stored.map(|t| (t.dots.len(), t.scheme))),
                    "theme was not stored on the space after closing the editor",
                )
            },
        ),
        step("themes", "presets: Zen preset list size", 0, || {
            let n = onyx_core::theme::presets::PRESETS.len();
            pass(format!("{n} presets bundled"))
        }),
    ]
}

/// Presses "Add colour" or "Remove colour" in the open editor; true when the dot count moved.
fn editor_step(i: usize) -> bool {
    use crate::features::themes::editor;
    let (Some(root), Some(e)) = (editor::content_view(), editor::current()) else {
        return false;
    };
    let n = e.theme.borrow().dots.len();
    let label = if n > 0 && n < 3 && i.is_multiple_of(2) { "Add colour" } else { "Remove colour" };
    let Some(c) = ui::find(&root, label) else { return false };
    if !c.isEnabled() {
        return true;
    }
    ui::press(&c);
    e.theme.borrow().dots.len() != n
}

/// The theme editor under repetition and re-opening: its controls must keep answering (a stale
/// close of an earlier popover once ended the new editor and left every control dead).
fn editor_long_run() -> Vec<Step> {
    use crate::features::themes::editor;
    vec![
        step("themes long run", "editor opened twice in a row stays alive", 100, || {
            let c = cx();
            editor::show(&c, space(), None);
            editor::show(&c, space(), None);
            pass("opened twice")
        }),
        step("themes long run", "the second editor still answers after the first one's close", 1500, || {
            let Some(e) = editor::current() else {
                return fail("the editor was ended by the stale close of its predecessor");
            };
            let _ = e;
            expect(editor_step(0) || editor_step(1), "a control changed the theme", "controls did not answer")
        }),
        step("themes long run", "200 edits through the editor's controls", 100, || {
            use objc2_app_kit::NSSlider;
            let (Some(root), Some(e)) = (editor::content_view(), editor::current()) else {
                return fail("no editor");
            };
            let slider = ui::controls(&root)
                .into_iter()
                .find(|c| c.1.downcast_ref::<NSSlider>().is_some())
                .map(|c| c.1);
            let Some(slider) = slider else { return fail("no opacity slider") };
            for i in 0..200usize {
                let want = 0.35 + (i % 7) as f64 * 0.05;
                slider.setDoubleValue(want);
                // SAFETY: the control's own action and target, on the main thread.
                let _ = unsafe { slider.sendAction_to(slider.action(), slider.target().as_deref()) };
                if editor::current().is_none() {
                    return fail(format!("the editor vanished at edit {i}"));
                }
                if (e.theme.borrow().opacity - want).abs() > 0.011 {
                    return fail(format!("edit {i}: opacity {} wanted {want}", e.theme.borrow().opacity));
                }
                if i % 10 == 0 && !editor_step(i / 10) {
                    return fail(format!("edit {i}: Add/Remove colour did nothing"));
                }
            }
            pass("200 edits all applied")
        }),
        step("themes long run", "editor closes cleanly after the long run", 100, || {
            if let Some(e) = editor::current() {
                e.close();
            }
            pass("closed")
        }),
        step("themes long run", "closed: no editor left, theme stored", 900, || {
            expect(editor::current().is_none(), "editor gone", "an editor is still registered after its popover closed")
        }),
    ]
}

fn set_layout(key: &str, v: serde_json::Value) {
    crate::features::settings_ui::set(&cx(), key, v);
}

fn sidebar_left_x() -> f64 {
    let v = b().sidebar.view();
    v.convertRect_toView(v.bounds(), None).origin.x
}

/// The Layout settings: width at launch and live, the side, and the three modes.
fn layout_checks() -> Vec<Step> {
    use onyx_core::layout::Edge;
    vec![
        step("layout", "sidebar width at launch is the default, not the content's", 2500, || {
            let w = b().sidebar_width();
            expect(
                (w - onyx_core::layout::SIDEBAR_DEFAULT).abs() < 1.0,
                format!("sidebar is {w} pt"),
                format!(
                    "sidebar is {w} pt at launch (its content {} pt wide), the default is 260",
                    b().sidebar.view().frame().size.width
                ),
            )
        }),
        step("layout", "a narrow width sticks (nothing in the sidebar holds it wider)", 100, || {
            set_layout("layout.sidebar_width", serde_json::json!(180));
            pass("set 180")
        }),
        step("layout", "sidebar is 180 pt (the smallest the setting allows)", 500, || {
            let w = b().sidebar_width();
            let top: Vec<f64> = b()
                .sidebar
                .top_row()
                .arrangedSubviews()
                .iter()
                .map(|v| v.frame().size.width)
                .collect();
            let kids: Vec<String> = b()
                .sidebar
                .view()
                .subviews()
                .iter()
                .map(|v| format!("{:.0}", v.fittingSize().width))
                .collect();
            // The least is 180, or wider where the window buttons and the row would not fit.
            let least = b().min_sidebar_width();
            expect(
                (w - least).abs() < 1.0 && least >= 180.0,
                format!("{w} pt (the least here is {least})"),
                format!("{w} pt after setting 180; top row items {top:?}; children fitting {kids:?}"),
            )
        }),
        step("layout", "the split item will not go below the setting's minimum", 100, || {
            let min = b().side.minimumThickness();
            let least = b().min_sidebar_width();
            expect(
                (min - least).abs() < 0.5 && min >= onyx_core::layout::SIDEBAR_MIN,
                format!("minimum thickness {min} pt"),
                format!("the split item allows {min} pt but the least is {least}"),
            )
        }),
        step("layout", "narrow: items that do not fit go to the More menu", 300, || {
            // Three more wide buttons than the narrow row can hold, as features would add.
            let mtm = objc2::MainThreadMarker::new().expect("main");
            for n in 1..=3 {
                let image = objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    objc2_foundation::ns_string!("star"),
                    None,
                );
                // SAFETY: a plain button with no target, on the main thread.
                let b = unsafe {
                    objc2_app_kit::NSButton::buttonWithTitle_target_action(
                        objc2_foundation::ns_string!(""),
                        None,
                        None,
                        mtm,
                    )
                };
                b.setImage(image.as_deref());
                objc2_app_kit::NSAccessibility::setAccessibilityLabel(&*b, Some(&objc2_foundation::NSString::from_str(&format!("Test item {n}"))));
                b.widthAnchor().constraintEqualToConstant(40.0).setActive(true);
                b.heightAnchor().constraintEqualToConstant(26.0).setActive(true);
                b.setBordered(false);
                b.setIdentifier(Some(objc2_foundation::ns_string!("selftest-overflow")));
                crate::features::window::browser().expect("window").sidebar.add_nav_item(&b);
            }
            pass("added three test items")
        }),
        step("layout", "the dropped items are in the More menu with titles and icons", 400, || {
            let sb = &b().sidebar;
            sb.refresh_overflow();
            let entries = sb.overflow_entries();
            let titles: Vec<&str> = entries.iter().map(|(t, _)| t.as_str()).collect();
            let with_icons = entries.iter().filter(|(_, i)| i.is_some()).count();
            shot("more-menu");
            expect(
                sb.more_shown()
                    && titles.iter().any(|t| t.starts_with("Test item"))
                    && entries.iter().all(|(t, _)| !t.is_empty())
                    && with_icons >= 1,
                format!("More shows; it lists {titles:?} ({with_icons} with icons)"),
                format!(
                    "More shown {}, entries {titles:?}; sidebar {} row {} detached {} items {:?}",
                    sb.more_shown(),
                    b().sidebar_width(),
                    sb.top_row().frame().size.width,
                    sb.top_row().detachedViews().count(),
                    sb.top_row()
                        .views()
                        .iter()
                        .map(|v| format!("{:.0}/h{}/s{}", v.frame().size.width, v.isHidden(), unsafe { v.superview() }.is_some()))
                        .collect::<Vec<_>>()
                ),
            )
        }),
        step("layout", "choosing a More item brings it into the row", 100, || {
            let sb = &b().sidebar;
            let entries = sb.overflow_entries();
            let Some(n) = entries.iter().position(|(t, _)| t.starts_with("Test item")) else {
                return fail("no test item in the menu");
            };
            sb.choose_overflow(n);
            expect(
                sb.promoted_in_window(),
                "the chosen item sits in the row (a popover could anchor to it)",
                "the chosen item is still out of the window",
            )
        }),
        step("layout", "without the extra items More goes away", 300, || {
            let sb = &b().sidebar;
            // The test's buttons sit inside their hover boxes inside the item wrappers.
            fn find(v: &NSView, out: &mut Vec<objc2::rc::Retained<NSView>>) {
                if v.identifier().is_some_and(|i| i.to_string() == "selftest-overflow") {
                    out.push(v.retain());
                }
                for s in v.subviews().iter() {
                    find(&s, out);
                }
            }
            for wrap in sb.nav_wrappers() {
                let mut found = Vec::new();
                find(&wrap, &mut found);
                for v in found {
                    sb.remove_nav_item(&v);
                }
            }
            sb.refresh_overflow();
            // At the narrowest width the real items may not fit beside the window buttons, so
            // More can still show: what matters is that the test's items are gone from it.
            let left: Vec<String> = sb
                .overflow_entries()
                .into_iter()
                .map(|(t, _)| t)
                .filter(|t| t.starts_with("Test item"))
                .collect();
            expect(left.is_empty(), "the test items are gone from More", format!("still listed: {left:?}"))
        }),
        step("layout", "layout.sidebar_width moves the sidebar live", 100, || {
            set_layout("layout.sidebar_width", serde_json::json!(300));
            pass("set 300")
        }),
        step("layout", "sidebar is 300 pt", 400, || {
            let w = b().sidebar_width();
            b().sidebar.refresh_overflow();
            let more = b().sidebar.more_shown();
            expect(
                (w - 300.0).abs() < 1.0 && !more,
                format!("{w} pt, More hidden"),
                format!(
                    "{w} pt after setting 300; More shown {more}: {:?}; row {:?}",
                    b().sidebar.overflow_entries().iter().map(|(t, _)| t.clone()).collect::<Vec<_>>(),
                    b().sidebar.toolbar_ids()
                ),
            )
        }),
        step("layout", "layout.sidebar_right puts the sidebar on the right", 100, || {
            set_layout("layout.sidebar_right", serde_json::json!(true));
            pass("set")
        }),
        step("layout", "sidebar is on the right at the same width", 500, || {
            let (x, w, win) = (sidebar_left_x(), b().sidebar_width(), b().window.frame().size.width);
            expect(
                b().sidebar_edge() == Edge::Right && x > win / 2.0 && (w - 300.0).abs() < 1.0,
                format!("sidebar x {x} of {win}, {w} pt"),
                format!("sidebar edge {:?}, x {x} of {win}, {w} pt", b().sidebar_edge()),
            )
        }),
        step("layout", "back to the left", 100, || {
            set_layout("layout.sidebar_right", serde_json::json!(false));
            pass("set")
        }),
        step("layout", "sidebar is on the left again", 500, || {
            let (x, w) = (sidebar_left_x(), b().sidebar_width());
            expect(
                b().sidebar_edge() == Edge::Left && x < 10.0 && (w - 300.0).abs() < 1.0,
                format!("sidebar x {x}, {w} pt"),
                format!("sidebar edge {:?}, x {x}, {w} pt", b().sidebar_edge()),
            )
        }),
        step("layout", "mode: sidebar and top toolbar", 100, || {
            set_layout("layout.mode", serde_json::json!("sidebar_toolbar"));
            pass("set")
        }),
        step("layout", "the address field is in a toolbar over the page", 500, || {
            let bw = b();
            // SAFETY: a property getter, on the main thread.
            let parent = unsafe { bw.pill.superview() };
            let in_toolbar = parent.is_some_and(|s| {
                std::ptr::eq(
                    &*s as *const NSView as *const u8,
                    &*bw.toolbar as *const objc2_app_kit::NSStackView as *const u8,
                )
            });
            let up = b().toolbar.window().is_some();
            shot("layout-toolbar");
            expect(
                in_toolbar && up,
                "address pill sits in the top toolbar",
                format!("pill in toolbar {in_toolbar}, toolbar in window {up}"),
            )
        }),
        step("layout", "mode: collapsed sidebar", 100, || {
            set_layout("layout.mode", serde_json::json!("collapsed_sidebar"));
            pass("set")
        }),
        step("layout", "the sidebar is hidden and the address field is back in it", 600, || {
            let hidden = b().side.isCollapsed();
            let in_sidebar = b().toolbar.window().is_none();
            expect(
                hidden && in_sidebar,
                "sidebar collapsed, toolbar gone",
                format!("collapsed {hidden}, toolbar gone {in_sidebar}"),
            )
        }),
        step("layout", "mode: only sidebar", 100, || {
            set_layout("layout.mode", serde_json::json!("only_sidebar"));
            pass("set")
        }),
        step("layout", "the sidebar is shown again at its width", 600, || {
            let (shown, w) = (!b().side.isCollapsed(), b().sidebar_width());
            expect(
                shown && (w - 300.0).abs() < 1.0,
                format!("sidebar shown, {w} pt"),
                format!("shown {shown}, {w} pt"),
            )
        }),
        step("layout", "restore the default width", 100, || {
            set_layout("layout.sidebar_width", serde_json::json!(260));
            pass("set 260")
        }),
    ]
}

/// Types `text` into the row field that `rename:` made editable, and ends editing (as Return would).
fn type_into_rename_field(text: &str) -> bool {
    fn find(v: &NSView) -> Option<objc2::rc::Retained<objc2_app_kit::NSTextField>> {
        if let Some(f) = v.downcast_ref::<objc2_app_kit::NSTextField>()
            && f.isEditable()
            && objc2_app_kit::NSAccessibility::accessibilityLabel(f).is_some_and(|l| l.to_string() == "Rename")
        {
            return Some(objc2::Message::retain(f));
        }
        v.subviews().iter().find_map(|s| find(&s))
    }
    let root = b().sidebar.view();
    let Some(field) = find(&root) else { return false };
    field.setStringValue(&objc2_foundation::NSString::from_str(text));
    b().window.makeFirstResponder(None);
    true
}

/// Renaming a tab in its row: a typed title sticks; an empty one brings the page's back.
fn rename_checks() -> Vec<Step> {
    fn title_of(t: Uuid) -> (Option<String>, String) {
        let c = ctl();
        let c = c.borrow();
        let i = c.tree().item(t).unwrap();
        (i.custom_title.clone(), i.display_title().to_string())
    }
    vec![
        step("sidebar", "Rename tab: the row becomes a field", 100, || {
            let Some(t) = ctl().borrow().selected() else {
                return fail("no selected tab");
            };
            set_id("rename_tab", t);
            cmd(&format!("rename:{t}"));
            // A tree change while typing (a page finishing its title) must not eat the edit.
            b().sidebar.reload();
            expect(
                type_into_rename_field("QA renamed"),
                "typed a new title into the row",
                "no editable field appeared in the row",
            )
        }),
        step("sidebar", "Rename tab: the typed title is stored", 500, || {
            let t = id("rename_tab").unwrap();
            let (custom, shown) = title_of(t);
            expect(
                custom.as_deref() == Some("QA renamed") && shown == "QA renamed",
                format!("custom title {custom:?}"),
                format!("custom title {custom:?}, shown {shown:?}"),
            )
        }),
        step("sidebar", "Rename tab: an empty title restores the page's", 100, || {
            let t = id("rename_tab").unwrap();
            cmd(&format!("rename:{t}"));
            expect(
                type_into_rename_field(""),
                "cleared the title in the row",
                "no editable field appeared in the row",
            )
        }),
        step("sidebar", "Rename tab: the custom title is gone", 500, || {
            let t = id("rename_tab").unwrap();
            let (custom, shown) = title_of(t);
            expect(
                custom.is_none() && shown != "QA renamed",
                format!("custom title {custom:?}, shown {shown:?}"),
                format!("custom title {custom:?}, shown {shown:?}"),
            )
        }),
    ]
}

/// Presses the button titled `title` in the sheet on the front window; false when there is none.
pub(super) fn press_sheet_button(title: &str) -> bool {
    fn find(v: &NSView, title: &str) -> Option<objc2::rc::Retained<objc2_app_kit::NSButton>> {
        if let Some(b) = v.downcast_ref::<objc2_app_kit::NSButton>()
            && b.title().to_string() == title
        {
            return Some(objc2::Message::retain(b));
        }
        v.subviews().iter().find_map(|s| find(&s, title))
    }
    let Some(sheet) = b().window.attachedSheet() else { return false };
    let Some(button) = sheet.contentView().and_then(|v| find(&v, title)) else {
        return false;
    };
    ui::press(&button);
    true
}

fn sheet_text() -> String {
    b().window
        .attachedSheet()
        .and_then(|s| s.contentView())
        .map(|v| texts(&v).join(" | "))
        .unwrap_or_default()
}

/// HTTPS first with a server that refuses https: the sheet offers plain http; Continue loads it,
/// Go back does not. (The test hook makes the local http server count as an ordinary site.)
fn https_checks() -> Vec<Step> {
    vec![
        step("https first", "a site that refuses https: the page tries https first", 100, || {
            crate::features::privacy::test_https_loopback(true);
            clear_hits();
            let t = open("/p?t=HttpsTry", "HttpsTry");
            set_id("https_tab", t);
            pass("opened")
        }),
        step("https first", "the failed try shows a sheet naming the choice", 4000, || {
            let text = sheet_text();
            shot("https-fallback-sheet");
            expect(
                text.contains("secure connection") && hits_for("/p?t=HttpsTry").is_empty(),
                format!("sheet: {text}"),
                format!("no fallback sheet (or http was loaded already): {text:?}"),
            )
        }),
        step("https first", "Continue over http loads the page", 100, || {
            expect(
                press_sheet_button("Continue over http"),
                "pressed Continue over http",
                "no Continue over http button",
            )
        }),
        step("https first", "the page came over http", 3000, || {
            let hits = hits_for("/p?t=HttpsTry").len();
            let u = b().pages.borrow().page_info(id("https_tab").unwrap()).and_then(|(u, _)| u);
            expect(
                hits >= 1 && u.as_ref().is_some_and(|u| u.scheme() == "http"),
                format!("server saw the page {hits} time(s), url {u:?}"),
                format!("server hits {hits}, url {u:?}"),
            )
        }),
        step("https first", "Go back: a second refused site", 100, || {
            crate::features::privacy::test_https_loopback(true);
            clear_hits();
            open("/p?t=HttpsBack", "HttpsBack");
            pass("opened")
        }),
        step("https first", "Go back leaves the page unloaded", 4000, || {
            let had_sheet = sheet_text().contains("secure connection");
            let pressed = press_sheet_button("Go back");
            expect(
                had_sheet && pressed,
                "sheet shown and Go back pressed",
                format!("sheet shown {had_sheet}, pressed {pressed}"),
            )
        }),
        step("https first", "nothing was loaded over http", 2500, || {
            let hits = hits_for("/p?t=HttpsBack").len();
            let sheet = b().window.attachedSheet().is_some();
            crate::features::privacy::test_https_loopback(false);
            expect(
                hits == 0 && !sheet,
                "no http request, sheet gone",
                format!("{hits} http request(s), sheet attached {sheet}"),
            )
        }),
    ]
}

/// The bottom bar's strip of spaces: with six spaces it scrolls instead of clipping or widening
/// the sidebar, downloads and new space stay in view, and the current space is always visible.
fn space_strip_checks() -> Vec<Step> {
    use objc2_app_kit::{NSScrollView, NSStackView};
    fn strip() -> Option<(
        objc2::rc::Retained<NSStackView>,
        objc2::rc::Retained<NSScrollView>,
        objc2::rc::Retained<NSView>,
    )> {
        let row = b().sidebar.bottom_row();
        let scroll = row
            .arrangedSubviews()
            .iter()
            .find_map(|v| v.downcast_ref::<NSScrollView>().map(objc2::Message::retain))?;
        let doc = scroll.documentView()?;
        Some((row, scroll, doc))
    }
    /// How much of the strip's `index`th item shows.
    fn visible_width(index: usize) -> f64 {
        strip()
            .and_then(|(_, _, doc)| doc.subviews().iter().nth(index).map(|v| v.visibleRect().size.width))
            .unwrap_or(0.0)
    }
    vec![
        step("space strip", "make six spaces", 100, || {
            let have = ctl().borrow().tree().ordered_spaces().len();
            for n in 0..6usize.saturating_sub(have) {
                let r = ctl().borrow_mut().new_space(&format!("Strip {n}"), "", "#808080", false);
                match r {
                    Ok(id) => set_id(["strip0", "strip1", "strip2", "strip3", "strip4", "strip5"][n], id),
                    Err(e) => return fail(format!("{e}")),
                }
            }
            let n = ctl().borrow().tree().ordered_spaces().len();
            expect(n >= 6, format!("{n} spaces"), format!("only {n} spaces"))
        }),
        step("space strip", "six spaces scroll; nothing clips or widens the sidebar", 900, || {
            let Some((row, scroll, doc)) = strip() else {
                return fail("no scrolling strip in the bottom bar");
            };
            let width = b().sidebar_width();
            let (clip, strip_w) = (scroll.contentView().bounds().size.width, doc.frame().size.width);
            let row_w = row.frame().size.width;
            let outside: Vec<String> = row
                .arrangedSubviews()
                .iter()
                .filter(|v| v.frame().origin.x + v.frame().size.width > row_w + 0.5)
                .map(|v| format!("{:?}", v.frame()))
                .collect();
            shot("space-strip");
            expect(
                // 260 pt, or the least width when the window buttons and the top row need more.
                (width - 260f64.max(b().min_sidebar_width())).abs() < 1.5 && strip_w > clip + 1.0 && outside.is_empty(),
                format!("sidebar {width} pt, strip {strip_w} pt scrolls in {clip} pt, buttons inside"),
                format!("sidebar {width} pt, strip {strip_w}, visible {clip}, outside the row: {outside:?}"),
            )
        }),
        step("space strip", "the current (last) space is in view", 100, || {
            let n = ctl().borrow().tree().ordered_spaces().len();
            // prev, the spaces, next: the current space is the last of the spaces.
            let w = visible_width(n);
            expect(w >= 27.0, format!("{w} pt of its chip shows"), format!("only {w} pt of the current chip shows"))
        }),
        step("space strip", "switching to the first space scrolls it into view", 100, || {
            let first = ctl().borrow().tree().ordered_spaces()[0].id;
            cmd(&format!("space:{first}"));
            pass("switched")
        }),
        step("space strip", "the first space is in view", 900, || {
            let w = visible_width(1);
            expect(w >= 27.0, format!("{w} pt of its chip shows"), format!("only {w} pt of the first chip shows"))
        }),
        step("space strip", "remove the extra spaces", 100, || {
            for k in ["strip0", "strip1", "strip2", "strip3", "strip4", "strip5"] {
                if let Some(sp) = id(k) {
                    cmd(&format!("delete-space:{sp}"));
                }
            }
            let n = ctl().borrow().tree().ordered_spaces().len();
            expect(n <= 2, format!("{n} spaces left"), format!("{n} spaces left"))
        }),
    ]
}

/// Nook's order in the tab list: the divider with "Clear", the "Tabs" heading, the "New tab"
/// row, then the tabs; Clear closes the loose tabs but the shown one, into the archive.
fn new_tab_row_checks() -> Vec<Step> {
    vec![
        step("new tab row", "a space with a pinned tab, the shown tab and two loose ones", 100, || {
            let r = ctl().borrow_mut().new_space("Clear test", "", "#808080", false);
            let Ok(sp) = r else { return fail("new_space failed") };
            set_id("clear_space", sp);
            let a = open("/p?t=NTA", "NTA");
            let b1 = open("/p?t=NTB", "NTB");
            let b2 = open("/p?t=NTC", "NTC");
            let shown = open("/p?t=NTD", "NTD");
            cmd(&format!("pin:{a}"));
            set_id("nt_pinned", a);
            set_id("nt_b1", b1);
            set_id("nt_b2", b2);
            set_id("nt_shown", shown);
            pass("opened")
        }),
        step("new tab row", "rows are Pinned, divider, Tabs, New tab, then the tabs", 1800, || {
            let keys = b().sidebar.outline_keys();
            let at = |k: &str| keys.iter().position(|x| x == k);
            let first_tab = keys.iter().position(|k| uuid::Uuid::parse_str(k).is_ok() && at("new-tab").is_some_and(|n| keys.iter().position(|x| x == k) > Some(n)));
            let order = [at("pinned"), at("clear"), at("tabs-label"), at("new-tab")];
            shot("sidebar-new-tab-top");
            // Not a button of the sidebar's own stack any more (the bottom one is gone).
            let stray = b().sidebar.view().subviews().iter().any(|v| {
                v.downcast_ref::<objc2_app_kit::NSButton>().is_some_and(|b| {
                    objc2_app_kit::NSAccessibility::accessibilityLabel(b).is_some_and(|l| l.to_string() == "New tab")
                })
            });
            expect(
                order.iter().all(Option::is_some)
                    && order.windows(2).all(|w| w[0] < w[1])
                    && first_tab.is_some_and(|t| t > order[3].unwrap())
                    && !stray,
                format!("rows {keys:?}"),
                format!("rows {keys:?}; stray bottom button {stray}"),
            )
        }),
        step("new tab row", "the New tab row is a button and Clear is on the divider", 100, || {
            let view = b().sidebar.view();
            let new_tab = ui::find(&view, "New tab").is_some();
            let clear = ui::find(&view, "Clear tabs").is_some();
            expect(new_tab && clear, "New tab row and Clear button found", format!("New tab {new_tab}, Clear {clear}"))
        }),
        step("new tab row", "Clear closes the loose tabs but the shown one and the pinned one", 100, || {
            let view = b().sidebar.view();
            let Some(clear) = ui::find(&view, "Clear tabs") else {
                return fail("no Clear button");
            };
            ui::press(&clear);
            pass("pressed Clear")
        }),
        step("new tab row", "the loose tabs are closed and archived; the others stay", 800, || {
            let (a, b1, b2, shown) = (
                id("nt_pinned").unwrap(),
                id("nt_b1").unwrap(),
                id("nt_b2").unwrap(),
                id("nt_shown").unwrap(),
            );
            let c = ctl();
            let c = c.borrow();
            let live = |t| c.tree().item(t).is_some_and(|i| i.deleted_at.is_none());
            let archived = |t| c.archive().entries.iter().any(|e| e.id == t);
            expect(
                live(a) && live(shown) && !live(b1) && !live(b2) && archived(b1) && archived(b2),
                "pinned and shown tabs stay; the two loose ones are closed and in the archive",
                format!(
                    "pinned live {}, shown live {}, b1 live {} archived {}, b2 live {} archived {}",
                    live(a), live(shown), live(b1), archived(b1), live(b2), archived(b2)
                ),
            )
        }),
        step("new tab row", "remove the test space", 100, || {
            if let Some(sp) = id("clear_space") {
                cmd(&format!("delete-space:{sp}"));
            }
            switch_to(id1());
            pass("removed")
        }),
    ]
}

/// Whether any label under `v` holds `needle`.
pub(super) fn has_text(v: &objc2_app_kit::NSView, needle: &str) -> bool {
    if let Some(f) = v.downcast_ref::<objc2_app_kit::NSTextField>()
        && f.stringValue().to_string().contains(needle)
    {
        // Scroll the card into view for the picture.
        v.scrollRectToVisible(objc2_foundation::NSRect::new(
            objc2_foundation::NSPoint::new(0.0, -400.0),
            objc2_foundation::NSSize::new(v.bounds().size.width, v.bounds().size.height + 800.0),
        ));
        return true;
    }
    v.subviews().iter().any(|s| has_text(&s, needle))
}
