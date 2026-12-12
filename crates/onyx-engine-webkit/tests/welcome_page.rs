//! Main-thread WebKit test (no libtest harness) of the welcome tour page
//! (`onyx-app-mac/resources/welcome`) loaded through `LocalPage`: every message it posts is in
//! the fixed set, Skip/Back/Continue behave, lessons tick, no network, no pink. Probe replies
//! from the test itself start with `T:`. Exits 0 on success, 1 on a failed check, 4 on timeout.

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::exit;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use onyx_engine_webkit::local_page::LocalPage;
use onyx_onboarding::msg::{EngineId, Inbound, Scene, parse};

thread_local! {
    static GOT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static PAGE: RefCell<Option<LocalPage>> = const { RefCell::new(None) };
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../onyx-app-mac/resources/welcome")
}

/// Messages from the page (not probes), parsed. Any that fails to parse fails the test.
fn inbound() -> Vec<Inbound> {
    GOT.with(|g| {
        g.borrow()
            .iter()
            .filter(|m| !m.starts_with("T:"))
            .map(|m| match parse(m) {
                Ok(i) => i,
                Err(e) => {
                    eprintln!("FAILED: every_posted_message_parses: {m} -> {e:?}");
                    exit(1);
                }
            })
            .collect()
    })
}

fn probes() -> Vec<String> {
    GOT.with(|g| {
        g.borrow()
            .iter()
            .filter_map(|m| m.strip_prefix("T:").map(str::to_owned))
            .collect()
    })
}

fn check(name: &str, ok: bool) {
    if ok {
        println!("ok: {name}");
    } else {
        eprintln!(
            "FAILED: {name}\n  probes: {:?}\n  inbound: {:?}",
            probes(),
            inbound()
        );
        exit(1);
    }
}

fn js(code: &str) {
    let wrapped = format!(
        "(() => {{ const T = (s) => window.webkit.messageHandlers.onyx.postMessage('T:' + s); {code} }})()"
    );
    PAGE.with(|p| p.borrow().as_ref().unwrap().post(&wrapped));
}

type Step = Box<dyn FnOnce()>;

thread_local! {
    static STEPS: RefCell<std::collections::VecDeque<Step>> = RefCell::default();
}

/// Runs the queued steps in order, 1.5 s apart (the page answers asynchronously).
fn tick() {
    if let Some(f) = STEPS.with(|s| s.borrow_mut().pop_front()) {
        f();
        let _ = DispatchQueue::main().after(
            DispatchTime::try_from(Duration::from_millis(1500)).unwrap(),
            tick,
        );
    }
}

fn count(f: impl Fn(&Inbound) -> bool) -> usize {
    inbound().iter().filter(|m| f(m)).count()
}

