//! Maps a link click or a context-menu item to the part that handles it. Peek and split view
//! register here at install; step 12's Little window registers `ClickAction::LittleWindow`
//! and the context actions it wants, without editing this file.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use dispatch2::DispatchQueue;
use onyx_browser::click::{Activation, ClickAction, ClickContext, LinkKeys, Mods, PeekKeys};
use onyx_core::model::Parent;
use onyx_engine::link::{ContextAction, LinkClick, LinkDecision, LinkRouter};
use onyx_settings::Registry as Settings;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::{find, for_context};

pub type ClickHandler = Rc<dyn Fn(&AppContext, &LinkClick, Uuid)>;
/// Returns true when it handled the action.
pub type ContextHandler = Rc<dyn Fn(&AppContext, &ContextAction, Uuid) -> bool>;

thread_local! {
    static KEYS: OnceCell<(LinkKeys, PeekKeys)> = const { OnceCell::new() };
    static CLICKS: RefCell<HashMap<ClickAction, ClickHandler>> = RefCell::default();
    static CONTEXT: RefCell<Vec<ContextHandler>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn register_settings(settings: &mut Settings) {
    let keys = onyx_browser::click::register(settings);
    KEYS.with(|k| {
        let _ = k.set(keys);
    });
}

/// `peek.*` settings, read with `f`.
pub(crate) fn peek_setting<T>(cx: &AppContext, f: impl Fn(&PeekKeys, &Settings) -> T) -> Option<T> {
    KEYS.with(|k| k.get().map(|(_, p)| f(p, &cx.settings.borrow())))
}

/// Handles `action` clicks; replaces an earlier handler for it.
pub fn register(action: ClickAction, handler: ClickHandler) {
    CLICKS.with(|c| c.borrow_mut().insert(action, handler));
}

/// Handles context-menu actions; asked before the built-in ones, newest first.
#[allow(dead_code, reason = "step 12's Little window registers here")]
pub fn register_context(handler: ContextHandler) {
    CONTEXT.with(|c| c.borrow_mut().insert(0, handler));
}

fn handler(action: ClickAction) -> Option<ClickHandler> {
    CLICKS.with(|c| c.borrow().get(&action).cloned())
}

/// The router for tab `tab`'s page in `cx`'s window.
pub fn router_for(cx: &AppContext, tab: Uuid) -> Rc<dyn LinkRouter> {
    Rc::new(TabRouter {
        window: for_context(cx).map_or(0, |b| b.id),
        tab,
    })
}

struct TabRouter {
    window: u64,
    tab: Uuid,
}

/// Runs `f` with the window's context on the next runloop turn: WebKit is mid-callback now.
fn later(window: u64, f: impl FnOnce(&AppContext) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(b) = find(window) {
            f(&b.cx);
        }
    });
}

impl TabRouter {
    fn decide(&self, cx: &AppContext, click: &LinkClick) -> ClickAction {
        let Some((links, peek_on)) = KEYS.with(|k| {
            k.get().map(|(l, p)| {
                let s = cx.settings.borrow();
                (
                    [&l.peek, &l.split, &l.little_window].map(|k| Activation::parse(&s.get(k))),
                    s.get(&p.favourite_links),
                )
            })
        }) else {
            return ClickAction::Default;
        };
        let c = cx.controller.borrow();
        let ctx = ClickContext {
            mods: Mods {
                cmd: click.mods.cmd,
                opt: click.mods.opt,
                ctrl: click.mods.ctrl,
                shift: click.mods.shift,
            },
            from_favourite: matches!(c.tree().section_of(self.tab), Some(Parent::Favorites { .. })),
            same_site: click
                .source
                .as_ref()
                .is_some_and(|s| onyx_browser::click::same_site(&click.url, s)),
            private: c.is_private(),
        };
        let [peek, split, little] = &links;
        onyx_browser::click::route(
            &ctx,
            peek,
            split,
            little,
            peek_on,
            handler(ClickAction::LittleWindow).is_some(),
        )
    }
}

