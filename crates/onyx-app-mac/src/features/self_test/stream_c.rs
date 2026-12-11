//! Stream C's checks (command bar, keys, links, Library search, bookmarks). One file, so the
//! other streams' self-test edits don't collide with it.

use super::steps::{b, cx, ctl, open};
use super::*;

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    v.extend(palette());
    v.extend(bar_text());
    v.extend(top_hit());
    v.extend(inline_completion());
    v.extend(return_opens_top_hit());
    v.extend(new_tab_row());
    v.extend(keys());
    v.extend(links());
    v.extend(bookmarks());
    v.extend(library_search());
    v.extend(site_info());
    v.extend(global_keys());
    v
}

fn palette() -> Vec<Step> {
    vec![
        step("palette", "start: the welcome tour is out of the way", 300, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(
                    r#"{"type":"finish","skipped":true}"#,
                );
            }
            pass("tour dismissed")
        }),
        step("palette", "every registered command is offered", 0, || {
            let hidden: Vec<_> = onyx_browser::commands::CommandRegistry::defaults()
                .all()
                .iter()
                .filter(|c| !crate::features::command_bar::offered(c.id))
                .map(|c| c.id)
                .collect();
            expect(hidden.is_empty(), "all 48 offered", format!("hidden: {hidden:?}"))
        }),
        step("palette", "Open Library asks the Library to open", 300, || {
            crate::features::library::close();
            crate::features::command_bar::test_run("open-library");
            pass("asked")
        }),
        step("palette", "Open Library opened the Library", 600, || {
            let a = crate::features::library::is_open();
            crate::features::library::close();
            expect(a, "Library opened from the palette", "Library did not open")
        }),
        step("palette", "Toggle Tabs on right flips the setting", 300, || {
            let key = "layout.sidebar_right";
            let before = cx().settings.borrow().value_json(key);
            crate::features::command_bar::test_run("toggle-tabs-on-right");
            let after = cx().settings.borrow().value_json(key);
            crate::features::command_bar::test_run("toggle-tabs-on-right");
            let back = cx().settings.borrow().value_json(key);
            expect(
                before != after && before == back,
                "flipped and flipped back",
                format!("before {before:?} after {after:?} back {back:?}"),
            )
        }),
        step("palette", "Sleep all tabs puts background tabs to sleep", 200, || {
            let t = open("/p?t=SleepMe", "SleepMe");
            let _ = t;
            let other = open("/p?t=Shown", "Shown");
            let _ = other;
            crate::features::command_bar::test_run("sleep-all-tabs");
            let awake = b().pages.borrow().sleepable().len();
            expect(awake == 0, "no background page left awake", format!("{awake} still awake"))
        }),
        step("palette", "open a tab to sleep", 400, || {
            let _ = open("/p?t=SleepCurrent", "SleepCurrent");
            pass("opened")
        }),
        step("palette", "Sleep this tab puts the tab you are on to sleep and shows another", 300, || {
            let Some(t) = ctl().borrow().selected() else { return fail("no tab") };
            let ok = crate::features::command_bar::test_run("sleep-this-tab");
            let moved = ctl().borrow().selected() != Some(t);
            set_id("slept tab", t);
            expect(ok && moved, "stepped aside", format!("ran {ok} moved {moved}"))
        }),
        step("palette", "the tab you were on is asleep", 100, || {
            let Some(t) = id("slept tab") else { return fail("no tab") };
            expect(!b().is_awake(t), "asleep", "still awake")
        }),
        step("palette", "Reset Pinned Tab runs on a pinned tab", 100, || {
            let t = open("/p?t=Pin", "Pin");
            let space = ctl().borrow().current_space();
            let _ = ctl().borrow_mut().set_parent(t, onyx_core::model::Parent::Pinned { space_id: space });
            let ok = crate::features::command_bar::test_run("reset-pinned-tab");
            expect(ok, "ran", "command not found")
        }),
    ]
}

use objc2_app_kit::{NSEvent, NSEventModifierFlags as F, NSEventType, NSPasteboard};
use objc2_foundation::NSString;
use onyx_core::shortcuts::{Action, Binding};

/// Sends a key press through every feature's `on_event`, as AppKit would. Never posted to the
/// system. `code` is an ANSI key code (the layout decides what it types).
fn press(code: u16, chars: &str, mods: F) -> bool {
    let ev = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown,
        objc2_foundation::NSPoint::ZERO,
        mods,
        0.0,
        b().window.windowNumber(),
        None,
        &NSString::from_str(chars),
        &NSString::from_str(chars),
        false,
        code,
    );
    let Some(ev) = ev else { return false };
    let c = cx();
    crate::features::FEATURES.iter().any(|f| f.on_event(&c, &ev))
}

const CMD: F = F::Command;
const K1: u16 = 18;
const K2: u16 = 19;
const K9: u16 = 25;
const K_LBRACKET: u16 = 33;
const K_RBRACKET: u16 = 30;

