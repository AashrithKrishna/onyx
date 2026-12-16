//! Step 6: the floating search bar (Cmd-T), history and page-text recording, Option+digit space
//! switching and the Ctrl+Tab card. Plan: `docs/superpowers/plans/2026-12-05-onyx-step-6.md`.
//!
//! Everything plugs in through `Feature` hooks: keys arrive in `on_event`, visits in
//! `on_page_event`, tree and space changes in `on_controller_event`. The logic lives in
//! `onyx_browser::{bar, commands, recorder, switcher, tint, memory}`; this folder draws it.

mod card;
mod forget_reading;
mod glue;
mod keys;
mod login;
pub(crate) mod site_info;
pub(crate) mod url_command;
mod panel;

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::msg_send;
use objc2_app_kit::{
    NSAppearance, NSApplication, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType,
    NSPasteboard, NSPasteboardTypeString,
};
use objc2_foundation::NSString;
use onyx_browser::bar::{
    ActionResult, BarContext, BarIndex, BarMode, BarOutcome, BarSession, BarView, ResultAction,
    ResultRef, Target, row_subtitle,
};
use onyx_browser::commands::{self, CommandContext, CommandRegistry, RunOutcome};
use onyx_browser::memory::{self, HungryTab};
use onyx_browser::recorder::{HistoryService, PageRecorder, ReadLimiter};
use onyx_browser::runtime::{MemoryUse, TabRuntime};
use onyx_browser::switcher::{SwitcherOptions, SwitcherOrder, SwitcherState, switcher_items};
use onyx_browser::tint::tint_for_space;
use onyx_browser::{Controller, Event};
use onyx_core::model::Parent;
use onyx_core::shortcuts::space_index;
use onyx_core::url_input::RefusalReason;
use onyx_engine::{PageEvent, PageView};
use onyx_history::suggest::suggestions;
use onyx_history::{
    EngineList, PageMatch, Ranker, SearchEngine, SiteSearchRegistry, Source, TopRow, UreqFetch,
};
use onyx_settings::Registry as Settings;
use onyx_settings::bar_keys::{self, BarKeys};
use url::Url;
use uuid::Uuid;

use crate::context::{AppContext, context};
use crate::features::Feature;
use crate::features::window::{Browser, browser};
use card::{Card, CardTile};
use glue::*;
use panel::{Hint, Panel, Row};

/// The address field's right-click "Paste and go" item sends this action.
pub(crate) const PASTE_AND_GO: &str = "bar.paste_and_go";

/// Adds "Paste and go" (or "Paste and search") to the address field's context menu.
pub(crate) fn add_paste_and_go(menu: &objc2_app_kit::NSMenu) {
    let (Some(title), Some(b)) = (keys::paste_title(), browser()) else {
        return;
    };
    let item = menu_item(title, b.actions());
    menu.insertItem_atIndex(&item, 0);
    menu.insertItem_atIndex(&objc2_app_kit::NSMenuItem::separatorItem(b.cx.mtm), 1);
}

fn menu_item(title: &str, target: &crate::features::window::Actions) -> Retained<objc2_app_kit::NSMenuItem> {
    use objc2::{MainThreadOnly, sel};
    let mtm = target.mtm();
    // SAFETY: `featureAction:` reads the represented object back as an NSString; the browser
    // window's `Actions` outlives its menus.
    unsafe {
        let item = objc2_app_kit::NSMenuItem::initWithTitle_action_keyEquivalent(
            objc2_app_kit::NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(sel!(featureAction:)),
            &NSString::from_str(""),
        );
        item.setTarget(Some(target as &AnyObject));
        let action = NSString::from_str(PASTE_AND_GO);
        item.setRepresentedObject(Some(&action as &AnyObject));
        item
    }
}

pub struct CommandBar;

pub static FEATURE: CommandBar = CommandBar;

/// Step 4 adds private windows; until then no tab is private. Every recording call and the bar
/// pass this, so a private tab will reach no history, page text, learner or suggestion request.
/// Private windows never reach history, the page-text index or the learner.
fn is_private(b: &Browser) -> bool {
    matches!(b.kind, crate::features::window::WindowKind::Private(_))
}

/// Seconds a page settles before its text is indexed.
const PAGE_TEXT_DELAY: Duration = Duration::from_secs(2);
const SUGGESTIONS_MAX: usize = 5;

static RANKER: LazyLock<Ranker> = LazyLock::new(Ranker::default);

type SearchSets = (EngineList, SiteSearchRegistry);

thread_local! {
    /// Every engine set built so far, by the usable engines it was built from.
    static SEARCH: RefCell<HashMap<String, &'static SearchSets>> = RefCell::default();
}

/// The built-in and user search engines for the setting as it is now. The bar session borrows
/// them for `'static`, so a set is kept for good, but only one per distinct list of usable
/// engines: editing a row that isn't usable yet, or reopening the bar, builds nothing new.
fn search_sets(cx: &AppContext) -> &'static SearchSets {
    let raw = cx
        .settings
        .borrow()
        .value_json("search.custom_engines")
        .unwrap_or_default();
    let usable = onyx_history::UserEngine::parse_list(&raw);
    let key = serde_json::to_string(&usable).unwrap_or_default();
    SEARCH.with(|s| {
        *s.borrow_mut()
            .entry(key)
            .or_insert_with(|| Box::leak(Box::new(onyx_history::search_sets(&usable))))
    })
}
static COMMANDS: CommandRegistry = CommandRegistry;
static SUPPORTED: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    let mut s = supported();
    // Hidden until the Docs redesign (1.3.2).
    if !crate::features::docs::ENABLED {
        s.remove("new-doc");
    }
    s
});

thread_local! {
    static KEYS: OnceCell<BarKeys> = const { OnceCell::new() };
    /// The app's context for the bar's whole life (it lives as long as the process).
    static CX: OnceCell<&'static AppContext> = const { OnceCell::new() };
    static HISTORY: OnceCell<(&'static HistoryService, PageRecorder)> = const { OnceCell::new() };
    static TIMERS: RefCell<TextTimers> = RefCell::default();
    static READS: RefCell<ReadLimiter> = RefCell::default();
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
    static SWITCH: RefCell<Option<Switch>> = const { RefCell::new(None) };
    static CARD: OnceCell<Card> = const { OnceCell::new() };
}

fn keys<T>(f: impl FnOnce(&BarKeys) -> T) -> Option<T> {
    KEYS.with(|k| k.get().map(f))
}

/// Reads the bar's settings keys with the settings of the app context.
fn keys_get<T>(f: impl FnOnce(&BarKeys, &Settings) -> T) -> Option<T> {
    let cx = app_cx()?;
    keys(|k| f(k, &cx.settings.borrow()))
}

fn app_cx() -> Option<&'static AppContext> {
    CX.with(|c| c.get().copied())
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn after(delay: Duration, f: impl FnOnce() + Send + 'static) {
    let when = DispatchTime::try_from(delay).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, f);
}

/// Cmd-L (the "Open location" menu item) and the bar's "Edit address" command: closes the bar
/// if open and focuses the toolbar's address field. Cmd-L never opens the bar.
pub fn focus_toolbar_field() {
    if bar_open() {
        with_bar(|bar, b| bar.close(b));
    }
    if let Some(b) = browser() {
        b.focus_address();
    }
}

// MARK: - History

/// The history database, opened on first use (the runloop turn after the first frame, or the
/// first Cmd-T if that comes sooner). A database that won't open is replaced by a throwaway
/// one, so the bar still works.
fn history() -> Option<&'static HistoryService> {
    let cx = app_cx()?;
    Some(HISTORY.with(|h| {
        h.get_or_init(|| {
            let dir = cx.data_dir.join("History");
            let _ = std::fs::create_dir_all(&dir);
            let service = HistoryService::open(&dir.join("history.db"), "default")
                .or_else(|e| {
                    eprintln!("onyx: history unavailable, using a temporary one: {e}");
                    HistoryService::open_in_memory("default")
                })
                .expect("a temporary history database opens");
            // Lives for the whole run; quit only waits for its queue (`on_quit`).
            let service: &'static Rc<HistoryService> = Box::leak(Box::new(Rc::new(service)));
            let recorder = PageRecorder::new(service.clone());
            recorder.prune_if_due(unix_now());
            // A vault from before the site hints: without them every site counts as signed in.
            after(Duration::from_secs(5), || {
                let missing = crate::context::context().is_some_and(|cx| {
                    onyx_passwords::site_hints::missing(&crate::features::passwords::service::vault_path(&cx.data_dir))
                });
                if missing {
                    crate::features::passwords::service::peek(|v| v.refresh_site_hints());
                }
            });
            (&**service, recorder)
        })
        .0
    }))
}

