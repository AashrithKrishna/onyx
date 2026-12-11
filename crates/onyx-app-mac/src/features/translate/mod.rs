//! Translate page: translates the shown page's visible text in place, from the page's context
//! menu, the bar ("Translate page") or the View menu. Plan:
//! `docs/superpowers/plans/2026-12-05-onyx-lookup-translate-dev.md`.
//!
//! Apple's on-device Translation framework is not reachable from Rust and objc2 alone (on
//! macOS 15 it needs a SwiftUI `.translationTask` host, and its direct session needs macOS 26),
//! so the AI client does the work and the page says "Translated by AI". Page text leaves the
//! Mac only after the person chooses Translate, and never from a private window.

mod model;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSError, NSString};
use objc2_web_kit::{WKContentWorld, WKWebView};
use onyx_ai::{CancelToken, Client, KeyStore, Message, UreqTransport};
use onyx_engine_webkit::extra_menu::{self, MenuChoice};
use onyx_settings::{Key, Registry as Settings};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::ai::{self, keychain, provider::provider_name};
use crate::features::lookup::{Readiness, readiness};
use crate::features::window::{Browser, WindowKind, find, for_context, owner_of_view};
use crate::features::{Feature, MenuItem};

pub struct Translate;

pub static FEATURE: Translate = Translate;

const ACTION: &str = "translate-page";

/// The Mac's first preferred language as its English name ("Japanese"), "English" when that
/// cannot be told: the language pages are translated into until the person picks another.
pub fn system_language_name() -> String {
    use objc2_foundation::NSLocale;
    let preferred = NSLocale::preferredLanguages();
    let first = preferred.iter().next().map(|l| l.to_string());
    first.and_then(|id| language_name_of(&id)).unwrap_or_else(|| "English".to_owned())
}

/// The English name of the language in a locale or language identifier ("pt-BR" is "Portuguese").
pub fn language_name_of(id: &str) -> Option<String> {
    use objc2_foundation::{NSLocale, NSLocaleLanguageCode, NSString};
    let code = id.split(['-', '_']).next().filter(|c| !c.is_empty())?;
    let english = NSLocale::localeWithLocaleIdentifier(&NSString::from_str("en"));
    // SAFETY: a plain lookup on a locale, with an immutable extern key.
    let name = unsafe { english.displayNameForKey_value(NSLocaleLanguageCode, &NSString::from_str(code)) }?;
    let name = name.to_string();
    (!name.is_empty() && name != code).then_some(name)
}

static LANGUAGE: std::sync::OnceLock<Key<String>> = std::sync::OnceLock::new();

thread_local! {
    /// The newest request per tab; an older one's late results are dropped.
    static RUNS: RefCell<HashMap<Uuid, (u64, CancelToken)>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

impl Feature for Translate {
    fn register_settings(&self, settings: &mut Settings) {
        let _ = LANGUAGE.set(settings.register(
            "translate.target_language",
            system_language_name(),
            "Translate pages into",
            &["translate", "language", "translation"],
        ));
    }

    fn install(&self, _cx: &AppContext) {
        extra_menu::add_handler(std::rc::Rc::new(|choice, view| {
            if choice == MenuChoice::TranslatePage
                && let Some((b, tab)) = owner_of_view(view)
            {
                translate(&b, tab);
            }
        }));
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "View",
            title: "Translate page".into(),
            key: String::new(),
            modifiers: objc2_app_kit::NSEventModifierFlags::empty(),
            action: ACTION,
        }]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action != ACTION {
            return false;
        }
        if let Some(b) = for_context(cx) {
            match b.shown() {
                Some(tab) => translate(&b, tab),
                None => b.toast("Open a page to translate it."),
            }
        }
        true
    }
}

fn language(cx: &AppContext) -> String {
    let l = LANGUAGE.get().map(|k| cx.settings.borrow().get(k));
    l.filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "English".into())
}

