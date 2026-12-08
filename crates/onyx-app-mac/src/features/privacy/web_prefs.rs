//! Per-site and per-window page choices: "When Onyx quits, clear", Do Not Track and Global
//! Privacy Control, the search engine of private windows, dark mode for websites and the user
//! agent of chosen sites.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use onyx_engine_webkit::{ScriptWorld, TweakScripts, UserScriptSpec, WebKitPage};
use onyx_privacy::clear::DataKind;
use onyx_security::permissions::site_key;
use onyx_settings::{Info, Key, Registry as Settings, Tab, Widget};
use url::Url;
use uuid::Uuid;

use super::clear_ui::{self, Step};
use crate::context::AppContext;

pub struct Keys {
    pub quit_history: Key<bool>,
    pub quit_cookies: Key<bool>,
    pub quit_cache: Key<bool>,
    pub dnt: Key<bool>,
    pub gpc: Key<bool>,
    pub private_engine: Key<String>,
    pub dark: Key<bool>,
    pub dark_sites: Key<Vec<String>>,
    pub agents: Key<Vec<String>>,
    pub custom_agent: Key<String>,
}

static KEYS: std::sync::OnceLock<Keys> = std::sync::OnceLock::new();

pub fn keys() -> &'static Keys {
    KEYS.get().expect("web preferences are registered before install")
}

/// "Same as other windows" first, then the search engines the bar offers.
pub const PRIVATE_ENGINES: &[(&str, &str)] = &[
    ("", "Same as other windows"),
    ("google", "Google"),
    ("duckDuckGo", "DuckDuckGo"),
    ("bing", "Bing"),
    ("brave", "Brave"),
    ("yahoo", "Yahoo"),
    ("perplexity", "Perplexity"),
    ("unduck", "Unduck"),
    ("ecosia", "Ecosia"),
    ("kagi", "Kagi"),
    ("startpage", "Startpage"),
];

pub fn register(r: &mut Settings) {
    let switch = |tab, help| Info { tab, widget: Widget::Switch, help, applied: true };
    let k = Keys {
        quit_history: r.register("privacy.clear_history_on_quit", false, "When Onyx quits, clear history", &["quit", "history", "clear", "exit", "close"]),
        quit_cookies: r.register("privacy.clear_cookies_on_quit", false, "When Onyx quits, clear cookies and site data", &["quit", "cookies", "site data", "clear", "exit", "logins"]),
        quit_cache: r.register("privacy.clear_cache_on_quit", false, "When Onyx quits, clear cache", &["quit", "cache", "clear", "exit"]),
        dnt: r.register("privacy.do_not_track", false, "Tell sites not to track me (Do Not Track)", &["dnt", "do not track", "tracking"]),
        gpc: r.register("privacy.global_privacy_control", false, "Send Global Privacy Control", &["gpc", "global privacy control", "tracking", "sell data"]),
        private_engine: r.register("bar.private_search_engine", String::new(), "Search engine in private windows", &["private", "search", "incognito", "duckduckgo"]),
        dark: r.register("page.dark_mode", false, "Dark mode for websites", &["dark", "night", "invert", "websites", "colour scheme"]),
        dark_sites: r.register("page.dark_sites", Vec::<String>::new(), "Sites that use the other dark mode choice", &["dark", "websites", "exceptions"]),
        agents: r.register("page.user_agents", Vec::<String>::new(), "Browser each site is told it is", &["user agent", "chrome", "safari", "site", "websites", "compatibility"]),
        custom_agent: r.register("page.custom_user_agent", String::new(), "Custom user agent", &["user agent", "custom", "websites"]),
    };
    r.describe("privacy.clear_history_on_quit", switch(Tab::Privacy, "Deletes your browsing history each time you quit Onyx."));
    r.describe("privacy.clear_cookies_on_quit", switch(Tab::Privacy, "Deletes cookies, local storage, IndexedDB and service workers from every profile each time you quit. You will be signed out of sites."));
    r.describe("privacy.clear_cache_on_quit", switch(Tab::Privacy, "Deletes cached pages and files from every profile each time you quit."));
    r.describe("privacy.do_not_track", switch(Tab::Privacy, "Pages that read navigator.doNotTrack see 1. WebKit can't add the DNT header to a page's own requests, so a site that only checks the header won't see it."));
    r.describe("privacy.global_privacy_control", switch(Tab::Privacy, "Pages that read navigator.globalPrivacyControl see true. WebKit can't add the Sec-GPC header to a page's own requests, so a site that only checks the header won't see it."));
    r.describe("bar.private_search_engine", Info { tab: Tab::Privacy, widget: Widget::Popup(PRIVATE_ENGINES), help: "Used for searches typed in private windows.", applied: true });
    r.describe("page.dark_mode", switch(Tab::Appearance, "Turns pages dark by inverting their colours; images, video and canvases keep theirs. Sites that already have a dark colour scheme are left alone. Each site can differ in its Site settings."));
    r.describe("page.dark_sites", Info { tab: Tab::Advanced, widget: Widget::List, help: "Set from Site settings. Sites here do the opposite of Dark mode for websites.", applied: true });
    r.describe("page.user_agents", Info { tab: Tab::General, widget: Widget::List, help: "One site per entry, written site=Safari, site=Chrome or site=Custom, such as web.example.com=Chrome. Custom uses the text below.", applied: true });
    r.describe("page.custom_user_agent", Info { tab: Tab::General, widget: Widget::Text, help: "The text sent for sites set to Custom.", applied: true });
    let _ = KEYS.set(k);
}