fn selected() -> Option<uuid::Uuid> {
    ctl().borrow().selected()
}

fn save_clipboard() {
    let pb = NSPasteboard::generalPasteboard();
    // SAFETY: an immutable extern static naming the plain-text type.
    let s = pb.stringForType(unsafe { objc2_app_kit::NSPasteboardTypeString });
    with(|r| r.strs.insert("clip", s.map(|s| s.to_string()).unwrap_or_default()));
}

fn restore_clipboard() {
    let s = with(|r| r.strs.get("clip").cloned().unwrap_or_default());
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: an immutable extern static naming the plain-text type.
    pb.setString_forType(&NSString::from_str(&s), unsafe { objc2_app_kit::NSPasteboardTypeString });
}

fn clipboard() -> String {
    let pb = NSPasteboard::generalPasteboard();
    // SAFETY: an immutable extern static naming the plain-text type.
    pb.stringForType(unsafe { objc2_app_kit::NSPasteboardTypeString })
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn keys() -> Vec<Step> {
    vec![
        step("keys", "Cmd+1, Cmd+2, Cmd+9, next and previous tab", 200, || {
            save_clipboard();
            for n in 0..3 {
                open(&format!("/p?t=Key{n}"), "Key");
            }
            let order = crate::features::command_bar::test_tab_order();
            if order.len() < 3 {
                return fail(format!("only {} tabs", order.len()));
            }
            let mut log = Vec::new();
            let h1 = press(K1, "1", CMD);
            log.push(selected() == Some(order[0]));
            let h2 = press(K2, "2", CMD);
            log.push(selected() == Some(order[1]));
            let h9 = press(K9, "9", CMD);
            log.push(selected() == order.last().copied());
            let hp = press(K_LBRACKET, "[", CMD | F::Shift);
            log.push(selected() == Some(order[order.len() - 2]));
            let hn = press(K_RBRACKET, "]", CMD | F::Shift);
            log.push(selected() == order.last().copied());
            expect(
                h1 && h2 && h9 && hp && hn && log.iter().all(|x| *x),
                "Cmd+1, 2, 9 and Cmd+Shift+[ ] move the selection",
                format!("handled {h1} {h2} {h9} {hp} {hn}; moved {log:?}"),
            )
        }),
        step("keys", "a rebound key works and the old one is released", 100, || {
            let order = crate::features::command_bar::test_tab_order();
            let c = cx();
            let new = Binding::cmd_opt('1');
            let ok = crate::features::settings_ui::shortcuts::rebind(&c, Action::GoToTab1, new);
            let _ = ctl().borrow_mut().select(*order.last().unwrap());
            let old_swallowed = press(K1, "1", CMD);
            let still_last = selected() == order.last().copied();
            let handled = press(K1, "1", CMD | F::Option);
            let moved = selected() == Some(order[0]);
            crate::features::settings_ui::shortcuts::reset_all(&c);
            let back = press(K1, "1", CMD) && selected() == Some(order[0]);
            expect(
                ok && !old_swallowed && still_last && handled && moved && back,
                "Cmd+Opt+1 goes to tab 1, Cmd+1 does not, reset restores Cmd+1",
                format!("rebind {ok}; old {old_swallowed}; handled {handled}; moved {moved}; back {back}"),
            )
        }),
        step("keys", "keys that were fixed menu items rebind (find, zoom, print, devtools, PiP, assistant, home, boost)", 100, || {
            use objc2_app_kit::NSApplication;
            let c = cx();
            let app = NSApplication::sharedApplication(c.mtm);
            let Some(main) = app.mainMenu() else { return fail("no main menu") };
            fn key_of(menu: &objc2_app_kit::NSMenu, title: &str) -> Option<(String, F)> {
                for it in menu.itemArray().iter() {
                    if let Some(sub) = it.submenu()
                        && let Some(k) = key_of(&sub, title)
                    {
                        return Some(k);
                    }
                    if it.title().to_string() == title {
                        return Some((it.keyEquivalent().to_string(), it.keyEquivalentModifierMask()));
                    }
                }
                None
            }
            let cases = [
                (Action::Find, "Find in page\u{2026}"),
                (Action::ZoomIn, "Zoom in"),
                (Action::Print, "Print\u{2026}"),
                (Action::DeveloperTools, "Show developer tools"),
                (Action::PictureInPicture, "Picture in picture"),
                (Action::ToggleAssistant, "Show or hide assistant"),
                (Action::Home, "Home"),
                (Action::NewBoost, "New Boost for this site"),
            ];
            let mut bad = Vec::new();
            for (a, title) in cases {
                let new = Binding { key: 'j', ..Binding::cmd_opt('j') };
                let new = if a == Action::Find { new } else { Binding { ctrl: true, ..new } };
                if !crate::features::settings_ui::shortcuts::rebind(&c, a, new) {
                    bad.push(format!("{a:?} refused"));
                    continue;
                }
                match key_of(&main, title) {
                    Some((k, m)) if k == "j" && m.contains(F::Option) => {}
                    other => bad.push(format!("{a:?}: {other:?}")),
                }
                crate::features::settings_ui::shortcuts::reset_all(&c);
            }
            expect(bad.is_empty(), "all eight menu items took the new keys", format!("{bad:?}"))
        }),
        step("keys", "duplicate, pin and unpin, reset pinned, close all unpinned", 100, || {
            let t = open("/p?t=Dup", "Dup");
            let before = ctl().borrow().tree().items.iter().filter(|i| i.deleted_at.is_none()).count();
            let dup = crate::features::command_bar::test_key(Action::DuplicateTab);
            let after = ctl().borrow().tree().items.iter().filter(|i| i.deleted_at.is_none()).count();
            let _ = ctl().borrow_mut().select(t);
            let pin = crate::features::command_bar::test_key(Action::TogglePin);
            let pinned = matches!(ctl().borrow().tree().section_of(t), Some(onyx_core::model::Parent::Pinned { .. }));
            let reset = crate::features::command_bar::test_key(Action::ResetPinned);
            let _ = ctl().borrow_mut().select(t);
            let unpin = crate::features::command_bar::test_key(Action::TogglePin);
            let unpinned = matches!(ctl().borrow().tree().section_of(t), Some(onyx_core::model::Parent::Tabs { .. }));
            let _ = ctl().borrow_mut().select(t);
            let _ = crate::features::command_bar::test_key(Action::TogglePin);
            let closed = crate::features::command_bar::test_key(Action::CloseAllUnpinned);
            let space = ctl().borrow().current_space();
            let left = ctl().borrow().tree().children(&onyx_core::model::Parent::Tabs { space_id: space }).len();
            let pinned_kept = ctl().borrow().tree().item(t).is_some_and(|i| i.deleted_at.is_none());
            let _ = ctl().borrow_mut().set_parent(t, onyx_core::model::Parent::Tabs { space_id: space });
            expect(
                dup && after == before + 1 && pin && pinned && reset && unpin && unpinned && closed && left == 0 && pinned_kept,
                "duplicate adds a tab, pin and unpin move it, close all unpinned keeps the pinned one",
                format!("dup {dup} {before}->{after}; pin {pin}/{pinned}; reset {reset}; unpin {unpin}/{unpinned}; closed {closed}; left {left}; kept {pinned_kept}"),
            )
        }),
        step("keys", "open a page to copy", 100, || {
            open("/p?t=CopyMe", "Copy me");
            pass("opened")
        }),
        step("keys", "copy URL and copy URL as Markdown", 2000, || {
            let a = crate::features::command_bar::test_key(Action::CopyUrl);
            let url = clipboard();
            let b2 = crate::features::command_bar::test_key(Action::CopyUrlMarkdown);
            let md = clipboard();
            expect(
                a && b2 && url.contains("/p?t=CopyMe") && md.starts_with('[') && md.contains("](") && md.contains("/p?t=CopyMe"),
                format!("url {url}; markdown {md}"),
                format!("url {url:?}; markdown {md:?}"),
            )
        }),
        step("keys", "the address field's menu offers Paste and go, or Paste and search for words", 100, || {
            use objc2::sel;
            let pb = NSPasteboard::generalPasteboard();
            let titles = |text: &str| {
                pb.clearContents();
                // SAFETY: an immutable extern static naming the plain-text type.
                pb.setString_forType(&NSString::from_str(text), unsafe { objc2_app_kit::NSPasteboardTypeString });
                let menu = objc2_app_kit::NSMenu::new(cx().mtm);
                crate::features::command_bar::add_paste_and_go(&menu);
                menu.itemArray().iter().next().map(|i| i.title().to_string())
            };
            let url = titles("https://example.com/a");
            let words = titles("how do bees fly");
            let wired: bool = {
                let f = b();
                let sel = sel!(textView:menu:forEvent:atIndex:);
                // SAFETY: respondsToSelector: takes a selector and answers a BOOL.
                unsafe { objc2::msg_send![&*f.field, respondsToSelector: sel] }
            };
            expect(
                url.as_deref() == Some("Paste and go") && words.as_deref() == Some("Paste and search") && wired,
                "go for an address, search for words, and the field serves the menu",
                format!("{url:?} {words:?} wired {wired}"),
            )
        }),
        step("keys", "paste and go opens the clipboard address in this tab", 100, || {
            clear_hits();
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            let u = super::url("/p?t=PasteGo").to_string();
            // SAFETY: an immutable extern static naming the plain-text type.
            pb.setString_forType(&NSString::from_str(&u), unsafe { objc2_app_kit::NSPasteboardTypeString });
            let ok = press(9, "v", CMD | F::Shift);
            expect(ok, "Cmd+Shift+V handled", "key not handled")
        }),
        step("keys", "paste and go loaded the page; hard reload fetches again", 2500, || {
            let n = hits_for("/p?t=PasteGo").len();
            if n == 0 {
                return fail("the clipboard address was not loaded");
            }
            crate::features::command_bar::test_key(Action::HardReload);
            with(|r| r.strs.insert("hits", n.to_string()));
            pass(format!("{n} hit(s) after paste and go"))
        }),
        step("keys", "hard reload hit the server again; stop loading is handled", 1200, || {
            let before: usize = with(|r| r.strs.get("hits").and_then(|s| s.parse().ok()).unwrap_or(0));
            let after = hits_for("/p?t=PasteGo").len();
            let stop = crate::features::command_bar::test_key(Action::StopLoading);
            restore_clipboard();
            expect(
                after > before && stop,
                format!("hits {before} -> {after}; stop handled"),
                format!("hits {before} -> {after}; stop {stop}"),
            )
        }),
        step("keys", "Ctrl+N goes to space N, and a number with no such space does nothing", 400, || {
            let first = ctl().borrow().current_space();
            let Ok(second) = ctl().borrow_mut().new_space("Keys B", "", "#445566", false) else {
                return fail("could not make a second space");
            };
            let _ = ctl().borrow_mut().switch_space(first);
            let at = |n: usize| ctl().borrow().tree().ordered_spaces().get(n).map(|s| s.id);
            let go = crate::features::command_bar::test_key(Action::GoToSpace2);
            let on_second = ctl().borrow().current_space() == at(1).unwrap_or_default();
            let back = crate::features::command_bar::test_key(Action::GoToSpace1);
            let on_first = ctl().borrow().current_space() == at(0).unwrap_or_default();
            let none = crate::features::command_bar::test_key(Action::GoToSpace9);
            let _ = ctl().borrow_mut().switch_space(first);
            with(|r| r.strs.insert("keys_second", second.to_string()));
            expect(
                go && on_second && back && on_first && !none,
                "Go to space 2 and 1 switch; space 9 is ignored",
                format!("go {go}, on 2nd {on_second}, back {back}, on 1st {on_first}, 9 handled {none}"),
            )
        }),
        step("keys", "next and previous space keys step through the spaces", 300, || {
            let first = ctl().borrow().current_space();
            let run = crate::features::command_bar::run_palette;
            run("next-space");
            let moved = ctl().borrow().current_space() != first;
            run("previous-space");
            let home = ctl().borrow().current_space() == first;
            let r = onyx_core::shortcuts::Registry::defaults();
            let bound = |a| r.bindings().iter().any(|(x, _)| *x == a);
            expect(
                moved && home && bound(Action::NextSpace) && bound(Action::PreviousSpace),
                "next then previous returns to the first space",
                format!("moved {moved}, home {home}"),
            )
        }),
        step("keys", "the profile switcher lists the profiles, and picking one sets the space's profile", 300, || {
            let space = ctl().borrow().current_space();
            let Some(mine) = ctl().borrow().tree().store_of(space) else { return fail("space has no profile") };
            if ctl().borrow_mut().set_profile(space, None, Some("Keys profile")).is_err() {
                return fail("could not make a profile");
            }
            let other = ctl().borrow().tree().store_of(space);
            let listed = ctl().borrow().tree().profiles().len();
            crate::features::spaces::bar::run(&format!("profile:{space}:{mine}"));
            let back = ctl().borrow().tree().store_of(space) == Some(mine);
            let handled = onyx_browser::commands::CommandRegistry.get("switch-profile").is_some();
            expect(
                other != Some(mine) && listed >= 2 && back && handled,
                "picking a profile from the menu command sets it",
                format!("other {other:?}, profiles {listed}, back {back}, key handled {handled}"),
            )
        }),
    ]
}

fn live_tabs() -> usize {
    ctl().borrow().tree().items.iter().filter(|i| i.deleted_at.is_none() && !i.is_folder()).count()
}

fn links() -> Vec<Step> {
    use crate::features::command_bar::{test_login_log, test_onyx_url};
    use crate::features::command_bar::url_command::Outcome;
    vec![
        step("links", "onyx:// links do nothing until the setting is on", 100, || {
            let n = live_tabs();
            let link = format!("onyx://open?url={}", super::url("/p?t=OnyxOff"));
            let out = test_onyx_url(&link);
            expect(
                out == Outcome::Off && live_tabs() == n,
                "refused with a toast, no tab opened",
                format!("{out:?}; tabs {n} -> {}", live_tabs()),
            )
        }),
        step("links", "onyx://open opens a page; reuse selects it again", 200, || {
            clear_hits();
            crate::features::settings_ui::set(&cx(), "links.onyx_urls", serde_json::json!(true));
            let n = live_tabs();
            let link = format!("onyx://open?url={}", super::url("/p?t=OnyxOpen"));
            let a = test_onyx_url(&link);
            let n1 = live_tabs();
            let a2 = test_onyx_url(&format!("{link}&reuse=1"));
            let n2 = live_tabs();
            let a3 = test_onyx_url(&link);
            let n3 = live_tabs();
            expect(
                a == Outcome::Done && a2 == Outcome::Done && a3 == Outcome::Done && n1 == n + 1 && n2 == n1 && n3 == n1 + 1,
                "one tab, reuse added none, a plain open added another",
                format!("{a:?} {a2:?} {a3:?}; tabs {n} {n1} {n2} {n3}"),
            )
        }),
        step("links", "the opened page loaded", 1500, || {
            let hits = hits_for("/p?t=OnyxOpen").len();
            expect(hits >= 1, format!("{hits} request(s)"), "the server saw no request")
        }),
        step("links", "onyx://space switches by name and refuses an unknown space", 200, || {
            let first = crate::features::self_test::steps::id1();
            if ctl().borrow().tree().ordered_spaces().len() < 2 {
                let _ = ctl().borrow_mut().new_space("Zed Space", "circle", "#123456", false);
            }
            let second = {
                let c = ctl();
                let c = c.borrow();
                c.tree().ordered_spaces().get(1).map(|s| (s.id, s.name.clone()))
            };
            let Some((second_id, name)) = second else { return fail("no second space") };
            let _ = ctl().borrow_mut().switch_space(first);
            let enc = name.replace(' ', "%20");
            let ok = test_onyx_url(&format!("onyx://space?name={enc}"));
            let now = ctl().borrow().current_space();
            let bad = test_onyx_url("onyx://space?name=No%20such%20space");
            let _ = ctl().borrow_mut().switch_space(first);
            expect(
                ok == Outcome::Done && now == second_id && matches!(bad, Outcome::Refused(_)),
                "switched to the named space; the unknown one was refused",
                format!("{ok:?}; in second: {}; {bad:?}", now == second_id),
            )
        }),
        step("links", "onyx://search opens a results tab; javascript: is refused", 200, || {
            let n = live_tabs();
            let s = test_onyx_url("onyx://search?q=onyx%20browser");
            let n1 = live_tabs();
            let sel = selected();
            if let Some(id) = sel {
                let _ = ctl().borrow_mut().close(id);
            }
            let bad = test_onyx_url("onyx://open?url=javascript%3Aalert(1)");
            expect(
                s == Outcome::Done && n1 == n + 1 && matches!(bad, Outcome::Refused(_)),
                "a search tab opened; the script link was refused",
                format!("{s:?} tabs {n}->{n1}; {bad:?}"),
            )
        }),
        step("links", "Open at login asks the system to add and remove the login item", 200, || {
            let c = cx();
            let before = test_login_log().len();
            crate::features::settings_ui::set(&c, "general.open_at_login", serde_json::json!(true));
            crate::features::settings_ui::set(&c, "general.open_at_login", serde_json::json!(false));
            crate::features::settings_ui::set(&c, "links.onyx_urls", serde_json::json!(false));
            let log = test_login_log();
            let new = &log[before.min(log.len())..];
            expect(new == [true, false], "register then unregister", format!("{log:?} (from {before})"))
        }),
    ]
}

fn bookmark_count() -> usize {
    crate::features::library::bookmarks::with(&cx(), |s| s.items().len())
}

fn bookmarks() -> Vec<Step> {
    use super::ui;
    vec![
        step("bookmarks", "open a page to bookmark", 100, || {
            open("/p?t=BookmarkMe", "BookmarkMe");
            pass("opened")
        }),
        step("bookmarks", "Cmd+D bookmarks the page once, and saves the file", 2000, || {
            let n = bookmark_count();
            let first = press(2, "d", CMD);
            let n1 = bookmark_count();
            let again = press(2, "d", CMD);
            let n2 = bookmark_count();
            let saved = std::fs::read_to_string(cx().data_dir.join("bookmarks.json")).unwrap_or_default();
            expect(
                first && again && n1 == n + 1 && n2 == n1 && saved.contains("BookmarkMe"),
                "one bookmark, the second Cmd+D added none, the file has it",
                format!("count {n} {n1} {n2}; file has it: {}", saved.contains("BookmarkMe")),
            )
        }),
        step("bookmarks", "the Bookmarks section lists it; Remove deletes it", 300, || {
            crate::features::library::open(Some(onyx_core::library::LibraryTab::Bookmarks));
            pass("asked")
        }),
        step("bookmarks", "an organize shows folder headings; Undo organize puts them back", 600, || {
            let c = cx();
            use crate::features::library::bookmarks::with as lib;
            let (a, extra) = lib(&c, |s| {
                let a = s.items().iter().find(|b| b.title.contains("BookmarkMe")).map(|b| b.id);
                let extra = match s.add(url::Url::parse("https://example.test/folder-two").unwrap(), "FolderTwo", 1) {
                    onyx_core::bookmarks::Added::New(id) => Some(id),
                    _ => None,
                };
                (a, extra)
            });
            let (Some(a), Some(extra)) = (a, extra) else { return fail("no test bookmarks") };
            let moved = crate::features::library::bookmarks::organize(&c, &[("Test folder".into(), vec![a])]);
            let Some(root) = b().window.contentView() else { return fail("no window") };
            let texts = super::steps::texts(&root);
            let headings = texts.iter().any(|t| t == "Test folder") && texts.iter().any(|t| t == "Other bookmarks");
            let move_button = ui::find(&root, "Move to folder BookmarkMe").is_some();
            let saved = std::fs::read_to_string(c.data_dir.join("bookmarks.json")).unwrap_or_default();
            let Some(undo) = ui::find(&root, "Undo organize: put bookmarks back in their earlier folders") else {
                return fail(format!("no Undo organize button; texts {texts:?}"));
            };
            ui::press(&undo);
            let back = lib(&c, |s| s.folders().is_empty() && !s.can_undo_organize());
            let undo_hidden = undo.isHidden();
            lib(&c, |s| s.remove(extra));
            crate::features::library::bookmarks::reload(&c);
            expect(
                moved == 1 && headings && move_button && saved.contains("Test folder") && back && undo_hidden,
                "the folder and Other bookmarks headed the list, it was saved, and Undo organize emptied it",
                format!("moved {moved} headings {headings} move button {move_button} saved {} back {back} undo hidden {undo_hidden}; texts {texts:?}", saved.contains("Test folder")),
            )
        }),
        step("bookmarks", "Remove button removes the bookmark and its file entry", 400, || {
            let Some(root) = b().window.contentView() else { return fail("no window") };
            let texts = super::steps::texts(&root);
            let listed = texts.iter().any(|t| t.contains("BookmarkMe"));
            let Some(button) = ui::find(&root, "Remove BookmarkMe") else {
                return fail(format!("no Remove button; texts {texts:?}"));
            };
            ui::press(&button);
            let n = bookmark_count();
            let saved = std::fs::read_to_string(cx().data_dir.join("bookmarks.json")).unwrap_or_default();
            crate::features::library::close();
            expect(
                listed && n == 0 && !saved.contains("BookmarkMe"),
                "listed, then removed from the list and the file",
                format!("listed {listed}; count {n}"),
            )
        }),
    ]
}

fn library_search() -> Vec<Step> {
    use onyx_core::library::LibraryTab as T;
    vec![
        step("library search", "the welcome tour is out of the way", 300, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            pass("tour dismissed")
        }),
        step("library search", "set up a bookmark and a tab to find", 100, || {
            let c = cx();
            crate::features::library::bookmarks::with(&c, |s| {
                s.add(url::Url::parse("https://example.test/zebra-notes").unwrap(), "Zebra bookmark", 1);
            });
            open("/p?t=ZebraTab", "Zebra tab");
            pass("ready")
        }),
        step("library search", "open the Library", 100, || {
            crate::features::library::open(Some(T::History));
            pass("asked")
        }),
        step("library search", "type a search for the picture", 100, || {
            crate::features::library::test_search("zebra");
            pass("typed")
        }),
        step("library search", "picture of the results", 800, || {
            shot("library-search-results");
            pass("taken")
        }),
        step("library search", "one field finds across sections; clearing brings the section back", 500, || {
            let Some((hits, showing)) = crate::features::library::test_search("zebra") else {
                return fail("no Library");
            };
            let has = |t: T| hits.iter().any(|(x, title)| *x == t && title.to_lowercase().contains("zebra"));
            let (bookmarks, spaces) = (has(T::Bookmarks), has(T::Spaces));
            shot("library-search");
            let none = crate::features::library::test_search("qqqqnothing").map(|(h, _)| h.len());
            // Escape (through the real key path) clears the text before it closes the Library.
            crate::features::library::test_search("zebra");
            let handled = press(53, "\u{1b}", F::empty());
            let state = crate::features::library::test_search_state();
            let still_open = crate::features::library::is_open();
            crate::features::library::close();
            expect(
                bookmarks && spaces && showing && none == Some(0) && handled
                    && state.is_some_and(|(active, _)| !active) && still_open,
                "bookmark and tab found; nothing found for nonsense; Esc cleared the search and kept the Library open",
                format!("hits {hits:?}; bookmark {bookmarks} tab {spaces} showing {showing} none {none:?} esc {handled} state {state:?} open {still_open}"),
            )
        }),
        step("library search", "cleanup: the test bookmark is removed", 100, || {
            let c = cx();
            crate::features::library::bookmarks::with(&c, |s| {
                let ids: Vec<_> = s.items().iter().map(|b| b.id).collect();
                for id in ids { s.remove(id); }
            });
            pass("removed")
        }),
    ]
}