/// Runs `js` in this app's own content world (the page's scripts cannot see or change it).
fn eval(view: &WKWebView, js: &str, done: Option<Box<dyn FnOnce(Option<String>)>>) {
    let mtm = MainThreadMarker::from(view);
    let done = Cell::new(done);
    let block = RcBlock::new(move |result: *mut AnyObject, _err: *mut NSError| {
        // SAFETY: WebKit passes the script's result (an NSString here) or nil.
        let text = unsafe { result.as_ref() }
            .and_then(|o| o.downcast_ref::<NSString>())
            .map(|s| s.to_string());
        if let Some(done) = done.take() {
            done(text);
        }
    });
    // SAFETY: main thread; the block is retained by WebKit until it runs.
    unsafe {
        let world = WKContentWorld::defaultClientWorld(mtm);
        view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
            &NSString::from_str(js),
            None,
            &world,
            Some(&block),
        );
    }
}

fn translate(b: &Browser, tab: Uuid) {
    // Private windows: Apple's on-device translation only, never the AI (and it is not
    // reachable yet), so nothing is sent.
    if matches!(b.kind, WindowKind::Private(_)) {
        return b.toast(model::PRIVATE_NOTE);
    }
    let Some(page) = b.pages.borrow().get(tab) else {
        return b.toast("Open a page to translate it.");
    };
    let prefs = ai::prefs(&b.cx);
    let cfg = prefs.config();
    let has_key = keychain::Keys.get(prefs.kind).is_some();
    let ready = readiness(prefs.kind.requires_key(), has_key, cfg.is_some());
    let (true, Some(cfg)) = (ready == Readiness::Ready, cfg) else {
        return b.toast(model::NEEDS_KEY_NOTE);
    };
    b.toast(&format!(
        "Translating with {}, {}.",
        provider_name(prefs.kind),
        cfg.model
    ));
    let run = NEXT.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let cancel = CancelToken::new();
    if let Some((_, old)) = RUNS.with(|r| r.borrow_mut().insert(tab, (run, cancel.clone()))) {
        old.cancel();
    }
    let (window, language) = (b.id, language(&b.cx));
    eval(
        page.web_view(),
        model::COLLECT_JS,
        Some(Box::new(move |json| {
            let Some(c) = json.as_deref().and_then(model::parse_collected) else {
                // Nothing to translate (or not an HTML page): the note never went up.
                if let Some(b) = find(window) {
                    b.toast("There\u{2019}s no text to translate on this page.");
                }
                return;
            };
            send(window, tab, run, cfg, language, c.texts, cancel);
        })),
    );
}

fn current(tab: Uuid, run: u64) -> bool {
    RUNS.with(|r| r.borrow().get(&tab).is_some_and(|(n, _)| *n == run))
}

/// Applies a script to tab `tab`'s page if this run is still the newest.
fn apply(window: u64, tab: Uuid, run: u64, js: String) {
    if !current(tab, run) {
        return;
    }
    let Some(page) = find(window).and_then(|b| b.pages.borrow().get(tab)) else {
        return;
    };
    eval(page.web_view(), &js, None);
}

fn send(
    window: u64,
    tab: Uuid,
    run: u64,
    cfg: onyx_ai::ProviderConfig,
    language: String,
    texts: Vec<String>,
    cancel: CancelToken,
) {
    std::thread::spawn(move || {
        let client = Client::new(Arc::new(UreqTransport::new()), Arc::new(keychain::Keys));
        let mut failed = false;
        for range in model::batches(&texts, model::BATCH_CHARS) {
            let batch = &texts[range.clone()];
            let messages = [
                Message::system(model::system_prompt(&language)),
                Message::user(model::user_prompt(batch)),
            ];
            let reply = client.chat(&cfg, &messages, &[], &cancel, |_| {});
            match reply.ok().and_then(|m| model::parse_reply(&m.content, batch.len())) {
                Some(translated) => {
                    let js = model::apply_js(range.start, &translated);
                    DispatchQueue::main().exec_async(move || apply(window, tab, run, js));
                }
                None if cancel.is_cancelled() => return,
                None => failed = true,
            }
        }
        let js = model::done_js(failed);
        DispatchQueue::main().exec_async(move || apply(window, tab, run, js));
    });
}

#[cfg(test)]
mod language_tests {
    #[test]
    fn a_language_id_gives_its_english_name() {
        assert_eq!(super::language_name_of("ja-JP").as_deref(), Some("Japanese"));
        assert_eq!(super::language_name_of("pt_BR").as_deref(), Some("Portuguese"));
        assert_eq!(super::language_name_of("en").as_deref(), Some("English"));
        assert_eq!(super::language_name_of(""), None);
        assert!(!super::system_language_name().is_empty());
    }
}
