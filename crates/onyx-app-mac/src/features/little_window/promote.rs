//! Promote a Little window to a tab: the live page moves into a tab of a regular window with
//! no reload (scroll position and form state stay), then the panel closes without taking
//! the page with it and without giving focus back.

use objc2_app_kit::NSApplication;
use onyx_browser::windows::link_window_kind;
use onyx_core::model::SidebarSection;
use url::Url;
use uuid::Uuid;

use crate::features::window::{Browser, SyncKind, find, open_window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromoteTarget {
    /// The space the Little window borrowed.
    SameWindow,
    Space(Uuid),
    NewWindow,
}

/// Where the tab goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// A tab in the window the Little window came from, in this space.
    InHost(Uuid),
    /// A tab in a new regular window, in this space.
    InNewWindow(Uuid),
}

/// What the source window is now: gone, private, or a regular window that is still open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Gone,
    Private,
    Regular,
}

/// A private window never takes the tab; a window that has gone is replaced by a new regular one.
pub fn resolve(target: PromoteTarget, host: Host, source_space: Uuid) -> Plan {
    let space = match target {
        PromoteTarget::Space(s) => s,
        _ => source_space,
    };
    match (target, host) {
        (PromoteTarget::NewWindow, _) | (_, Host::Gone | Host::Private) => Plan::InNewWindow(space),
        _ => Plan::InHost(space),
    }
}

/// The spaces "Open in…" offers: every space but the source one, in order.
pub fn other_spaces(all: &[(Uuid, String)], source: Uuid) -> Vec<(Uuid, String)> {
    all.iter().filter(|(id, _)| *id != source).cloned().collect()
}

/// Moves the Little window's page into a new tab. Does nothing if the window has no page.
pub fn to_tab(id: Uuid, target: PromoteTarget) {
    let Some(little) = super::panel::get(id) else {
        return;
    };
    let Some(url) = little.url() else { return };
    let host = match find(little.host) {
        None => Host::Gone,
        Some(b) if b.sync == SyncKind::Private => Host::Private,
        Some(_) => Host::Regular,
    };
    let browser = match resolve(target, host, little.source_space) {
        Plan::InHost(_) => find(little.host),
        Plan::InNewWindow(space) => {
            let kind = new_window_kind(&little);
            open_window(kind, Some(space)).or_else(|| open_window(SyncKind::Synced, Some(space)))
        }
    };
    let Some(b) = browser else { return };
    let space = match resolve(target, host, little.source_space) {
        Plan::InHost(s) | Plan::InNewWindow(s) => s,
    };
    let Some(page) = little.take_page() else {
        return;
    };
    let tab = new_tab(&b, space, &url, &little.title());
    if let Some(tab) = tab {
        b.adopt_moved_page(tab, page, url);
    }
    little.promoted.set(true);
    little.panel.close();
    b.window.makeKeyAndOrderFront(None);
    NSApplication::sharedApplication(b.cx.mtm).activate();
}

/// The kind "Open in new window" makes: the link rule (`sync.link_in_unsynced`).
fn new_window_kind(_l: &super::panel::Little) -> SyncKind {
    let Some(cx) = crate::context::context() else {
        return SyncKind::Synced;
    };
    let (enabled, link_unsynced) = super::sync_flags(&cx);
    link_window_kind(enabled, link_unsynced)
}

/// Makes a tab for the page in `space` of `b`, selects it and returns its id.
fn new_tab(b: &Browser, space: Uuid, url: &Url, title: &str) -> Option<Uuid> {
    let mut c = b.controller.borrow_mut();
    if c.current_space() != space {
        let _ = c.switch_space(space);
    }
    c.new_tab(url.clone(), title, SidebarSection::Tabs).ok()?;
    c.selected()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn promote_target_resolution() {
        let src = id(1);
        let other = id(2);
        // Same window, still open: a tab in the source space.
        assert_eq!(
            resolve(PromoteTarget::SameWindow, Host::Regular, src),
            Plan::InHost(src)
        );
        // The source window is gone: a new regular window.
        assert_eq!(
            resolve(PromoteTarget::SameWindow, Host::Gone, src),
            Plan::InNewWindow(src)
        );
        // A private window never takes the tab, whichever target.
        for t in [
            PromoteTarget::SameWindow,
            PromoteTarget::Space(other),
            PromoteTarget::NewWindow,
        ] {
            assert!(matches!(resolve(t, Host::Private, src), Plan::InNewWindow(_)), "{t:?}");
        }
        assert_eq!(
            resolve(PromoteTarget::Space(other), Host::Regular, src),
            Plan::InHost(other)
        );
        assert_eq!(
            resolve(PromoteTarget::NewWindow, Host::Regular, src),
            Plan::InNewWindow(src)
        );
    }

    #[test]
    fn promote_does_not_restore_focus() {
        use onyx_browser::little::{PreviousApp, should_return_focus};
        let prev = PreviousApp {
            pid: 5,
            bundle_id: None,
        };
        // `to_tab` sets `promoted` before closing, so focus stays with Onyx.
        assert!(should_return_focus(Some(&prev), 1, true, true, false, false));
        assert!(!should_return_focus(Some(&prev), 1, true, true, true, false));
    }

    #[test]
    fn open_in_lists_other_spaces_only() {
        let all = vec![
            (id(1), "Home".to_string()),
            (id(2), "Work".to_string()),
            (id(3), "Play".to_string()),
        ];
        let others = other_spaces(&all, id(2));
        assert_eq!(
            others.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(),
            ["Home", "Play"]
        );
        assert_eq!(other_spaces(&all[..1], id(1)), vec![]);
    }
}
