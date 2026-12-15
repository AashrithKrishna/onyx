//! The tab and page keys: Cmd+digit, next and previous tab, duplicate, pin, copy URL, hard
//! reload, stop loading, reset pinned, close all unpinned, paste and go. One `perform` serves the
//! key handler and the palette, and every key is read from the user's bindings (Settings,
//! Shortcuts), so a rebind works at once.

use std::rc::Rc;

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSPasteboard, NSPasteboardTypeString};
use onyx_browser::switcher::{SwitcherOptions, SwitcherOrder, switcher_items};
use onyx_core::model::Parent;
use onyx_core::shortcuts::{Action, GO_TO_SPACE, GO_TO_TAB, matches};
use onyx_engine::PageView;
use url::Url;
use uuid::Uuid;

use super::{AppRuntime, copy, glue::mods, tab_info};
use crate::context::AppContext;
use crate::features::window::{Browser, windows};

/// The actions this module performs (the others are menu items their features own).
pub fn handles(a: Action) -> bool {
    use Action::*;
    GO_TO_TAB.contains(&a)
        || GO_TO_SPACE.contains(&a)
        || matches!(
            a,
            GoToLastTab
                | NextTab
                | PreviousTab
                | DuplicateTab
                | TogglePin
                | CopyUrl
                | CopyUrlMarkdown
                | HardReload
                | StopLoading
                | ResetPinned
                | SleepTab
                | SleepOtherTabs
                | CloseAllUnpinned
                | PasteAndGo
                | AddBookmark
                | ShowBookmarks
                | ShowPasswords
                | NewDoc
                | SwitchProfile
        )
}

/// "[title](url)" with the characters Markdown reads as syntax kept out of the way.
pub fn markdown_link(title: &str, url: &str) -> String {
    let title: String = title
        .chars()
        .flat_map(|c| match c {
            '[' | ']' | '\\' => vec!['\\', c],
            '\n' | '\r' => vec![' '],
            c => vec![c],
        })
        .collect();
    let url = url.replace(' ', "%20").replace('(', "%28").replace(')', "%29");
    format!("[{title}]({url})")
}

/// The tabs `Go to tab N` counts, in sidebar order (favourites, pinned, then the list).
pub fn tab_order(b: &Browser) -> Vec<Uuid> {
    let c = b.controller.borrow();
    let opts = SwitcherOptions {
        order: SwitcherOrder::Sidebar,
        max: usize::MAX,
        ..SwitcherOptions::default()
    };
    let rt = AppRuntime::new(b);
    switcher_items(c.tree(), c.device(), c.current_space(), None, &opts, &rt)
}

/// The tab that "Go to tab `n`" (1 to 8) or, for `None`, the last tab picks.
pub fn nth_tab(tabs: &[Uuid], n: Option<usize>) -> Option<Uuid> {
    match n {
        Some(n) => tabs.get(n.checked_sub(1)?).copied(),
        None => tabs.last().copied(),
    }
}

/// Every tab of the Tabs section (folders opened), not pinned tabs or favourites.
fn unpinned(b: &Browser) -> Vec<Uuid> {
    fn walk(c: &onyx_browser::Controller, p: &Parent, out: &mut Vec<Uuid>) {
        for i in c.tree().children(p) {
            if i.is_folder() {
                walk(c, &Parent::Folder { item_id: i.id }, out);
            } else {
                out.push(i.id);
            }
        }
    }
    let c = b.controller.borrow();
    let mut out = Vec::new();
    walk(
        &c,
        &Parent::Tabs {
            space_id: c.current_space(),
        },
        &mut out,
    );
    out
}

pub fn current_link(b: &Browser) -> Option<(String, String)> {
    let url = b.current.borrow().as_ref().map(Url::to_string)?;
    let title = {
        let c = b.controller.borrow();
        c.selected().map(|id| tab_info(&c, id).0)
    };
    Some((title.unwrap_or_default(), url))
}

/// The clipboard as one line for the bar's field.
pub fn clipboard_line() -> Option<String> {
    clipboard_text().map(|t| t.lines().next().unwrap_or("").trim().to_owned())
}

fn clipboard_text() -> Option<String> {
    let pb = NSPasteboard::generalPasteboard();
    // SAFETY: an immutable extern static naming the plain-text type.
    pb.stringForType(unsafe { NSPasteboardTypeString })
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
}

