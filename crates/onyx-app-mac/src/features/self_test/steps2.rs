#![allow(clippy::let_and_return, clippy::type_complexity, clippy::collapsible_if)]
//! More checks: pages, settings, windows, library and the rest of the feature list.

use std::rc::Rc;

use onyx_core::model::SidebarSection;
use onyx_engine::PageView as _;
use onyx_engine::caps::PageCapture as _;
use uuid::Uuid;

use super::steps::{
    b, cmd, ctl, cx, eval, got, history_db, id1, menu_do, open, space, switch_to, texts,
};
use super::ui;
use super::*;

fn first_tab_with(query: &str) -> Option<Uuid> {
    let c = ctl();
    let c = c.borrow();
    c.tree()
        .items
        .iter()
        .find(|i| i.deleted_at.is_none() && i.url().is_some_and(|u| u.query() == Some(query)))
        .map(|i| i.id)
}

fn window_texts() -> Vec<String> {
    b().window
        .contentView()
        .map(|v| texts(&v))
        .unwrap_or_default()
}

fn labels_main() -> Vec<String> {
    b().window
        .contentView()
        .map(|v| {
            ui::controls(&v)
                .into_iter()
                .map(|c| c.0)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn pages() -> Vec<Step> {
    vec![
        step("ad blocker", "rule lists compiled and active", 4000, || {
            let active = cx().data_dir.join("ContentBlocker/active.json");
            expect(
                active.exists(),
                "active.json written",
                "ad-block lists were not compiled within ~15 s of launch",
            )
        }),
        step("ad blocker", "open the ad test page", 100, || {
            clear_hits();
            let port = with(|r| r.port);
            let c = ctl();
            let _ = c.borrow_mut().new_tab(
                url::Url::parse(&format!("http://localhost:{port}/ads")).unwrap(),
                "Ads",
                SidebarSection::Tabs,
            );
            pass("opened /ads on localhost")
        }),
        step(
            "ad blocker",
            "ad scripts blocked, local script loads",
            7000,
            || {
                shot("adblock");
                let body = hits_for("/b?ads=")
                    .first()
                    .map(|x| x.path.clone())
                    .unwrap_or_default();
                let blocked =
                    body.contains("ga%22%3A%22blocked") && body.contains("dc%22%3A%22blocked");
                let ok = body.contains("ok%22%3A%22loaded");
                expect(
                    blocked && ok,
                    format!("googlesyndication+doubleclick blocked, local script loaded: {body}"),
                    format!("ad result: {body:?}"),
                )
            },
        ),
        step(
            "ad blocker",
            "per-site allowlist: setting accepted",
            100,
            || {
                let ok = crate::features::settings_ui::set(
                    &cx(),
                    "adblock.allowlist",
                    serde_json::json!(["localhost"]),
                );
                clear_hits();
                if let Some(p) = b().shown_page() {
                    p.reload();
                }
                expect(
                    ok,
                    "allowlist accepted; page reloaded",
                    "adblock.allowlist refused the entry",
                )
            },
        ),
        step(
            "ad blocker",
            "allowlisted page (reloaded) loads the ad script",
            7000,
            || {
                let body = hits_for("/b?ads=")
                    .first()
                    .map(|x| x.path.clone())
                    .unwrap_or_default();
                expect(
                    body.contains("ga%22%3A%22loaded"),
                    format!("allowlisted: {body}"),
                    format!(
                        "after allowlisting localhost and reloading, ads are still blocked: {body:?}"
                    ),
                )
            },
        ),
        step(
            "ad blocker",
            "allowlisted site in a NEW tab loads the ad script",
            100,
            || {
                clear_hits();
                let port = with(|r| r.port);
                let c = ctl();
                let _ = c.borrow_mut().new_tab(
                    url::Url::parse(&format!("http://localhost:{port}/ads")).unwrap(),
                    "Ads2",
                    SidebarSection::Tabs,
                );
                pass("opened")
            },
        ),
        step("ad blocker", "new tab result", 7000, || {
            let body = hits_for("/b?ads=")
                .first()
                .map(|x| x.path.clone())
                .unwrap_or_default();
            crate::features::settings_ui::set(&cx(), "adblock.allowlist", serde_json::json!([]));
            expect(
                body.contains("ga%22%3A%22loaded"),
                format!("allowlisted new tab: {body}"),
                format!("even a new tab on an allowlisted site blocks ads: {body:?}"),
            )
        }),
        step(
            "reading mode",
            "a site set to lighter mode opens with WebAssembly off (Lockdown)",
            100,
            || {
                let ok = crate::features::settings_ui::set(
                    &cx(),
                    "page.lighter_sites",
                    serde_json::json!(["localhost"]),
                );
                let port = with(|r| r.port);
                let _ = ctl().borrow_mut().new_tab(
                    url::Url::parse(&format!("http://localhost:{port}/ads")).unwrap(),
                    "Light1",
                    SidebarSection::Tabs,
                );
                expect(ok, "lighter site saved; tab opened", "page.lighter_sites refused the entry")
            },
        ),
        step("reading mode", "ask the lighter tab", 4000, || {
            eval("light on", "(()=>{const t=performance.now();const f=n=>n<2?n:f(n-1)+f(n-2);f(30);return typeof WebAssembly+'/'+typeof WebGL2RenderingContext+'/'+Math.round(performance.now()-t)})()");
            pass("asked")
        }),
        step("reading mode", "lighter tab has no WebAssembly", 1500, || {
            let v = got("light on");
            expect(v.starts_with("undefined"), format!("lighter tab: {v}"), format!("lighter-mode site still has WebAssembly: {v:?}"))
        }),
        step("reading mode", "a site not in the list opens normally", 100, || {
            crate::features::settings_ui::set(&cx(), "page.lighter_sites", serde_json::json!([]));
            let port = with(|r| r.port);
            let _ = ctl().borrow_mut().new_tab(
                url::Url::parse(&format!("http://localhost:{port}/ads?plain")).unwrap(),
                "Light2",
                SidebarSection::Tabs,
            );
            pass("opened")
        }),
        step("reading mode", "ask the normal tab", 4000, || {
            eval("light off", "(()=>{const t=performance.now();const f=n=>n<2?n:f(n-1)+f(n-2);f(30);return typeof WebAssembly+'/'+typeof WebGL2RenderingContext+'/'+Math.round(performance.now()-t)})()");
            pass("asked")
        }),
        step("reading mode", "normal tab keeps WebAssembly", 1500, || {
            let v = got("light off");
            expect(v.starts_with("object"), format!("normal tab: {v}"), format!("a site outside the list lost WebAssembly: {v:?}"))
        }),
        step("ad blocker", "unsplash keeps its ad tag; other sites stay blocked", 100, || {
            let lists = onyx_adblock::compile_rule_lists(
                &[onyx_adblock::FilterList { name: "t".into(), text: "||doubleclick.net^\n".into(), trusted: false }],
                &[],
            );
            let rules = &lists.chunks[0];
            expect(
                rules.contains("*unsplash.com") && rules.contains("doubleclick"),
                "the compiled lists exempt unsplash.com's ad tag",
                "the compat rule is missing from the compiled lists",
            )
        }),
        step(
            "ad blocker",
            "turning the blocker off in Settings loads ads on a new tab",
            100,
            || {
                clear_hits();
                crate::features::settings_ui::set(
                    &cx(),
                    "adblock.enabled",
                    serde_json::json!(false),
                );
                let port = with(|r| r.port);
                let c = ctl();
                let _ = c.borrow_mut().new_tab(
                    url::Url::parse(&format!("http://127.0.0.1:{port}/ads")).unwrap(),
                    "Ads3",
                    SidebarSection::Tabs,
                );
                pass("blocker off; opened /ads")
            },
        ),
        step("ad blocker", "blocker-off result", 7000, || {
            let body = hits_for("/b?ads=")
                .first()
                .map(|x| x.path.clone())
                .unwrap_or_default();
            crate::features::settings_ui::set(&cx(), "adblock.enabled", serde_json::json!(true));
            expect(
                body.contains("ga%22%3A%22loaded"),
                format!("ads loaded with the blocker off: {body}"),
                format!("with adblock.enabled=false ads are still blocked: {body:?}"),
            )
        }),
        step("ad blocker", "YouTube video loads and plays", 100, || {
            let c = ctl();
            let _ = c.borrow_mut().new_tab(
                url::Url::parse("https://www.youtube.com/watch?v=jNQXAC9IVRw").unwrap(),
                "YouTube",
                SidebarSection::Tabs,
            );
            pass("opened")
        }),
        step("ad blocker", "YouTube video state", 14000, || {
            // No click is available to start playback; the page is muted, so this is silent.
            if let Some(p) = b().shown_page() {
                // SAFETY: WebKit configuration calls on the main thread.
                unsafe {
                    p.web_view()
                        .configuration()
                        .setMediaTypesRequiringUserActionForPlayback(
                            objc2_web_kit::WKAudiovisualMediaTypes::empty(),
                        )
                };
            }
            eval(
                "yt",
                "(()=>{const v=document.querySelector('video');if(v){v.muted=true;v.play().catch(()=>{});}return JSON.stringify({video:!!v,ready:v&&v.readyState,err:v&&v.error&&v.error.code,adShowing:!!document.querySelector('.ad-showing'),captcha:/unusual traffic/i.test(document.body?document.body.innerText:'')})})()",
            );
            pass("asked")
        }),
        step("ad blocker", "YouTube playback progresses", 4000, || {
            let first = got("yt");
            eval(
                "yt2",
                "String(document.querySelector('video')&&document.querySelector('video').currentTime)",
            );
            pass(first)
        }),
        step("ad blocker", "YouTube verdict", 500, || {
            shot("youtube");
            let (a, t) = (got("yt"), got("yt2"));
            // Google answers repeated test runs with a robot check; that is Google, not Onyx.
            if a.contains("\"captcha\":true") {
                return pass("skipped: Google showed its unusual-traffic check to this network");
            }
            let ok = a.contains("\"video\":true") && t.parse::<f64>().is_ok_and(|v| v > 0.2);
            expect(
                ok,
                format!("{a} currentTime={t}"),
                format!("{a} currentTime={t}"),
            )
        }),
        step("pages", "a local page from another app opens as a page", 100, || {
            let dir = std::env::temp_dir().join(format!("onyx-file-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join("board.html");
            if std::fs::write(&path, "<html><head><title>Local board</title></head><body>ok</body></html>").is_err() {
                return fail("couldn't write the test page");
            }
            let u = url::Url::from_file_path(&path).expect("file url").to_string();
            b().open_urls(&[u]);
            pass("asked")
        }),
        step("pages", "the local page loaded, not a web search", 2500, || {
            eval("filetitle", "document.title + ' | ' + location.protocol");
            pass("asked")
        }),
        step("pages", "local page verdict", 300, || {
            let t = got("filetitle");
            expect(t.contains("Local board") && t.contains("file:"), t.clone(), t)
        }),
        step("pages", "full screen is available to pages", 100, || {
            eval("fsok", "String(document.fullscreenEnabled) + ' ' + String(!!document.documentElement.requestFullscreen) + ' ' + String(document.webkitFullscreenEnabled)");
            pass("asked")
        }),
        step("pages", "full screen verdict", 400, || {
            let t = got("fsok");
            expect(t.starts_with("true true"), t.clone(), t)
        }),
        step("pages", "zoom page", 100, || {
            open("/zoom", "Zoom");
            pass("opened")
        }),
        step("pages", "zoom in via View menu", 2500, || {
            eval("dpr0", "String(devicePixelRatio)");
            pass(format!("menu found: {}", menu_do("View", "Zoom in")))
        }),
        step("pages", "read scale", 1200, || {
            eval("dpr1", "String(devicePixelRatio)");
            pass("asked")
        }),
        step(
            "pages",
            "zoom changes the page scale and resets",
            600,
            || {
                let (a, z) = (got("dpr0"), got("dpr1"));
                menu_do("View", "Actual size");
                expect(
                    a != z && z != "<no answer>",
                    format!("devicePixelRatio {a} -> {z}"),
                    format!("devicePixelRatio {a} -> {z}: zoom did nothing"),
                )
            },
        ),
        step("pages", "find bar opens (Edit > Find in page)", 100, || {
            let before = b()
                .window
                .contentView()
                .map(|v| ui::controls(&v).len())
                .unwrap_or(0);
            with(|r| r.strs.insert("labels_before", before.to_string()));
            pass(format!("menu found: {}", menu_do("Edit", "Find in page…")))
        }),
        step(
            "pages",
            "find bar is visible and not clipped by the window",
            600,
            || {
                shot("find-bar");
                let br = b();
                let Some(root) = br.window.contentView() else {
                    return fail("no content view");
                };
                let Some(field) = ui::find(&root, "Find in page") else {
                    return fail("no find field after Edit > Find in page");
                };
                let frame_in_window = field.convertRect_toView(field.bounds(), None);
                let win_w = root.bounds().size.width;
                let hidden = field.isHiddenOrHasHiddenAncestor();
                expect(
                    !hidden && frame_in_window.origin.x + frame_in_window.size.width <= win_w + 0.5,
                    format!(
                        "find field x {:.0}..{:.0} of {win_w:.0}",
                        frame_in_window.origin.x,
                        frame_in_window.origin.x + frame_in_window.size.width
                    ),
                    format!(
                        "find field spans x {:.0}..{:.0} but the window is {win_w:.0} wide (hidden={hidden}): the find bar is clipped",
                        frame_in_window.origin.x,
                        frame_in_window.origin.x + frame_in_window.size.width
                    ),
                )
            },
        ),
        step("pages", "error page for a refused connection", 100, || {
            let c = ctl();
            let _ = c.borrow_mut().new_tab(
                url::Url::parse("http://127.0.0.1:1/").unwrap(),
                "Refused",
                SidebarSection::Tabs,
            );
            pass("opened")
        }),
        step("pages", "error page shows its reason", 4000, || {
            shot("error-page");
            let br = b();
            let shown = br.pages.borrow().shown();
            let failure = shown.and_then(|t| br.pages.borrow().failure(t));
            let visible = !br.error.isHidden();
            let t = texts(&br.error);
            expect(
                failure.is_some() && visible,
                format!("failure recorded, error view visible, text {t:?}"),
                format!("failure {failure:?}, error view visible={visible}"),
            )
        }),
        step(
            "pages",
            "HTTPS-first: typing a bare host gives https",
            0,
            || {
                let n = crate::features::window::interpret_typed("example.com");
                let ok = format!("{n:?}").contains("scheme: \"https\"")
                    && format!("{n:?}").contains("example.com");
                expect(
                    ok,
                    "typing example.com gives an https address",
                    format!("typing example.com gives {n:?}"),
                )
            },
        ),
        step(
            "pages",
            "HTTPS-first: clicking a plain http link upgrades it",
            100,
            || {
                open("/p?t=LinkPage", "LinkPage");
                pass("opened")
            },
        ),
        step("pages", "click the link", 2500, || {
            eval(
                "click",
                "(()=>{const a=document.createElement('a');a.href='http://example.com/';a.textContent='x';document.body.appendChild(a);a.click();return 'clicked'})()",
            );
            pass("asked")
        }),
        step("pages", "HTTPS-first result", 7000, || {
            let br = b();
            let shown = br.pages.borrow().shown();
            let u = shown
                .and_then(|t| br.pages.borrow().page_info(t))
                .and_then(|(u, _)| u);
            shot("https-first");
            expect(
                u.as_ref()
                    .is_some_and(|u| u.scheme() == "https" && u.host_str() == Some("example.com")),
                format!("final url {u:?}"),
                format!("final url {u:?} is not https://example.com"),
            )
        }),
        step(
            "pages",
            "JS alert shows a sheet and OK answers the page",
            100,
            || {
                let replied: Rc<std::cell::RefCell<Option<Option<String>>>> = Rc::default();
                let r2 = replied.clone();
                crate::features::page_area::sheets::js_dialog(
                    onyx_engine::JsDialog {
                        message: "QA alert".into(),
                        origin: "127.0.0.1".into(),
                        kind: onyx_engine::JsDialogKind::Alert,
                    },
                    Box::new(move |a| *r2.borrow_mut() = Some(a)),
                );
                let w = b().window.clone();
                let Some(sheet) = w.attachedSheet() else {
                    return fail("no sheet shown for a JS alert");
                };
                shot("js-alert");
                // An NSAlert sheet draws itself outside what AppKit can cache (every picture of
                // it comes out blank), so its texts and buttons are written down instead.
                if let Some(v) = sheet.contentView() {
                    let dir = with(|r| r.dir.clone());
                    let mut lines = texts(&v);
                    lines.extend(ui::controls(&v).into_iter().map(|(l, _)| format!("[{l}]")));
                    let _ = std::fs::write(dir.join("js-alert-sheet.txt"), lines.join("\n"));
                }
                let ok = sheet.contentView().and_then(|v| {
                    ui::controls(&v)
                        .into_iter()
                        .find(|(l, _)| l == "OK")
                        .map(|c| c.1)
                });
                let Some(ok) = ok else {
                    return fail("no OK button in the alert");
                };
                ui::press(&ok);
                JSREPLY.with(|j| *j.borrow_mut() = Some(replied));
                pass("sheet shown, OK pressed")
            },
        ),
        step("pages", "JS alert reply arrived", 400, || {
            let r = JSREPLY
                .with(|j| j.borrow().as_ref().map(|r| r.borrow().clone()))
                .flatten();
            expect(
                r == Some(Some(String::new())),
                format!("page got {r:?}"),
                format!("page got {r:?}, expected OK"),
            )
        }),
        step("pages", "JS confirm Cancel and prompt text", 100, || {
            let c: Rc<std::cell::RefCell<Option<Option<String>>>> = Rc::default();
            let c2 = c.clone();
            crate::features::page_area::sheets::js_dialog(
                onyx_engine::JsDialog {
                    message: "QA confirm".into(),
                    origin: "127.0.0.1".into(),
                    kind: onyx_engine::JsDialogKind::Confirm,
                },
                Box::new(move |a| *c2.borrow_mut() = Some(a)),
            );
            let w = b().window.clone();
            let Some(sheet) = w.attachedSheet() else {
                return fail("no sheet for a confirm");
            };
            let cancel = sheet.contentView().and_then(|v| {
                ui::controls(&v)
                    .into_iter()
                    .find(|(l, _)| l == "Cancel")
                    .map(|c| c.1)
            });
            if let Some(cn) = cancel {
                ui::press(&cn);
            } else {
                return fail("no Cancel button in the confirm");
            }
            JSREPLY.with(|j| *j.borrow_mut() = Some(c));
            pass("confirm cancelled")
        }),
        step("pages", "confirm gave Cancel; now a prompt", 400, || {
            let r = JSREPLY
                .with(|j| j.borrow().as_ref().map(|r| r.borrow().clone()))
                .flatten();
            if r != Some(None) {
                return fail(format!("confirm Cancel gave {r:?}"));
            }
            let p: Rc<std::cell::RefCell<Option<Option<String>>>> = Rc::default();
            let p2 = p.clone();
            crate::features::page_area::sheets::js_dialog(
                onyx_engine::JsDialog {
                    message: "QA prompt".into(),
                    origin: "127.0.0.1".into(),
                    kind: onyx_engine::JsDialogKind::Prompt {
                        default: "dflt".into(),
                    },
                },
                Box::new(move |a| *p2.borrow_mut() = Some(a)),
            );
            let w = b().window.clone();
            let Some(sheet) = w.attachedSheet() else {
                return fail("no sheet for a prompt");
            };
            let root = sheet.contentView();
            let Some(root) = root else {
                return fail("no sheet content");
            };
            if let Some(f) = ui::find(&root, "Your answer") {
                if let Some(tf) = f.downcast_ref::<objc2_app_kit::NSTextField>() {
                    tf.setStringValue(&objc2_foundation::NSString::from_str("typed answer"));
                }
            }
            let ok = ui::controls(&root)
                .into_iter()
                .find(|(l, _)| l == "OK")
                .map(|c| c.1);
            if let Some(o) = ok {
                ui::press(&o);
            } else {
                return fail("no OK in the prompt");
            }
            JSREPLY.with(|j| *j.borrow_mut() = Some(p));
            pass("prompt answered")
        }),
        step("pages", "prompt reply", 400, || {
            let r = JSREPLY
                .with(|j| j.borrow().as_ref().map(|r| r.borrow().clone()))
                .flatten();
            expect(
                r == Some(Some("typed answer".into())),
                format!("page got {r:?}"),
                format!("page got {r:?}, expected the typed answer"),
            )
        }),
        step("pages", "print panel opens as a sheet", 100, || {
            let _ = menu_do("File", "Print…");
            pass("print requested")
        }),
        step("pages", "print sheet attached", 1000, || {
            let w = b().window.clone();
            let sheet = w.attachedSheet();
            shot("print-sheet");
            let ok = sheet.is_some();
            if let Some(sh) = sheet {
                // Cancel it the way a person would, so the print operation ends for good (a
                // sheet merely detached leaves the app in the panel's modal state).
                let cancel = sh.contentView().and_then(|v| {
                    ui::controls(&v)
                        .into_iter()
                        .find(|(l, c)| {
                            l == "Cancel"
                                || c.downcast_ref::<objc2_app_kit::NSButton>()
                                    .is_some_and(|b| b.title().to_string() == "Cancel")
                        })
                        .map(|c| c.1)
                });
                match cancel {
                    Some(c) => ui::press(&c),
                    None => w.endSheet(&sh),
                }
            }
            expect(
                ok,
                "print sheet attached to the window",
                "no print sheet after File > Print…",
            )
        }),
        step(
            "pages",
            "page can be turned into a PDF and a screenshot",
            100,
            || {
                let Some(p) = b().shown_page() else {
                    return fail("no page");
                };
                let sizes = Rc::new(std::cell::RefCell::new((0usize, 0usize)));
                let (s1, s2) = (sizes.clone(), sizes.clone());
                p.pdf(Box::new(move |d| {
                    s1.borrow_mut().0 = d.map_or(0, |d| d.len())
                }));
                p.snapshot_visible(
                    None,
                    Box::new(move |d| s2.borrow_mut().1 = d.map_or(0, |d| d.len())),
                );
                set_id("capture", Uuid::nil());
                with(|r| r.strs.insert("capture_ptr", "pending".into()));
                // Read the sizes in the next step.
                std::mem::forget(sizes.clone());
                CAPTURE.with(|c| *c.borrow_mut() = Some(sizes));
                pass("requested")
            },
        ),
        step("pages", "pdf and screenshot bytes", 2500, || {
            let (pdf, png) = CAPTURE
                .with(|c| c.borrow().as_ref().map(|s| *s.borrow()))
                .unwrap_or((0, 0));
            expect(
                pdf > 1000 && png > 1000,
                format!("pdf {pdf} bytes, screenshot {png} bytes"),
                format!("pdf {pdf} bytes, screenshot {png} bytes"),
            )
        }),
        step(
            "pages",
            "share and picture-in-picture menu items run without a crash",
            100,
            || {
                let a = menu_do("File", "Share…");
                let p = menu_do("View", "Picture in picture");
                let toast = crate::features::window::normal()
                    .map(|n| n.toast.stringValue().to_string())
                    .unwrap_or_default();
                pass(format!("share item {a}, pip item {p}; toast: {toast:?}"))
            },
        ),
        step("pages", "translate page gives feedback", 100, || {
            let found = menu_do("View", "Translate page");
            pass(format!("menu found {found}"))
        }),
        step("pages", "translate feedback text", 2500, || {
            let t = toast_text();
            let sheet = b().window.attachedSheet().is_some();
            shot("translate");
            expect(
                (t.starts_with("Add an AI key") || t.starts_with("Translating")) || sheet,
                format!("toast {t:?} sheet {sheet}"),
                "Translate page did nothing visible (no toast, no sheet)",
            )
        }),
        step(
            "pages",
            "developer tools: asks for the setting, then works",
            100,
            || {
                let found = menu_do("View", "Show developer tools");
                pass(format!("menu found {found}"))
            },
        ),
        step("pages", "developer tools feedback", 2500, || {
            let t = toast_text();
            crate::features::settings_ui::set(
                &cx(),
                "developer.web_inspector",
                serde_json::json!(true),
            );
            let _ = menu_do("View", "Show developer tools");
            expect(
                t.starts_with("Turn on Web Inspector") && t.ends_with('.'),
                format!("first press said {t:?}"),
                "developer tools gave no feedback when the setting was off",
            )
        }),
        step(
            "pages",
            "history: visited pages recorded with their text",
            3000,
            || {
                let Some(db) = history_db() else {
                    return fail("history db will not open");
                };
                let rows = db.search_history("One", 10).unwrap_or_default();
                let text = db
                    .search_page_text("zebracrossingOne", 5)
                    .unwrap_or_default();
                expect(
                    !rows.is_empty() && !text.is_empty(),
                    format!(
                        "{} history row(s), {} page-text hit(s)",
                        rows.len(),
                        text.len()
                    ),
                    format!("history rows {} page-text hits {}", rows.len(), text.len()),
                )
            },
        ),
        step(
            "pages",
            "privacy: clear this site's cookies (cookie set first)",
            100,
            || {
                switch_to(id1());
                let c = ctl();
                let _ = c.borrow_mut().new_tab(
                    url::Url::parse("https://example.org/").unwrap(),
                    "CookieSite",
                    SidebarSection::Tabs,
                );
                pass("opened example.org")
            },
        ),
        step("pages", "privacy: set a cookie with JS", 6000, || {
            eval(
                "ck_set",
                "(()=>{document.cookie='qa=1; path=/; max-age=3600';return document.cookie})()",
            );
            pass("asked")
        }),
        step(
            "pages",
            "privacy: cookie is there; ask to clear",
            700,
            || {
                let before = got("ck_set");
                with(|r| r.strs.insert("ck_before", before.clone()));
                let found = menu_do("Privacy", "Clear cookies for this site…");
                pass(format!("cookie before: {before:?}; menu found {found}"))
            },
        ),
        step(
            "pages",
            "privacy: confirm the clear in its window sheet, then read the cookie again",
            1500,
            || {
                let w = crate::features::window::normal().map(|n| n.window.clone());
                let Some(sheet) = w.and_then(|w| w.attachedSheet()) else {
                    return fail("clearing cookies showed no sheet (a blocking alert, or nothing)");
                };
                let button = sheet
                    .contentView()
                    .and_then(|v| ui::find(&v, "cannot be undone"));
                let Some(button) = button else {
                    return fail("no Clear button in the sheet");
                };
                ui::press(&button);
                pass("sheet confirmed")
            },
        ),
        step("pages", "privacy: read the cookie again", 2500, || {
            eval("ck_after", "document.cookie");
            pass("asked")
        }),
        step("pages", "privacy: verdict", 700, || {
            let (before, after) = (got("ck_before"), got("ck_after"));
            let toast = toast_text();
            expect(
                before.contains("qa=1") && !after.contains("qa=1") && toast.starts_with("Cleared"),
                format!("cookie before {before:?}, after clearing {after:?}; toast {toast:?}"),
                format!("cookie before {before:?}, after clearing {after:?}; toast {toast:?}"),
            )
        }),
        step("profiles", "cookie set in profile A", 100, || {
            switch_to(id1());
            clear_hits();
            open("/setck?profileA", "SetCookie");
            pass("opened /setck in the first space")
        }),
        step("profiles", "same profile sees its cookie", 2500, || {
            open("/readck?sameprofile", "ReadSame");
            pass("opened /readck in the same space")
        }),
        step(
            "profiles",
            "separate-login space does not see it",
            2500,
            || {
                let other = id("space2").unwrap();
                switch_to(other);
                open("/readck?otherprofile", "ReadOther");
                pass("opened /readck in the separate-login space")
            },
        ),
        step("profiles", "cookie isolation verdict", 3000, || {
            let same = hits_for("/readck?sameprofile")
                .first()
                .and_then(|h| h.cookie.clone());
            let other = hits_for("/readck?otherprofile");
            let other_cookie = other.first().and_then(|h| h.cookie.clone());
            expect(
                same.as_deref() == Some("qa=profileA")
                    && other.len() == 1
                    && other_cookie.is_none(),
                format!("same profile sent {same:?}; separate profile sent {other_cookie:?}"),
                format!(
                    "same profile sent {same:?}; separate profile sent {other_cookie:?} (hits {})",
                    other.len()
                ),
            )
        }),
        step(
            "downloads",
            "page download lands in the test downloads folder",
            100,
            || {
                // Never the real ~/Downloads: a folder inside the test data dir.
                let dir = cx().data_dir.join("qa-downloads");
                if std::fs::create_dir_all(&dir).is_err() {
                    return fail("couldn't make the test downloads folder");
                }
                crate::features::settings_ui::set(
                    &cx(),
                    "downloads.folder",
                    serde_json::Value::String(dir.to_string_lossy().into_owned()),
                );
                switch_to(id1());
                open("/p?t=DL", "DL");
                pass("opened")
            },
        ),
        step("downloads", "start download", 2500, || {
            let Some(p) = b().shown_page() else {
                return fail("no page");
            };
            p.download_url(&url("/dl"));
            pass("download_url called")
        }),
        step("downloads", "file written to the test downloads folder", 3500, || {
            let dir = cx().data_dir.join("qa-downloads");
            let found: Vec<_> = std::fs::read_dir(&dir)
                .map(|d| {
                    d.flatten()
                        .filter(|e| e.file_name().to_string_lossy().starts_with("qa-download"))
                        .collect()
                })
                .unwrap_or_default();
            let body = found
                .first()
                .and_then(|e| std::fs::read_to_string(e.path()).ok())
                .unwrap_or_default();
            // The file stays until the Library check has seen it (it lives in the test data dir).
            shot("downloads");
            let listed: Vec<String> = crate::features::downloads::store_io::items()
                .iter()
                .map(|i| format!("{} {:?} private={}", i.name, i.state, i.private))
                .collect();
            expect(
                body.contains("self test download"),
                format!(
                    "{} file(s) written to the test downloads folder; list {listed:?}",
                    found.len()
                ),
                format!("no downloaded file in {} (found {})", dir.display(), found.len()),
            )
        }),
        step("downloads", "fast download: start (9 MiB, ranges)", 100, || {
            clear_hits();
            let Some(p) = b().shown_page() else {
                return fail("no page");
            };
            p.download_url(&url("/bigfile"));
            pass("download_url called")
        }),
        step("downloads", "fast download: complete, correct, split over connections, listed", 1500, || {
            use super::server::{BIG_LEN, big_byte};
            let dir = cx().data_dir.join("qa-downloads");
            let path = dir.join("qa-fast-download.bin");
            let ranged = hits_for("/bigfile").iter().filter(|h| h.range.is_some()).count();
            let listed = crate::features::downloads::store_io::items()
                .iter()
                .find(|i| i.name.starts_with("qa-fast-download"))
                .map(|i| i.state.clone());
            let done = listed == Some(onyx_downloads::list::State::Done);
            let Ok(bytes) = std::fs::read(&path) else {
                return fail(format!("no file yet (ranged requests {ranged}, list {listed:?})"));
            };
            if !done || bytes.len() as u64 != BIG_LEN {
                return fail(format!("{} bytes, list {listed:?}, ranged {ranged}", bytes.len()));
            }
            let wrong = bytes.iter().enumerate().position(|(i, b)| *b != big_byte(i as u64));
            let part_left = dir.join("qa-fast-download.bin.part").exists();
            expect(
                wrong.is_none() && ranged >= 2 && !part_left,
                format!("complete and correct; {ranged} ranged requests; listed as finished"),
                format!("first wrong byte {wrong:?}, ranged requests {ranged}, .part left {part_left}"),
            )
        })
        .retry(30),
        step("downloads", "resume: start a slow download (9 MiB, ranges)", 100, || {
            clear_hits();
            let Some(p) = b().shown_page() else {
                return fail("no page");
            };
            p.download_url(&url("/bigslow"));
            pass("download_url called")
        }),
        step("downloads", "resume: progress is saved, then a quit stops it", 1000, || {
            let dir = cx().data_dir.join("downloads-resume");
            let saved = std::fs::read_dir(&dir)
                .map(|d| d.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).count())
                .unwrap_or(0);
            if saved == 0 {
                return fail("no resume record yet");
            }
            // What quitting does to the downloader: stop, keep the .part.
            crate::features::downloads::fast::suspend_all();
            pass(format!("{saved} record(s); stopped like a quit"))
        })
        .retry(20),
        step("downloads", "resume: the row offers Resume; record and .part are on disk", 1500, || {
            use crate::features::downloads::{popover, store_io};
            let part = cx().data_dir.join("qa-downloads").join("qa-slow-resume.bin.part");
            let Some(item) = store_io::items().into_iter().find(|i| i.name == "qa-slow-resume.bin") else {
                return fail("not listed");
            };
            store_io::forget_exists(Some(item.id));
            let acts = popover::actions(&item, &store_io::row_ctx(&item));
            let record = store_io::resume_record(item.id);
            let done_bytes: u64 = record.as_ref().map_or(0, |r| r.done.iter().map(|s| s.end - s.start).sum());
            expect(
                acts.contains(&popover::Action::Resume)
                    && !acts.contains(&popover::Action::TryAgain)
                    && record.is_some()
                    && part.exists(),
                format!("Resume offered; record with ~{done_bytes} bytes; .part kept"),
                format!("state {:?}, actions {acts:?}, record {}, .part {}", item.state, record.is_some(), part.exists()),
            )
        })
        .retry(10),
        step("downloads", "resume: press Resume", 100, || {
            use crate::features::downloads::{popover::Action, perform, store_io};
            let Some(item) = store_io::items().into_iter().find(|i| i.name == "qa-slow-resume.bin") else {
                return fail("not listed");
            };
            clear_hits();
            perform(Action::Resume, item.id);
            pass("Resume pressed")
        }),
        step("downloads", "resume: finishes correct, fetched less than the file, record and .part gone", 1500, || {
            use super::server::{BIG_LEN, big_byte};
            use crate::features::downloads::store_io;
            let data = cx().data_dir.clone();
            let dir = data.join("qa-downloads");
            let path = dir.join("qa-slow-resume.bin");
            let listed = store_io::items().into_iter().filter(|i| i.name == "qa-slow-resume.bin").collect::<Vec<_>>();
            let done = listed.len() == 1 && listed[0].state == onyx_downloads::list::State::Done;
            let Ok(bytes) = std::fs::read(&path) else {
                return fail(format!("no file yet; list {:?}", listed.iter().map(|i| i.state.clone()).collect::<Vec<_>>()));
            };
            if !done || bytes.len() as u64 != BIG_LEN {
                return fail(format!("{} bytes, rows {}, done {done}", bytes.len(), listed.len()));
            }
            let wrong = bytes.iter().enumerate().position(|(i, b)| *b != big_byte(i as u64));
            // Bytes the server was asked for on the resumed run (the probe asks for one).
            let asked: u64 = hits_for("/bigslow")
                .iter()
                .filter_map(|h| {
                    let r = h.range.as_deref()?.strip_prefix("bytes=")?;
                    let (a, e) = r.split_once('-')?;
                    let a: u64 = a.parse().ok()?;
                    let e = if e.is_empty() { BIG_LEN - 1 } else { e.parse().ok()? };
                    Some(e - a + 1)
                })
                .sum();
            let records = std::fs::read_dir(data.join("downloads-resume")).map(|d| d.flatten().count()).unwrap_or(0);
            let part_left = dir.join("qa-slow-resume.bin.part").exists();
            expect(
                wrong.is_none() && asked < BIG_LEN && records == 0 && !part_left,
                format!("complete and correct; resumed run asked for {asked} of {BIG_LEN} bytes; no record, no .part"),
                format!("wrong byte {wrong:?}, asked {asked} of {BIG_LEN}, records {records}, .part {part_left}"),
            )
        })
        .retry(40),
        step(
            "pages",
            "media: audio page plays and is reported",
            100,
            || {
                open("/media", "Media");
                pass("opened")
            },
        ),
        step(
            "pages",
            "media: allow playback without a click, then play",
            2500,
            || {
                // A web page may not start sound without a click; the test has no click to give.
                if let Some(p) = b().shown_page() {
                    // SAFETY: WebKit configuration calls on the main thread.
                    unsafe {
                        p.web_view()
                            .configuration()
                            .setMediaTypesRequiringUserActionForPlayback(
                                objc2_web_kit::WKAudiovisualMediaTypes::empty(),
                            )
                    };
                }
                eval(
                    "play",
                    "(()=>{const a=document.getElementById('a');a.play().then(()=>fetch('/b?playok=1')).catch(e=>fetch('/b?playerr2='+e.name));return 'played'})()",
                );
                pass("asked")
            },
        ),
        step("pages", "media: playing state", 4000, || {
            eval(
                "audio",
                "(()=>{const a=document.getElementById('a');return a?String(!a.paused&&a.currentTime>0):'none'})()",
            );
            pass("asked")
        }),
        step("pages", "media verdict", 800, || {
            shot("media");
            let media = b().shown_page().map(|p| p.media().audio);
            let js = got("audio");
            let err = hits_for("/b?playerr=").first().map(|h| h.path.clone());
            expect(
                js == "true" && media == Some(true),
                format!("page audio playing {js}, engine says audio={media:?}"),
                format!(
                    "page audio playing {js}, engine says audio={media:?}; play() error {err:?}"
                ),
            )
        }),
        step("pages", "mute: the card follows the audio page", 100, || {
            let Some(tab) = ctl().borrow().selected() else { return fail("no selected tab") };
            set_id("mute_tab", tab);
            // The page keeps playing (paused media has no card); its tone is silence, so it can
            // stay unmuted between steps.
            ui::MUTE_SUSPENDED.set(true);
            crate::features::media::test_follow(tab);
            pass("following the audio page")
        }),
        step("pages", "mute: the tab menu command flips the mute; the card agrees", 1200, || {
            let tab = id("mute_tab").unwrap();
            let engine = || b().shown_page().and_then(|p| onyx_engine_webkit::private::is_audio_muted(p.web_view()));
            // The harness mutes every page, so the page may start muted: test both directions.
            let Some(before) = engine() else { return fail("the engine does not report the mute state") };
            with(|r| r.strs.insert("mute0", before.to_string()));
            let label = crate::features::media::test_card_mute_label();
            let want = if before { "Unmute" } else { "Mute" };
            if label.as_deref() != Some(want) {
                return fail(format!("before: page muted {before}, card mute button {label:?}, wanted {want:?}"));
            }
            cmd(&format!("mute:{tab}"));
            crate::features::media::test_poll();
            pass(format!("tab menu command run (page was muted: {before})"))
        }),
        step("pages", "mute: after the tab menu command, card and engine agree; the card flips it back", 1200, || {
            let before = got("mute0") == "true";
            let label = crate::features::media::test_card_mute_label();
            let engine = b().shown_page().and_then(|p| onyx_engine_webkit::private::is_audio_muted(p.web_view()));
            let want = if before { "Mute" } else { "Unmute" };
            if label.as_deref() != Some(want) || engine != Some(!before) {
                return fail(format!("after the tab menu: card {label:?} (wanted {want:?}), engine muted {engine:?} (wanted {:?})", !before));
            }
            crate::features::media::test_press_mute();
            pass("card mute pressed")
        }),
        step("pages", "mute: after the card press, card and engine agree it is back as it was", 1200, || {
            let before = got("mute0") == "true";
            crate::features::media::test_poll();
            pass(format!("polled (wanted muted={before})"))
        }),
        step("pages", "mute: card and engine show the original state again", 1200, || {
            let before = got("mute0") == "true";
            let label = crate::features::media::test_card_mute_label();
            let engine = b().shown_page().and_then(|p| onyx_engine_webkit::private::is_audio_muted(p.web_view()));
            crate::features::media::test_unfollow();
            ui::MUTE_SUSPENDED.set(false);
            ui::mute_all_web_views();
            let want = if before { "Unmute" } else { "Mute" };
            expect(
                label.as_deref() == Some(want) && engine == Some(before),
                format!("card {label:?}, engine muted {engine:?}: back to the start"),
                format!("after the card: card {label:?} (wanted {want:?}), engine muted {engine:?} (wanted {before})"),
            )
        }),
        step(
            "extensions",
            "Chrome Web Store page offers Add to Onyx",
            100,
            || {
                let c = ctl();
                let _ = c.borrow_mut().new_tab(url::Url::parse("https://chromewebstore.google.com/detail/bitwarden-password-manager/nngceckbapebfimnlniiiahkandclblb").unwrap(), "Bitwarden", SidebarSection::Tabs);
                pass("opened")
            },
        ),
        step(
            "extensions",
            "Add to Onyx button appears on the store page",
            14000,
            || {
                shot("cws");
                let labels = labels_main();
                let has = labels.iter().any(|l| l.contains("to Onyx"));
                let t = window_texts();
                expect(
                    has || t.iter().any(|x| x.contains("Add to Onyx")),
                    "the toolbar offers Add to Onyx on the Chrome Web Store page",
                    format!("no Add to Onyx control; labels {labels:?}"),
                )
            },
        ),
    ]
}

thread_local! {
    static JSREPLY: std::cell::RefCell<Option<Rc<std::cell::RefCell<Option<Option<String>>>>>> = const { std::cell::RefCell::new(None) };
    static CAPTURE: std::cell::RefCell<Option<Rc<std::cell::RefCell<(usize, usize)>>>> = const { std::cell::RefCell::new(None) };
}

pub fn settings() -> Vec<Step> {
    vec![
        step("settings", "registry switches flip", 100, || {
            let c = cx();
            let entries = c.settings.borrow().entries();
            let mut tested = 0;
            let mut bad = Vec::new();
            for e in entries.iter().filter(|e| {
                matches!(e.info.widget, onyx_settings::Widget::Switch) && e.info.applied
            }) {
                let old = e.value.clone();
                let flipped = serde_json::json!(!old.as_bool().unwrap_or(false));
                let ok = crate::features::settings_ui::set(&c, e.key, flipped.clone());
                let now = c.settings.borrow().value_json(e.key);
                if !ok || now != Some(flipped) {
                    bad.push(e.key);
                }
                crate::features::settings_ui::set(&c, e.key, old);
                tested += 1;
            }
            expect(
                bad.is_empty(),
                format!("{tested} switches flipped and restored"),
                format!("{} of {tested} would not change: {bad:?}", bad.len()),
            )
        }),
        step("settings", "window opens", 100, || {
            crate::features::dispatch_action(&cx(), "settings.open");
            pass("action dispatched")
        }),
        step("settings", "window is up with controls", 800, || {
            shot("settings-open");
            let Some(w) = ui::window_titled("Settings") else {
                let titles: Vec<String> = ui::windows()
                    .iter()
                    .map(|w| w.title().to_string())
                    .collect();
                return fail(format!("no window titled Settings; windows {titles:?}"));
            };
            let n = w.contentView().map(|v| ui::controls(&v).len()).unwrap_or(0);
            expect(
                w.isVisible() && n > 5,
                format!("visible, {n} controls"),
                format!("visible={} controls={n}", w.isVisible()),
            )
        }),
        step(
            "settings",
            "each tab opens through its deep link and shows its rows",
            100,
            || {
                let c = cx();
                let mut report = Vec::new();
                let mut bad = Vec::new();
                let mut tabs_seen: Vec<String> = Vec::new();
                let entries = c.settings.borrow().entries();
                for e in entries.iter().filter(|e| e.info.applied) {
                    let tab = format!("{:?}", e.info.tab);
                    if tabs_seen.contains(&tab) {
                        continue;
                    }
                    tabs_seen.push(tab.clone());
                    crate::features::dispatch_action(&c, &format!("settings.open:{}", e.key));
                    let Some(w) = ui::window_titled("Settings") else {
                        bad.push(format!("{tab}: no window"));
                        continue;
                    };
                    let Some(root) = w.contentView() else {
                        continue;
                    };
                    // The Fonts page words some rows shorter than the setting's label.
                    let label = match e.key {
                        "fonts.tab_titles" => "tab titles".to_string(),
                        _ => e.label.to_lowercase(),
                    };
                    let found = ui::controls(&root)
                        .into_iter()
                        .any(|(l, _)| l.to_lowercase().contains(&label));
                    report.push(format!(
                        "{tab}:{}",
                        if found { "ok" } else { "ROW MISSING" }
                    ));
                    if !found {
                        bad.push(format!("{tab} (looked for {:?})", e.label));
                    }
                    super::shot(&format!("settings-tab-{}", tab.to_lowercase()));
                }
                expect(
                    bad.is_empty(),
                    report.join(" "),
                    format!(
                        "tabs where the row for the deep-linked key was not on screen: {bad:?}; all: {}",
                        report.join(" ")
                    ),
                )
            },
        ),
        step(
            "settings",
            "pressing a switch in the window changes its setting (Privacy)",
            400,
            || {
                let c = cx();
                crate::features::dispatch_action(&c, "settings.open:privacy.strip_tracking_params");
                let Some(w) = ui::window_titled("Settings") else {
                    return fail("no settings window");
                };
                let Some(root) = w.contentView() else {
                    return fail("no content");
                };
                let key = "privacy.strip_tracking_params";
                let Some(label) = c
                    .settings
                    .borrow()
                    .entries()
                    .into_iter()
                    .find(|e| e.key == key)
                    .map(|e| e.label)
                else {
                    return skip("key not registered");
                };
                let before = c.settings.borrow().value_json(key);
                let found = ui::controls(&root)
                    .into_iter()
                    .find(|(l, _)| l.to_lowercase().contains(&label.to_lowercase()));
                let Some((_, sw)) = found else {
                    return fail(format!("no control labelled like {label:?}"));
                };
                ui::press(&sw);
                let after = c.settings.borrow().value_json(key);
                expect(
                    before != after,
                    format!("{key}: {before:?} -> {after:?}"),
                    format!("{key} unchanged ({before:?}) after pressing its switch"),
                )
            },
        ),
        step(
            "settings",
            "pressing a switch in the window changes its setting (Layout/Tabs)",
            400,
            || {
                let c = cx();
                let key = "tabs.select_recent_on_close";
                crate::features::dispatch_action(&c, &format!("settings.open:{key}"));
                let Some(w) = ui::window_titled("Settings") else {
                    return fail("no settings window");
                };
                let Some(root) = w.contentView() else {
                    return fail("no content");
                };
                let Some(label) = c
                    .settings
                    .borrow()
                    .entries()
                    .into_iter()
                    .find(|e| e.key == key)
                    .map(|e| e.label)
                else {
                    return skip("key not registered");
                };
                let before = c.settings.borrow().value_json(key);
                let found = ui::controls(&root)
                    .into_iter()
                    .find(|(l, _)| l.to_lowercase().contains(&label.to_lowercase()));
                let Some((_, sw)) = found else {
                    return fail(format!("no control labelled like {label:?}"));
                };
                ui::press(&sw);
                let after = c.settings.borrow().value_json(key);
                ui::press(&sw);
                expect(
                    before != after,
                    format!("{key}: {before:?} -> {after:?}"),
                    format!("{key} unchanged after pressing its switch"),
                )
            },
        ),
        step("settings", "the sidebar kept its width while tabs and spaces came and went", 100, || {
            let w = b().sidebar_width();
            let want = onyx_core::layout::SIDEBAR_DEFAULT;
            expect(
                (w - want).abs() < 1.0,
                format!("sidebar still {w} pt"),
                format!("sidebar {w} pt, the setting says {want}"),
            )
        }),
        step(
            "settings",
            "sidebar width setting resizes the sidebar",
            100,
            || {
                let c = cx();
                let w0 = b().sidebar_width();
                with(|r| r.strs.insert("sw0", format!("{w0}")));
                crate::features::settings_ui::set(
                    &c,
                    "layout.sidebar_width",
                    serde_json::json!(320),
                );
                pass(format!("was {w0}"))
            },
        ),
        step("settings", "sidebar width after", 1000, || {
            let w1 = b().sidebar_width();
            expect(
                (w1 - 320.0).abs() < 1.0,
                format!("sidebar {} -> {w1}", got("sw0")),
                format!(
                    "sidebar {} -> {w1} after layout.sidebar_width=320 (live resize missing)",
                    got("sw0")
                ),
            )
        }),
        step(
            "settings",
            "memory.saving_level setting is honoured by the coordinator",
            100,
            || {
                let c = cx();
                let ok = crate::features::settings_ui::set(
                    &c,
                    "memory.saving_level",
                    serde_json::json!("aggressive"),
                );
                let v = c.settings.borrow().value_json("memory.saving_level");
                let budget = crate::features::sleeper::coord(|c| c.budget_mb());
                crate::features::settings_ui::set(
                    &c,
                    "memory.saving_level",
                    serde_json::json!("balanced"),
                );
                expect(
                    ok && v == Some(serde_json::json!("aggressive")) && budget == Some(750.0),
                    "level accepted and the budget followed",
                    format!("set ok={ok} value {v:?} budget {budget:?}"),
                )
            },
        ),
        step(
            "settings",
            "tabs.sleep_after (2 hours) sets the coordinator's sleep delay and hot window at every level",
            400,
            || {
                use onyx_browser::coordinator::SaveLevel;
                let c = cx();
                let set = |v: &str| {
                    crate::features::settings_ui::set(&c, "tabs.sleep_after", serde_json::json!(v))
                };
                let ok = set("2h");
                let mut got = Vec::new();
                for l in [SaveLevel::Maximum, SaveLevel::Aggressive, SaveLevel::Balanced] {
                    crate::features::sleeper::set_level(l);
                    got.push(crate::features::sleeper::coord(|c| (c.sleep_after(), c.hot_window())));
                }
                crate::features::dispatch_action(&c, "settings.open:tabs.sleep_after");
                super::shot("sleep-after-2h");
                let reset = set("default");
                let after = crate::features::sleeper::coord(|c| (c.sleep_after(), c.hot_window()));
                expect(
                    ok && reset && got.iter().all(|g| *g == Some((7200.0, 7200.0))) && after == Some((1800.0, 1800.0)),
                    "7200 s at every level, back to the level's default after reset",
                    format!("ok={ok} reset={reset} got {got:?} after {after:?}"),
                )
            },
        ),
        step(
            "settings",
            "a switch flipped from outside the window is saved, announced and drawn (open or closed)",
            400,
            || {
                use crate::features::settings_ui::style::Toggle;
                let c = cx();
                let key = "privacy.strip_tracking_params";
                let shown = |c: &Rc<crate::context::AppContext>| -> Option<bool> {
                    crate::features::dispatch_action(c, &format!("settings.open:{key}"));
                    let root = ui::window_titled("Settings")?.contentView()?;
                    let label = c.settings.borrow().entries().into_iter().find(|e| e.key == key)?.label;
                    let sw = ui::find(&root, label)?;
                    sw.downcast_ref::<Toggle>().map(Toggle::is_on)
                };
                let was = c.settings.borrow().value_json(key).and_then(|v| v.as_bool());
                let Some(shown_before) = shown(&c) else {
                    return fail("no switch for the key in the Settings window");
                };
                // Closed: the bar's toggle must still reach the file, and the next open must
                // draw the new value (it used to show the old one and write the inverse).
                if let Some(w) = ui::window_titled("Settings") {
                    w.close();
                }
                let flipped = crate::features::settings_ui::toggle(key);
                let closed_ok = shown(&c) == flipped;
                // Open: the visible window redraws at once.
                let flipped2 = crate::features::settings_ui::toggle(key);
                let open_ok = shown(&c) == flipped2;
                let file = std::fs::read(onyx_store::settings_file(&c.data_dir))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                    .and_then(|v| v.get(key).and_then(|x| x.as_bool()));
                let saved_ok = file == flipped2 || (file.is_none() && flipped2 == was);
                crate::features::settings_ui::set(&c, key, serde_json::json!(was.unwrap_or(true)));
                expect(
                    Some(shown_before) == was && flipped == was.map(|w| !w) && closed_ok && open_ok && saved_ok,
                    format!("{key}: closed window {closed_ok}, open window {open_ok}, file {file:?}"),
                    format!(
                        "{key}: before {shown_before} (setting {was:?}), toggle {flipped:?}, closed window drew it {closed_ok}, open window {open_ok}, file {file:?}"
                    ),
                )
            },
        ),
        step(
            "settings",
            "the shortcut recorder disarms on a tab change, a page rebuild and a close",
            400,
            || {
                use crate::features::settings_ui::shortcuts::is_recording;
                use onyx_settings::Tab;
                let arm = || -> Option<()> {
                    crate::features::settings_ui::window::open_on(Tab::Shortcuts);
                    let root = ui::window_titled("Settings")?.contentView()?;
                    let button = ui::find(&root, ", shortcut ")?;
                    // The button's own action, as a click sends it (no event is made).
                    // SAFETY: sends the control's action to its own target on the main thread.
                    unsafe { button.sendAction_to(button.action(), button.target().as_deref()) };
                    is_recording().then_some(())
                };
                let mut bad = Vec::new();
                if arm().is_none() {
                    let found = ui::window_titled("Settings")
                        .and_then(|w| w.contentView())
                        .map(|r| ui::controls(&r).into_iter().map(|c| c.0).filter(|l| l.contains("shortcut")).count());
                    return fail(format!("a recorder button did not arm the recorder (buttons found: {found:?})"));
                }
                crate::features::settings_ui::window::open_on(Tab::Privacy);
                if is_recording() {
                    bad.push("tab change");
                }
                let _ = arm();
                crate::features::settings_ui::window::open_on(Tab::Shortcuts);
                if is_recording() {
                    bad.push("page rebuild");
                }
                let _ = arm();
                if let Some(w) = ui::window_titled("Settings") {
                    w.close();
                }
                if is_recording() {
                    bad.push("close");
                }
                expect(
                    bad.is_empty(),
                    "disarmed by a tab change, a rebuild and a close",
                    format!("still armed after: {bad:?}"),
                )
            },
        ),
        step(
            "settings",
            "a switch answers an AX press, performClick and a first click in an inactive window",
            400,
            || {
                use crate::features::settings_ui::style::Toggle;
                use objc2_app_kit::NSAccessibility as _;
                let c = cx();
                let key = "privacy.strip_tracking_params";
                crate::features::dispatch_action(&c, &format!("settings.open:{key}"));
                let Some(root) = ui::window_titled("Settings").and_then(|w| w.contentView()) else {
                    return fail("no settings window");
                };
                let Some(label) = c.settings.borrow().entries().into_iter().find(|e| e.key == key).map(|e| e.label) else {
                    return skip("key not registered");
                };
                let Some(sw) = ui::find(&root, label) else {
                    return fail(format!("no control labelled like {label:?}"));
                };
                let Some(t) = sw.downcast_ref::<Toggle>() else {
                    return fail("the control is not the custom switch");
                };
                let value = || c.settings.borrow().value_json(key).and_then(|v| v.as_bool());
                let ax_value = || t.accessibilityValue().and_then(|v| v.downcast::<objc2_foundation::NSNumber>().ok()).map(|n| n.intValue());
                let was = value();
                let mut bad = Vec::new();
                // VoiceOver's "press": flips the switch, runs its action, reports success.
                let handled = t.accessibilityPerformPress();
                if !handled || value() == was || ax_value() != Some(i32::from(t.is_on())) {
                    bad.push(format!("AX press (handled {handled}, setting {was:?} -> {:?})", value()));
                }
                let mid = value();
                ui::press(&sw);
                if value() == mid {
                    bad.push("performClick".to_string());
                }
                // The first click on an inactive window must reach the switch, not just
                // activate the window.
                if !t.acceptsFirstMouse(None) {
                    bad.push("acceptsFirstMouse is false: a first click in an inactive window is eaten".into());
                }
                if t.accessibilityRole().is_none_or(|r| r.to_string() != "AXCheckBox") || t.accessibilityLabel().is_none() {
                    bad.push("role or label".into());
                }
                crate::features::settings_ui::set(&c, key, serde_json::json!(was.unwrap_or(true)));
                expect(
                    bad.is_empty(),
                    "AX press, performClick and first-mouse all work; role checkbox, labelled",
                    format!("{bad:?}"),
                )
            },
        ),
        step("settings", "close settings", 100, || {
            if let Some(w) = ui::window_titled("Settings") {
                w.close();
            }
            pass("closed")
        }),
    ]
}

pub fn windows() -> Vec<Step> {
    vec![
        step("split view", "open two tabs", 100, || {
            open("/p?t=SA", "SA");
            open("/p?t=SB", "SB");
            pass("two tabs open")
        }),
        step(
            "split view",
            "split-with makes a 2 pane group",
            2500,
            || {
                let Some(first) = first_tab_with("t=SA") else {
                    return fail("tab SA missing");
                };
                cmd(&format!("split-with:{first}"));
                let n = crate::features::split_view::split::group_len(&cx());
                shot("split-2");
                expect(
                    n == 2,
                    format!("{n} panes"),
                    format!("{n} panes after split-with"),
                )
            },
        ),
        step("split view", "grow to 4 panes", 100, || {
            let mut counts = vec![];
            for i in 0..3 {
                let t = open(&format!("/p?t=SX{i}"), "SX");
                let Some(first) = first_tab_with("t=SA") else {
                    return fail("SA gone");
                };
                cmd(&format!("select:{first}"));
                cmd(&format!("split-with:{t}"));
                counts.push(crate::features::split_view::split::group_len(&cx()));
            }
            expect(
                counts.iter().max() == Some(&4),
                format!("pane counts {counts:?}"),
                format!("pane counts {counts:?}: never reached 4"),
            )
        }),
        step("split view", "4 pane picture and unsplit", 2500, || {
            shot("split-4");
            let n = crate::features::split_view::split::group_len(&cx());
            crate::features::dispatch_action(&cx(), "split.unsplit");
            expect(
                n == 4,
                format!("{n} panes shown"),
                format!("{n} panes shown, expected 4"),
            )
        }),
        step("split view", "unsplit leaves one pane", 600, || {
            let n = crate::features::split_view::split::group_len(&cx());
            expect(
                n <= 1,
                format!("{n} panes after unsplit"),
                format!("{n} panes after unsplit"),
            )
        }),
        step("split view", "a sleeping tab in a split shows a stand-in", 100, || {
            let z1 = open("/p?t=SZ1", "SZ1");
            let z2 = open("/p?t=SZ2", "SZ2");
            cmd(&format!("select:{z1}"));
            cmd(&format!("split-with:{z2}"));
            let Some(away) = first_tab_with("t=SA") else {
                return fail("SA gone");
            };
            // Leave the group so its tabs may sleep, put one to sleep, then come back.
            cmd(&format!("select:{away}"));
            cmd(&format!("sleep:{z2}"));
            cmd(&format!("select:{z1}"));
            pass("SZ2 slept; the group is shown again")
        }),
        step("split view", "the sleeping pane stays asleep behind a picture", 2500, || {
            shot("split-sleeping");
            let Some(z2) = first_tab_with("t=SZ2") else {
                return fail("SZ2 missing");
            };
            let awake = b().is_awake(z2);
            let covered = crate::features::split_view::split::pane_covered(&cx(), z2);
            expect(
                !awake && covered,
                "asleep with a stand-in".to_string(),
                format!("awake={awake} covered={covered}"),
            )
        }),
        step("split view", "the stand-in carries the space's theme", 100, || {
            let Some(z2) = first_tab_with("t=SZ2") else {
                return fail("SZ2 missing");
            };
            let dir = with(|r| r.dir.clone());
            match crate::features::pager::probe_tab_stand_in(&cx(), z2, &dir) {
                Ok(m) => pass(m),
                Err(m) => fail(m),
            }
        }),
        step("split view", "click the sleeping pane", 100, || {
            let Some(z2) = first_tab_with("t=SZ2") else {
                return fail("SZ2 missing");
            };
            // The stand-in's own press action, which is what a click runs.
            if !crate::features::split_view::split::press_cover(&cx(), z2) {
                return fail("no stand-in to press");
            }
            pass("pressed the SZ2 stand-in")
        }),
        step("split view", "the clicked pane wakes", 2500, || {
            let Some(z2) = first_tab_with("t=SZ2") else {
                return fail("SZ2 missing");
            };
            shot("split-woken");
            expect(
                b().is_awake(z2),
                "woken when focused".to_string(),
                "still asleep after focus".to_string(),
            )
        }),
        step("split view", "unsplit the sleeping-pane group", 600, || {
            crate::features::dispatch_action(&cx(), "split.unsplit");
            pass("unsplit")
        }),
        step("peek", "peek opens over the page", 100, || {
            let sel = {
                let c = ctl();
                let s = c.borrow().selected();
                s
            };
            let Some(sel) = sel else {
                return fail("no selected tab to peek from");
            };
            clear_hits();
            crate::features::split_view::peek::open(&cx(), url("/p?t=Peek"), sel);
            pass("open() called")
        }),
        step(
            "peek",
            "peek card is open and its page fetched",
            2500,
            || {
                shot("peek");
                let open = crate::features::split_view::peek::is_open(&cx());
                let fetched = !hits_for("/p?t=Peek").is_empty();
                crate::features::split_view::peek::close(&cx());
                expect(
                    open && fetched,
                    "peek card open and its page fetched",
                    format!("open={open} fetched={fetched}"),
                )
            },
        ),
        step("compact mode", "toggle on", 100, || {
            crate::features::dispatch_action(&cx(), "compact.toggle");
            pass("toggled")
        }),
        step("compact mode", "sidebar collapsed", 1500, || {
            let collapsed = b()
                .split
                .splitViewItems()
                .firstObject()
                .is_some_and(|i| i.isCollapsed());
            shot("compact-on");
            crate::features::dispatch_action(&cx(), "compact.toggle");
            expect(
                collapsed,
                "sidebar collapsed in compact mode",
                "sidebar still docked after compact.toggle",
            )
        }),
        step("compact mode", "sidebar returns", 1500, || {
            let collapsed = b()
                .split
                .splitViewItems()
                .firstObject()
                .is_some_and(|i| i.isCollapsed());
            expect(
                !collapsed,
                "sidebar docked again",
                "sidebar still collapsed after toggling off",
            )
        }),
        step("windows", "new synced window shares the tabs", 100, || {
            let n0 = crate::features::window::windows().len();
            let main = ctl();
            let w = crate::features::window::open_window(
                crate::features::window::SyncKind::Synced,
                None,
            );
            let n1 = crate::features::window::windows().len();
            let same = w.as_ref().is_some_and(|w| Rc::ptr_eq(&w.controller, &main));
            let r = expect(
                n1 == n0 + 1 && same,
                format!("{n0} -> {n1} windows, same controller"),
                format!("{n0} -> {n1} windows, shared controller={same}"),
            );
            if let Some(w) = w {
                w.window.close();
            }
            r
        }),
        step(
            "windows",
            "new unsynced window has its own tabs",
            400,
            || {
                let main = ctl();
                let w = crate::features::window::open_window(
                    crate::features::window::SyncKind::Unsynced,
                    None,
                );
                let own = w
                    .as_ref()
                    .is_some_and(|w| !Rc::ptr_eq(&w.controller, &main));
                if let Some(w) = w {
                    w.window.close();
                }
                expect(
                    own,
                    "unsynced window has a separate controller",
                    "unsynced window shares the main controller (or did not open)",
                )
            },
        ),
        step(
            "private window",
            "open a page in a private window",
            400,
            || {
                let Some(w) = crate::features::window::open_window(
                    crate::features::window::SyncKind::Private,
                    None,
                ) else {
                    return fail("no private window");
                };
                let _ = w.controller.borrow_mut().new_tab(
                    url("/p?t=PrivateOnly"),
                    "PrivateOnly",
                    SidebarSection::Tabs,
                );
                pass("loading a page in the private window")
            },
        ),
        step("private window", "history has no private row", 3500, || {
            let Some(db) = history_db() else {
                return fail("history db will not open");
            };
            let rows = db.search_history("PrivateOnly", 10).unwrap_or_default();
            let text = db
                .search_page_text("zebracrossingPrivateOnly", 5)
                .unwrap_or_default();
            let fetched = !hits_for("/p?t=PrivateOnly").is_empty();
            let privates: Vec<_> = crate::features::window::windows()
                .into_iter()
                .filter(|w| w.controller.borrow().is_private())
                .collect();
            for w in privates {
                w.window.close();
            }
            expect(
                fetched && rows.is_empty() && text.is_empty(),
                format!(
                    "private page was fetched; {} history rows, {} text rows",
                    rows.len(),
                    text.len()
                ),
                format!(
                    "fetched={fetched}; history rows {} text rows {}",
                    rows.len(),
                    text.len()
                ),
            )
        }),
        step("little window", "opens", 300, || {
            let n0 = ui::windows().len();
            set_id("little_n0", Uuid::from_u128(n0 as u128));
            crate::features::dispatch_action(&cx(), "little.new");
            pass(format!("{n0} visible windows before"))
        }),
        step("little window", "panel appeared", 1500, || {
            let n0 = id("little_n0").map(|u| u.as_u128()).unwrap_or(0) as usize;
            let n1 = ui::windows().len();
            shot("little-window");
            expect(
                n1 > n0,
                format!("{n0} -> {n1} visible windows"),
                format!("{n0} -> {n1}: Little window did not appear"),
            )
        }),
        step("little window", "an alert from a page in the Little window sheets onto the panel", 100, || {
            let panel = ui::windows().into_iter().find(|w| {
                objc2::runtime::AnyObject::class(w).name().to_string_lossy().contains("LittlePanel")
            });
            let Some(panel) = panel else {
                return fail("no Little panel among the windows");
            };
            let chosen = crate::features::window::sheet::window_for(&b().window);
            let is_panel = std::ptr::eq(&*chosen, &*panel);
            crate::features::page_area::sheets::js_dialog(
                onyx_engine::JsDialog {
                    message: "From the Little window".into(),
                    origin: "127.0.0.1".into(),
                    kind: onyx_engine::JsDialogKind::Alert,
                },
                Box::new(|_| {}),
            );
            let on_panel = panel.attachedSheet().is_some();
            let on_browser = b().window.attachedSheet().is_some();
            shot("little-sheet");
            if let Some(sheet) = panel.attachedSheet()
                && let Some(ok) = sheet.contentView().and_then(|v| ui::find(&v, "OK"))
            {
                ui::press(&ok);
            }
            expect(
                is_panel && on_panel && !on_browser,
                "window_for and the JS alert both chose the Little panel",
                format!("window_for chose the panel {is_panel}; sheet on panel {on_panel}, on browser {on_browser}"),
            )
        }),
        step("little window", "closes again so later sheets go to the browser window", 600, || {
            for w in ui::windows() {
                if objc2::runtime::AnyObject::class(&w).name().to_string_lossy().contains("LittlePanel") {
                    w.close();
                }
            }
            pass("closed")
        }),
        step("sheets", "with no window on screen a question falls back to the modal, never an unseen sheet", 100, || {
            let mtm = objc2::MainThreadMarker::new().expect("main");
            let shown: Vec<_> = ui::windows().into_iter().filter(|w| w.isVisible()).collect();
            let with_windows = crate::features::window::sheet::parent(mtm).is_some();
            for w in &shown {
                w.orderOut(None);
            }
            let hidden = crate::features::window::sheet::parent(mtm).is_none();
            // The quit warning's own gate is the same call.
            for w in &shown {
                w.orderFront(None);
            }
            let back = crate::features::window::sheet::parent(mtm).is_some();
            expect(
                with_windows && hidden && back,
                "a sheet goes on a window only while one is on screen",
                format!("windows shown {with_windows}, all hidden -> none {hidden}, shown again {back}"),
            )
        }),
        step("windows", "link from another app opens a tab", 100, || {
            clear_hits();
            if let Some(n) = crate::features::window::normal() {
                n.open_urls(&[url("/p?t=Ext").to_string()]);
            }
            pass("open_urls called")
        }),
        step(
            "windows",
            "external link tab exists and loaded",
            3000,
            || {
                let c = ctl();
                let n = c
                    .borrow()
                    .tree()
                    .items
                    .iter()
                    .filter(|i| {
                        i.deleted_at.is_none()
                            && i.url().is_some_and(|u| u.query() == Some("t=Ext"))
                    })
                    .count();
                let hit = !hits_for("/p?t=Ext").is_empty();
                expect(
                    n == 1 && hit,
                    "tab created and page fetched",
                    format!("tabs {n}, fetched {hit}"),
                )
            },
        ),
        step(
            "site rules",
            "a rule sends a site to its space",
            100,
            || {
                let sp2 = id("space2").unwrap();
                let dir = cx().data_dir.clone();
                let mut t = crate::features::boosts::routing::load(&dir);
                let ok = crate::features::boosts::routing::add_rule(&mut t, onyx_tweaks::MatchKind::Domain, "example.org", sp2)
                    .is_some();
                let saved = crate::features::boosts::routing::save(&dir, &t).is_ok();
                if !(ok && saved) {
                    return fail(format!("could not add/save the rule ({ok}/{saved})"));
                }
                switch_to(id1());
                if let Some(n) = crate::features::window::normal() {
                    n.open_urls(&["https://example.org/?t=Routed".to_string()]);
                }
                pass("rule saved, link opened")
            },
        ),
        step(
            "site rules",
            "the routing hook itself honours the rule",
            100,
            || {
                switch_to(id1());
                let u = url::Url::parse("https://example.org/?t=Hook").unwrap();
                let took = crate::features::new_tab_request(&cx(), &u);
                with(|r| r.strs.insert("hook_took", took.to_string()));
                pass(format!("new_tab_request returned {took}"))
            },
        ),
        step("site rules", "hook result", 1500, || {
            let sp2 = id("space2").unwrap();
            let took = got("hook_took");
            let at = first_tab_with("t=Hook").and_then(|t| {
                let c = ctl();
                let s = c.borrow().tree().space_id_of(t);
                s
            });
            expect(
                took == "true" && at == Some(sp2),
                "hook took the link and opened it in the rule's space",
                format!(
                    "new_tab_request took={took}, tab in {at:?}, rule space {sp2}; windows {}, context window found {}; current {}, spaces {:?}, rules {:?}, private {}",
                    crate::features::window::windows().len(),
                    crate::features::window::for_context(&cx()).is_some(),
                    ctl().borrow().current_space(),
                    ctl().borrow().tree().ordered_spaces().iter().map(|s| s.id).collect::<Vec<_>>(),
                    crate::features::boosts::routing::load(&cx().data_dir).rules.len(),
                    ctl().borrow().is_private()
                ),
            )
        }),
        step(
            "site rules",
            "a link opened from another app obeys the rule",
            2500,
            || {
                let sp2 = id("space2").unwrap();
                let c = ctl();
                let (in_rule, elsewhere) = {
                    let c = c.borrow();
                    let tabs: Vec<_> = c
                        .tree()
                        .items
                        .iter()
                        .filter(|i| {
                            i.deleted_at.is_none()
                                && i.url().is_some_and(|u| u.query() == Some("t=Routed"))
                        })
                        .map(|i| i.id)
                        .collect();
                    let in_rule = tabs
                        .iter()
                        .filter(|t| c.tree().space_id_of(**t) == Some(sp2))
                        .count();
                    (in_rule, tabs.len() - in_rule)
                };
                expect(
                    in_rule >= 1 && elsewhere == 0,
                    format!("{in_rule} tab(s) in the rule's space, none elsewhere"),
                    format!(
                        "{in_rule} tab(s) in the rule's space and {elsewhere} in other spaces: a link opened from another app ignored or duplicated the site rule; {}",
                        got("route_diag")
                    ),
                )
            },
        ),
        step(
            "link catching",
            "site icons: a real site's icon appears for its row",
            100,
            || {
                let c = ctl();
                let _ = c.borrow_mut().new_tab(
                    url::Url::parse("https://www.wikipedia.org/").unwrap(),
                    "Wikipedia",
                    SidebarSection::Tabs,
                );
                pass("opened wikipedia.org")
            },
        ),
        step("link catching", "site icon cached", 9000, || {
            let u = url::Url::parse("https://www.wikipedia.org/").unwrap();
            let img = b().favicons().image(&u);
            shot("site-icons");
            expect(
                img.is_some(),
                "favicon stored for the site",
                "no favicon stored after loading wikipedia.org",
            )
        }),
    ]
}

/// The last normal window closes but stays listed (another window keeps the app alive), then
/// shows again: its Library must still open and list the spaces.
pub fn library_reopen() -> Vec<Step> {
    use onyx_core::library::LibraryTab::Spaces;
    use crate::features::window::{SyncKind, normal, open_window};
    vec![
        step("library", "close the last normal window while a private one is open", 600, || {
            let Some(private) = open_window(SyncKind::Private, None) else {
                return fail("no private window to keep the app alive");
            };
            // Kept for the next steps (a window number identifies it).
            set_id("reopen_private", Uuid::from_u128(private.id as u128));
            let Some(main) = normal() else { return fail("no normal window") };
            main.window.close();
            pass("closed the normal window; it stays in the window list")
        }),
        step("library", "the closed window shows again and its Library opens and lists spaces", 3000, || {
            let Some(main) = normal() else { return fail("the closed normal window left the window list") };
            main.window.makeKeyAndOrderFront(None);
            crate::features::library::open(Some(Spaces));
            pass("shown again; open(Spaces) asked")
        }),
        step("library", "reopened window's Library is open with the spaces", 100, || {
            shot("library-reopened");
            let t = window_texts();
            let names: Vec<String> =
                ctl().borrow().tree().ordered_spaces().iter().map(|s| s.name.clone()).collect();
            let missing: Vec<&String> =
                names.iter().filter(|n| !t.iter().any(|x| x.contains(n.as_str()))).collect();
            let open = crate::features::library::is_open();
            if let Some(n) = id("reopen_private") {
                if let Some(p) = crate::features::window::find(n.as_u128() as u64) {
                    p.window.close();
                }
            }
            crate::features::library::close();
            // The window stayed listed, so its Docs sidebar section must still be tracked too.
            let docs_side = crate::features::docs::sidebar::state(b().id).is_some();
            expect(
                open && missing.is_empty() && docs_side,
                format!("open after the window came back; shows {names:?}"),
                format!("open={open}; docs section tracked={docs_side}; space names not shown: {missing:?}; texts {t:?}"),
            )
        }),
    ]
}

pub fn library_bar() -> Vec<Step> {
    use onyx_core::library::LibraryTab::*;
    vec![
        step(
            "library",
            "close a tab so Archive has something",
            100,
            || {
                switch_to(id1());
                let t = open("/p?t=ArchMe", "ArchMe");
                set_id("arch", t);
                pass("opened")
            },
        ),
        step("library", "close it", 2500, || {
            let t = id("arch").unwrap();
            cmd(&format!("close:{t}"));
            pass("closed")
        }),
        step("library", "opens", 300, || {
            crate::features::library::open(Some(Spaces));
            pass("open(Spaces)")
        }),
        step("library", "Spaces section lists spaces", 3000, || {
            shot("library-spaces");
            let t = window_texts();
            let c = ctl();
            let names: Vec<String> = c
                .borrow()
                .tree()
                .ordered_spaces()
                .iter()
                .map(|s| s.name.clone())
                .collect();
            let missing: Vec<&String> = names
                .iter()
                .filter(|n| !t.iter().any(|x| x.contains(n.as_str())))
                .collect();
            expect(
                crate::features::library::is_open() && missing.is_empty(),
                format!("open; shows {names:?}"),
                format!(
                    "open={}; space names not shown: {missing:?}; texts {t:?}",
                    crate::features::library::is_open()
                ),
            )
        }),
        step("library", "an empty part of a space's column switches to it and closes the Library", 100, || {
            let c = ctl();
            let now = c.borrow().current_space();
            let made = c.borrow_mut().new_space("Click space", "circle", "#7C7C7C", false);
            let Ok(made) = made else { return fail("no new space") };
            set_id("lib click made", made);
            crate::features::library::open(Some(Spaces));
            let other = c.borrow().tree().ordered_spaces().iter().position(|s| s.id == made);
            let Some(i) = other else { return fail("no column") };
            let want = crate::features::library::test_click_empty(i);
            set_id("lib click space", want.unwrap_or_default());
            set_id("lib click home", now);
            expect(want.is_some(), "clicked", "no column")
        }),
        step("library", "the Library closed and that space is showing", 1200, || {
            let c = ctl();
            let (want, home) = (id("lib click space").unwrap_or_default(), id("lib click home").unwrap_or_default());
            let at = c.borrow().current_space();
            let closed = !crate::features::library::is_open();
            let _ = c.borrow_mut().switch_space(home);
            if let Some(made) = id("lib click made") {
                let _ = c.borrow_mut().delete_space(made);
            }
            crate::features::library::open(Some(Spaces));
            expect(
                at == want && closed,
                "switched to that space and the Library closed",
                format!("space {at} (wanted {want}), library closed {closed}"),
            )
        }),
        step("library", "History section", 100, || {
            crate::features::library::select(History);
            pass("selected")
        }),
        step("library", "History lists a site that is only in history", 2500, || {
            let Some(mut db) = history_db() else {
                return fail("history db will not open");
            };
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let v = onyx_history::Visit { url: "https://history-only.test/x", title: "HistoryOnlySite", at };
            // Its own visited page too, so the "visited pages" check needs no earlier section.
            let w = onyx_history::Visit { url: "https://history-only.test/y", title: "LibVisitedPage", at };
            if db.record_visit(&v, false).is_err() || db.record_visit(&w, false).is_err() {
                return fail("couldn't record the history-only visits");
            }
            crate::features::library::open(Some(History));
            pass("recorded and reloaded")
        }),
        step("library", "opening History contacts no site", 100, || {
            let shown = window_texts().join(" | ").contains("HistoryOnlySite");
            let looked = b().favicons().was_looked_up(&url::Url::parse("https://history-only.test/x").unwrap());
            expect(
                shown && !looked,
                "the history-only row is listed and its site was not looked up",
                format!("row shown={shown}, site looked up={looked}"),
            )
        }),
        step("library", "History shows visited pages", 2500, || {
            shot("library-history");
            let t = window_texts().join(" | ");
            let result = expect(
                t.contains("LibVisitedPage"),
                "visited page titles listed",
                format!("history text: {}", t.chars().take(300).collect::<String>()),
            );
            // A real page for the Archive step to start its own download from (Downloads below
            // lists it, so the check needs no earlier section).
            if !crate::features::downloads::store_io::items().iter().any(|i| i.name.starts_with("qa-download")) {
                let dir = cx().data_dir.join("qa-downloads");
                let _ = std::fs::create_dir_all(&dir);
                crate::features::settings_ui::set(&cx(), "downloads.folder", serde_json::Value::String(dir.to_string_lossy().into_owned()));
                open("/p?t=DLlib", "DLlib");
            }
            result
        }),
        step("library", "Archive section", 100, || {
            if !crate::features::downloads::store_io::items().iter().any(|i| i.name.starts_with("qa-download"))
                && let Some(p) = b().shown_page()
            {
                p.download_url(&url("/dl"));
            }
            crate::features::library::select(Archive);
            pass("selected")
        }),
        step("library", "Archive lists the closed tab", 2500, || {
            shot("library-archive");
            let t = window_texts().join(" | ");
            expect(
                t.contains("ArchMe"),
                "closed tab appears in the archive",
                format!("archive text: {}", t.chars().take(300).collect::<String>()),
            )
        }),
        step("library", "Downloads section", 100, || {
            crate::features::library::select(Downloads);
            pass("selected")
        }),
        step(
            "library",
            "Downloads lists the file we downloaded",
            4500,
            || {
                shot("library-downloads");
                let t = window_texts().join(" | ");
                expect(
                    t.contains("qa-download") && t.contains("Done") && t.contains("bytes"),
                    "download listed with its name, state and size",
                    format!(
                        "downloads text around the file: {}; start: {}",
                        t.find("qa-download")
                            .map(|i| t[i.saturating_sub(40)..].chars().take(200).collect::<String>())
                            .unwrap_or_else(|| "(file not listed)".into()),
                        t.chars().take(200).collect::<String>()
                    ),
                )
            },
        ),
        step("library", "Media section", 100, || {
            crate::features::library::select(Media);
            pass("selected")
        }),
        step("stand-ins", "page and sidebar stand-ins, dark and light", 300, || {
            let dir = with(|r| r.dir.clone());
            crate::features::pager::write_stand_in_samples(&dir);
            let made: Vec<String> = ["page-dark", "page-light", "sidebar-dark", "sidebar-light"]
                .iter()
                .filter(|n| dir.join(format!("standin-{n}.png")).exists())
                .map(|n| n.to_string())
                .collect();
            expect(
                made.len() == 4,
                format!("wrote {made:?}"),
                format!("only wrote {made:?}"),
            )
        }),
        step("library", "Media filter with nothing of that type", 100, || {
            // Audio: the fixture history holds a video page and no audio.
            crate::features::library::select_media_filter(3);
            pass("filter set to Audio")
        }),
        step("library", "Media empty state picture", 800, || {
            shot("library-media-empty");
            crate::features::library::select_media_filter(0);
            pass("picture taken")
        }),
        step("library", "Media section picture", 1200, || {
            shot("library-media");
            pass(format!(
                "texts: {}",
                window_texts()
                    .join(" | ")
                    .chars()
                    .take(200)
                    .collect::<String>()
            ))
        }),
        step("library", "Boosts section", 100, || {
            crate::features::library::select(Boosts);
            pass("selected")
        }),
        step("library", "Boosts section picture", 1200, || {
            shot("library-boosts");
            pass(format!(
                "texts: {}",
                window_texts()
                    .join(" | ")
                    .chars()
                    .take(200)
                    .collect::<String>()
            ))
        }),
        step("library", "Site rules section", 100, || {
            // Its own rule, when the site rules section has not run before this one.
            let dir = cx().data_dir.clone();
            let mut t = crate::features::boosts::routing::load(&dir);
            if !format!("{:?}", t.rules).contains("example.org")
                && crate::features::boosts::routing::add_rule(&mut t, onyx_tweaks::MatchKind::Domain, "example.org", id1()).is_some()
            {
                let _ = crate::features::boosts::routing::save(&dir, &t);
            }
            crate::features::library::select(SiteRules);
            pass("selected")
        }),
        step("library", "Site rules lists our rule", 2500, || {
            shot("library-site-rules");
            let t = window_texts().join(" | ");
            crate::features::library::close();
            expect(
                t.contains("example.org"),
                "rule listed",
                format!(
                    "site rules text: {}",
                    t.chars().take(300).collect::<String>()
                ),
            )
        }),
    ]
}

pub fn extras() -> Vec<Step> {
    vec![
        step(
            "settings",
            "every shown setting key is read by some code (list written to applied-keys.txt)",
            0,
            || {
                let keys: Vec<&str> = cx()
                    .settings
                    .borrow()
                    .entries()
                    .iter()
                    .filter(|e| e.info.applied)
                    .map(|e| e.key)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .collect();
                let path = with(|r| r.dir.join("applied-keys.txt"));
                let _ = std::fs::write(&path, keys.join("\n"));
                pass(format!("{} keys listed", keys.len()))
            },
        ),
        // Its own page, so the page-text row does not depend on what earlier checks visited.
        step("command bar", "open a page whose text the bar can find", 100, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            open("/p?t=BarText", "Bar text");
            pass("opened /p?t=BarText")
        }),
        step(
            "command bar",
            "bar opens with typed text and shows results",
            // The page loads, then its text is indexed after a short settle (PAGE_TEXT_DELAY).
            4500,
            || {
                crate::features::command_bar::test_open_with("zebra");
                pass("opened with 'zebra'")
            },
        ),
        step(
            "command bar",
            "history by page text appears in the bar",
            1500,
            || {
                shot("command-bar-text");
                let panel = ui::windows()
                    .into_iter()
                    .find(|w| (w.frame().size.width - 620.0).abs() < 2.0);
                let Some(p) = panel else {
                    return fail("no bar panel");
                };
                let t = p.contentView().map(|v| texts(&v)).unwrap_or_default();
                expect(
                    t.iter().any(|x| {
                        x.contains("zebracrossingBarText") || x.contains("Bar text")
                    }),
                    format!("bar rows: {t:?}"),
                    format!("page-text match for 'zebra' not shown; bar texts {t:?}"),
                )
            },
        ),
        step(
            "command bar",
            "open tab switching: typing a tab title lists it",
            100,
            || {
                crate::features::command_bar::test_open_with("SA");
                pass("opened with 'SA'")
            },
        ),
        step("command bar", "open tab row shown", 1200, || {
            shot("command-bar-tabs");
            let panel = ui::windows()
                .into_iter()
                .find(|w| (w.frame().size.width - 620.0).abs() < 2.0);
            let t = panel
                .and_then(|p| p.contentView().map(|v| texts(&v)))
                .unwrap_or_default();
            expect(
                t.iter().any(|x| x.contains("SA")),
                format!("bar rows: {t:?}"),
                format!("bar texts {t:?}"),
            )
        }),
        step("command bar", "site search: yt then Tab hint", 100, || {
            crate::features::command_bar::test_open_with("yt");
            pass("opened with 'yt'")
        }),
        step("command bar", "site search hint shown", 1000, || {
            shot("command-bar-yt");
            let panel = ui::windows()
                .into_iter()
                .find(|w| (w.frame().size.width - 620.0).abs() < 2.0);
            let t = panel
                .and_then(|p| p.contentView().map(|v| texts(&v)))
                .unwrap_or_default();
            if let Some(p) = ui::windows()
                .into_iter()
                .find(|w| (w.frame().size.width - 620.0).abs() < 2.0)
            {
                p.orderOut(None);
            }
            expect(
                t.iter().any(|x| x.to_lowercase().contains("youtube")),
                format!("bar texts {t:?}"),
                format!(
                    "typing yt shows the generic hint 'Search a site' and Google suggestions instead of naming YouTube: {t:?}"
                ),
            )
        }),
        step("command bar", "Ctrl+Tab card shows tabs", 100, || {
            let ok = crate::features::command_bar::test_card();
            pass(format!("card requested: {ok}"))
        }),
        step("command bar", "Ctrl+Tab card picture", 1200, || {
            shot("ctrl-tab-card");
            let wins: Vec<(String, f64)> = ui::windows()
                .iter()
                .map(|w| (w.title().to_string(), w.frame().size.width))
                .collect();
            pass(format!("windows {wins:?}"))
        }),
        step(
            "shortcuts",
            "Option+2 switches to the second space (key event handler)",
            100,
            || {
                use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
                switch_to(id1());
                let c = cx();
                let ev = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                NSEventType::KeyDown,
                objc2_foundation::NSPoint::ZERO,
                NSEventModifierFlags::Option,
                0.0,
                b().window.windowNumber(),
                None,
                &objc2_foundation::NSString::from_str("™"),
                &objc2_foundation::NSString::from_str("2"),
                false,
                19,
            );
                let Some(ev) = ev else {
                    return fail("could not build the event");
                };
                let handled = crate::features::FEATURES
                    .iter()
                    .any(|f| f.on_event(&c, &ev));
                let now = space();
                expect(
                    handled && now != id1(),
                    format!("handled; now in space {now}"),
                    format!("handled={handled}; still in the first space"),
                )
            },
        ),
        step(
            "import",
            "import flow reads a fixture Chrome profile",
            100,
            || {
                let flow = crate::features::import_tour::import::flow(&cx());
                let cards = flow.cards();
                let ids: Vec<String> = cards.iter().map(|c| c.id.clone()).collect();
                if !ids.iter().any(|i| i == "chrome") {
                    return fail(format!("fixture Chrome not detected; cards {ids:?}"));
                }
                let spaces0 = {
                    let c = ctl();
                    let n = c.borrow().tree().ordered_spaces().len();
                    n
                };
                set_id("import_spaces0", Uuid::from_u128(spaces0 as u128));
                let sink: Rc<dyn Fn(onyx_onboarding::msg::Outbound)> = Rc::new(|_| {});
                flow.start(
                    vec![onyx_onboarding::sources::Source::Browser(
                        onyx_importers::BrowserKind::Chrome,
                    )],
                    sink,
                );
                pass(format!("started; cards {ids:?}"))
            },
        ),
        step(
            "import",
            "imported bookmarks became a folder; no secrets copied",
            4000,
            || {
                let c = ctl();
                let found = c
                    .borrow()
                    .tree()
                    .items
                    .iter()
                    .filter(|i| i.is_folder() && i.deleted_at.is_none())
                    .map(|i| i.display_title().to_string())
                    .collect::<Vec<_>>();
                let has = found.iter().any(|t| {
                    t.contains("Bookmarks") || t.contains("Reading") || t.contains("Chrome")
                });
                // Passwords and cookies must never be copied anywhere under the data dir.
                let dir = cx().data_dir.clone();
                let mut leaked = false;
                fn scan(p: &std::path::Path, leaked: &mut bool) {
                    if let Ok(rd) = std::fs::read_dir(p) {
                        for e in rd.flatten() {
                            let path = e.path();
                            if path.is_dir() {
                                scan(&path, leaked);
                            } else if std::fs::read(&path)
                                .is_ok_and(|b| b.windows(6).any(|w| w == b"SECRET"))
                            {
                                *leaked = true;
                            }
                        }
                    }
                }
                scan(&dir, &mut leaked);
                expect(
                    has && !leaked,
                    format!("folders {found:?}; no secret strings in the data dir"),
                    format!("folders {found:?}; secret strings leaked={leaked}"),
                )
            },
        ),
        step(
            "import",
            "profile lists are made off the main thread",
            600,
            || {
                let flow = crate::features::import_tour::import::flow(&cx());
                flow.load_cards(Box::new(|_| {}));
                // Nothing is cached until the worker answers.
                expect(
                    flow.profiles(onyx_importers::BrowserKind::Chrome).is_empty(),
                    "listing started on a worker",
                    "the list was already there: it was made on the main thread",
                )
            },
        ),
        step(
            "import",
            "the import sheet offers each profile by name with the last used ticked",
            100,
            || {
                use crate::features::import_tour::import::sheet;
                let mtm = objc2::MainThreadMarker::new().expect("main thread");
                let flow = crate::features::import_tour::import::flow(&cx());
                // As on a Mac that has not imported yet (the earlier step did).
                let mut cards = flow.cards();
                cards.iter_mut().for_each(|c| c.already_imported = false);
                let rows = sheet::rows(&cards);
                let titles: Vec<(String, bool)> =
                    rows.iter().map(|r| (r.title.clone(), r.ticked)).collect();
                let (alert, _) = sheet::build_sheet(mtm, &rows);
                // An alert draws nothing until it is shown, so its checkbox list is pictured alone.
                if let Some(v) = alert.accessoryView() {
                    shot_view("import-sheet", &v);
                }
                let ok = titles.iter().any(|(t, on)| t == "Chrome: Work" && *on)
                    && titles.iter().any(|(t, on)| t == "Chrome: Personal" && !*on);
                expect(ok, format!("rows {titles:?}"), format!("rows {titles:?}"))
            },
        ),
        step(
            "import",
            "the summary says what came over and what was left out",
            100,
            || {
                use crate::features::import_tour::import::sheet;
                use onyx_onboarding::{service, sources::Source};
                let mtm = objc2::MainThreadMarker::new().expect("main thread");
                let home = std::path::PathBuf::from(std::env::var_os("ONYX_IMPORT_HOME").unwrap_or_default());
                let env = onyx_importers::Env::new(&home, vec![]);
                let p = service::read_selected(
                    &env,
                    &home,
                    &[
                        Source::Browser(onyx_importers::BrowserKind::Chrome),
                        Source::Browser(onyx_importers::BrowserKind::Firefox),
                    ],
                    0,
                    &|_| {},
                );
                let v = crate::features::import_tour::import::done_view(&p, Some(&service::ApplyReport::default()));
                let alert = sheet::build_summary(mtm, &v.title, &v.lines);
                let label = objc2_app_kit::NSTextField::wrappingLabelWithString(
                    &objc2_foundation::NSString::from_str(&format!("{}\n\n{}", v.title, alert.informativeText())),
                    mtm,
                );
                label.setPreferredMaxLayoutWidth(320.0);
                label.setFrameSize(label.fittingSize());
                shot_view("import-summary", &label);
                let text = v.lines.join(" | ");
                expect(
                    text.contains("Chrome (Personal, Work)") && text.contains("Firefox: nothing was found"),
                    text.clone(),
                    text,
                )
            },
        ),
    ]
}

/// The newest toast text in any browser window (the action runs in the front one).
fn toast_text() -> String {
    crate::features::window::windows()
        .iter()
        .map(|b| b.toast.stringValue().to_string())
        .find(|t| !t.is_empty())
        .unwrap_or_default()
}
