//! Lighter pages: embeds wait for a click and Gmail's Chat and Meet are not loaded. Each check also records the WebContent footprint it measured.

use serde_json::json;

use super::steps::{b, ctl, eval, got, open};
use super::*;

fn set(key: &str, v: serde_json::Value) {
    if let Some(cx) = crate::context::context() {
        crate::features::settings_ui::set(&cx, key, v);
    }
}

/// The shown page's WebContent footprint in MB, and its pid.
fn footprint() -> (f64, i32) {
    let pid = b().shown_page().and_then(|p| p.web_process_id()).unwrap_or(0);
    let mb = onyx_engine_webkit::memory::footprint(pid).map_or(0.0, |b| b as f64 / 1_048_576.0);
    (mb, pid)
}

fn measure(label: &'static str) -> Outcome {
    let (mb, pid) = footprint();
    eprintln!("self-test: lighter {label}: {mb:.0} MB (pid {pid})");
    with(|r| r.strs.insert(label, format!("{mb:.1}")));
    pass(format!("{label}: {mb:.0} MB WebContent (pid {pid})"))
}

fn close_shown() {
    let c = ctl();
    let id = c.borrow().selected();
    if let Some(id) = id {
        let _ = c.borrow_mut().close(id);
    }
}

fn embeds_path() -> String {
    format!("/embeds?p={}", with(|r| r.port2))
}

const COUNTS: &str = "JSON.stringify([document.querySelectorAll('iframe[src]').length,document.querySelectorAll('[data-onyx-facade]').length,!!window.__chatLoaded])";

fn counts(key: &'static str, want: &str, what: &str) -> Outcome {
    let r = got(key);
    if r != want {
        eval(key, COUNTS);
    }
    expect(r == want, format!("{what}: {r}"), format!("{what}: {r}, wanted {want}"))
}

fn open_embeds(always: &[&str], facades: bool) {
    set("tweaks.embeds.always_sites", json!(always));
    set("tweaks.embeds.facades", json!(facades));
    clear_hits();
    close_shown();
    open(&embeds_path(), "Embeds");
}