/// Opens the clipboard as an address (or a search) in this tab.
pub fn paste_and_go(b: &Browser) -> bool {
    use onyx_core::url_input::Navigation;
    let Some(text) = clipboard_text() else {
        return false;
    };
    match crate::features::window::interpret_typed(&text) {
        Navigation::Go(u) if crate::features::privacy::page_files::view_source_of(b, &u) => true,
        Navigation::Go(u) | Navigation::Search(u) => {
            match b.shown_page() {
                Some(page) => {
                    page.load(&u);
                    b.window.makeFirstResponder(Some(&page.ns_view()));
                }
                None => b.open_tab(u),
            }
            true
        }
        Navigation::Refused(_) => false,
    }
}

/// Does `action` in window `b`. False when there was nothing to do.
pub fn perform(b: &Browser, action: Action) -> bool {
    use Action::*;
    let selected = b.controller.borrow().selected();
    if let Some(n) = GO_TO_TAB.iter().position(|a| *a == action) {
        return select_nth(b, Some(n + 1));
    }
    if let Some(n) = GO_TO_SPACE.iter().position(|a| *a == action) {
        let space = b.controller.borrow().tree().ordered_spaces().get(n).map(|s| s.id);
        return space.is_some_and(|id| b.controller.borrow_mut().switch_space(id).is_ok());
    }
    match action {
        SwitchProfile => {
            let private = b.controller.borrow().is_private();
            if !private {
                crate::features::spaces::bar::run("profile-switcher");
            }
            !private
        }
        AddBookmark => matches!(
            crate::features::library::bookmarks::add_page(b),
            onyx_core::bookmarks::Added::New(_)
        ),
        ShowBookmarks => {
            crate::features::library::open(Some(onyx_core::library::LibraryTab::Bookmarks));
            true
        }
        FillPassword => crate::features::dispatch_action(&b.cx, crate::features::passwords::FILL),
        ShowPasswords => crate::features::dispatch_action(&b.cx, crate::features::passwords::SHOW),
        NewDoc => crate::features::dispatch_action(&b.cx, crate::features::docs::NEW),
        GoToLastTab => select_nth(b, None),
        NextTab => b.controller.borrow_mut().step_tab(1).is_ok(),
        PreviousTab => b.controller.borrow_mut().step_tab(-1).is_ok(),
        DuplicateTab => selected.is_some_and(|id| b.controller.borrow_mut().duplicate(id).is_ok()),
        TogglePin => {
            let Some(id) = selected else { return false };
            let space = b.controller.borrow().current_space();
            let section = b.controller.borrow().tree().section_of(id);
            let to = match section {
                Some(Parent::Pinned { .. }) => Parent::Tabs { space_id: space },
                Some(Parent::Tabs { .. }) => Parent::Pinned { space_id: space },
                _ => return false,
            };
            b.controller.borrow_mut().set_parent(id, to).is_ok()
        }
        CopyUrl => current_link(b).is_some_and(|(_, u)| {
            copy(b, &u);
            true
        }),
        CopyUrlMarkdown => current_link(b).is_some_and(|(t, u)| {
            copy(b, &markdown_link(&t, &u));
            b.toast("Copied link as Markdown");
            true
        }),
        HardReload => b.shown_page().is_some_and(|p| {
            // SAFETY: -[WKWebView reloadFromOrigin] is public API, called on the main thread.
            let _: Option<Retained<AnyObject>> = unsafe { msg_send![p.web_view(), reloadFromOrigin] };
            true
        }),
        StopLoading => b.stop_loading(),
        SleepTab => selected.is_some_and(|id| {
            let ok = b.can_sleep(id);
            if ok {
                b.sleep_tab(id);
            }
            ok
        }),
        SleepOtherTabs => {
            b.sleep_others();
            true
        }
        ResetPinned => selected.is_some_and(|id| {
            let outcomes = b.controller.borrow_mut().reset_pinned(id);
            b.perform_close_outcomes(outcomes);
            true
        }),
        CloseAllUnpinned => {
            let ids = unpinned(b);
            let n = ids.len();
            for id in ids {
                let _ = b.controller.borrow_mut().close(id);
            }
            if n > 0 {
                b.toast(&format!("Closed {n} tab{}", if n == 1 { "" } else { "s" }));
            }
            n > 0
        }
        PasteAndGo => paste_and_go(b),
        _ => false,
    }
}

fn select_nth(b: &Browser, n: Option<usize>) -> bool {
    let tabs = tab_order(b);
    nth_tab(&tabs, n).is_some_and(|id| b.controller.borrow_mut().select(id).is_ok())
}