/// The history service, opened if it isn't yet, with the local zone set for "yesterday" and
/// "last week": for features that look through what the person read (the assistant).
pub(crate) fn history_service() -> Option<&'static HistoryService> {
    let h = history()?;
    h.set_utc_offset(objc2_foundation::NSTimeZone::localTimeZone().secondsFromGMT() as i32);
    Some(h)
}

fn on_load_started(tab: Uuid) {
    TIMERS.with(|t| t.borrow_mut().cancel(tab));
}

/// Privacy > Remember what you read: page text and read passages are kept only while it is on.
pub(crate) fn remembering() -> bool {
    keys_get(|k, s| s.get(&k.remember_reading)).unwrap_or(true)
}

thread_local! {
    /// Registrable domains where a sign-in form was submitted this session (memory only).
    static SIGNED_IN: RefCell<std::collections::HashSet<String>> = RefCell::default();
}

/// A sign-in form was submitted on `origin`: Remember what you read skips that site from now on.
pub(crate) fn note_signed_in(origin: &onyx_passwords::origin::Origin) {
    SIGNED_IN.with(|s| s.borrow_mut().insert(origin.site_key()));
}

/// Deletes every read passage (self-test).
pub(crate) fn delete_read_for_test() -> usize {
    forget_reading::delete_all()
}

/// Forgets this session's sign-ins (self-test).
pub(crate) fn forget_signed_in_for_test() {
    SIGNED_IN.with(|s| s.borrow_mut().clear());
}

/// Whether the person is signed in to `url`'s site as far as Onyx can tell: a built-in signed-in
/// app, a sign-in submitted this session, or a login saved in the vault (from hashes kept beside it).
fn signed_in_to(url: &Url) -> bool {
    let Some(host) = url.host_str() else { return false };
    if onyx_privacy::signed_in::is_signed_in_app(host) {
        return true;
    }
    let Some(origin) = onyx_passwords::origin::Origin::parse(url.as_str()).ok() else { return false };
    if SIGNED_IN.with(|s| s.borrow().contains(&origin.site_key())) {
        return true;
    }
    // Hashes kept outside the vault answer even before it is first unlocked.
    // A vault whose hints do not exist yet: nothing is known, so no site is recorded.
    crate::context::context().is_some_and(|cx| {
        let vault = crate::features::passwords::service::vault_path(&cx.data_dir);
        onyx_passwords::site_hints::missing(&vault) || onyx_passwords::site_hints::has_login(&vault, &origin)
    })
}

/// Whether what is read on `url` may be kept: a public site the person is not signed in to.
fn reads_here(url: &Url) -> bool {
    url.host_str().is_some_and(onyx_history::is_public_host) && !signed_in_to(url)
}

/// Whether words kept from the page at `url` may be found: not on a site the person is signed
/// in to. (Docs and other local matches are not web pages, so they pass.)
pub(crate) fn may_show(url: &str) -> bool {
    Url::parse(url).map_or(true, |u| !matches!(u.scheme(), "http" | "https") || reads_here(&u))
}

/// Lets `tab`'s page track what is read only in a normal window with Remember what you read on,
/// on a site the person is not signed in to (the page script does nothing until told, and stops
/// its timers and observers when told no).
fn apply_reading(b: &Browser, tab: Uuid) {
    let url = b.pages.borrow().page_info(tab).and_then(|(u, _)| u);
    let on = !is_private(b) && remembering() && url.is_some_and(|u| reads_here(&u));
    let page = b.pages.borrow().get(tab);
    if let Some(page) = page {
        page.set_reading(on);
    }
}

/// Passages the user read on `tab`'s page. The page is untrusted, so the address it reports
/// must be on the tab's own origin (a page can change its path without a load, never its
/// origin). A private window or the setting turned off records nothing.
fn on_read(b: &Browser, tab: Uuid, url: &Url, passages: &[onyx_engine::ReadPassage]) {
    if history().is_none() || !READS.with(|r| r.borrow_mut().allow(tab, unix_now())) {
        return;
    }
    let private = is_private(b) || !remembering();
    let Some((Some(current), title)) = b.pages.borrow().page_info(tab) else {
        return;
    };
    if current.origin() != url.origin() || !reads_here(url) {
        return;
    }
    // The tab's title belongs to its current address; an older address gets its host instead.
    let title = if current == *url { title } else { String::new() };
    let passages: Vec<onyx_history::Passage> = passages
        .iter()
        .map(|p| onyx_history::Passage {
            text: p.text.clone(),
            heading: p.heading.clone(),
            dwell_ms: p.ms,
        })
        .collect();
    HISTORY.with(|h| {
        if let Some((_, recorder)) = h.get() {
            recorder.on_read_passages(url, &title, passages, unix_now(), private);
        }
    });
}

/// Records the selected tab's visit, then indexes its text once the page has settled.
fn on_load_finished(b: &Browser, tab: Uuid) {
    if b.controller.borrow().selected() != Some(tab) || history().is_none() {
        return;
    }
    let Some((Some(url), title)) = b.pages.borrow().page_info(tab) else {
        return;
    };
    let private = is_private(b);
    // The visit is history; the page's words are kept only while Remember what you read is on,
    // and never from a site the person is signed in to.
    let text_private = private || !remembering() || !reads_here(&url);
    let index_text = b.cx.settings.borrow().value_json("privacy.index_page_text").and_then(|v| v.as_bool()) != Some(false);
    let timer = HISTORY.with(|h| {
        let (_, recorder) = h.get()?;
        TIMERS.with(|t| {
            t.borrow_mut()
                .commit(recorder, tab, &url, &title, unix_now(), private)
        })
    });
    let Some(timer) = timer else { return };
    // `privacy.index_page_text` off: the visit is still recorded, the page's words are not.
    if !index_text {
        return;
    }
    after(PAGE_TEXT_DELAY, move || {
        if !TIMERS.with(|t| t.borrow_mut().fire(tab, timer)) {
            return;
        }
        let Some(page) = browser().and_then(|b| b.pages.borrow().get(tab)) else {
            return;
        };
        page.page_text(Box::new(move |text| {
            let Some(text) = text else { return };
            HISTORY.with(|h| {
                if let Some((_, recorder)) = h.get() {
                    recorder.on_page_text(&url, &title, text, unix_now(), text_private);
                }
            });
        }));
    });
}

// MARK: - Tab runtime

/// Step 3's sleeper and web views behind `TabRuntime`.
struct AppRuntime<'a> {
    b: &'a Browser,
    pids: Vec<(Uuid, i32)>,
}

impl<'a> AppRuntime<'a> {
    fn new(b: &'a Browser) -> Self {
        let pids = b.pages.borrow().pids();
        Self { b, pids }
    }
}

impl TabRuntime for AppRuntime<'_> {
    fn is_asleep(&self, item: Uuid) -> bool {
        self.b.pages.borrow().get(item).is_none()
    }

    fn memory(&self, item: Uuid) -> Option<MemoryUse> {
        let pid = self.pids.iter().find(|(id, _)| *id == item)?.1;
        let shared = self.pids.iter().filter(|(_, p)| *p == pid).count() - 1;
        Some(MemoryUse {
            bytes: onyx_engine_webkit::memory::footprint(pid)?,
            pid: pid as u32,
            shared_with: shared as u32,
        })
    }

    /// shortcut: refuses the shown tab and tabs playing audio or capturing, but cannot see a
    /// dirty form (`Pages` keeps that private); upgrade when page_area exposes its protection.
    fn sleep(&mut self, item: Uuid) -> bool {
        let page = self.b.pages.borrow().get(item);
        let Some(page) = page else { return false };
        let media = page.media();
        if media.audio || media.capture {
            return false;
        }
        let taken = self.b.take_for_sleep(item);
        match taken {
            Some(p) => {
                p.ns_view().removeFromSuperview();
                true
            }
            None => false,
        }
    }
}

/// A tab's title and URL as the sidebar shows them.
fn tab_info(c: &Controller, id: Uuid) -> (String, Option<Url>) {
    let live = c.device().open_pages.get(&id);
    let item = c.tree().item(id);
    let url = live.map(|p| p.url.clone()).or_else(|| item?.url().cloned());
    let title = item
        .and_then(|i| i.custom_title.clone().filter(|t| !t.is_empty()))
        .or_else(|| live.map(|p| p.title.clone()).filter(|t| !t.is_empty()))
        .or_else(|| item?.page_title().map(str::to_owned).filter(|t| !t.is_empty()))
        .or_else(|| url.as_ref()?.host_str().map(str::to_owned))
        .unwrap_or_else(|| "Untitled".into());
    (title, url)
}

// MARK: - The bar

/// A bar session. It reads settings through `&cx.settings`, borrowing per query.
struct Live {
    session: BarSession<'static>,
}

