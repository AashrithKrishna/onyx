//! Look it up: a clean written answer page for a query, from the command bar ("Look it up:
//! <query>") or the page's selection menu. Plan:
//! `docs/superpowers/plans/2026-12-05-onyx-lookup-translate-dev.md`.
//!
//! The answer is one streaming, tool-less request to the AI feature's provider (the same key,
//! provider and model). The page is a `LocalPage` on `onyx://lookup/`, shown inside a tab whose
//! URL is `onyx://lookup/<id>` through the `page_content` hook. With no key, a friendly page
//! says how to add one and nothing is sent.

mod model;

pub(crate) use model::{Readiness, readiness};

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::sync::Arc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2_app_kit::NSView;
use onyx_ai::{CancelToken, Client, Delta, Error, KeyStore, Message, UreqTransport};
use onyx_browser::Event;
use onyx_core::model::SidebarSection;
use onyx_engine_webkit::extra_menu::{self, MenuChoice};
use onyx_engine_webkit::local_page::LocalPage;
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::ai::{self, keychain, provider::provider_name};
use crate::features::window::{
    Browser, WindowKind, find, for_context, owner_of_view,
};
use crate::features::Feature;
use model::Body;

pub struct Lookup;

pub static FEATURE: Lookup = Lookup;

const PREFIX: &str = "lookup.query:";
const HOST: &str = "lookup";

struct Answer {
    page: LocalPage,
    root: PathBuf,
    query: String,
    note: String,
    text: String,
    cancel: CancelToken,
}

thread_local! {
    static ANSWERS: RefCell<HashMap<Uuid, Answer>> = RefCell::new(HashMap::new());
    /// Which answer each tab showed, so a closed tab's answer can go.
    static TABS: RefCell<HashMap<Uuid, Uuid>> = RefCell::new(HashMap::new());
}

/// Written once per run; removed on quit.
fn temp_root() -> PathBuf {
    std::env::temp_dir().join(format!("{TEMP_PREFIX}{}", std::process::id()))
}

const TEMP_PREFIX: &str = "onyx-lookup-";

/// Removes `onyx-lookup-<pid>` folders under `dir` left by a run that no longer exists (a crash
/// skips `on_quit`). Only folders of that exact name shape, never this run's, never links.
fn sweep_stale(dir: &Path, alive: impl Fn(u32) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix(TEMP_PREFIX))
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir && pid != std::process::id() && !alive(pid) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// After the first frame, once per run (`install` runs for every window).
fn schedule_sweep() {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Ok(when) = dispatch2::DispatchTime::try_from(Duration::from_secs(5)) {
        let _ = DispatchQueue::main().after(when, || {
            std::thread::spawn(|| sweep_stale(&std::env::temp_dir(), pid_alive));
        });
    }
}

fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return true };
    // SAFETY: signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    // EPERM: it exists but belongs to someone else.
    found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn write_files(a: &Answer, body: &str) {
    let html = model::page_html(
        &a.query,
        body,
        &crate::features::window::typed_search_url(&a.query)
            .map(|u| u.to_string())
            .unwrap_or_default(),
        &a.note,
    );
    let ok = std::fs::create_dir_all(&a.root).is_ok()
        && std::fs::write(a.root.join("index.html"), html).is_ok()
        && std::fs::write(a.root.join("lookup.css"), model::CSS_FILE).is_ok()
        && std::fs::write(a.root.join("lookup.js"), model::JS_FILE).is_ok();
    if !ok {
        eprintln!("onyx: couldn't write the Look it up page");
    }
}

fn tab_title(query: &str) -> String {
    let q: String = query.chars().take(60).collect();
    format!("Look it up: {q}")
}

/// Makes the answer's page and registers it under `id`. The body is baked into the page, so a
/// page that loads after the request finished still shows it.
fn make_answer(
    cx: &AppContext,
    window: u64,
    id: Uuid,
    query: &str,
    note: String,
    body: &Body,
) {
    let answer = Answer {
        page: LocalPage::new(
            cx.mtm,
            temp_root().join(id.to_string()),
            HOST,
            Box::new(move |msg| {
                // The page posts only the link a person clicked; check it again here.
                if let (Some(u), Some(b)) = (model::safe_link(msg), find(window)) {
                    b.open_tab(u);
                }
            }),
        ),
        root: temp_root().join(id.to_string()),
        query: query.to_string(),
        note,
        text: String::new(),
        cancel: CancelToken::new(),
    };
    write_files(&answer, &model::body_html(body));
    answer.page.load("/");
    ANSWERS.with(|a| a.borrow_mut().insert(id, answer));
}

fn start(cx: &AppContext, query: &str) {
    let Some(b) = for_context(cx) else { return };
    // The answer is written under the temp folder and asked of the AI provider: neither
    // belongs in a private window.
    if matches!(b.kind, WindowKind::Private(_)) {
        return b.toast(model::PRIVATE_NOTE);
    }
    let id = Uuid::new_v4();
    let prefs = ai::prefs(cx);
    let provider = provider_name(prefs.kind);
    let cfg = prefs.config();
    let has_key = keychain::Keys.get(prefs.kind).is_some();
    let ready = model::readiness(prefs.kind.requires_key(), has_key, cfg.is_some());
    let who = cfg.as_ref().map(|c| format!("{provider}, {}", c.model));
    let (body, note) = match ready {
        Readiness::Ready => (Body::Writing(""), model::note(&who.unwrap_or_default())),
        Readiness::NeedsKey => (Body::NeedsKey { provider }, String::new()),
        Readiness::NeedsModel => (Body::NeedsModel { provider }, String::new()),
    };
    make_answer(cx, b.id, id, query, note, &body);
    open_tab(&b, id, query);
    let (Readiness::Ready, Some(cfg)) = (ready, cfg) else {
        return;
    };
    let cancel = ANSWERS.with(|a| a.borrow().get(&id).map(|x| x.cancel.clone()));
    let Some(cancel) = cancel else { return };
    let messages = vec![
        Message::system(model::SYSTEM),
        Message::user(model::user_prompt(query)),
    ];
    std::thread::spawn(move || {
        let client = Client::new(Arc::new(UreqTransport::new()), Arc::new(keychain::Keys));
        let result = client.chat(&cfg, &messages, &[], &cancel, |d| {
            if let Delta::Text(t) = d {
                DispatchQueue::main().exec_async(move || on_text(id, &t));
            }
        });
        let result = result.map(|m| m.content);
        DispatchQueue::main().exec_async(move || on_done(id, result));
    });
}