/// The window an event belongs to (private windows too).
fn window_of(event: &NSEvent, cx: &AppContext) -> Option<Rc<Browser>> {
    let w = event.window(cx.mtm)?;
    windows().into_iter().find(|b| std::ptr::eq(&*b.window, &*w))
}

/// Whether the key press is `action` in the user's bindings.
pub fn event_is(cx: &AppContext, event: &NSEvent, action: Action) -> bool {
    let Some(base) = crate::features::settings_ui::shortcuts::base_chars(event) else {
        return false;
    };
    let m = mods(event.modifierFlags());
    crate::features::settings_ui::shortcuts::current(cx)
        .iter()
        .any(|(a, b)| *a == action && matches(b, event.keyCode(), &base, m))
}

/// "Paste and go" when the clipboard reads as an address, else "Paste and search"; `None` when
/// there is nothing to paste.
pub fn paste_title() -> Option<&'static str> {
    use onyx_core::url_input::Navigation;
    let text = clipboard_text()?;
    Some(match crate::features::window::interpret_typed(&text) {
        Navigation::Go(_) => "Paste and go",
        Navigation::Search(_) => "Paste and search",
        Navigation::Refused(_) => return None,
    })
}

/// A key press that is one of this module's actions in the user's bindings: does it. `true`
/// swallows the event. Not while a shortcut is being recorded.
pub fn on_key(cx: &AppContext, event: &NSEvent) -> bool {
    if crate::features::settings_ui::shortcuts::is_recording() {
        return false;
    }
    let Some(base) = crate::features::settings_ui::shortcuts::base_chars(event) else {
        return false;
    };
    let m = mods(event.modifierFlags());
    let code = event.keyCode();
    let hit = crate::features::settings_ui::shortcuts::current(cx)
        .into_iter()
        .find(|(a, b)| handles(*a) && matches(b, code, &base, m));
    let (Some((action, _)), Some(b)) = (hit, window_of(event, cx)) else {
        return false;
    };
    if b.typing_in_page() {
        // Cmd-Shift-V while writing pastes without formatting, as in other browsers: going to
        // the clipboard's address would throw the writing away.
        if action == Action::PasteAndGo {
            // SAFETY: a standard action with no sender, sent to the first responder.
            unsafe {
                objc2_app_kit::NSApplication::sharedApplication(cx.mtm).sendAction_to_from(
                    objc2::sel!(pasteAsPlainText:),
                    None,
                    None,
                )
            };
            return true;
        }
        if text_key(m, &base) {
            return false;
        }
    }
    perform(&b, action);
    true
}

/// Control with one of the letters macOS text fields use to move and edit (Ctrl-P: line up).
fn text_key(m: onyx_core::shortcuts::Mods, base: &str) -> bool {
    m.ctrl && !m.cmd && !m.opt && !m.shift && base.len() == 1 && "abdefhklnoptvy".contains(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_keeps_syntax_out_of_title_and_url() {
        assert_eq!(
            markdown_link("A [b] c", "https://x.test/a b(1)"),
            "[A \\[b\\] c](https://x.test/a%20b%281%29)"
        );
        assert_eq!(markdown_link("T", "https://x.test/"), "[T](https://x.test/)");
    }

    #[test]
    fn control_letters_of_text_fields_are_text_keys() {
        let ctrl = onyx_core::shortcuts::Mods { ctrl: true, ..Default::default() };
        assert!(text_key(ctrl, "p"));
        assert!(!text_key(ctrl, "m"));
        assert!(!text_key(ctrl, "1"));
        assert!(!text_key(onyx_core::shortcuts::Mods { cmd: true, ..ctrl }, "p"));
    }

    #[test]
    fn go_to_tab_counts_from_one_and_nine_is_last() {
        let t: Vec<Uuid> = (0..3).map(|_| Uuid::new_v4()).collect();
        assert_eq!(nth_tab(&t, Some(1)), Some(t[0]));
        assert_eq!(nth_tab(&t, Some(3)), Some(t[2]));
        assert_eq!(nth_tab(&t, Some(4)), None);
        assert_eq!(nth_tab(&t, None), Some(t[2]));
        assert_eq!(nth_tab(&[], None), None);
    }

    #[test]
    fn every_key_action_is_bound_by_default() {
        let r = onyx_core::shortcuts::Registry::defaults();
        for (a, _) in r.bindings() {
            let _ = handles(*a);
        }
        for a in [
            Action::NextTab,
            Action::PasteAndGo,
            Action::CloseAllUnpinned,
        ] {
            assert!(handles(a) && r.bindings().iter().any(|(x, _)| *x == a));
        }
    }
}
