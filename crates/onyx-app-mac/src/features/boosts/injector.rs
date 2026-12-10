//! Maps `onyx-tweaks` injections to the engine's user scripts, and wraps each tab's host so a
//! main-frame navigation installs the right scripts for its target URL before it commits.

use std::cell::RefCell;
use std::rc::Rc;

use onyx_engine::{
    DownloadAnswer, DownloadRequest, FilePick, JsDialog, MediaRequest, NavDecision, NavRequest, PageHost,
};
use onyx_engine_webkit::{ScriptWorld, TweakScripts, UserScriptSpec};
use onyx_tweaks::tweakset::{Injection, Kind, TweakSet, TweakSettings, World, Time, tweaks_for};
use url::Url;

/// The isolated world Boost CSS goes into, so a live edit can find and replace it.
pub const STYLE_WORLD: &str = "OnyxBoostStyle";

/// A script that puts `css` in one `<style>` of the page, making it, or replacing its text.
/// Running it again updates the style, which is how an edit shows without a reload.
pub fn style_script(css: &str) -> String {
    let css = serde_json::to_string(css).expect("a string serialises");
    format!(
        "(()=>{{const id='onyx-boost-style';let s=document.getElementById(id);\
if(!s){{s=document.createElement('style');s.id=id;\
(document.head||document.documentElement).appendChild(s);}}s.textContent={css};}})();"
    )
}

/// Removes the style [`style_script`] made.
pub const STYLE_REMOVE: &str =
    "(()=>{const s=document.getElementById('onyx-boost-style');if(s)s.remove();})();";

/// One injection as one user script: same id, world and time. A stylesheet becomes the script
/// that adds it.
pub fn spec_for(i: &Injection) -> UserScriptSpec {
    UserScriptSpec {
        id: i.id.clone(),
        source: match i.kind {
            Kind::Script => i.source.clone(),
            Kind::Style => style_script(&i.source),
        },
        world: match i.world {
            World::Page => ScriptWorld::Page,
            World::Isolated(name) => ScriptWorld::Isolated(name.to_string()),
        },
        at_start: i.time == Time::DocumentStart,
        main_frame_only: i.main_frame_only,
    }
}

/// What to inject for `url`. With Boosts switched off none of them apply, but the site tweaks do.
pub fn compute(url: &Url, s: &TweakSettings, boosts_enabled: bool, private: bool) -> TweakSet {
    if boosts_enabled {
        return tweaks_for(url, s, private);
    }
    let mut s = s.clone();
    s.boosts.clear();
    tweaks_for(url, &s, private)
}

/// Whether `action` (a feature broadcast) means a tweak or Boost setting changed.
pub fn is_tweak_change(action: &str) -> bool {
    action == "boosts.changed"
        || action
            .strip_prefix("settings.changed:")
            .is_some_and(|k| k.starts_with("tweaks.") || k.starts_with("boosts."))
}

/// Lets a redirect happen once: the redirected load must not be redirected again.
#[derive(Default)]
pub struct OnceRedirect {
    last: RefCell<Option<Url>>,
}

impl OnceRedirect {
    /// `want` is where the tweaks would send this navigation. Returns it unless this very
    /// redirect was just made. A navigation that wants none clears the memory.
    pub fn next(&self, want: Option<Url>) -> Option<Url> {
        let mut last = self.last.borrow_mut();
        match want {
            Some(u) if last.as_ref() == Some(&u) => None,
            Some(u) => {
                *last = Some(u.clone());
                Some(u)
            }
            None => {
                *last = None;
                None
            }
        }
    }
}

/// What the host needs from the app: the current settings and Boosts for one window.
pub trait Source {
    /// The tweak settings (Boosts included), whether Boosts are on, and whether this is a
    /// private window.
    fn settings(&self) -> (TweakSettings, bool, bool);
}

/// Wraps a tab's host: every method delegates, and a main-frame navigation first installs the
/// tweak scripts for its URL. Reddit's Hot redirect is answered here, once.
pub struct TweakHost {
    pub inner: Option<Rc<dyn PageHost>>,
    pub scripts: TweakScripts,
    pub source: Rc<dyn Source>,
    pub redirect: OnceRedirect,
    /// The window, for the toast when a saved image or video lands.
    pub window: u64,
}