enum List {
    Results(Vec<ResultRef>),
    Actions {
        row: ResultRef,
        title: String,
        actions: Vec<ResultAction>,
    },
    Spaces {
        tab: Uuid,
        spaces: Vec<(Uuid, String)>,
    },
    Hungry(Vec<HungryTab>),
}

struct Bar {
    panel: Panel,
    live: Option<Live>,
    view: Option<BarView>,
    list: List,
    selected: usize,
    /// The text when the bar last closed, and when (unix seconds).
    last: (String, i64),
}

/// What to do once the bar's borrow is released.
enum After {
    Nothing,
    Outcome(BarOutcome),
    Copy(String),
    Beep,
    Toast(String),
}

impl Bar {
    fn open(&mut self, b: &Browser, cx: &'static AppContext) {
        let Some(history) = history() else { return };
        let now = unix_now();
        self.live = None;
        let (suggestions_on, engine, wait) = keys(|k| {
            let s = cx.settings.borrow();
            (
                s.get(&k.search_suggestions),
                s.get(&k.search_engine),
                s.get(&k.wait_to_clear_secs),
            )
        })
        .unwrap_or((true, "google".into(), 45));
        // A private window may search somewhere else; empty means the same as the others.
        let private_engine = cx.settings.borrow().get(&crate::features::privacy::web_prefs::keys().private_engine);
        let engine = if b.controller.borrow().is_private() && !private_engine.is_empty() { private_engine } else { engine };
        let (index, command_ctx, tint, space) = {
            let c = b.controller.borrow();
            let rt = AppRuntime::new(b);
            let space = c.tree().space(c.current_space());
            (
                BarIndex::build(c.tree(), c.device(), &rt),
                CommandContext::from(&c),
                space.map(tint_for_space),
                space.map(|s| s.name.clone()).unwrap_or_default(),
            )
        };
        let flag = |k: &str| {
            cx.settings.borrow().value_json(k).and_then(|v| v.as_bool()) != Some(false)
        };
        let bookmarks: Vec<(String, String)> = crate::features::library::bookmarks::with(cx, |b| {
            b.items().iter().map(|m| (m.display_title().to_owned(), m.url.to_string())).collect()
        });
        let (engines, sites) = search_sets(cx);
        let engine_id = SearchEngine::from_id(&engine)
            .map(SearchEngine::id)
            .or_else(|| {
                engines
                    .custom
                    .iter()
                    .find(|c| c.id == engine)
                    .map(|c| c.id.as_str())
            })
            .unwrap_or("google");
        let session = BarSession::open(
            BarMode::NewTab,
            index,
            BarContext {
                sources: onyx_browser::bar::Sources {
                    history: flag("bar.source_history"),
                    bookmarks: flag("bar.source_bookmarks"),
                    tabs: flag("bar.source_tabs"),
                },
                bookmarks,
                history,
                ranker: &RANKER,
                sites,
                engines,
                engine_id,
                commands: &COMMANDS,
                supported: &SUPPORTED,
                command_ctx,
                settings: &cx.settings,
                suggestions_on,
                private: is_private(b),
                now,
            },
        );
        let text = BarSession::reopen_text(&self.last.0, self.last.1, now, wait)
            .unwrap_or_else(|| session.initial().text);
        self.live = Some(Live { session });
        if let Some(tint) = tint {
            self.panel.set_tint(tint, &space);
        }
        self.panel.show(&b.window, &text, !text.is_empty());
        self.query(b, &text);
    }

    fn close(&mut self, b: &Browser) {
        OWNER.with(|o| o.set(None));
        crate::features::intent::typing_done();
        if self.live.take().is_some() {
            self.last = (self.panel.text(), unix_now());
        }
        self.view = None;
        self.panel.hide();
        b.window.makeKeyAndOrderFront(None);
        b.focus_page();
    }

