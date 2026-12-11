//! Duplicate tabs in a window: the "Already open in <space>" note when a page that is open
//! is opened again, and the "Close duplicate tabs" command. The policy is `onyx_browser::dupes`.

use onyx_browser::dupes::{self, Entry};
use onyx_core::model::Parent;
use url::Url;
use uuid::Uuid;

use crate::features::window::Browser;

/// Every web tab of the window as the duplicate policy wants it. Pinned tabs and favourites
/// count as on screen, so they are kept and never closed as copies.
fn entries(b: &Browser) -> Vec<(Entry, Url)> {
    let Ok(c) = b.controller.try_borrow() else { return Vec::new() };
    let shown = b.shown();
    c.tree()
        .items
        .iter()
        .filter(|i| i.deleted_at.is_none() && !i.is_folder())
        .filter_map(|i| {
            let url = c.tab_url(i.id).filter(|u| matches!(u.scheme(), "http" | "https"))?;
            let space = c.tree().space_id_of(i.id)?;
            let kept = matches!(c.tree().section_of(i.id), Some(Parent::Pinned { .. } | Parent::Favorites { .. }));
            let entry = Entry {
                id: i.id,
                store: c.tree().store_of(space)?,
                last_used: crate::features::sleeper::coord(|k| k.last_used(i.id)).flatten().unwrap_or(0.0),
                awake: b.is_awake(i.id),
                visible: kept || shown == Some(i.id),
            };
            Some((entry, url))
        })
        .collect()
}

/// An open tab already showing `url` in the current space's profile, and the name of its space.
/// Call it before opening the page.
pub fn already_open(b: &Browser, url: &Url) -> Option<(Uuid, String)> {
    let store = {
        let c = b.controller.try_borrow().ok()?;
        c.tree().store_of(c.current_space())?
    };
    let id = dupes::existing(&entries(b), store, url)?;
    let c = b.controller.try_borrow().ok()?;
    let name = c.tree().space(c.tree().space_id_of(id)?)?.name.clone();
    Some((id, name))
}

/// "Already open in Work · Switch", after the page was opened again.
pub fn announce(b: &Browser, found: Option<(Uuid, String)>) {
    if let Some((id, space)) = found {
        b.toast_with_switch(&format!("Already open in {space}"), id);
    }
}

/// "Close duplicate tabs": every copy of an open page but the one on screen or used last. They
/// go to the closed list, so the note's Undo (or Reopen closed tab) brings them back.
pub fn close_duplicates(b: &Browser) {
    let ids = dupes::closable(&dupes::groups(&entries(b)));
    if ids.is_empty() {
        return b.toast("There are no duplicate tabs.");
    }
    let n = ids.len();
    super::bulk::begin_batch(b);
    super::bulk::close_many(b, ids.clone());
    // Closed on the spot (no question asked): say so; a question's own close speaks for itself.
    let done = b.controller.borrow().tree().item(ids[0]).is_none_or(|i| i.deleted_at.is_some());
    if done {
        super::bulk::end_batch(b, n);
        b.toast_with_undo(&if n == 1 { "1 duplicate tab closed".to_owned() } else { format!("{n} duplicate tabs closed") });
    }
}