impl TweakHost {
    fn install(&self, url: &Url) -> Option<Url> {
        let (s, enabled, private) = self.source.settings();
        let set = compute(url, &s, enabled, private);
        let specs: Vec<UserScriptSpec> = set.injections.iter().map(spec_for).collect();
        self.scripts.set(&specs);
        self.redirect.next(set.redirect)
    }
}

impl PageHost for TweakHost {
    fn decide_navigation(&self, req: &NavRequest) -> NavDecision {
        let decision = self
            .inner
            .as_ref()
            .map_or(NavDecision::Allow, |h| h.decide_navigation(req));
        if req.main_frame
            && decision == NavDecision::Allow
            && let Some(to) = self.install(&req.url)
        {
            return NavDecision::Load(to);
        }
        decision
    }

    fn exempt_from_blocking(&self, url: &Url) -> bool {
        self.inner.as_ref().is_some_and(|h| h.exempt_from_blocking(url))
    }

    fn lighter(&self, url: &Url) -> bool {
        self.inner.as_ref().is_some_and(|h| h.lighter(url))
    }

    fn cosmetic_script(&self, url: &Url, reply: Box<dyn FnOnce(Option<String>)>) {
        match &self.inner {
            Some(h) => h.cosmetic_script(url, reply),
            None => reply(None),
        }
    }

    fn media_capture(&self, req: MediaRequest, reply: Box<dyn FnOnce(bool)>) {
        match &self.inner {
            Some(h) => h.media_capture(req, reply),
            None => reply(false),
        }
    }

    fn autoplay(&self, url: &Url) -> onyx_engine::Autoplay {
        self.inner
            .as_ref()
            .map_or(onyx_engine::Autoplay::AllowAll, |h| h.autoplay(url))
    }

    fn cert_exception(&self, host: &str, port: u16) -> bool {
        self.inner.as_ref().is_some_and(|h| h.cert_exception(host, port))
    }

    fn note_hsts(&self, host: &str, header: &str) {
        if let Some(h) = &self.inner {
            h.note_hsts(host, header);
        }
    }

    fn download(&self, req: DownloadRequest, reply: Box<dyn FnOnce(DownloadAnswer)>) {
        // A save from the photo and video button: remember where the file goes, for the toast.
        let ours = super::social_save::take(&req.url);
        let reply: Box<dyn FnOnce(DownloadAnswer)> = if ours {
            Box::new(move |answer| {
                if let DownloadAnswer::Save(p) = &answer {
                    super::social_save::mark(p.clone());
                }
                reply(answer)
            })
        } else {
            reply
        };
        match &self.inner {
            Some(h) => h.download(req, reply),
            None => reply(DownloadAnswer::Cancel),
        }
    }

    fn download_finished(&self, path: &std::path::Path, result: Result<(), String>) {
        let ok = result.is_ok();
        if let Some(h) = &self.inner {
            h.download_finished(path, result);
        }
        if let Some(text) = super::social_save::finished(path, ok)
            && let Some(b) = crate::features::window::find(self.window)
        {
            b.toast(&text);
        }
    }

    fn pick_files(&self, req: FilePick, reply: Box<dyn FnOnce(Option<Vec<std::path::PathBuf>>)>) {
        match &self.inner {
            Some(h) => h.pick_files(req, reply),
            None => reply(None),
        }
    }