// ---- when Onyx quits ---------------------------------------------------------------------

/// What to clear at quit, as steps; empty when nothing is switched on.
pub fn quit_steps(history: bool, cookies: bool, cache: bool) -> Vec<Step> {
    use DataKind::*;
    let mut steps = Vec::new();
    if cookies {
        let kinds = vec![Cookies, LocalStorage, SessionStorage, IndexedDb, WebSql, ServiceWorkers];
        steps.push(Step::Remove { kinds, hosts: None });
    }
    if cache {
        steps.push(Step::Remove { kinds: vec![DiskCache, MemoryCache, FetchCache, OfflineAppCache], hosts: None });
    }
    if history {
        steps.push(Step::History);
    }
    steps
}

/// Clears what the user chose, then returns (the run loop turns until WebKit is done, at most
/// four seconds, so quitting is never held up for long).
pub fn clear_on_quit(cx: &AppContext) {
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    let (h, c, k) = {
        let s = cx.settings.borrow();
        let k = keys();
        (s.get(&k.quit_history), s.get(&k.quit_cookies), s.get(&k.quit_cache))
    };
    let steps = quit_steps(h, c, k);
    let Some(b) = crate::features::window::normal() else { return };
    if steps.is_empty() || DONE.with(|d| d.replace(true)) {
        return;
    }
    let backend: Rc<dyn clear_ui::Backend> = Rc::new(clear_ui::Live { data_dir: cx.data_dir.clone(), page_host: None });
    let finished = Rc::new(std::cell::Cell::new(false));
    let f = finished.clone();
    clear_ui::execute(backend, clear_ui::every_store(&b), steps, Box::new(move |_| f.set(true)));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while !finished.get() && std::time::Instant::now() < deadline {
        let until = objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.05);
        // SAFETY: the default run loop mode constant, on the main thread.
        let mode = unsafe { objc2_foundation::NSDefaultRunLoopMode };
        objc2_foundation::NSRunLoop::currentRunLoop().runMode_beforeDate(mode, &until);
    }
}

// ---- page scripts: signals and dark mode -------------------------------------------------

const SIGNALS_WORLD_ISOLATED: &str = "onyx-dark";

/// Page-world script for the privacy signals; empty when both are off.
pub fn signals_script(dnt: bool, gpc: bool) -> Option<String> {
    let mut js = String::new();
    if dnt {
        js.push_str("try{Object.defineProperty(Navigator.prototype,'doNotTrack',{get(){return '1'},configurable:true});}catch(e){}");
    }
    if gpc {
        js.push_str("try{Object.defineProperty(Navigator.prototype,'globalPrivacyControl',{get(){return true},configurable:true});}catch(e){}");
    }
    (!js.is_empty()).then(|| format!("(()=>{{{js}}})();"))
}