impl LinkRouter for TabRouter {
    fn route(&self, click: &LinkClick) -> LinkDecision {
        let Some(b) = find(self.window) else {
            return LinkDecision::Default;
        };
        // Pages may only open ordinary web links this way.
        if !matches!(click.url.scheme(), "http" | "https") {
            return LinkDecision::Default;
        }
        let action = self.decide(&b.cx, click);
        if action == ClickAction::Default || handler(action).is_none() {
            let m = click.mods;
            if let Some(foreground) = onyx_browser::click::tab_click(m.cmd, m.opt, m.ctrl, m.shift, m.middle) {
                let (url, tab) = (click.url.clone(), self.tab);
                later(self.window, move |cx| open_tab(cx, url, tab, foreground));
                return LinkDecision::Handled;
            }
            return LinkDecision::Default;
        }
        let (click, tab) = (click.clone(), self.tab);
        later(self.window, move |cx| {
            if let Some(h) = handler(action) {
                h(cx, &click, tab);
            }
        });
        LinkDecision::Handled
    }

    fn context(&self, action: ContextAction) {
        let tab = self.tab;
        later(self.window, move |cx| context(cx, &action, tab));
    }

    fn offers_little_window(&self) -> bool {
        handler(ClickAction::LittleWindow).is_some()
    }

    fn space_choices(&self) -> Vec<(String, String)> {
        find(self.window).map(|b| crate::features::spaces::link_spaces(&b.cx)).unwrap_or_default()
    }

    fn offers_search_in_peek(&self) -> bool {
        find(self.window)
            .and_then(|b| peek_setting(&b.cx, |p, s| s.get(&p.context_search)))
            .unwrap_or(false)
    }
}

/// Opens `url` as a tab after `opener`; selects it when `foreground`.
fn open_tab(cx: &AppContext, url: url::Url, opener: Uuid, foreground: bool) {
    let opened = cx.controller.borrow_mut().open_from_link(opener, url);
    if let (Ok(new), true) = (opened, foreground) {
        let _ = cx.controller.borrow_mut().select(new);
    }
}

fn context(cx: &AppContext, action: &ContextAction, tab: Uuid) {
    let handlers = CONTEXT.with(|c| c.borrow().clone());
    if handlers.iter().any(|h| h(cx, action, tab)) {
        return;
    }
    match action {
        ContextAction::OpenInPeek(url) => super::peek::open(cx, url.clone(), tab),
        ContextAction::OpenInSplit(url) => super::split::open_in_split(cx, url.clone(), tab),
        ContextAction::OpenInSplitLeft(url) => {
            super::split::open_in_split_on(cx, url.clone(), tab, onyx_core::split::Side::Left)
        }
        ContextAction::SearchInPeek(text) => {
            if let Some(url) = crate::features::window::typed_search_url(text) {
                super::peek::open(cx, url, tab);
            }
        }
        // Handled by `spaces` (registered through `register_context`).
        ContextAction::OpenInSpace(..) => {}
        ContextAction::OpenInBackground(url) => {
            if matches!(url.scheme(), "http" | "https") {
                let _ = cx.controller.borrow_mut().open_from_link(tab, url.clone());
            }
        }
        // Until step 12 registers a window for these, they open a tab, as before.
        ContextAction::OpenInNewWindow(url) | ContextAction::OpenInLittleWindow(url) => {
            if matches!(url.scheme(), "http" | "https") {
                let opened = cx.controller.borrow_mut().open_from_link(tab, url.clone());
                if let Ok(new) = opened {
                    let _ = cx.controller.borrow_mut().select(new);
                }
            }
        }
    }
}

/// Peek and split view take their clicks.
pub(crate) fn install() {
    register(
        ClickAction::Peek,
        Rc::new(|cx, click, tab| super::peek::open(cx, click.url.clone(), tab)),
    );
    register(
        ClickAction::Split,
        Rc::new(|cx, click, tab| super::split::open_in_split(cx, click.url.clone(), tab)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_handles_only_registered_actions() {
        assert!(handler(ClickAction::LittleWindow).is_none());
        register(ClickAction::LittleWindow, Rc::new(|_, _, _| {}));
        assert!(handler(ClickAction::LittleWindow).is_some());
    }

}