fn site_info() -> Vec<Step> {
    use super::ui;
    vec![
        step("site info", "open a local page", 100, || {
            open("/p?t=SiteInfo", "Site info");
            pass("opened")
        }),
        step("site info", "the padlock is in the window and says the page is on this Mac", 2000, || {
            let Some(root) = b().window.contentView() else { return fail("no window") };
            let Some((label, button)) = ui::controls(&root).into_iter().find(|(l, _)| l.contains("Site information")) else {
                return fail("no padlock button in the window");
            };
            expect(
                label.contains("on your Mac") && button.isEnabled(),
                format!("padlock: {label}"),
                format!("padlock label {label:?}, enabled {}", button.isEnabled()),
            )
        }),
    ]
}

fn global_keys() -> Vec<Step> {
    use crate::features::little_window::global;
    use crate::features::settings_ui::shortcuts::{rebind, reset_all, NONE};
    vec![
        step("global shortcuts", "off by default: nothing registered; on: both; unbound one drops; off again: none", 100, || {
            let c = cx();
            let off = global::test_ids();
            crate::features::settings_ui::set(&c, "shortcuts.global_enabled", serde_json::json!(true));
            let on = global::test_ids();
            rebind(&c, Action::GlobalNewTab, NONE);
            crate::features::little_window::global::apply(&c);
            let one = global::test_ids();
            reset_all(&c);
            let both = global::test_ids();
            crate::features::settings_ui::set(&c, "shortcuts.global_enabled", serde_json::json!(false));
            let none = global::test_ids();
            expect(
                off.is_empty() && on == vec![2, 3] && one == vec![2] && both == vec![2, 3] && none.is_empty(),
                "registered ids follow the setting and the bindings",
                format!("off {off:?} on {on:?} one {one:?} both {both:?} none {none:?}"),
            )
        }),
        step("global shortcuts", "the New tab from any app key opens the command bar", 100, || {
            global::fire(&cx(), 3);
            let open = crate::features::command_bar::bar_is_open();
            crate::features::command_bar::focus_toolbar_field();
            expect(open, "the bar opened", "the bar did not open")
        }),
    ]
}