const DARK_JS: &str = r#"
window.__onyxDark = (cfg) => {
  window.__onyxDarkCfg = cfg;
  const ID = 'onyx-dark-style';
  const CSS = ':where(html){background-color:#fff}html{filter:invert(1) hue-rotate(180deg)!important}' +
    'img,picture,video,canvas,svg image,embed,object,[style*="background-image"]{filter:invert(1) hue-rotate(180deg)!important}';
  const host = location.hostname.replace(/^www\./, '');
  // Exact host, as Site settings shows and changes it.
  const listed = cfg.sites.some((h) => host === h);
  const on = cfg.all !== listed && (location.protocol === 'http:' || location.protocol === 'https:');
  const style = () => document.getElementById(ID);
  if (!on) { const s = style(); if (s) s.remove(); return; }
  // A site that already says it has a dark colour scheme keeps its own.
  const declared = () => {
    const m = document.querySelector('meta[name="color-scheme"]');
    if (m && /\bdark\b/.test(m.content)) return true;
    return /\bdark\b/.test(getComputedStyle(document.documentElement).colorScheme || '');
  };
  const apply = () => {
    if (!window.__onyxDarkCfg || window.__onyxDarkCfg !== cfg) return;
    if (declared()) { const s = style(); if (s) s.remove(); return; }
    if (!style()) {
      const s = document.createElement('style');
      s.id = ID; s.textContent = CSS;
      (document.head || document.documentElement).appendChild(s);
    }
  };
  if (!style()) {
    const s = document.createElement('style');
    s.id = ID; s.textContent = CSS;
    (document.head || document.documentElement).appendChild(s);
  }
  // One watcher per page: a settings change replaces the last one instead of adding more.
  if (window.__onyxDarkObs) window.__onyxDarkObs.disconnect();
  window.__onyxDarkObs = new MutationObserver((ms) => {
    if (ms.some((m) => [...m.addedNodes].some((n) => n.nodeName === 'META'))) apply();
  });
  window.__onyxDarkObs.observe(document.documentElement, { childList: true, subtree: true });
  if (window.__onyxDarkApply) {
    document.removeEventListener('DOMContentLoaded', window.__onyxDarkApply);
    removeEventListener('load', window.__onyxDarkApply);
  }
  window.__onyxDarkApply = apply;
  document.addEventListener('DOMContentLoaded', apply);
  addEventListener('load', apply);
};
"#;

/// The dark mode script: the choice for every site and the sites that differ, then the code.
pub fn dark_script(all: bool, sites: &[String]) -> String {
    let cfg = serde_json::json!({ "all": all, "sites": sites });
    format!("(()=>{{{DARK_JS}window.__onyxDark({cfg});}})();")
}

/// Whether dark mode applies to `host` now.
pub fn dark_on(all: bool, sites: &[String], host: &str) -> bool {
    let key = site_key(host);
    all != sites.iter().any(|s| site_key(s) == key)
}

thread_local! {
    /// Each page's script table, so a page that is gone takes its entry with it.
    static SCRIPTS: RefCell<HashMap<Uuid, TweakScripts>> = RefCell::default();
}

fn specs(cx: &AppContext) -> Vec<UserScriptSpec> {
    let s = cx.settings.borrow();
    let k = keys();
    let mut out = Vec::new();
    if let Some(source) = signals_script(s.get(&k.dnt), s.get(&k.gpc)) {
        out.push(UserScriptSpec { id: "privacy-signals".into(), source, world: ScriptWorld::Page, at_start: true, main_frame_only: false });
    }
    let (all, sites) = (s.get(&k.dark), s.get(&k.dark_sites));
    // Off everywhere with no exception: nothing is injected, so pages pay nothing.
    if all || !sites.is_empty() {
        out.push(UserScriptSpec {
            id: "dark-mode".into(),
            source: dark_script(all, &sites),
            world: ScriptWorld::Isolated(SIGNALS_WORLD_ISOLATED.into()),
            at_start: true,
            main_frame_only: true,
        });
    }
    out
}

pub fn page_created(cx: &AppContext, tab: Uuid, page: &WebKitPage) {
    let scripts = page.tweak_scripts();
    scripts.set(&specs(cx));
    SCRIPTS.with(|s| s.borrow_mut().insert(tab, scripts));
}

pub fn on_tab_closed(tab: Uuid) {
    SCRIPTS.with(|s| s.borrow_mut().remove(&tab));
}

/// A settings change: every page of every window gets the new scripts, and a page showing now
/// is turned dark or light at once.
pub fn apply_everywhere(cx: &AppContext) {
    for b in crate::features::window::windows() {
        let specs = specs(&b.cx);
        let pages = b.pages.borrow();
        for id in pages.ids() {
            SCRIPTS.with(|s| {
                if let Some(t) = s.borrow().get(&id) {
                    t.set(&specs);
                }
            });
        }
        if let Some(p) = b.shown_page() {
            let (all, sites) = {
                let s = b.cx.settings.borrow();
                (s.get(&keys().dark), s.get(&keys().dark_sites))
            };
            // The whole script, not a call into what an earlier load defined: WebKit drops an
            // isolated world's globals once its last user script is removed.
            let source = if all || !sites.is_empty() {
                dark_script(all, &sites)
            } else {
                "window.__onyxDarkCfg = null; document.getElementById('onyx-dark-style')?.remove();".to_owned()
            };
            p.eval_in_world(&source, Some(SIGNALS_WORLD_ISOLATED), Box::new(|_| {}));
        }
    }
    let _ = cx;
}