    fn js_dialog(&self, req: JsDialog, reply: Box<dyn FnOnce(Option<String>)>) {
        match &self.inner {
            Some(h) => h.js_dialog(req, reply),
            None => reply(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_tweaks::Boost;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn injector_maps_injection_to_spec_one_to_one() {
        let s = TweakSettings {
            reddit_sort_hot: true,
            sponsor_block_enabled: true,
            ..Default::default()
        };
        let set = tweaks_for(&u("https://www.reddit.com/r/rust/"), &s, false);
        assert_eq!(set.injections.len(), 1);
        let spec = spec_for(&set.injections[0]);
        assert_eq!(spec.id, "reddit-tweaks");
        assert_eq!(spec.world, ScriptWorld::Page);
        assert!(spec.at_start && spec.main_frame_only);
        let mut b = Boost::new("example.com");
        b.dark_page = true;
        b.script = "1".into();
        b.script_enabled = true;
        let s = TweakSettings {
            boosts: vec![b],
            ..Default::default()
        };
        let set = tweaks_for(&u("https://example.com/"), &s, false);
        let specs: Vec<_> = set.injections.iter().map(spec_for).collect();
        assert_eq!(specs[0].world, ScriptWorld::Isolated("OnyxBoostStyle".into()));
        assert!(specs[0].source.contains("onyx-boost-style"));
        assert!(specs[0].at_start);
        assert_eq!(specs[1].world, ScriptWorld::Isolated("OnyxBoostScript".into()));
        assert!(!specs[1].at_start);
        assert_eq!(specs[1].source, set.injections[1].source);
    }

    #[test]
    fn style_world_matches_the_crate() {
        let mut b = Boost::new("example.com");
        b.brightness = 0.5;
        let s = TweakSettings {
            boosts: vec![b],
            ..Default::default()
        };
        let set = tweaks_for(&u("https://example.com/"), &s, false);
        assert_eq!(set.injections[0].world, World::Isolated(STYLE_WORLD));
    }

    #[test]
    fn private_window_skips_anonymous_disabled_boost() {
        let mut b = Boost::new("example.com");
        b.dark_page = true;
        b.disable_on_anonymous = true;
        let s = TweakSettings {
            boosts: vec![b],
            ..Default::default()
        };
        assert!(compute(&u("https://example.com/"), &s, true, true).injections.is_empty());
        assert_eq!(compute(&u("https://example.com/"), &s, true, false).injections.len(), 1);
    }

    #[test]
    fn boosts_disabled_key_yields_nothing_but_keeps_site_tweaks() {
        let mut b = Boost::new("www.reddit.com");
        b.dark_page = true;
        let s = TweakSettings {
            boosts: vec![b],
            reddit_sort_hot: true,
            ..Default::default()
        };
        let set = compute(&u("https://www.reddit.com/"), &s, false, false);
        let ids: Vec<_> = set.injections.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["reddit-tweaks"]);
    }

    #[test]
    fn non_http_url_gets_nothing() {
        let mut b = Boost::new("example.com");
        b.dark_page = true;
        let s = TweakSettings {
            boosts: vec![b],
            ..Default::default()
        };
        assert_eq!(compute(&u("file:///a.html"), &s, true, false), TweakSet::default());
        assert_eq!(compute(&u("onyx://settings"), &s, true, false), TweakSet::default());
    }

    #[test]
    fn zaps_become_hide_rules_and_bait_is_dropped() {
        let mut b = Boost::new("example.com");
        b.zaps = vec![".ad".into(), "a{b}".into()];
        let s = TweakSettings {
            boosts: vec![b],
            ..Default::default()
        };
        let set = compute(&u("https://example.com/"), &s, true, false);
        let css = &set.injections[0].source;
        assert!(css.contains(".ad { display: none !important; }"));
        assert!(!css.contains("a{b}"));
    }

    #[test]
    fn changed_key_triggers_reinject() {
        assert!(is_tweak_change("settings.changed:tweaks.youtube.hide_shorts"));
        assert!(is_tweak_change("settings.changed:boosts.enabled"));
        assert!(is_tweak_change("boosts.changed"));
        assert!(!is_tweak_change("settings.changed:ui.font"));
        assert!(!is_tweak_change("fonts.changed"));
    }

    #[test]
    fn reddit_redirect_applies_once() {
        let r = OnceRedirect::default();
        let hot = u("https://www.reddit.com/r/rust/hot/");
        assert_eq!(r.next(Some(hot.clone())), Some(hot.clone()));
        // The redirected load wants nothing: allowed, and the memory clears.
        assert_eq!(r.next(None), None);
        assert_eq!(r.next(Some(hot.clone())), Some(hot.clone()));
        // The same redirect asked for again at once is refused (a loop).
        assert_eq!(r.next(Some(hot)), None);
    }
}