fn bar_text() -> Vec<Step> {
    use crate::features::command_bar::{test_bar_text, test_close, test_open_with};
    vec![
        step("bar text", "text put in the bar is exactly what shows, however often it is reopened", 100, || {
            let mut bad = Vec::new();
            for (i, (old, new)) in [
                ("youtube ", "zebra"),
                ("a long line of text typed before", "yt"),
                ("x", "a longer new query"),
                ("", "SA"),
                ("needs to do", "zebra"),
            ]
            .into_iter()
            .cycle()
            .take(15)
            .enumerate()
            {
                test_open_with(old);
                test_close();
                test_open_with(new);
                let got = test_bar_text().unwrap_or_default();
                if got != new {
                    bad.push(format!("#{i}: put {new:?}, field has {got:?} (after {old:?})"));
                }
                test_close();
            }
            expect(bad.is_empty(), "15 reopen cycles, text exact each time", format!("{bad:?}"))
        }),
    ]
    .into_iter()
    .chain(bar_text_over_time())
    .collect()
}

/// The same, but with run-loop turns between the steps, so a suggestion or page-text answer for
/// the old text can land in between (the way a person types, closes and reopens).
fn bar_text_over_time() -> Vec<Step> {
    use crate::features::command_bar::{test_bar_text, test_close, test_open_with};
    let pairs = [
        ("youtube ", "zebra"),
        ("needs to do", "yt"),
        ("a long line of text typed before", "SA"),
        ("x", "a longer new query"),
        ("zebra", "ab"),
        ("how do bees fly", "z"),
    ];
    let mut v = Vec::new();
    for (i, (old, new)) in pairs.into_iter().enumerate() {
        v.push(step("bar text", "type into the bar", 150, move || {
            test_open_with(old);
            pass(format!("typed {old:?}"))
        }));
        v.push(step("bar text", "close it while answers are still arriving", 900, || {
            test_close();
            pass("closed")
        }));
        v.push(step("bar text", "reopen with new text", 40, move || {
            test_open_with(new);
            pass(format!("typed {new:?}"))
        }));
        v.push(step("bar text", "the field has exactly the new text", 700, move || {
            let got = test_bar_text().unwrap_or_default();
            let state = crate::features::command_bar::test_bar_debug();
            test_close();
            expect(got == new, format!("#{i}: {got:?}"), format!("#{i}: put {new:?}, field has {got:?} (after {old:?}); {state}"))
        }));
    }
    v
}