    /// The synchronous pass, then the page-text and suggestion jobs for the same token.
    fn query(&mut self, b: &Browser, typed: &str) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let view = live.session.set_query(typed);
        let (token, pending) = (view.token, view.pending);
        let want = live.session.want_suggestions(typed);
        self.show_view(b, view, 0);
        let top = match &self.list {
            List::Results(refs) => refs.first().and_then(|r| self.tab_at(r)),
            _ => None,
        };
        crate::features::intent::typed(b, typed, top);
        if !pending || typed.trim().is_empty() {
            return;
        }
        if let Some(h) = history() {
            // Docs are found by title and text too (never from a private window).
            let docs_dir = (!is_private(b)).then(|| b.context().data_dir.clone());
            let docs_query = typed.to_owned();
            // Remember what you read off: what was kept stays on disk but is not offered.
            let remember = remembering();
            // "Yesterday" and "last week" are the user's local days (re-read: they may travel).
            h.set_utc_offset(objc2_foundation::NSTimeZone::localTimeZone().secondsFromGMT() as i32);
            h.search_text(
                typed.to_owned(),
                token,
                Box::new(move |token, mut matches| {
                    if !remember {
                        matches.clear();
                    }
                    if let Some(dir) = &docs_dir {
                        matches.extend(crate::features::docs::search::page_matches(dir, &docs_query));
                    }
                    DispatchQueue::main().exec_async(move || {
                        // Onyx 1.3 kept the words of pages this version would skip.
                        matches.retain(|m| may_show(&m.url));
                        on_text_matches(token, matches)
                    });
                }),
            );
        }
        if want {
            let q = typed.to_owned();
            std::thread::spawn(move || {
                let list = suggestions(&UreqFetch::default(), &q, SUGGESTIONS_MAX);
                DispatchQueue::main().exec_async(move || on_suggestions(token, list));
            });
        }
    }

    fn show_view(&mut self, b: &Browser, view: BarView, selected: usize) {
        let mut refs = Vec::new();
        if view.ranking.top.is_some() {
            refs.push(ResultRef::Top);
        }
        for (g, group) in view.ranking.groups.iter().enumerate() {
            refs.extend((0..group.results.len()).map(|i| ResultRef::Group(g, i)));
        }
        let n = refs.len();
        self.selected = selected.min(n.saturating_sub(1));
        self.list = List::Results(refs);
        self.view = Some(view);
        self.render(b);
        self.panel.announce(&match n {
            1 => "1 result".to_owned(),
            n => format!("{n} results"),
        });
    }

    fn source_at(&self, row: &ResultRef) -> Option<Source> {
        let view = self.view.as_ref()?;
        match row {
            ResultRef::Top => match &view.ranking.top {
                Some(TopRow::Tab(c)) => Some(c.source),
                _ => None,
            },
            ResultRef::Group(g, i) => Some(view.ranking.groups[*g].results[*i].candidate.source),
        }
    }

    fn tab_at(&self, row: &ResultRef) -> Option<Uuid> {
        let view = self.view.as_ref()?;
        let c = match row {
            ResultRef::Top => match &view.ranking.top {
                Some(TopRow::Tab(c)) => c,
                _ => return None,
            },
            ResultRef::Group(g, i) => &view.ranking.groups[*g].results[*i].candidate,
        };
        Uuid::parse_str(c.id.strip_prefix("tab:")?).ok()
    }

    fn render(&self, b: &Browser) {
        let typed = self.panel.text();
        let mut rows = Vec::new();
        let mut hints = Vec::new();
        let item = |symbol, icon, title: String, mark: &str, detail: String, n: usize| Row::Item {
            symbol,
            icon,
            title,
            mark: mark.to_owned(),
            detail,
            selected: n == self.selected,
            enabled: true,
        };
        let icon = |url: Option<&str>| {
            let url = Url::parse(url?).ok()?;
            b.favicons().image(&url)
        };
        match &self.list {
            List::Results(refs) => {
                let (Some(view), Some(live)) = (&self.view, &self.live) else {
                    return;
                };
                let now = unix_now();
                let mut group = None;
                for (n, r) in refs.iter().enumerate() {
                    match r {
                        ResultRef::Top => {
                            let top = view.ranking.top.as_ref().expect("top row listed");
                            let (symbol, detail, url) = match top {
                                TopRow::Tab(c) => (
                                    symbol_for(c.source),
                                    live.session.subtitle_for(&c.id).unwrap_or("").to_owned(),
                                    c.url.as_deref(),
                                ),
                                TopRow::Url(u) => ("globe", "Open address".into(), Some(u.as_str())),
                                TopRow::Autofill(_) => ("globe", "Open site".into(), None),
                                TopRow::Search(_) | TopRow::SiteSearch { .. } => {
                                    ("magnifyingglass", "Search".into(), None)
                                }
                            };
                            rows.push(item(
                                symbol,
                                icon(url),
                                top_title(top, &typed),
                                &typed,
                                detail,
                                n,
                            ));
                        }
                        ResultRef::Group(g, i) => {
                            let grp = &view.ranking.groups[*g];
                            if group != Some(*g) {
                                group = Some(*g);
                                rows.push(Row::Header(group_title(grp.kind).into()));
                            }
                            let c = &grp.results[*i].candidate;
                            let host = c
                                .url
                                .as_deref()
                                .map(|u| row_subtitle(u).host)
                                .unwrap_or_default();
                            let (title, detail) = match c.source {
                                Source::OpenTab | Source::Favourite | Source::Pinned => (
                                    c.title.clone(),
                                    live.session.subtitle_for(&c.id).unwrap_or("").to_owned(),
                                ),
                                Source::History => (
                                    if host.is_empty() {
                                        c.title.clone()
                                    } else {
                                        format!("{} \u{b7} {host}", c.title)
                                    },
                                    when(c.last_visit, now),
                                ),
                                Source::PageText => {
                                    // Page text keeps its line breaks ("Reply\nForward…"): one line here.
                                    let snippet = one_line(live.session.subtitle_for(&c.id).unwrap_or(""));
                                    let title = if snippet.is_empty() {
                                        c.title.clone()
                                    } else {
                                        format!("\u{201c}{snippet}\u{201d} in {}", c.title)
                                    };
                                    (title, "Words on page".into())
                                }
                                Source::Command => (c.title.clone(), "Command".into()),
                                Source::Setting => (c.title.clone(), "Setting".into()),
                                Source::Suggestion => (c.title.clone(), "Search suggestion".into()),
                            };
                            rows.push(item(
                                symbol_for(c.source),
                                icon(c.url.as_deref()),
                                title,
                                &typed,
                                detail,
                                n,
                            ));
                        }
                    }
                }
                let sel = refs.get(self.selected);
                let source = sel.and_then(|r| self.source_at(r));
                hints.push(Hint {
                    key: "Return",
                    label: return_label(view.ranking.top.as_ref(), source).into(),
                    left: true,
                });
                if sel.is_some_and(|r| !live.session.actions_for(r, &features()).is_empty()) {
                    hints.push(Hint {
                        key: "\u{2318}K",
                        label: "Actions".into(),
                        left: true,
                    });
                }
                if let Some(hint) = &view.tab_hint {
                    hints.push(Hint {
                        key: "Tab",
                        label: tab_label(hint),
                        left: false,
                    });
                }
            }
            List::Actions {
                title, actions, ..
            } => {
                rows.push(Row::Header(format!("Actions for {title}")));
                for (n, a) in actions.iter().enumerate() {
                    rows.push(item("chevron.right", None, action_title(*a).into(), "", String::new(), n));
                }
                hints.push(Hint {
                    key: "Return",
                    label: "Do it".into(),
                    left: true,
                });
            }
            List::Spaces { spaces, .. } => {
                rows.push(Row::Header("Move to space".into()));
                for (n, (_, name)) in spaces.iter().enumerate() {
                    rows.push(item("rectangle.stack", None, name.clone(), "", String::new(), n));
                }
                hints.push(Hint {
                    key: "Return",
                    label: "Move".into(),
                    left: true,
                });
            }
            List::Hungry(list) => {
                rows.push(Row::Header("Memory-hungry tabs".into()));
                let c = b.controller.borrow();
                for (n, t) in list.iter().enumerate() {
                    let (title, url) = tab_info(&c, t.item);
                    rows.push(item(
                        "memorychip",
                        icon(url.as_ref().map(Url::as_str)),
                        title,
                        "",
                        memory::label(t),
                        n,
                    ));
                }
                rows.push(if list.is_empty() {
                    Row::Item {
                        symbol: "moon.zzz",
                        icon: None,
                        title: "Asleep tabs aren't listed".into(),
                        mark: String::new(),
                        detail: String::new(),
                        selected: false,
                        enabled: false,
                    }
                } else {
                    item(
                        "moon.zzz",
                        None,
                        "Sleep these".into(),
                        "",
                        format!("{} MB", memory::total_bytes(list) / 1_000_000),
                        list.len(),
                    )
                });
                hints.push(Hint {
                    key: "Return",
                    label: if self.selected < list.len() {
                        "Switch to tab".into()
                    } else {
                        "Sleep".into()
                    },
                    left: true,
                });
            }
        }
        hints.push(Hint {
            key: "Esc",
            label: if matches!(self.list, List::Results(_)) {
                "Close".into()
            } else {
                "Back".into()
            },
            left: false,
        });
        self.panel.render(&b.window, &rows, &hints);
        crate::features::fonts::restyle::adopt_window(b.cx.mtm, self.panel.window());
    }

    fn len(&self) -> usize {
        match &self.list {
            List::Results(r) => r.len(),
            List::Actions { actions, .. } => actions.len(),
            List::Spaces { spaces, .. } => spaces.len(),
            // The "Sleep these" row counts only when there is something to sleep.
            List::Hungry(l) if l.is_empty() => 0,
            List::Hungry(l) => l.len() + 1,
        }
    }

    fn step(&mut self, b: &Browser, by: isize) {
        let n = self.len() as isize;
        if n > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(n) as usize;
            self.render(b);
        }
    }

    fn back(&mut self, b: &Browser) {
        match self.view.clone() {
            Some(view) if !matches!(self.list, List::Results(_)) => self.show_view(b, view, 0),
            _ => self.close(b),
        }
    }

    fn show_actions(&mut self, b: &Browser) {
        let (List::Results(refs), Some(live)) = (&self.list, &self.live) else {
            return;
        };
        let Some(row) = refs.get(self.selected).copied() else {
            return;
        };
        let actions = live.session.actions_for(&row, &features());
        if actions.is_empty() {
            return;
        }
        let title = match (row, self.view.as_ref()) {
            (ResultRef::Group(g, i), Some(v)) => v.ranking.groups[g].results[i].candidate.title.clone(),
            (ResultRef::Top, Some(v)) => v
                .ranking
                .top
                .as_ref()
                .map(|t| top_title(t, &self.panel.text()))
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.list = List::Actions {
            row,
            title,
            actions,
        };
        self.selected = 0;
        self.render(b);
    }

    fn show_hungry(&mut self, b: &Browser) {
        let ids = b.pages.borrow().ids();
        let list = memory::hungry_tabs(&ids, &AppRuntime::new(b));
        self.list = List::Hungry(list);
        self.selected = 0;
        self.render(b);
    }

    /// Return (or a click) on the selected row. `alt` is Cmd-Return.
    fn accept(&mut self, b: &Browser, alt: bool) -> After {
        let typed = self.panel.text();
        let sel = self.selected;
        let list = std::mem::replace(&mut self.list, List::Results(vec![]));
        let after = match &list {
            List::Results(refs) => {
                let (Some(row), Some(live)) = (refs.get(sel), self.live.as_mut()) else {
                    return After::Nothing;
                };
                match live.session.accept(row, &typed, alt) {
                    BarOutcome::RunCommand("show-memory-hungry-tabs") => {
                        self.show_hungry(b);
                        return After::Nothing;
                    }
                    o => After::Outcome(o),
                }
            }
            List::Actions { row, actions, .. } => {
                let (Some(action), Some(live)) = (actions.get(sel).copied(), self.live.as_mut())
                else {
                    return After::Nothing;
                };
                let mut rt = AppRuntime::new(b);
                let result = live
                    .session
                    .perform(action, row, &mut b.controller.borrow_mut(), &mut rt);
                match result {
                    ActionResult::Done => After::Nothing,
                    ActionResult::Copy(s) => After::Copy(s),
                    ActionResult::Outcome(BarOutcome::RunCommand("show-memory-hungry-tabs")) => {
                        self.show_hungry(b);
                        return After::Nothing;
                    }
                    ActionResult::Outcome(o) => After::Outcome(o),
                    ActionResult::NeedsUi(ResultAction::MoveToSpace) => {
                        let Some(tab) = self.tab_at(row) else {
                            return After::Beep;
                        };
                        let c = b.controller.borrow();
                        let here = c.tree().space_id_of(tab);
                        let spaces = c
                            .tree()
                            .ordered_spaces()
                            .iter()
                            .filter(|s| Some(s.id) != here)
                            .map(|s| (s.id, s.name.clone()))
                            .collect();
                        drop(c);
                        self.list = List::Spaces { tab, spaces };
                        self.selected = 0;
                        self.render(b);
                        return After::Nothing;
                    }
                    ActionResult::NeedsUi(_) | ActionResult::Declined => After::Beep,
                    ActionResult::Failed(e) => {
                        eprintln!("onyx: bar action failed: {e:?}");
                        After::Beep
                    }
                }
            }
            List::Spaces { tab, spaces } => {
                let Some((space_id, _)) = spaces.get(sel) else {
                    return After::Nothing;
                };
                let moved = b.controller.borrow_mut().set_parent(
                    *tab,
                    Parent::Tabs {
                        space_id: *space_id,
                    },
                );
                if moved.is_err() {
                    After::Beep
                } else {
                    After::Nothing
                }
            }
            List::Hungry(l) => match l.get(sel) {
                Some(t) => After::Outcome(BarOutcome::SwitchTab(t.item)),
                None if l.is_empty() => {
                    self.list = list;
                    return After::Nothing;
                }
                None => {
                    let n = memory::sleep_these(l, &mut AppRuntime::new(b));
                    After::Toast(match n {
                        1 => "Put 1 tab to sleep".into(),
                        n => format!("Put {n} tabs to sleep"),
                    })
                }
            },
        };
        self.list = list;
        self.close(b);
        after
    }
}