fn steps_embeds() -> Vec<Step> {
    vec![
        step("lighter pages", "an article with five videos and a chat snippet opens", 3500, || {
            open_embeds(&[], true);
            pass("opened")
        }),
        step("lighter pages", "the frames and the chat widget wait behind placeholders", 500, || {
            eval("lp c1", COUNTS);
            pass("asked")
        }),
        step("lighter pages", "no frame and no widget was requested", 600, || {
            let c = counts("lp c1", "[0,6,false]", "frames, placeholders, chat");
            if !matches!(c, Outcome::Pass(_)) {
                return c;
            }
            let n = hits_for("/embed/").len() + hits_for("/chat-widget.js").len();
            if n != 0 {
                return fail(format!("{n} requests went out"));
            }
            shot("lighter-facades");
            measure("embeds with placeholders")
        })
        .retry(6),
        step("lighter pages", "clicking a video placeholder loads that one video only", 1500, || {
            eval("lp click", "document.querySelectorAll('[data-onyx-facade]')[0].shadowRoot.querySelector('button').click();'ok'");
            pass("clicked")
        }),
        step("lighter pages", "one frame is now live", 300, || {
            eval("lp c2", COUNTS);
            pass("asked")
        }),
        step("lighter pages", "only the clicked video was requested", 300, || {
            let c = counts("lp c2", "[1,5,false]", "frames, placeholders, chat");
            if !matches!(c, Outcome::Pass(_)) {
                return c;
            }
            let n = hits_for("/embed/").len();
            expect(n == 1, "one frame request", format!("{n} frame requests"))
        })
        .retry(6),
        step("lighter pages", "clicking the chat button loads the widget", 1500, || {
            eval("lp chat", "const all=document.querySelectorAll('[data-onyx-facade]');all[all.length-1].shadowRoot.querySelector('button').click();'ok'");
            pass("clicked")
        }),
        step("lighter pages", "the chat widget ran", 300, || {
            eval("lp c3", COUNTS);
            pass("asked")
        }),
        step("lighter pages", "the chat script was requested and its button is gone", 300, || {
            let c = counts("lp c3", "[1,4,true]", "frames, placeholders, chat");
            if !matches!(c, Outcome::Pass(_)) {
                return c;
            }
            expect(hits_for("/chat-widget.js").len() == 1, "chat requested once", "chat not requested once")
        })
        .retry(6),
        step("lighter pages", "with the site's switch on, everything loads at once", 3500, || {
            open_embeds(&["127.0.0.1"], true);
            pass("opened")
        }),
        step("lighter pages", "asked: always-load site", 500, || {
            eval("lp c4", COUNTS);
            pass("asked")
        }),
        step("lighter pages", "an always-load site shows the real frames and widget", 600, || {
            let c = counts("lp c4", "[5,0,true]", "frames, placeholders, chat");
            if !matches!(c, Outcome::Pass(_)) {
                return c;
            }
            let n = hits_for("/embed/").len();
            if n != 5 {
                return fail(format!("{n} frame requests"));
            }
            measure("embeds loaded")
        })
        .retry(6),
        step("lighter pages", "the provider's own site is left alone", 3500, || {
            set("tweaks.embeds.always_sites", json!([]));
            set("tweaks.embeds.facades", json!(true));
            clear_hits();
            close_shown();
            // `localhost` stands in for a provider's own site while testing.
            let port = with(|r| r.port);
            let url = url::Url::parse(&format!("http://localhost:{port}{}", embeds_path())).expect("url");
            ctl().borrow_mut().new_tab(url, "Own site", onyx_core::model::SidebarSection::Tabs).expect("tab");
            pass("opened")
        }),
        step("lighter pages", "asked: provider site", 500, || {
            eval("lp c5", COUNTS);
            pass("asked")
        }),
        step("lighter pages", "a provider's own page keeps its real frames and chat", 300, || {
            counts("lp c5", "[5,0,true]", "frames, placeholders, chat")
        })
        .retry(6),
        step("lighter pages", "with the switch off nothing is held back", 3500, || {
            open_embeds(&[], false);
            pass("opened")
        }),
        step("lighter pages", "asked: switch off", 500, || {
            eval("lp c6", COUNTS);
            pass("asked")
        }),
        step("lighter pages", "the switch off leaves frames and chat alone", 300, || {
            let r = counts("lp c6", "[5,0,true]", "frames, placeholders, chat");
            set("tweaks.embeds.facades", json!(true));
            r
        })
        .retry(6),
    ]
}

fn compute_ids(url: &str) -> Vec<String> {
    let Some(cx) = crate::context::context() else { return vec![] };
    let s = crate::features::boosts::keys().read(&cx.settings.borrow());
    let u = url::Url::parse(url).expect("url");
    onyx_tweaks::tweaks_for(&u, &s, false).injections.into_iter().map(|i| i.id).collect()
}

fn steps_toggles() -> Vec<Step> {
    vec![
        step("lighter pages", "YouTube keeps its hover previews and the untested Gmail tweak is off by default", 100, || {
            let g = compute_ids("https://mail.google.com/mail/u/0/");
            let y = compute_ids("https://www.youtube.com/watch?v=abcdefghijk");
            let ok = !g.contains(&"gmail-lighter".to_string()) && !y.contains(&"youtube-tweaks".to_string());
            expect(ok, format!("gmail {g:?}, youtube {y:?}"), format!("gmail {g:?}, youtube {y:?}"))
        }),
        step("lighter pages", "the Gmail switch adds and removes its script", 100, || {
            set("tweaks.gmail.hide_chat_meet", json!(true));
            let on = compute_ids("https://mail.google.com/mail/u/0/");
            set("tweaks.gmail.hide_chat_meet", json!(false));
            let g = compute_ids("https://mail.google.com/mail/u/0/");
            expect(on.contains(&"gmail-lighter".to_string()) && !g.contains(&"gmail-lighter".to_string()), "added, then gone", format!("on {on:?}, off {g:?}"))
        }),
        step("lighter pages", "the Gmail script is only for Gmail", 100, || {
            let o = compute_ids("https://docs.google.com/");
            expect(!o.contains(&"gmail-lighter".to_string()), "not on Docs", format!("{o:?}"))
        }),
        step("lighter pages", "YouTube's hover preview and autoplay switches change the injection", 100, || {
            let Some(cx) = crate::context::context() else { return fail("no context") };
            let src = |cx: &crate::context::AppContext| {
                let s = crate::features::boosts::keys().read(&cx.settings.borrow());
                let u = url::Url::parse("https://www.youtube.com/").expect("url");
                onyx_tweaks::tweaks_for(&u, &s, false)
                    .injections
                    .into_iter()
                    .find(|i| i.id == "youtube-tweaks")
                    .map(|i| i.source)
            };
            set("tweaks.youtube.no_hover_preview", json!(true));
            set("tweaks.youtube.no_autoplay_next", json!(true));
            let on = src(&cx).unwrap_or_default();
            set("tweaks.youtube.no_hover_preview", json!(false));
            set("tweaks.youtube.no_autoplay_next", json!(false));
            let off = src(&cx);
            set("tweaks.youtube.no_autoplay_next", json!(false));
            let ok = on.contains("\"noHoverPreview\":true") && on.contains("\"noAutoplayNext\":true") && off.is_none();
            expect(ok, "on: both set; off: no script", format!("on has both: {}, off: {off:?}", on.contains("\"noAutoplayNext\":true")))
        }),
    ]
}