/// Site settings: whether dark mode applies to `host`.
pub fn site_dark(cx: &AppContext, host: &str) -> bool {
    let s = cx.settings.borrow();
    dark_on(s.get(&keys().dark), &s.get(&keys().dark_sites), host)
}

/// Site settings: dark mode on or off for `host` (stored as the difference from the global choice).
pub fn set_site_dark(cx: &AppContext, host: &str, on: bool) {
    {
        let mut s = cx.settings.borrow_mut();
        let all = s.get(&keys().dark);
        let mut list = s.get(&keys().dark_sites);
        list.retain(|x| site_key(x) != site_key(host));
        if on != all {
            list.push(site_key(host));
        }
        s.set(&keys().dark_sites, list);
    }
    if !cx.controller.borrow().is_private() {
        crate::features::settings_ui::commit(cx, &["page.dark_sites"], &[]);
    }
    apply_everywhere(cx);
}

// ---- user agent per site -----------------------------------------------------------------

pub const CHROME_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// The user agent for `host`: `None` is the app's own (Safari's).
pub fn agent_for(entries: &[String], custom: &str, host: &str) -> Option<String> {
    let key = site_key(host);
    entries.iter().find_map(|e| {
        let (site, choice) = e.split_once('=')?;
        if site_key(site.trim()) != key {
            return None;
        }
        match choice.trim().to_ascii_lowercase().as_str() {
            "chrome" => Some(CHROME_UA.to_owned()),
            "custom" if !custom.trim().is_empty() => Some(custom.trim().to_owned()),
            _ => None,
        }
    })
}

/// Before a main-frame navigation: the page takes the user agent of the site it goes to.
pub fn apply_agent(cx: &AppContext, page: &WebKitPage, url: &Url) {
    let Some(host) = url.host_str() else { return };
    let s = cx.settings.borrow();
    let ua = agent_for(&s.get(&keys().agents), &s.get(&keys().custom_agent), host);
    page.set_custom_user_agent(ua.as_deref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_steps_follow_the_switches() {
        assert!(quit_steps(false, false, false).is_empty());
        assert_eq!(quit_steps(true, false, false), [Step::History]);
        let all = quit_steps(true, true, true);
        assert_eq!(all.len(), 3);
        assert!(matches!(&all[0], Step::Remove { kinds, hosts: None } if kinds.contains(&DataKind::Cookies) && !kinds.contains(&DataKind::DiskCache)));
        assert!(matches!(&all[1], Step::Remove { kinds, .. } if kinds.contains(&DataKind::DiskCache) && !kinds.contains(&DataKind::Cookies)));
    }

    #[test]
    fn signals_say_what_is_on() {
        assert_eq!(signals_script(false, false), None);
        assert!(signals_script(true, false).unwrap().contains("doNotTrack"));
        let both = signals_script(true, true).unwrap();
        assert!(both.contains("globalPrivacyControl") && both.contains("doNotTrack"));
    }

    #[test]
    fn dark_mode_is_the_global_choice_flipped_by_the_site_list() {
        let sites = vec!["www.example.com".to_owned()];
        assert!(!dark_on(false, &[], "example.com"));
        assert!(dark_on(false, &sites, "example.com"));
        assert!(!dark_on(false, &sites, "other.org"));
        assert!(dark_on(true, &[], "other.org"));
        assert!(!dark_on(true, &sites, "WWW.Example.com"));
        assert!(dark_script(true, &sites).contains("\"all\":true"));
    }

    #[test]
    fn a_site_gets_its_listed_user_agent() {
        let list = vec!["web.example.com=Chrome".to_owned(), "x.test = custom".to_owned(), "s.test=Safari".to_owned()];
        assert_eq!(agent_for(&list, "", "web.example.com"), Some(CHROME_UA.to_owned()));
        assert_eq!(agent_for(&list, "Mine/1", "x.test"), Some("Mine/1".to_owned()));
        assert_eq!(agent_for(&list, "", "x.test"), None);
        assert_eq!(agent_for(&list, "", "s.test"), None);
        assert_eq!(agent_for(&list, "", "other.org"), None);
    }
}