/// What `actions_for` may offer beyond the basics.
fn features() -> HashSet<&'static str> {
    HashSet::from(["sleep"])
}

fn with_bar<T>(f: impl FnOnce(&mut Bar, &Browser) -> T) -> Option<T> {
    let b = browser()?;
    BAR.with(|bar| bar.borrow_mut().as_mut().map(|bar| f(bar, &b)))
}

#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub(crate) fn bar_is_open() -> bool {
    bar_open()
}

fn bar_open() -> bool {
    BAR.with(|bar| bar.borrow().as_ref().is_some_and(|b| b.live.is_some()))
}

thread_local! {
    /// The window the bar was opened for: its results go there, even after the floating bar
    /// takes the keyboard (a private window's search must not land in the normal window).
    static OWNER: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// The browser window the open command bar belongs to, if the bar is open.
pub(crate) fn owner_window() -> Option<u64> {
    OWNER.with(|o| o.get())
}

/// Cmd-T: opens the floating bar for a new tab.
pub fn open_bar() {
    let (Some(b), Some(cx)) = (browser(), app_cx()) else {
        return;
    };
    OWNER.with(|o| o.set(Some(b.id)));
    BAR.with(|bar| {
        let mut bar = bar.borrow_mut();
        let bar = bar.get_or_insert_with(|| Bar {
            panel: Panel::new(cx.mtm, &cx.typography),
            live: None,
            view: None,
            list: List::Results(vec![]),
            selected: 0,
            last: (String::new(), 0),
        });
        bar.open(&b, cx);
    });
}

fn on_text_changed() {
    with_bar(|bar, b| {
        let text = bar.panel.text();
        bar.query(b, &text);
        if let Some(full) = bar.live.as_ref().and_then(|l| l.session.completion()) {
            bar.panel.complete(&full, text.encode_utf16().count());
        }
    });
}

fn on_text_matches(token: u64, matches: Vec<PageMatch>) {
    with_bar(|bar, b| {
        let view = bar.live.as_mut()?.session.apply_text_matches(token, matches)?;
        if matches!(bar.list, List::Results(_)) {
            let sel = bar.selected;
            bar.show_view(b, view, sel);
        }
        Some(())
    });
}

fn on_suggestions(token: u64, list: Vec<String>) {
    with_bar(|bar, b| {
        let view = bar.live.as_mut()?.session.apply_suggestions(token, list)?;
        if matches!(bar.list, List::Results(_)) {
            let sel = bar.selected;
            bar.show_view(b, view, sel);
        }
        Some(())
    });
}

/// Runs after the bar's borrow is released, so the controller and settings are free.
fn finish(b: &Browser, after: After) {
    match after {
        After::Nothing => {}
        After::Beep => crate::features::options::beep(),
        After::Toast(t) => b.toast(&t),
        After::Copy(s) => copy(b, &s),
        After::Outcome(o) => match o {
            BarOutcome::SwitchTab(id) => {
                let _ = b.controller.borrow_mut().select(id);
            }
            BarOutcome::Open { url, .. } if crate::features::privacy::page_files::view_source_of(b, &url) => {}
            // A doc opens its own tab (or the one it is already in), never in a web view.
            BarOutcome::Open { url, .. } if crate::features::docs::is_doc_url(&url) => crate::features::docs::open_url(b, &url),
            BarOutcome::Open { url, target } => match (target, b.shown_page()) {
                (Target::Current, Some(page)) => {
                    page.load(&url);
                    b.window.makeFirstResponder(Some(&page.ns_view()));
                }
                _ => b.open_tab(url),
            },
            BarOutcome::RunCommand(id) => run_command(b, id),
            BarOutcome::ToggleSetting(key) => toggle_setting(b, key),
            BarOutcome::LookUp(query) => {
                crate::features::dispatch_action(&b.cx, &format!("lookup.query:{query}"));
            }
            BarOutcome::Refused(RefusalReason::Empty) | BarOutcome::Nothing => {}
            BarOutcome::Refused(_) => b.notice.setHidden(false),
        },
    }
}

fn copy(b: &Browser, text: &str) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: an immutable extern static naming the plain-text type.
    pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    b.toast("Copied link");
}

/// Collapses runs of whitespace, newlines included, so a result row stays one line.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn run_command(b: &Browser, id: &'static str) {
    let outcome = commands::run(&mut b.controller.borrow_mut(), id);
    let ui = match outcome {
        RunOutcome::Done => return,
        RunOutcome::Failed(e) => {
            eprintln!("onyx: command {id} failed: {e:?}");
            return crate::features::options::beep();
        }
        RunOutcome::NeedsUi(id) => ui_command(id),
    };
    let page = b.shown_page();
    match ui {
        Some(UiCommand::Reload) => {
            if let Some(p) = page {
                p.reload();
            }
        }
        Some(UiCommand::ReloadFromOrigin) => {
            if let Some(p) = page {
                // SAFETY: -[WKWebView reloadFromOrigin] is public API, called on the main thread.
                let _: Option<Retained<AnyObject>> =
                    unsafe { msg_send![p.web_view(), reloadFromOrigin] };
            }
        }
        Some(UiCommand::CopyUrl) => {
            let url = b.current.borrow().as_ref().map(Url::to_string);
            match url {
                Some(u) => copy(b, &u),
                None => crate::features::options::beep(),
            }
        }
        Some(UiCommand::Settings) => {
            crate::features::dispatch_action(&b.cx, "settings.open");
        }
        Some(UiCommand::NewTab) => DispatchQueue::main().exec_async(open_bar),
        Some(UiCommand::EditAddress) => focus_toolbar_field(),
        Some(UiCommand::Appearance(name)) => {
            let appearance = name.and_then(|n| NSAppearance::appearanceNamed(&NSString::from_str(n)));
            NSApplication::sharedApplication(b.cx.mtm).setAppearance(appearance.as_deref());
        }
        Some(UiCommand::Key(action)) => {
            if !keys::perform(b, action) {
                crate::features::options::beep();
            }
        }
        Some(UiCommand::Action(action)) => {
            crate::features::dispatch_action(&b.cx, action);
        }
        Some(UiCommand::OpenLibrary(tab)) => {
            // After the bar has closed, so the Library takes the keyboard.
            DispatchQueue::main().exec_async(move || crate::features::library::open(tab));
        }
        Some(UiCommand::ResetPinned) => {
            let selected = b.controller.borrow().selected();
            if let Some(id) = selected {
                let outcomes = b.controller.borrow_mut().reset_pinned(id);
                b.perform_close_outcomes(outcomes);
            }
        }
        Some(UiCommand::SleepAll) => b.sleep_others(),
        Some(UiCommand::UnloadOtherSpaces) => {
            let ids = {
                let c = b.controller.borrow();
                let here = c.current_space();
                let live = b.pages.borrow().sleepable();
                live.into_iter()
                    .filter(|&t| c.tree().space_id_of(t).is_some_and(|s| s != here))
                    .collect::<Vec<_>>()
            };
            b.sleep(ids);
        }
        Some(UiCommand::ToggleTabsOnRight) => {
            if crate::features::settings_ui::toggle("layout.sidebar_right").is_none() {
                crate::features::options::beep();
            }
        }
        Some(UiCommand::ManageExtensions) => {
            crate::features::settings_ui::window::open_on(onyx_settings::Tab::Extensions);
        }
        // Handled while the bar is still open.
        Some(UiCommand::MemoryHungry) => {}
        // Commands other features own (split view, compact mode, the tour).
        None => {
            crate::features::dispatch_action(&b.cx, id);
        }
    }
}

fn toggle_setting(b: &Browser, key: &'static str) {
    let hit = b.cx.settings.borrow().search_hits("").into_iter().find(|h| h.key == key);
    // The main window's settings are the ones the app applies and Settings edits.
    let Some(now) = crate::features::settings_ui::toggle(key) else {
        return crate::features::options::beep();
    };
    if let Some(h) = hit {
        b.toast(&format!("{} turned {}", h.label, if now { "on" } else { "off" }));
    }
}

