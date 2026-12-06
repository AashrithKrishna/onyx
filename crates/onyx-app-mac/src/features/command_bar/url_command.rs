//! `onyx://open`, `onyx://search` and `onyx://space`: what `Browser::open_urls` hands over when
//! the system or a launcher opens an Onyx link. Off until `links.onyx_urls` is on.

use onyx_core::url_command::{Action, UrlCommand, is_same_page, match_space, parse};
use url::Url;
use uuid::Uuid;

use crate::features::window::Browser;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The setting is off.
    Off,
    /// Not a command Onyx knows, or it names a space that doesn't exist.
    Refused(String),
    Done,
}

fn spaces(b: &Browser) -> Vec<(Uuid, String)> {
    let c = b.controller.borrow();
    c.tree()
        .ordered_spaces()
        .iter()
        .map(|s| (s.id, s.name.clone()))
        .collect()
}

/// A tab of the current space already on `url`.
fn existing_tab(b: &Browser, url: &Url) -> Option<Uuid> {
    let ids: Vec<Uuid> = {
        let c = b.controller.borrow();
        let space = c.current_space();
        c.tree()
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none() && c.tree().space_id_of(i.id) == Some(space))
            .map(|i| i.id)
            .collect()
    };
    ids.into_iter().find(|&id| {
        let live = b.page_url(id);
        let stored = b.controller.borrow().tree().item(id).and_then(|i| i.url().cloned());
        live.or(stored).is_some_and(|u| is_same_page(&u, url))
    })
}

fn run(b: &Browser, cmd: UrlCommand) -> Outcome {
    let named = cmd.space.is_some();
    if let Some(name) = &cmd.space {
        let Some(id) = match_space(name, &spaces(b)) else {
            return Outcome::Refused(format!("No space called {name}"));
        };
        if b.controller.borrow_mut().switch_space(id).is_err() {
            return Outcome::Refused(format!("Couldn't switch to {name}"));
        }
    }
    let open = |u: Url| {
        if named || !crate::features::new_tab_request(&b.cx, &u) {
            b.open_tab(u);
        }
    };
    match cmd.action {
        Action::SwitchSpace => {}
        Action::Open { url, reuse } => match reuse.then(|| existing_tab(b, &url)).flatten() {
            Some(id) => {
                let _ = b.controller.borrow_mut().select(id);
            }
            None => open(url),
        },
        Action::Search(q) => match crate::features::window::typed_search_url(&q) {
            Some(u) => open(u),
            None => return Outcome::Refused("No search engine to use".into()),
        },
    }
    Outcome::Done
}

/// Handles `link` in `b`; tells the user when it does nothing.
pub fn handle(b: &Browser, link: &str) -> Outcome {
    let on = super::keys_get(|k, s| s.get(&k.onyx_urls)).unwrap_or(false);
    let outcome = if !on {
        Outcome::Off
    } else {
        match Url::parse(link).ok().and_then(|u| parse(&u)) {
            Some(cmd) => run(b, cmd),
            None => Outcome::Refused("Onyx doesn't know that link".into()),
        }
    };
    match &outcome {
        Outcome::Off => b.toast("onyx:// links are off. Turn them on in Settings, Links."),
        Outcome::Refused(why) => b.toast(why),
        Outcome::Done => {}
    }
    outcome
}