fn main() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let page = LocalPage::new(
        mtm,
        root(),
        "welcome",
        Box::new(|m| GOT.with(|g| g.borrow_mut().push(m.to_owned()))),
    );
    page.load("index.html");
    PAGE.with(|p| *p.borrow_mut() = Some(page));

    let steps: Vec<Step> = vec![
        Box::new(|| {}),
        Box::new(|| {
            check(
                "page_sends_ready",
                inbound().first() == Some(&Inbound::Ready),
            );
            js("onyxNative.receive({type:'state',scene:'hello',reduceMotion:true,lessons:[],ticked:[],imported:[]});
                document.querySelector('#begin').click();
                T('focus=' + document.activeElement.id);");
        }),
        Box::new(|| {
            check(
                "begin_shows_presets_scene_and_focuses_its_heading",
                inbound().contains(&Inbound::Goto(Scene::Presets))
                    && probes().contains(&"focus=h-presets".into()),
            );
            // Every control on the presets and theme scenes.
            js("document.querySelectorAll('.preset').forEach(b => b.click());
                document.querySelector('#next').click();
                document.querySelectorAll('#swatches button, #appearance button, #fonts button').forEach(b => b.click());
                document.querySelector('#mute').click();
                document.querySelector('#next').click();
                T('import-disabled=' + document.querySelector('#importBtn').disabled);");
        }),
        Box::new(|| {
            check(
                "import_scene_asks_for_browsers",
                inbound().contains(&Inbound::DetectBrowsers),
            );
            check(
                "import_button_disabled_with_nothing_ticked",
                probes().contains(&"import-disabled=true".into()),
            );
            js("onyxNative.receive({type:'browsers',browsers:[
                  {id:'chrome',name:'Chrome',isDefault:true,alreadyImported:false,state:'ready'},
                  {id:'safari',name:'Safari',isDefault:false,alreadyImported:false,state:'needsFullDiskAccess'},
                  {id:'zen',name:'Zen',isDefault:false,alreadyImported:false,state:'ready',profiles:[{id:'a.default',name:'Home',lastUsed:false},{id:'b.work',name:'Work',lastUsed:true}]}]});
                T('profile-boxes=' + document.querySelectorAll('#profilePanel fieldset[data-source=zen] input').length);
                T('picks=' + JSON.stringify(profilePicks(['zen'])));
                document.querySelectorAll('#profilePanel input').forEach(i => { i.checked = false; i.dispatchEvent(new Event('change')); });
                T('profile-needed=' + document.querySelector('#importBtn').disabled);
                const access = document.querySelector('.bcard[data-id=safari] .access');
                T('access=' + !!access);
                access.click();
                document.querySelectorAll('#browsers input').forEach(i => { i.checked = false; i.dispatchEvent(new Event('change')); });
                T('none-ticked-disabled=' + document.querySelector('#importBtn').disabled);
                const c = document.querySelector('.bcard[data-id=chrome] input'); c.checked = true; c.dispatchEvent(new Event('change'));
                document.querySelector('#importBtn').click();
                T('next-while-importing=' + document.querySelector('#next').disabled);
                document.querySelector('#back').click();");
        }),
        Box::new(|| {
            check(
                "needs_full_disk_access_card_shows_guide_button",
                probes().contains(&"access=true".into())
                    && inbound().contains(&Inbound::StartImport(vec!["safari".into()])),
            );
            check(
                "profile_choice_lists_profiles_defaults_to_last_used_and_needs_one",
                probes().contains(&"profile-boxes=2".into())
                    && probes().contains(&r#"picks=[{"source":"zen","profile":"b.work"}]"#.into())
                    && probes().contains(&"profile-needed=true".into()),
            );
            check(
                "import_button_disabled_with_nothing_ticked (after unticking)",
                probes().contains(&"none-ticked-disabled=true".into()),
            );
            check(
                "import_posts_only_ticked_sources",
                inbound().contains(&Inbound::StartImport(vec!["chrome".into()])),
            );
            check(
                "continue_waits_for_the_import",
                probes().contains(&"next-while-importing=true".into()),
            );
            js("onyxNative.receive({type:'importProgress',source:'chrome',state:'ready',done:1,total:1,counts:{spaces:1,tabs:4,bookmarks:7,history:20}});
                onyxNative.receive({type:'importDone',counts:{spaces:1,tabs:4,bookmarks:7,history:20},failed:0,needsAccess:[]});
                document.querySelector('#back').click();
                document.querySelector('#next').click();
                document.querySelector('[data-engine=duckDuckGo]').click();
                document.querySelector('#next').click();
                document.querySelector('#next').click();
                T('next=' + document.querySelector('#next').textContent);");
        }),
        Box::new(|| {
            check(
                "engine_scene_posts_the_chosen_engine",
                inbound().contains(&Inbound::Goto(Scene::Engine))
                    && inbound().contains(&Inbound::SetEngine(EngineId::DuckDuckGo)),
            );
            check(
                "back_never_posts_start_import",
                count(|m| matches!(m, Inbound::StartImport(_))) == 2,
            );
            check(
                "lesson_scene_offers_skip_this_lesson",
                probes().contains(&"next=Skip this lesson".into()),
            );
            js("onyxNative.receive({type:'lessonDone',lesson:'spaces'});
                T('spaces-done=' + document.querySelector('#tSpace').classList.contains('done'));
                T('next-after=' + document.querySelector('#next').textContent);
                document.querySelector('#next').click();
                document.querySelector('#demoSearch').click();
                document.querySelector('#next').click();
                document.querySelector('#ffwd').click();");
        }),
        Box::new(|| {
            check(
                "lesson_done_ticks_task_and_enables_continue",
                probes().contains(&"spaces-done=true".into())
                    && probes().contains(&"next-after=Continue".into()),
            );
            js("document.querySelector('#next').click();
                document.querySelector('#plink').click();
                document.querySelector('#toSplit').click();
                document.querySelector('#next').click();
                T('scene=' + document.querySelector('.scene.on').dataset.name);");
        }),
        Box::new(|| {
            check(
                "in_page_lessons_post_mark_lesson",
                ["search", "sleep", "peek"].iter().all(|l| {
                    inbound()
                        .iter()
                        .any(|m| matches!(m, Inbound::MarkLesson(x) if x.id() == *l))
                }),
            );
            check(
                "extras_scene_skipped_without_bitwarden_capability",
                !inbound().contains(&Inbound::Goto(Scene::Extras))
                    && inbound().contains(&Inbound::Goto(Scene::Done))
                    && probes().contains(&"scene=done".into()),
            );
            js("onyxNative.receive({type:'extensions',items:[{id:'cjpalhdlnbpafiamejdnhcphjbkeiagm',name:'uBlock Origin',from:'Chrome'},{id:'eimadpbcbfnmbkopoojfekhnkhdbieeh',name:'Dark Reader',from:'Firefox'}]});
                T('ext-cards=' + document.querySelectorAll('#extList .bcard').length);
                document.querySelector('#extList input').click();
                document.querySelector('#extBtn').click();
                document.querySelector('#makeDefault').click();
                document.querySelector('#startBrowsing').click();
                document.querySelector('#skipAll').click();
                document.querySelector('#bitwarden').click();
                const unnamed = [...document.querySelectorAll('button, input, [role=button], a[href]')].filter(e => {
                  const named = (e.getAttribute('aria-label') || '').trim() || (e.textContent || '').trim()
                    || (e.getAttribute('aria-labelledby') && document.getElementById(e.getAttribute('aria-labelledby')));
                  return !named;
                });
                T('unnamed=' + unnamed.length);
                const loose = [...document.querySelectorAll('.scene:not(.on) button, .scene:not(.on) input, .scene:not(.on) [tabindex]')]
                  .filter(e => !e.closest('[inert]'));
                T('loose=' + loose.length);
                const order = ['skipAll', 'back', 'next'].map(id => document.getElementById(id));
                T('order=' + (order[0].compareDocumentPosition(order[1]) & 4 && order[1].compareDocumentPosition(order[2]) & 4 ? 'ok' : 'bad'));
                const off = performance.getEntriesByType('resource').filter(r => !r.name.startsWith('onyx://welcome/'));
                T('offsite=' + off.length + ':' + performance.getEntriesByType('resource').length);
                T('reduce=' + document.body.classList.contains('reduce'));");
        }),
        Box::new(|| {
            check(
                "default_browser_and_finish_messages",
                inbound().contains(&Inbound::SetDefaultBrowser)
                    && inbound().contains(&Inbound::Finish { skipped: false }),
            );
            check(
                "skip_posts_finish_skipped_true",
                inbound().contains(&Inbound::Finish { skipped: true }),
            );
            check(
                "extensions_step_lists_the_offered_extensions_and_posts_the_ticked_ones",
                probes().contains(&"ext-cards=2".into())
                    && inbound().contains(&Inbound::InstallExtensions(vec![
                        "eimadpbcbfnmbkopoojfekhnkhdbieeh".into(),
                    ])),
            );
            check(
                "every_control_has_an_accessible_name",
                probes().contains(&"unnamed=0".into()),
            );
            check(
                "no_scene_traps_focus",
                probes().contains(&"loose=0".into()) && probes().contains(&"order=ok".into()),
            );
            check(
                "page_makes_no_network_requests",
                probes().iter().any(|p| p.starts_with("offsite=0:")),
            );
            check(
                "reduced_motion_makes_transitions_instant",
                probes().contains(&"reduce=true".into()),
            );
            check("every_posted_message_parses", !inbound().is_empty());
            page_colours_are_never_pink();
            exit(0);
        }),
    ];
    STEPS.with(|s| s.borrow_mut().extend(steps));
    tick();
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_secs(60)).unwrap(),
        || {
            eprintln!("timeout");
            exit(4);
        },
    );
    app.run();
}

/// Every `#rgb`/`#rrggbb` in the page's own files is outside the excluded (pink) hues.
fn page_colours_are_never_pink() {
    use onyx_core::theme::{Rgb, presets::is_excluded_hue};
    let mut bad = Vec::new();
    for f in ["index.html", "welcome.css", "welcome.js"] {
        let text = std::fs::read_to_string(root().join(f)).unwrap();
        let b = text.as_bytes();
        for (i, _) in text.match_indices('#') {
            let hexes: String = b[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_hexdigit())
                .map(|&c| c as char)
                .collect();
            let full = match hexes.len() {
                3 => hexes.chars().flat_map(|c| [c, c]).collect::<String>(),
                6 | 8 => hexes[..6].to_owned(),
                _ => continue,
            };
            if let Some(c) = Rgb::from_hex(&format!("#{full}"))
                && is_excluded_hue(c)
            {
                bad.push(format!("{f}: #{hexes}"));
            }
        }
    }
    check(
        &format!("page_colours_are_never_pink {bad:?}"),
        bad.is_empty(),
    );
}