/// Keys and clicks for the open bar. `true` swallows the event.
fn bar_event(event: &NSEvent, b: &Browser) -> bool {
    let ty = event.r#type();
    let mtm = b.cx.mtm;
    let in_panel = BAR.with(|bar| {
        bar.borrow().as_ref().is_some_and(|bar| {
            event
                .window(mtm)
                .is_some_and(|w| std::ptr::eq(&*w, bar.panel.window()))
        })
    });
    if ty == NSEventType::LeftMouseDown {
        if !in_panel {
            with_bar(|bar, b| bar.close(b));
            return false;
        }
        let after = with_bar(|bar, b| {
            let n = bar.panel.row_at(event.locationInWindow())?;
            bar.selected = n;
            Some(bar.accept(b, false))
        })
        .flatten();
        if let Some(after) = after {
            finish(b, after);
            return true;
        }
        return false;
    }
    if ty != NSEventType::KeyDown || !in_panel {
        return false;
    }
    let m = mods(event.modifierFlags());
    let plain = m == onyx_core::shortcuts::Mods::default();
    // Paste and go: the clipboard becomes the query and Return follows.
    if keys::event_is(&b.cx, event, onyx_core::shortcuts::Action::PasteAndGo) {
        let text = keys::clipboard_line();
        let after = with_bar(|bar, b| {
            let text = text?;
            bar.panel.show(&b.window, &text, false);
            bar.query(b, &text);
            Some(bar.accept(b, false))
        })
        .flatten();
        match after {
            Some(a) => finish(b, a),
            None => crate::features::options::beep(),
        }
        return true;
    }
    let after = with_bar(|bar, b| match event.keyCode() {
        KEY_ESC => {
            bar.back(b);
            Some(After::Nothing)
        }
        KEY_DOWN if plain => {
            bar.step(b, 1);
            Some(After::Nothing)
        }
        KEY_UP if plain => {
            bar.step(b, -1);
            Some(After::Nothing)
        }
        KEY_RETURN | KEY_ENTER if !m.opt && !m.ctrl => Some(bar.accept(b, m.cmd)),
        KEY_TAB => {
            if plain
                && matches!(bar.list, List::Results(_))
                && let Some(view) = bar.live.as_mut().and_then(|l| l.session.press_tab())
            {
                bar.panel.show(&b.window, "", false);
                bar.show_view(b, view, 0);
            }
            Some(After::Nothing)
        }
        KEY_K if m.cmd && !m.opt && !m.ctrl => {
            bar.show_actions(b);
            Some(After::Nothing)
        }
        _ => None,
    })
    .flatten();
    match after {
        Some(after) => {
            finish(b, after);
            true
        }
        None => false,
    }
}

// MARK: - Ctrl+Tab

struct Switch {
    state: SwitcherState,
    monitor: Option<Retained<AnyObject>>,
    generation: u64,
}

thread_local! {
    static SWITCH_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn switcher_options(cx: &AppContext) -> (SwitcherOptions, bool) {
    let s = cx.settings.borrow();
    keys(|k| {
        (
            SwitcherOptions {
                order: SwitcherOrder::from_setting(&s.get(&k.tab_order)),
                all_spaces: s.get(&k.tab_scope) == "all",
                favourites: s.get(&k.tab_favourites),
                pinned: s.get(&k.tab_pinned),
                sleeping: s.get(&k.tab_sleeping),
                max: s.get(&k.tab_card_size).max(2) as usize,
            },
            s.get(&k.tab_card),
        )
    })
    .unwrap_or((SwitcherOptions::default(), true))
}

/// The modifier whose release ends the switcher: the binding's own (Control for Ctrl+Tab).
fn hold_of(b: &onyx_core::shortcuts::Binding) -> NSEventModifierFlags {
    if b.ctrl {
        NSEventModifierFlags::Control
    } else if b.opt {
        NSEventModifierFlags::Option
    } else {
        NSEventModifierFlags::Command
    }
}

/// Whether the key press is the switcher's next or previous key, as the user bound them:
/// `Some((backwards, held modifier))`.
fn switcher_key(
    cx: &AppContext,
    event: &NSEvent,
) -> Option<(bool, NSEventModifierFlags)> {
    use onyx_core::shortcuts::{Action, matches};
    let base = crate::features::settings_ui::shortcuts::base_chars(event)?;
    let m = mods(event.modifierFlags());
    crate::features::settings_ui::shortcuts::current(cx)
        .into_iter()
        .find_map(|(a, bind)| {
            let back = match a {
                Action::SwitcherNext => false,
                Action::SwitcherPrevious => true,
                _ => return None,
            };
            matches(&bind, event.keyCode(), &base, m).then(|| (back, hold_of(&bind)))
        })
}

/// The tabs Ctrl+Tab would cycle through, current first (the intent feature warms the second).
pub(crate) fn switcher_targets(b: &Browser) -> Vec<Uuid> {
    let (opts, _) = switcher_options(&b.cx);
    let c = b.controller.borrow();
    let rt = AppRuntime::new(b);
    switcher_items(c.tree(), c.device(), c.current_space(), c.selected(), &opts, &rt)
}

fn ctrl_tab(b: &Browser, backwards: bool, hold: NSEventModifierFlags) {
    let step = if backwards { -1 } else { 1 };
    let advanced = SWITCH.with(|s| {
        let mut s = s.borrow_mut();
        let sw = s.as_mut()?;
        sw.state.advance(step);
        if sw.state.presented {
            CARD.with(|c| c.get().map(|c| c.highlight(sw.state.index())));
        }
        Some(sw.state.highlighted())
    });
    if let Some(tab) = advanced {
        crate::features::intent::switcher(b, tab);
        return;
    }
    let (opts, show_card) = switcher_options(&b.cx);
    let items = {
        let c = b.controller.borrow();
        let rt = AppRuntime::new(b);
        switcher_items(
            c.tree(),
            c.device(),
            c.current_space(),
            c.selected(),
            &opts,
            &rt,
        )
    };
    let Some(state) = SwitcherState::start(items, step) else {
        return;
    };
    if !NSEvent::modifierFlags_class().contains(hold) {
        let _ = b.controller.borrow_mut().select(state.highlighted());
        return;
    }
    crate::features::intent::switcher(b, state.highlighted());
    let generation = SWITCH_GEN.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    let block = RcBlock::new(move |e: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit hands the monitor a valid event.
        let event = unsafe { e.as_ref() };
        match event.r#type() {
            NSEventType::FlagsChanged if !event.modifierFlags().contains(hold) =>
            {
                DispatchQueue::main().exec_async(|| end_switch(true));
            }
            NSEventType::KeyDown if event.keyCode() == KEY_ESC => {
                DispatchQueue::main().exec_async(|| end_switch(false));
                return std::ptr::null_mut();
            }
            _ => {}
        }
        e.as_ptr()
    });
    // SAFETY: the block returns the event it was given or null; the monitor is removed in
    // `end_switch`.
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(
            NSEventMask::FlagsChanged | NSEventMask::KeyDown,
            &block,
        )
    };
    SWITCH.with(|s| {
        *s.borrow_mut() = Some(Switch {
            state,
            monitor,
            generation,
        })
    });
    if show_card {
        after(
            Duration::from_secs_f64(SwitcherState::PRESENT_DELAY),
            move || present_card(generation),
        );
    }
}

fn present_card(generation: u64) {
    let (Some(b), Some(cx)) = (browser(), app_cx()) else {
        return;
    };
    let Some((items, index)) = SWITCH.with(|s| {
        let mut s = s.borrow_mut();
        let sw = s.as_mut().filter(|sw| sw.generation == generation)?;
        sw.state.presented = true;
        Some((sw.state.items().to_vec(), sw.state.index()))
    }) else {
        return;
    };
    let (tiles, tint) = {
        let c = b.controller.borrow();
        let pages = b.pages.borrow();
        let tiles: Vec<CardTile> = items
            .iter()
            .map(|&id| {
                let (title, url) = tab_info(&c, id);
                let snapshot = pages.cache().snapshot(id).and_then(|jpeg| {
                    crate::features::spaces::icons::thumbnail(&jpeg, 640.0, b.window.backingScaleFactor())
                });
                CardTile {
                    title,
                    host: url
                        .as_ref()
                        .map(|u| row_subtitle(u.as_str()).host)
                        .unwrap_or_default(),
                    icon: url.as_ref().and_then(|u| b.favicons().image(u)),
                    snapshot,
                    asleep: pages.get(id).is_none(),
                }
            })
            .collect();
        let tint = c.tree().space(c.current_space()).map(tint_for_space);
        (tiles, tint)
    };
    let Some(tint) = tint else { return };
    CARD.with(|card| {
        card.get_or_init(|| Card::new(cx.mtm, &cx.typography))
            .show(&b.window, tint, &tiles, index)
    });
}