/// Frames a Gmail-like page adds (`addChat`) with and without the Gmail script.
fn steps_gmail() -> Vec<Step> {
    let script = || {
        let s = onyx_tweaks::lighter::LighterSettings {
            gmail_hide_chat_meet: true,
            embed_test_mode: true,
            ..Default::default()
        };
        onyx_tweaks::lighter::gmail_script("mail.google.com", &s).expect("gmail script")
    };
    vec![
        step("lighter pages", "a Gmail-like page adds its chat frames", 3000, || {
            clear_hits();
            close_shown();
            open("/gmail", "Mail");
            pass("opened")
        }),
        step("lighter pages", "load the chat frames", 3500, || {
            eval("lp g1", "addChat();'ok'");
            pass("sent")
        }),
        step("lighter pages", "Gmail page footprint with chat frames", 300, || measure("gmail page, chat frames loaded")),
        step("lighter pages", "the same page with the Gmail script", 3000, || {
            clear_hits();
            close_shown();
            open("/gmail", "Mail");
            pass("opened")
        }),
        step("lighter pages", "run the Gmail script, then load the chat frames", 3500, move || {
            let js = format!("{};addChat();'ok'", script());
            eval("lp g2", &js);
            pass("sent")
        }),
        step("lighter pages", "the chat frames never loaded and the Meet button is hidden", 400, || {
            eval(
                "lp g3",
                "JSON.stringify([[...document.querySelectorAll('iframe')].map(f=>f.getAttribute('src')),getComputedStyle(document.getElementById('meet')).display,getComputedStyle(document.getElementById('mail')).display])",
            );
            pass("asked")
        }),
        step("lighter pages", "no chat request, Meet hidden, Inbox shown", 500, || {
            let r = got("lp g3");
            let n = hits_for("/chat-frame").len();
            let ok = r == r#"[["about:blank","about:blank"],"none","block"]"# && n == 0;
            if !ok {
                eval("lp g3", "JSON.stringify([[...document.querySelectorAll('iframe')].map(f=>f.getAttribute('src')),getComputedStyle(document.getElementById('meet')).display,getComputedStyle(document.getElementById('mail')).display])");
            }
            expect(ok, format!("{r}, {n} chat requests"), format!("{r}, {n} chat requests"))
        })
        .retry(6),
        step("lighter pages", "Gmail page footprint with the script", 300, || measure("gmail page, script on")),
    ]
}

pub fn steps() -> Vec<Step> {
    let mut v = vec![step("lighter pages", "no welcome tour in the way", 100, || {
        if crate::features::import_tour::welcome::is_showing() {
            crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
        }
        pass("clear")
    })];
    v.extend(steps_toggles());
    v.extend(steps_embeds());
    v.extend(steps_gmail());
    v.push(step("lighter pages", "clean up", 100, || {
        close_shown();
        pass("closed")
    }));
    v
}