fn open_tab(b: &Browser, id: Uuid, query: &str) {
    let Ok(url) = Url::parse(&format!("onyx://{HOST}/{id}")) else {
        return;
    };
    let result = b
        .controller
        .borrow_mut()
        .new_tab(url, &tab_title(query), SidebarSection::Tabs);
    if let Err(e) = result {
        eprintln!("onyx: couldn't open a tab: {e}");
    }
}

fn on_text(id: Uuid, text: &str) {
    ANSWERS.with(|a| {
        if let Some(a) = a.borrow_mut().get_mut(&id) {
            a.text.push_str(text);
            let html = model::body_html(&Body::Writing(&a.text));
            a.page.post(&model::set_answer_js(&html));
        }
    });
}

fn on_done(id: Uuid, result: Result<String, Error>) {
    ANSWERS.with(|a| {
        let mut a = a.borrow_mut();
        let Some(a) = a.get_mut(&id) else { return };
        let why;
        let body = match &result {
            Ok(full) => Body::Done(full),
            Err(Error::Cancelled) => return,
            Err(Error::MissingApiKey) => Body::NeedsKey { provider: "your provider" },
            Err(e) => {
                why = e.to_string();
                Body::Failed(&why)
            }
        };
        let html = model::body_html(&body);
        // Rewritten too, so the page shows it if it is reloaded.
        write_files(a, &html);
        a.page.post(&model::set_answer_js(&html));
    });
}

fn lookup_id(cx: &AppContext, tab: Uuid) -> Option<Uuid> {
    let c = cx.controller.try_borrow().ok()?;
    let url = c.tree().item(tab)?.url()?.clone();
    if url.scheme() != "onyx" || url.host_str() != Some(HOST) {
        return None;
    }
    Uuid::parse_str(url.path().trim_start_matches('/')).ok()
}

impl Feature for Lookup {
    fn install(&self, _cx: &AppContext) {
        schedule_sweep();
        extra_menu::add_handler(std::rc::Rc::new(|choice, view| {
            if let MenuChoice::LookUp(q) = choice
                && let Some((b, _tab)) = owner_of_view(view)
            {
                start(&b.cx, &q);
            }
        }));
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        let Some(query) = action.strip_prefix(PREFIX) else {
            return false;
        };
        start(cx, query);
        true
    }

    fn page_content(&self, cx: &AppContext, tab: Uuid) -> Option<Retained<NSView>> {
        let id = lookup_id(cx, tab)?;
        let known = ANSWERS.with(|a| a.borrow().contains_key(&id));
        if !known {
            // A tab restored from a past run: its answer was not kept.
            let b = for_context(cx)?;
            let title = {
                let c = cx.controller.borrow();
                let t = c.tree().item(tab)?.display_title().to_string();
                t.strip_prefix("Look it up: ").unwrap_or(&t).to_string()
            };
            make_answer(cx, b.id, id, &title, String::new(), &Body::Expired);
        }
        TABS.with(|t| t.borrow_mut().insert(tab, id));
        ANSWERS.with(|a| {
            let view = a.borrow().get(&id)?.page.view();
            Some(Retained::into_super(view))
        })
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        if !matches!(event, Event::TreeChanged) {
            return;
        }
        let gone: Vec<(Uuid, Uuid)> = {
            let c = cx.controller.borrow();
            TABS.with(|t| {
                t.borrow()
                    .iter()
                    .filter(|(tab, _)| c.tree().item(**tab).is_none())
                    .map(|(t, a)| (*t, *a))
                    .collect()
            })
        };
        for (tab, id) in gone {
            TABS.with(|t| t.borrow_mut().remove(&tab));
            if let Some(a) = ANSWERS.with(|a| a.borrow_mut().remove(&id)) {
                a.cancel.cancel();
                let _ = std::fs::remove_dir_all(&a.root);
                a.page.destroy();
            }
        }
    }

    fn on_quit(&self, _cx: &AppContext) {
        let _ = std::fs::remove_dir_all(temp_root());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_removes_only_dead_lookup_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let mk = |n: &str| std::fs::create_dir(tmp.path().join(n)).unwrap();
        let own = format!("{TEMP_PREFIX}{}", std::process::id());
        for n in ["onyx-lookup-111", "onyx-lookup-222", "onyx-lookup-x", "other-111", &own] {
            mk(n);
        }
        std::fs::write(tmp.path().join("onyx-lookup-333"), "a file").unwrap();
        sweep_stale(tmp.path(), |pid| pid == 222);
        let left = |n: &str| tmp.path().join(n).exists();
        assert!(!left("onyx-lookup-111"));
        assert!(left("onyx-lookup-222") && left("onyx-lookup-x") && left("other-111"));
        assert!(left(&own) && left("onyx-lookup-333"));
    }

    #[test]
    fn this_process_is_alive() {
        assert!(pid_alive(std::process::id()));
    }
}