/// Ends the switcher: `commit` selects the highlighted tab, otherwise nothing changes.
fn end_switch(commit: bool) {
    let Some(sw) = SWITCH.with(|s| s.borrow_mut().take()) else {
        return;
    };
    if let Some(m) = &sw.monitor {
        // SAFETY: `m` is the monitor `addLocalMonitorForEventsMatchingMask` returned.
        unsafe { NSEvent::removeMonitor(m) };
    }
    CARD.with(|c| c.get().map(Card::hide));
    if commit && let Some(b) = browser() {
        let _ = b.controller.borrow_mut().select(sw.state.highlighted());
    }
}

/// Tabs closed under the card leave it; with fewer than two left it closes.
fn switch_tree_changed(c: &Controller) {
    let gone = SWITCH.with(|s| {
        let mut s = s.borrow_mut();
        let sw = s.as_mut()?;
        let missing: Vec<Uuid> = sw
            .state
            .items()
            .iter()
            .copied()
            .filter(|&id| c.tree().item(id).is_none())
            .collect();
        let mut alive = true;
        for id in missing {
            alive &= sw.state.drop_item(id);
        }
        Some((alive, sw.state.presented, sw.generation))
    });
    match gone {
        Some((false, ..)) => end_switch(false),
        Some((true, true, generation)) => present_card(generation),
        _ => {}
    }
}

// MARK: - Keys

/// Option+digit: the space for this key, if any (no space for the digit passes the key on).
fn space_switch(event: &NSEvent, b: &Browser) -> bool {
    let Some(want) = keys(|k| space_modifier(&b.cx.settings.borrow().get(&k.space_modifier)))
        .flatten()
    else {
        return false;
    };
    let spaces: Vec<Uuid> = {
        let c = b.controller.borrow();
        c.tree().ordered_spaces().iter().map(|s| s.id).collect()
    };
    let Some(i) = space_index(event.keyCode(), mods(event.modifierFlags()), want, spaces.len())
    else {
        return false;
    };
    // On many keyboards Option and a digit type text: [ ] | { } in German, # in British.
    let typed = event.characters().map(|s| s.to_string()).unwrap_or_default();
    let in_text = b.typing_in_page()
        || b.window
            .firstResponder()
            .is_some_and(|r| r.downcast_ref::<objc2_app_kit::NSText>().is_some());
    if in_text && types_text(&typed) {
        return false;
    }
    let _ = b.controller.borrow_mut().switch_space(spaces[i]);
    true
}

/// Whether what Option and a digit typed is a character people write with (the US layout's
/// symbols, such as the trademark sign, are not: there the keys switch spaces).
fn types_text(s: &str) -> bool {
    let mut c = s.chars();
    matches!((c.next(), c.next()), (Some(c), None) if c == '€' || (c.is_ascii_graphic() && !c.is_ascii_digit()))
}

/// Every event, before AppKit. `true` swallows it.
fn handle_event(event: &NSEvent, b: &Browser) -> bool {
    match event.r#type() {
        NSEventType::KeyDown => {}
        NSEventType::LeftMouseDown if bar_open() => return bar_event(event, b),
        // The app went to the background: nothing of ours stays up.
        NSEventType::AppKitDefined if event.subtype().0 == 1 => {
            end_switch(false);
            with_bar(|bar, b| bar.close(b));
            return false;
        }
        _ => return false,
    }
    if space_switch(event, b) {
        return true;
    }
    if keys::on_key(&b.cx, event) {
        return true;
    }
    let m = mods(event.modifierFlags());
    if let Some((back, hold)) = switcher_key(&b.cx, event) {
        ctrl_tab(b, back, hold);
        return true;
    }
    if bar_open() && bar_event(event, b) {
        return true;
    }
    // Cmd-T by default: the user's New tab binding, so a rebind moves the bar's key too.
    let new_tab = crate::features::settings_ui::shortcuts::base_chars(event).is_some_and(|base| {
        crate::features::settings_ui::shortcuts::current(&b.cx)
            .iter()
            .any(|(a, bind)| {
                *a == onyx_core::shortcuts::Action::NewTab
                    && onyx_core::shortcuts::matches(bind, event.keyCode(), &base, m)
            })
    });
    if new_tab {
        open_bar();
        return true;
    }
    false
}

/// The page window `b` shows, as (title, address).
pub(crate) fn current_page(b: &Browser) -> Option<(String, Url)> {
    let (t, u) = keys::current_link(b)?;
    Some((t, Url::parse(&u).ok()?))
}

/// Self-test hook: the tabs "Go to tab N" counts.
pub(crate) fn test_tab_order() -> Vec<Uuid> {
    browser().map(|b| keys::tab_order(&b)).unwrap_or_default()
}

/// Self-test hook: does a key action on the front window.
pub(crate) fn test_key(a: onyx_core::shortcuts::Action) -> bool {
    browser().is_some_and(|b| keys::perform(&b, a))
}

/// Self-test hook: the text in the bar's field now.
pub(crate) fn test_bar_text() -> Option<String> {
    with_bar(|bar, _| bar.panel.text())
}

/// Self-test hook: records `visits` visits of `url` now, as if browsed.
pub(crate) fn test_visit(url: &str, title: &str, visits: u32) {
    let Some(h) = history() else { return };
    for _ in 0..visits {
        let v = onyx_history::Visit { url, title, at: unix_now() };
        let _ = h.db().borrow_mut().record_visit(&v, false);
    }
}

/// Self-test hook: the top row now, as "hit:<id>", "autofill:<host>", "url", "search" or "".
pub(crate) fn test_bar_top() -> String {
    with_bar(|bar, _| match bar.view.as_ref().and_then(|v| v.ranking.top.as_ref()) {
        Some(TopRow::Tab(c)) => format!("hit:{}", c.id),
        Some(TopRow::Autofill(h)) => format!("autofill:{h}"),
        Some(TopRow::Url(_)) => "url".into(),
        Some(_) => "search".into(),
        None => String::new(),
    })
    .unwrap_or_default()
}

/// Self-test hook: Return on the selected row. The address it would open, "switch" for a tab, or
/// "other"; nothing is opened.
pub(crate) fn test_return() -> String {
    match with_bar(|bar, b| bar.accept(b, false)) {
        Some(After::Outcome(BarOutcome::Open { url, .. })) => url.to_string(),
        Some(After::Outcome(BarOutcome::SwitchTab(_))) => "switch".into(),
        _ => "other".into(),
    }
}

/// Self-test hook: the Down (1) or Up (-1) arrow; the selected row after it.
pub(crate) fn test_arrow(by: isize) -> usize {
    with_bar(|bar, b| {
        bar.step(b, by);
        bar.selected
    })
    .unwrap_or_default()
}

/// Self-test hook: the field's whole text and the length of its selection.
pub(crate) fn test_bar_field() -> (String, usize) {
    with_bar(|bar, _| bar.panel.raw()).unwrap_or_default()
}

/// Self-test hook: a key press in the field: `text` typed, or Backspace for an empty string.
pub(crate) fn test_bar_key(text: &str) {
    if let Some(editor) = with_bar(|bar, _| bar.panel.editor()).flatten() {
        panel::send_key(&editor, text);
    }
}

/// Self-test hook: the field's and its editor's contents.
pub(crate) fn test_bar_debug() -> String {
    with_bar(|bar, _| bar.panel.debug_state()).unwrap_or_default()
}

/// Self-test hook: closes the bar.
pub(crate) fn test_close() {
    with_bar(|bar, b| bar.close(b));
}

/// Whether the bar offers command `id`.
pub(crate) fn offered(id: &str) -> bool {
    SUPPORTED.contains(id)
}

/// Self-test hook: opens an `onyx://` link in the front window.
pub(crate) fn test_onyx_url(link: &str) -> url_command::Outcome {
    match browser() {
        Some(b) => url_command::handle(&b, link),
        None => url_command::Outcome::Refused("no window".into()),
    }
}

/// Self-test hook: what the login-item setting asked the system for.
pub(crate) fn test_login_log() -> Vec<bool> {
    login::test_log()
}

/// Runs palette command `id` as if chosen in the bar (menus use this too).
pub(crate) fn run_palette(id: &str) -> bool {
    test_run(id)
}

/// Self-test hook: runs palette command `id` as if chosen in the bar.
pub(crate) fn test_run(id: &str) -> bool {
    let (Some(b), Some(c)) = (browser(), COMMANDS.get(id)) else {
        return false;
    };
    run_command(&b, c.id);
    true
}