/// The best match leads: a page whose host starts with the typed text beats one that only has it
/// in its title, however visited the title page is.
fn top_hit() -> Vec<Step> {
    use crate::features::command_bar::{test_bar_top, test_close, test_open_with, test_visit};
    vec![
        step("command bar", "history is seeded for the top hit", 50, || {
            test_visit("https://hubspot.test/p", "Hubspot", 1);
            test_visit("https://zzz.test/", "Hubsy notes", 40);
            pass("seeded")
        }),
        step("command bar", "the top row is the host match, not the busier title match", 50, || {
            test_open_with("hubs");
            let top = test_bar_top();
            test_close();
            expect(
                top == "hit:hist:https://hubspot.test/p",
                format!("top {top}"),
                format!("top row was {top:?}"),
            )
        }),
        step("command bar", "a search with no strong page keeps the search row", 50, || {
            test_open_with("qqq nothing");
            let top = test_bar_top();
            test_close();
            expect(top == "search", format!("top {top}"), format!("top row was {top:?}"))
        }),
    ]
}

/// Typing completes the top hit's host in the field, the rest selected; deleting, a space or a
/// key over the selection never fights the user.
fn inline_completion() -> Vec<Step> {
    use crate::features::command_bar::{
        test_bar_field as field, test_bar_key as key, test_bar_text, test_bar_top, test_close, test_open_with,
        test_visit,
    };
    vec![
        step("command bar", "completion: typing 'zq' fills in the host with the rest selected", 50, || {
            test_visit("https://zqxample.test/", "Zqxample", 3);
            test_open_with("");
            key("z");
            key("q");
            let (full, sel) = field();
            expect(
                full == "zqxample.test" && sel == 11 && test_bar_text().as_deref() == Some("zq"),
                format!("field {full:?}, {sel} selected"),
                format!("field {full:?}, {sel} selected, typed {:?}", test_bar_text()),
            )
        }),
        step("command bar", "completion: Return opens the completed host as the top hit", 50, || {
            let top = test_bar_top();
            expect(top == "autofill:zqxample.test", format!("top {top}"), format!("top {top:?}"))
        }),
        step("command bar", "completion: Backspace removes the completion, not a letter", 50, || {
            key("");
            let (full, sel) = field();
            let first = (full.clone(), sel);
            key("");
            let (full2, _) = field();
            expect(
                first == ("zq".to_owned(), 0) && full2 == "z",
                format!("after one {first:?}, after two {full2:?}"),
                format!("after one {first:?}, after two {full2:?}"),
            )
        }),
        step("command bar", "completion: typing on after a deletion completes again", 50, || {
            key("q");
            let (full, sel) = field();
            expect(full == "zqxample.test" && sel == 11, format!("{full:?}"), format!("{full:?} {sel}"))
        }),
        step("command bar", "completion: typing over the selection continues normally", 50, || {
            key("x");
            let (full, sel) = field();
            expect(full == "zqxample.test" && sel == 10, format!("{full:?}"), format!("{full:?} {sel}"))
        }),
        step("command bar", "completion: a space ends it", 50, || {
            key(" ");
            let (full, sel) = field();
            test_close();
            expect(full == "zqx " && sel == 0, format!("{full:?}"), format!("{full:?} {sel}"))
        }),
    ]
}