/// Self-test hook: opens the bar with `text` typed and queried.
pub(crate) fn test_open_with(text: &str) {
    open_bar();
    with_bar(|bar, b| {
        bar.panel.show(&b.window, text, false);
        bar.query(b, text);
    });
}

/// Self-test hook: makes the bar take the interface font as it is now and answers with the
/// families of its field and its rows. The bar is made if needed, and left closed.
pub(crate) fn test_bar_fonts() -> Option<(String, String)> {
    open_bar();
    with_bar(|bar, b| {
        bar.panel.refresh_fonts();
        let out = bar.panel.font_families();
        bar.close(b);
        out
    })
}

/// Self-test hook: the Ctrl+Tab card, as `ONYX_DEBUG_CARD` shows it.
pub(crate) fn test_card() -> bool {
    let Some(b) = browser() else { return false };
    let items = {
        let c = b.controller.borrow();
        let opts = SwitcherOptions::default();
        switcher_items(c.tree(), c.device(), c.current_space(), c.selected(), &opts, &AppRuntime::new(&b))
    };
    let Some(state) = SwitcherState::start(items, 1) else { return false };
    SWITCH.with(|s| *s.borrow_mut() = Some(Switch { state, monitor: None, generation: 0 }));
    present_card(0);
    true
}

/// Debug builds only: `ONYX_DEBUG_BAR=<text>` opens the bar with `<text>` typed, and
/// `ONYX_DEBUG_CARD=1` shows the Ctrl+Tab card, three seconds after launch, so the look can be
/// checked without sending keys to the app.
#[cfg(debug_assertions)]
fn debug_show() {
    if let Ok(text) = std::env::var("ONYX_DEBUG_BAR") {
        after(Duration::from_secs(3), move || {
            open_bar();
            with_bar(|bar, b| {
                bar.panel.show(&b.window, &text, false);
                bar.query(b, &text);
            });
        });
    }
    if std::env::var_os("ONYX_DEBUG_CARD").is_some() {
        after(Duration::from_secs(3), || {
            let Some(b) = browser() else { return };
            let items = {
                let c = b.controller.borrow();
                let opts = SwitcherOptions::default();
                switcher_items(
                    c.tree(),
                    c.device(),
                    c.current_space(),
                    c.selected(),
                    &opts,
                    &AppRuntime::new(&b),
                )
            };
            if let Some(state) = SwitcherState::start(items, 1) {
                SWITCH.with(|s| {
                    *s.borrow_mut() = Some(Switch {
                        state,
                        monitor: None,
                        generation: 0,
                    })
                });
                present_card(0);
            }
        });
    }
}

impl Feature for CommandBar {
    fn register_settings(&self, settings: &mut Settings) {
        let k = bar_keys::register(settings);
        KEYS.with(|keys| {
            let _ = keys.set(k);
        });
    }

    fn install(&self, _cx: &AppContext) {
        forget_reading::contribute_once();
        // The self-test serves its pages from 127.0.0.1, which is otherwise never recorded.
        onyx_history::allow_local_hosts_for_test(crate::features::self_test::instant());
        if let Some(rc) = context() {
            let leaked: &'static Rc<AppContext> = Box::leak(Box::new(rc));
            CX.with(|c| {
                let _ = c.set(&**leaked);
            });
        }
        // The history database opens on the runloop turn after the first frame.
        DispatchQueue::main().exec_async(|| {
            history();
        });
        #[cfg(debug_assertions)]
        debug_show();
    }

    fn on_event(&self, _cx: &AppContext, event: &NSEvent) -> bool {
        // Esc in the address field is "done typing": the page gets the keys back.
        if event.r#type() == objc2_app_kit::NSEventType::KeyDown
            && event.keyCode() == 53
            && let Some(b) = browser().filter(|b| b.field.currentEditor().is_some())
        {
            b.field.abortEditing();
            b.focus_page();
            return true;
        }
        browser().is_some_and(|b| handle_event(event, &b))
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action == PASTE_AND_GO {
            return crate::features::window::for_context(cx)
                .is_some_and(|b| keys::perform(&b, onyx_core::shortcuts::Action::PasteAndGo));
        }
        if action == "settings.changed:privacy.index_page_text"
            && cx.settings.borrow().value_json("privacy.index_page_text").and_then(|v| v.as_bool()) == Some(false)
        {
            offer_to_delete_page_text(cx);
        }
        if action == "settings.changed:privacy.remember_reading" {
            if !remembering() {
                forget_reading::offer_to_delete(cx);
            }
            for b in crate::features::window::windows() {
                let ids = b.pages.borrow().ids();
                for id in ids {
                    apply_reading(&b, id);
                }
            }
        }
        if action == "settings.changed:general.open_at_login" {
            let on = keys(|k| cx.settings.borrow().get(&k.open_at_login)).unwrap_or(false);
            if let Some(why) = login::apply(on)
                && let Some(b) = crate::features::window::for_context(cx)
            {
                b.toast(&format!("Couldn't change the login item: {why}"));
            }
        }
        false
    }

    fn on_launched(&self, cx: &AppContext, _opened_urls: bool) {
        // The setting is on but the system lost the item (a moved app, a reset): put it back.
        if keys(|k| cx.settings.borrow().get(&k.open_at_login)).unwrap_or(false) {
            let _ = login::apply(true);
        }
    }

    fn toolbar_items(&self, cx: &AppContext) -> Vec<(&'static str, Retained<objc2_app_kit::NSView>)> {
        site_info::toolbar_item(cx)
            .map(|v| vec![("onyx.siteinfo", v)])
            .unwrap_or_default()
    }

    fn on_page_event(&self, cx: &AppContext, tab: Uuid, event: &PageEvent) {
        if matches!(
            event,
            PageEvent::UrlChanged(_) | PageEvent::LoadFinished | PageEvent::FirstPaint
        ) {
            site_info::refresh_soon(cx);
        }
        match event {
            PageEvent::LoadStarted => on_load_started(tab),
            PageEvent::LoadFinished => {
                // The window that owns the page, not whichever window is key.
                if let Some(b) = crate::features::window::for_context(cx) {
                    apply_reading(&b, tab);
                    on_load_finished(&b, tab);
                }
            }
            PageEvent::FirstPaint => {
                if let Some(b) = crate::features::window::for_context(cx) {
                    apply_reading(&b, tab);
                }
            }
            PageEvent::ReadPassages { url, passages } => {
                if let Some(b) = crate::features::window::for_context(cx) {
                    on_read(&b, tab, url, passages);
                }
            }
            _ => {}
        }
    }

    fn on_tab_closed(&self, _cx: &AppContext, tab: Uuid) {
        READS.with(|r| r.borrow_mut().forget(tab));
    }

    fn on_controller_event(&self, cx: &AppContext, event: &Event) {
        if matches!(event, Event::SelectionChanged(_)) {
            site_info::refresh_soon(cx);
        }
        let Some(b) = browser() else { return };
        match event {
            Event::TreeChanged => switch_tree_changed(&b.controller.borrow()),
            Event::SpaceChanged(_) => {
                end_switch(false);
                // An open bar takes the new space's colour.
                with_bar(|bar, b| {
                    if bar.live.is_some() {
                        let c = b.controller.borrow();
                        if let Some(space) = c.tree().space(c.current_space()) {
                            bar.panel.set_tint(tint_for_space(space), &space.name);
                        }
                        drop(c);
                        bar.render(b);
                    }
                });
            }
            _ => {}
        }
    }

    fn on_quit(&self, _cx: &AppContext) {
        // Page text still queued is written before Onyx exits.
        HISTORY.with(|h| {
            if let Some((service, _)) = h.get() {
                service.sync();
            }
        });
    }
}

/// `privacy.index_page_text` was just turned off: offers to forget the page text already saved.
pub(crate) fn offer_to_delete_page_text(cx: &AppContext) {
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn};
    use objc2_foundation::ns_string;
    // The self-test flips settings in bulk; a question nobody answers would block every sheet after it.
    if crate::features::self_test::instant() {
        return;
    }
    let alert = NSAlert::new(cx.mtm);
    alert.setMessageText(ns_string!("Delete the page text already saved?"));
    alert.setInformativeText(ns_string!(
        "Onyx no longer saves the words of pages you visit. The text it saved earlier still lets the address bar find pages by what they say. Your history list is not touched. The paragraphs kept by Remember what you read are separate: delete them in Settings, under Privacy."
    ));
    alert.addButtonWithTitle(ns_string!("Delete page text"));
    alert.addButtonWithTitle(ns_string!("Keep it"));
    crate::features::window::sheet::alert(&alert, cx.mtm, |response| {
        if response != NSAlertFirstButtonReturn {
            return;
        }
        if let Some(h) = history() {
            let _ = h.db().borrow_mut().clear_page_text();
        }
    });
}