/// Return opens the top hit; the arrows still walk the rows.
fn return_opens_top_hit() -> Vec<Step> {
    use crate::features::command_bar::{test_arrow, test_close, test_open_with, test_return, test_visit};
    vec![
        step("command bar", "Return opens the top hit", 50, || {
            test_visit("https://enterhit.test/page", "Enter hit", 3);
            test_open_with("enterh");
            let got = test_return();
            expect(got == "https://enterhit.test/", got.clone(), format!("Return opened {got:?}"))
        }),
        step("command bar", "the arrows move through the rows and Return opens the one reached", 50, || {
            test_open_with("enterh");
            let down = test_arrow(1);
            let up = test_arrow(-1);
            let down_again = test_arrow(1);
            let got = test_return();
            test_close();
            expect(
                (down, up, down_again) == (1, 0, 1) && got == "https://enterhit.test/page",
                format!("rows {down} {up} {down_again}, opened {got}"),
                format!("rows {down} {up} {down_again}, opened {got:?}"),
            )
        }),
    ]
}

/// Clicking "+ New tab" in the sidebar opens the floating bar, as Cmd-T does, and no blank tab.
fn new_tab_row() -> Vec<Step> {
    use crate::features::command_bar::{bar_is_open, test_close};
    vec![
        step("sidebar", "the New tab row opens the command bar, not a blank tab", 100, || {
            test_close();
            let before = ctl().borrow().tree().items.len();
            crate::features::sidebar::open_new_tab_bar();
            let open = bar_is_open();
            let after = ctl().borrow().tree().items.len();
            test_close();
            expect(
                open && before == after,
                "the bar opened and no tab was added",
                format!("bar open {open}, tabs {before} -> {after}"),
            )
        }),
    ]
}

/// The last check of the run: the hidden instance was never the active app, never had a key
/// window, and no real key event reached it.
pub fn focus_check() -> Step {
    step("focus", "the hidden instance never became the active app or a key window, and no real key reached it", 300, || {
        let (active, key, keys) = super::focus_counts();
        expect(
            active == 0 && key == 0 && keys == 0,
            "never active, never key, no real key events",
            format!("looks active {active}, looks with a key window {key}, real key events {keys}"),
        )
    })
}
