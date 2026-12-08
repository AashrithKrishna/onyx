//! Checks for 1.1 stream B: tab menu and folder tools, spaces. Each drives the same command
//! strings the menus send, then asserts the tree.

use objc2::MainThreadOnly;
use objc2_app_kit::NSMenu;
use onyx_core::model::{Parent, SidebarSection};
use uuid::Uuid;

use super::steps::{b, cmd, ctl, press_sheet_button, space};
use super::*;

/// Titles in a menu, submenus' items included (as "Parent > Item").
pub(super) fn titles(menu: &NSMenu) -> Vec<String> {
    let mut out = Vec::new();
    for i in menu.itemArray().iter() {
        let t = i.title().to_string();
        if let Some(sub) = i.submenu() {
            out.extend(titles(&sub).into_iter().map(|s| format!("{t} > {s}")));
        }
        out.push(t);
    }
    out
}

fn tab(title: &'static str) -> Uuid {
    let u = url(&format!("/qa-b-{title}"));
    ctl().borrow_mut().new_tab(u, title, SidebarSection::Tabs).expect("new tab");
    ctl().borrow().selected().expect("selected")
}

fn children(folder: Uuid) -> Vec<String> {
    let c = ctl();
    let c = c.borrow();
    c.tree()
        .children(&Parent::Folder { item_id: folder })
        .iter()
        .map(|i| i.display_title().to_string())
        .collect()
}

fn exists(t: Uuid) -> bool {
    ctl().borrow().tree().item(t).is_some()
}

fn toast_text() -> String {
    b().toast.stringValue().to_string()
}

/// Sets prefs on the front window's controller (the settings window would do the same).
fn prefs(f: impl FnOnce(&mut onyx_browser::prefs::Prefs)) {
    let c = ctl();
    let mut p = c.borrow().prefs().clone();
    f(&mut p);
    c.borrow_mut().set_prefs(p);
}

fn bulk_steps() -> Vec<Step> {
    vec![
        step("bulk close", "closing a tab says how to undo", 100, || {
            let t = tab("note");
            cmd(&format!("close:{t}"));
            let text = toast_text();
            expect(text.starts_with("Tab closed"), format!("{text:?}"), format!("toast was {text:?}"))
        }),
        step("bulk close", "the note can be turned off", 700, || {
            prefs(|p| p.closure_toast = false);
            b().toast.setStringValue(&objc2_foundation::NSString::from_str(""));
            let t = tab("quiet");
            cmd(&format!("close:{t}"));
            prefs(|p| p.closure_toast = true);
            let text = toast_text();
            expect(text.is_empty(), "no note with the setting off", format!("toast was {text:?}"))
        }),
        step("bulk close", "closing 5 or more tabs asks first; Cancel keeps them", 200, || {
            let ids: Vec<Uuid> = ["w1", "w2", "w3", "w4", "w5", "w6"].into_iter().map(tab).collect();
            let keep = *ids.last().unwrap();
            set_id("b_keep", keep);
            let before = ctl().borrow().other_tabs(keep).len();
            cmd(&format!("close-others:{keep}"));
            let asked = b().window.attachedSheet().is_some();
            let cancelled = press_sheet_button("Cancel");
            let after = ctl().borrow().other_tabs(keep).len();
            expect(
                asked && cancelled && after == before && before >= 5,
                format!("sheet shown, Cancel kept all {after}"),
                format!("asked {asked}, cancelled {cancelled}, {before} -> {after}"),
            )
        }),
        step("bulk close", "the question's Close button closes them", 300, || {
            let keep = id("b_keep").unwrap();
            cmd(&format!("close-others:{keep}"));
            let n = ctl().borrow().other_tabs(keep).len();
            let pressed = press_sheet_button(&format!("Close {n} tabs"));
            expect(pressed, "pressed Close", "no Close button in the sheet")
        }),
        step("bulk close", "the tabs are gone, and the setting off skips the question", 500, || {
            let keep = id("b_keep").unwrap();
            let left = ctl().borrow().other_tabs(keep).len();
            prefs(|p| p.warn_close_many = false);
            let more: Vec<Uuid> = ["x1", "x2", "x3", "x4", "x5"].into_iter().map(tab).collect();
            cmd(&format!("close-others:{keep}"));
            let sheet = b().window.attachedSheet().is_some();
            prefs(|p| p.warn_close_many = true);
            let left2 = ctl().borrow().other_tabs(keep).len();
            expect(
                left == 0 && !sheet && left2 == 0 && more.len() == 5,
                "closed after Close; no sheet with the setting off",
                format!("left {left}, sheet {sheet}, left2 {left2}"),
            )
        }),
        step("links", "a link opens in the background when the setting is on", 200, || {
            let from = tab("opener");
            let u = url("/qa-b-bg");
            prefs(|p| p.open_links_in_background = true);
            b().handle(from, onyx_engine::PageEvent::OpenRequested { url: u.clone() });
            let stayed = ctl().borrow().selected() == Some(from);
            prefs(|p| p.open_links_in_background = false);
            b().handle(from, onyx_engine::PageEvent::OpenRequested { url: u });
            let moved = ctl().borrow().selected() != Some(from);
            expect(stayed && moved, "stayed with the setting on, switched with it off", format!("stayed {stayed}, moved {moved}"))
        }),
    ]
}

fn setting(key: &str, v: serde_json::Value) {
    super::steps::cx().settings.borrow_mut().set_json(key, v).expect("setting");
}

fn space_steps() -> Vec<Step> {
    vec![
        step("space switch", "the modifier-scroll step moves to the next space", 100, || {
            let first = space();
            let Ok(second) = ctl().borrow_mut().new_space("B scroll", "", "#334455", false) else {
                return fail("no new space");
            };
            set_id("b_second", second);
            set_id("b_first", first);
            let _ = ctl().borrow_mut().switch_space(first);
            let _ = crate::features::spaces::scroll::switch(&b(), true);
            let moved = space() == second;
            let _ = crate::features::spaces::scroll::switch(&b(), false);
            expect(moved && space() == first, "next then previous", format!("moved {moved}"))
        }),
        step("space switch", "swipe length and sensitivity settings reach the pager", 100, || {
            let cx = super::steps::cx();
            setting("spaces.switch_duration_ms", serde_json::json!(500));
            setting("spaces.swipe_sensitivity", serde_json::json!(2.0));
            crate::features::spaces::scroll::apply_tuning(&cx);
            let long = (onyx_core::pager::spring_response(), onyx_core::pager::finger_scale());
            setting("spaces.switch_duration_ms", serde_json::json!(250));
            setting("spaces.swipe_sensitivity", serde_json::json!(1.0));
            crate::features::spaces::scroll::apply_tuning(&cx);
            let back = (onyx_core::pager::spring_response(), onyx_core::pager::finger_scale());
            expect(
                (long.0 - 0.4).abs() < 1e-9
                    && (long.1 - 1.0).abs() < 1e-9
                    && (back.0 - 0.2).abs() < 1e-9
                    && (back.1 - 0.5).abs() < 1e-9,
                format!("slow {long:?}, default {back:?}"),
                format!("slow {long:?}, default {back:?}"),
            )
        }),
        step("space switch", "space menu offers unload others and move all tabs", 100, || {
            let first = space();
            let t = titles(&crate::features::spaces::bar::space_menu_for_test(b().window.mtm(), first));
            let want = ["Unload other spaces", "Move all tabs to > B scroll"];
            let missing: Vec<_> = want.iter().filter(|w| !t.iter().any(|x| x == **w)).collect();
            expect(missing.is_empty(), "both items there", format!("missing {missing:?} in {t:?}"))
        }),
        step("space switch", "Move all tabs to a space moves the loose tabs", 300, || {
            let (first, second) = (space(), id("b_second").unwrap());
            let a = tab("mv1");
            let before = ctl().borrow().tree().children(&Parent::Tabs { space_id: first }).len();
            cmd(&format!("move-all:{first}:{second}"));
            let c = ctl();
            let c = c.borrow();
            let left = c.tree().children(&Parent::Tabs { space_id: first }).len();
            let there = c.tree().children(&Parent::Tabs { space_id: second }).len();
            let _ = a;
            expect(before >= 1 && left == 0 && there == before, format!("{before} moved"), format!("before {before}, left {left}, there {there}"))
        }),
        step("space switch", "Unload other spaces sleeps the tabs of the other spaces", 300, || {
            let (first, second) = (space(), id("b_second").unwrap());
            let (a, shown) = (tab("ua"), tab("ub"));
            let _ = b().page_for(a);
            let awake = b().pages.borrow().get(a).is_some();
            // From the second space's menu: everything but it unloads (the shown tab stays).
            cmd(&format!("unload-others:{second}"));
            let asleep = b().pages.borrow().get(a).is_none();
            expect(
                awake && asleep && ctl().borrow().selected() == Some(shown) && space() == first,
                "the other tab's page went away",
                format!("awake {awake}, asleep {asleep}"),
            )
        }),
        step("space switch", "Open link in space: the router offers the other spaces", 100, || {
            let cx = super::steps::cx();
            let tab = ctl().borrow().selected().expect("selected");
            let router = crate::features::split_view::link_router::router_for(&cx, tab);
            let second = id("b_second").unwrap();
            let choices = router.space_choices();
            let ok = choices.iter().any(|(i, n)| *i == second.to_string() && n == "B scroll")
                && choices.iter().all(|(i, _)| *i != space().to_string());
            if ok {
                router.context(onyx_engine::link::ContextAction::OpenInSpace(url("/qa-b-inspace"), second.to_string()));
            }
            expect(ok, format!("{} other space(s) offered", choices.len()), format!("{choices:?}"))
        }),
        step("space switch", "Open link in space: the tab lands there, nothing switches", 400, || {
            let second = id("b_second").unwrap();
            let c = ctl();
            let c = c.borrow();
            let landed = c
                .tree()
                .children(&Parent::Tabs { space_id: second })
                .iter()
                .any(|i| i.url().is_some_and(|u| u.path() == "/qa-b-inspace"));
            expect(landed && c.current_space() != second, "tab in the other space, still here", format!("landed {landed}"))
        }),
        step("routing b", "exact and expression rules route, and others do not", 100, || {
            use crate::features::boosts::routing;
            use onyx_tweaks::{MOST_RECENT, MatchKind};
            let (cx, second) = (super::steps::cx(), id("b_second").unwrap());
            let dir = cx.data_dir.clone();
            let old = routing::load(&dir);
            with(|r| r.strs.insert("b_rules", serde_json::to_string(&old).unwrap()));
            let mut t = old;
            let added = [
                routing::add_rule(&mut t, MatchKind::Exact, "https://exact.test/x", second),
                routing::add_rule(&mut t, MatchKind::Regex, r"^https://rx\.test/", second),
                routing::add_rule(&mut t, MatchKind::Domain, "recent.test", MOST_RECENT),
            ];
            if added.iter().any(Option::is_none) || routing::save(&dir, &t).is_err() {
                return fail("could not add or save the rules");
            }
            let first = id("b_first").unwrap();
            // A routed link switches to its space, so each one starts from the first again.
            let took: Vec<bool> = ["https://exact.test/x", "https://rx.test/page", "https://exact.test/y"]
                .iter()
                .map(|u| {
                    let _ = ctl().borrow_mut().switch_space(first);
                    crate::features::new_tab_request(&cx, &url::Url::parse(u).unwrap())
                })
                .collect();
            with(|r| r.strs.insert("b_took", format!("{took:?}")));
            expect(took == [true, true, false], format!("took {took:?}"), format!("took {took:?}"))
        }),
        step("routing b", "exact and expression links landed in the rule's space", 800, || {
            let (second, first) = (id("b_second").unwrap(), space());
            let c = ctl();
            let c = c.borrow();
            let in_space = |host: &str, sp: uuid::Uuid| {
                c.tree().items.iter().any(|i| {
                    i.deleted_at.is_none() && i.url().is_some_and(|u| u.host_str() == Some(host)) && c.tree().space_id_of(i.id) == Some(sp)
                })
            };
            let (a, b2) = (in_space("exact.test", second), in_space("rx.test", second));
            expect(
                (a && b2) || first == second,
                "both tabs are in the rule's space",
                format!("exact {a}, regex {b2}, now in {first}"),
            )
        }),
        step("routing b", "a most-recent target goes to the space before this one", 100, || {
            let (second, first, cx) = (id("b_second").unwrap(), id("b_first").unwrap(), super::steps::cx());
            // Land in the second space from the first, so "recent" is the space we left.
            let from = first;
            let _ = ctl().borrow_mut().switch_space(first);
            let _ = ctl().borrow_mut().switch_space(second);
            let recent = ctl().borrow().recent_space();
            with(|r| r.strs.insert("b_recent", format!("{recent:?}")));
            let took = crate::features::new_tab_request(&cx, &url::Url::parse("https://recent.test/").unwrap());
            expect(
                recent == Some(from) && took,
                format!("recent space is {from}, link taken"),
                format!("recent {recent:?}, took {took}"),
            )
        }),
        step("routing b", "the most-recent link landed there; rules put back", 800, || {
            use crate::features::boosts::routing;
            let c = ctl();
            let landed = {
                let c = c.borrow();
                let at = c
                    .tree()
                    .items
                    .iter()
                    .find(|i| i.deleted_at.is_none() && i.url().is_some_and(|u| u.host_str() == Some("recent.test")))
                    .and_then(|i| c.tree().space_id_of(i.id));
                at.is_some_and(|s| Some(s) != id("b_second"))
            };
            let dir = super::steps::cx().data_dir.clone();
            let old: onyx_tweaks::RoutingTable = serde_json::from_str(&with(|r| r.strs["b_rules"].clone())).unwrap();
            let _ = routing::save(&dir, &old);
            expect(landed, "tab opened in the earlier space", "the most-recent link did not leave the second space")
        }),
        step("space switch", "clean up", 100, || {
            if let Some(s) = id("b_second") {
                let _ = ctl().borrow_mut().delete_space(s);
            }
            pass("removed the test space")
        }),
    ]
}

fn icon_steps() -> Vec<Step> {
    vec![
        step("custom icons", "tabs, pinned tabs, favourites and folders take and lose an icon", 200, || {
            let (t, p, f) = (tab("ic-tab"), tab("ic-pin"), tab("ic-fav"));
            let space = space();
            let _ = ctl().borrow_mut().move_item(p, Parent::Pinned { space_id: space }, None);
            let _ = ctl().borrow_mut().make_favorite(f);
            let folder = ctl().borrow_mut().create_folder("ic-folder", Parent::Tabs { space_id: space }).unwrap();
            let all = [t, p, f, folder];
            let mut seen = Vec::new();
            for id in all {
                let none = {
                    let c = ctl();
                    let c = c.borrow();
                    crate::features::spaces::item_icon(&c, c.tree().item(id).unwrap(), 16.0).is_none()
                };
                let menu = titles(&crate::features::spaces::bar::row_menu(b().window.mtm(), id));
                let before = menu.iter().any(|x| x == "Change icon…") && !menu.iter().any(|x| x == "Reset icon");
                let _ = ctl().borrow_mut().set_item_icon(id, Some("star"));
                let (some, after) = {
                    let c = ctl();
                    let c = c.borrow();
                    let menu = titles(&crate::features::spaces::bar::row_menu(b().window.mtm(), id));
                    (
                        crate::features::spaces::item_icon(&c, c.tree().item(id).unwrap(), 16.0).is_some(),
                        menu.iter().any(|x| x == "Reset icon"),
                    )
                };
                cmd(&format!("reset-icon:{id}"));
                let gone = ctl().borrow().tree().item(id).unwrap().custom_icon.is_none();
                seen.push(none && before && some && after && gone);
            }
            set_id("b_icon_tab", t);
            set_id("b_icon_folder", folder);
            expect(seen.iter().all(|x| *x), "all four kinds: menu, picture, reset", format!("{seen:?}"))
        }),
        step("custom icons", "a picture icon keeps its file from clean-up", 100, || {
            let t = id("b_icon_tab").unwrap();
            let pic = uuid::Uuid::new_v4();
            let wire = onyx_core::icon::Glyph::Image(pic).to_wire();
            let _ = ctl().borrow_mut().set_item_icon(t, Some(&wire));
            let used = crate::features::spaces::icons::pictures_in_use(ctl().borrow().tree()).contains(&pic);
            let _ = ctl().borrow_mut().set_item_icon(t, None);
            expect(used, "the picture counts as in use", "clean-up would delete the picture")
        }),
        step("custom icons", "clean up", 100, || {
            for k in ["b_icon_tab", "b_icon_folder"] {
                if let Some(i) = id(k) {
                    let _ = ctl().borrow_mut().close(i);
                }
            }
            pass("closed the test items")
        }),
    ]
}

fn pick_steps() -> Vec<Step> {
    fn picked() -> Vec<Uuid> {
        ["b_p1", "b_p2", "b_p3"].iter().filter_map(|k| id(k)).collect()
    }
    fn loose(t: Uuid) -> bool {
        let c = ctl();
        let c = c.borrow();
        matches!(c.tree().section_of(t), Some(Parent::Tabs { .. }))
    }
    vec![
        step("multi-select", "several rows can be picked without changing the shown tab", 200, || {
            let ids = [tab("m1"), tab("m2"), tab("m3")];
            for (k, i) in ["b_p1", "b_p2", "b_p3"].into_iter().zip(ids) {
                set_id(k, i);
            }
            let shown = tab("m-shown");
            set_id("b_pshown", shown);
            b().sidebar.reload();
            b().sidebar.pick(&ids);
            let got = b().sidebar.picked_ids();
            let mut want = ids.to_vec();
            let mut sorted = got.clone();
            want.sort();
            sorted.sort();
            expect(
                sorted == want && ctl().borrow().selected() == Some(shown),
                "3 rows picked, the shown tab kept",
                format!("picked {} rows, selected {:?}", got.len(), ctl().borrow().selected()),
            )
        }),
        step("multi-select", "the right-click menu offers bulk actions", 100, || {
            let ids = picked();
            let t = titles(&crate::features::spaces::bar::multi_menu(b().window.mtm(), &ids));
            let want = ["Copy 3 links", "Copy links as Markdown", "Pin 3 tabs", "New folder with these tabs", "Put 3 tabs to sleep", "Close 3 items"];
            let missing: Vec<_> = want.iter().filter(|w| !t.iter().any(|x| x == **w)).collect();
            expect(missing.is_empty(), "all bulk items there", format!("missing {missing:?} in {t:?}"))
        }),
        step("multi-select", "copy links puts one link per line on the pasteboard", 100, || {
            let ids = picked();
            cmd(&format!("copy-links:{}", ids.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",")));
            let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
            // SAFETY: a static AppKit constant.
            let got = pb.stringForType(unsafe { objc2_app_kit::NSPasteboardTypeString }).map(|s| s.to_string()).unwrap_or_default();
            expect(got.lines().count() == 3 && got.lines().all(|l| l.starts_with("http")), "3 lines", format!("{got:?}"))
        }),
        step("multi-select", "pin and unpin work on all picked tabs", 200, || {
            let ids = picked();
            let joined = ids.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",");
            cmd(&format!("pin-many:{joined}"));
            let pinned = ids.iter().all(|t| !loose(*t));
            cmd(&format!("unpin-many:{joined}"));
            let back = ids.iter().all(|t| loose(*t));
            expect(pinned && back, "pinned all three, then unpinned them", format!("pinned {pinned}, back {back}"))
        }),
        step("multi-select", "Pin and Unpin leave the tabs they do not count alone", 200, || {
            let (a, b2, c) = (id("b_p1").unwrap(), id("b_p2").unwrap(), id("b_p3").unwrap());
            let space = space();
            let pinned_order = || -> Vec<Uuid> {
                ctl().borrow().tree().children(&Parent::Pinned { space_id: space }).iter().map(|i| i.id).collect()
            };
            let loose_order = || -> Vec<Uuid> {
                ctl().borrow().tree().children(&Parent::Tabs { space_id: space }).iter().map(|i| i.id).collect()
            };
            let join = |v: &[Uuid]| v.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",");
            // `a` is pinned already. Pin on [b, a, c] puts b then c in front, and `a` stays put:
            // [c, b, a] (acting on `a` too would make it [c, a, b]).
            let _ = ctl().borrow_mut().move_item(a, Parent::Pinned { space_id: space }, None);
            let before = pinned_order();
            cmd(&format!("pin-many:{}", join(&[b2, a, c])));
            let after = pinned_order();
            let pin_ok = after == [vec![c, b2], before.clone()].concat();
            // Unpin on [d, a] with `d` a loose tab: only `a` moves, to the list's front, and `d`
            // keeps its place behind it (acting on `d` too would put it in front of `a`).
            let d = tab("m-d");
            let loose_before = loose_order();
            cmd(&format!("unpin-many:{}", join(&[d, a])));
            let unpin_ok = loose_order() == [vec![a], loose_before].concat();
            let _ = ctl().borrow_mut().close(d);
            let c_still_pinned = pinned_order().contains(&c);
            expect(
                pin_ok && c_still_pinned && unpin_ok,
                "Pin moved only loose tabs, Unpin only pinned ones",
                format!("pin {pin_ok} (before {before:?}, after {after:?}), c pinned {c_still_pinned}, unpin {unpin_ok}"),
            )
        }),
        step("multi-select", "move to a space takes all picked tabs", 300, || {
            let ids = picked();
            let first = space();
            let Ok(other) = ctl().borrow_mut().new_space("B pick", "", "#445566", false) else {
                return fail("no space");
            };
            let _ = ctl().borrow_mut().switch_space(first);
            set_id("b_pick_space", other);
            let joined = ids.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",");
            cmd(&format!("move-many:{other}:{joined}"));
            let moved = ids.iter().all(|t| ctl().borrow().tree().space_id_of(*t) == Some(other));
            expect(moved, "all three are in the other space", "some stayed behind")
        }),
        step("multi-select", "close many closes them all (3 tabs: no question)", 300, || {
            let ids = picked();
            let joined = ids.iter().map(Uuid::to_string).collect::<Vec<_>>().join(",");
            cmd(&format!("close-many:{joined}"));
            let sheet = b().window.attachedSheet().is_some();
            let gone = ids.iter().all(|t| !exists(*t));
            if let Some(s) = id("b_pick_space") {
                let _ = ctl().borrow_mut().delete_space(s);
            }
            if let Some(t) = id("b_pshown") {
                let _ = ctl().borrow_mut().close(t);
            }
            expect(gone && !sheet, "all closed", format!("gone {gone}, sheet {sheet}"))
        }),
    ]
}

fn tear_steps() -> Vec<Step> {
    vec![
        step("tab tear-off", "tabs moved out of the window open together in a new one", 500, || {
            let (a, c) = (tab("tear-a"), tab("tear-c"));
            let n0 = crate::features::window::windows().len();
            let src = b();
            // What a drag ending over the desktop runs.
            crate::features::spaces::bar::move_tabs_to_new_window(&src, &[a, c], Some(objc2_foundation::NSPoint::new(40.0, 600.0)));
            let wins = crate::features::window::windows();
            let Some(dst) = wins.iter().find(|w| !std::rc::Rc::ptr_eq(w, &src)) else {
                return fail("no new window");
            };
            let in_new: Vec<String> = dst
                .controller
                .borrow()
                .tree()
                .items
                .iter()
                .filter(|i| i.deleted_at.is_none())
                .filter_map(|i| i.url().map(|u| u.path().to_string()))
                .collect();
            let left = exists(a) || exists(c);
            let ok = wins.len() == n0 + 1 && in_new.iter().any(|p| p == "/qa-b-tear-a") && in_new.iter().any(|p| p == "/qa-b-tear-c") && !left;
            dst.window.close();
            expect(ok, "one new window holds both tabs; they left the first", format!("windows {} -> {}, new has {in_new:?}, left behind {left}", n0, wins.len()))
        }),
    ]
}

pub fn steps() -> Vec<Step> {
    let mut v = folder_steps();
    v.extend(bulk_steps());
    v.extend(space_steps());
    v.extend(icon_steps());
    v.extend(pick_steps());
    v.extend(tear_steps());
    v.push(step("sidebar menu", "right-click on empty space offers Zen's sidebar menu", 100, || {
        let t = titles(&crate::features::spaces::bar::blank_menu(b().window.mtm()));
        let want = [
            "Compact mode", "New tab", "New folder", "New live folder", "Set profile",
            "Reload selected tab", "Bookmark selected tab…", "Select all tabs",
            "Reopen closed tab", "Tabs on the right",
        ];
        let missing: Vec<_> = want.iter().filter(|w| !t.iter().any(|x| x == *w)).collect();
        expect(missing.is_empty(), format!("{t:?}"), format!("missing {missing:?} in {t:?}"))
    }));
    v
}

fn folder_steps() -> Vec<Step> {
    vec![
        step("tab menu", "has Markdown, Share, folder and close-above items", 100, || {
            let (a, m, z) = (tab("zeta"), tab("mid"), tab("alpha"));
            set_id("b_a", a);
            set_id("b_m", m);
            set_id("b_z", z);
            let menu = crate::features::spaces::bar::row_menu(b().window.mtm(), m);
            let t = titles(&menu);
            let want = ["Copy link as Markdown", "Share…", "New folder with this tab", "Close tabs above"];
            let missing: Vec<_> = want.iter().filter(|w| !t.iter().any(|x| x == **w)).collect();
            expect(missing.is_empty(), format!("menu has {want:?}"), format!("missing {missing:?} in {t:?}"))
        }),
        step("tab menu", "Copy link as Markdown puts [title](url) on the pasteboard", 100, || {
            let m = id("b_m").unwrap();
            cmd(&format!("copy-md:{m}"));
            let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
            // SAFETY: a static AppKit constant.
            let got = pb.stringForType(unsafe { objc2_app_kit::NSPasteboardTypeString }).map(|s| s.to_string());
            let want_tail = "/qa-b-mid)";
            expect(
                got.as_deref().is_some_and(|g| g.starts_with("[mid](") && g.ends_with(want_tail)),
                format!("{got:?}"),
                format!("pasteboard held {got:?}"),
            )
        }),
        step("tab menu", "Close tabs above closes only the tabs above", 200, || {
            // New tabs open on top: the list reads alpha (b_z), mid, zeta (b_a).
            let (m, a, z) = (id("b_m").unwrap(), id("b_a").unwrap(), id("b_z").unwrap());
            let above = ctl().borrow().tabs_above(m);
            cmd(&format!("close-above:{m}"));
            let ok = above.contains(&z) && !exists(z) && exists(m) && exists(a);
            // Put one back for the folder checks.
            set_id("b_z", tab("alpha"));
            expect(ok, format!("closed {} above, kept the rest", above.len()), format!("above {above:?}"))
        }),
        step("folders", "New folder with these tabs gathers them", 200, || {
            let (m, z, a) = (id("b_m").unwrap(), id("b_z").unwrap(), id("b_a").unwrap());
            let before = ctl().borrow().tree().items.len();
            cmd(&format!("folder-with:{m},{z},{a}"));
            let c = ctl();
            let c = c.borrow();
            let folder = c.tree().item(m).and_then(|i| match &i.parent {
                Parent::Folder { item_id } => Some(*item_id),
                _ => None,
            });
            let Some(f) = folder else { return fail("tab did not land in a folder") };
            set_id("b_folder", f);
            expect(
                c.tabs_in_folder(f).len() == 3 && c.tree().items.len() == before + 1,
                "folder holds the 3 tabs",
                format!("{} tabs in folder", c.tabs_in_folder(f).len()),
            )
        }),
        step("folders", "folder menu offers sort, unload and expand/collapse", 100, || {
            let f = id("b_folder").unwrap();
            let t = titles(&crate::features::spaces::bar::row_menu(b().window.mtm(), f));
            let want = ["Sort tabs A to Z", "Put tabs in this folder to sleep", "Expand all folders", "Collapse all folders"];
            let missing: Vec<_> = want.iter().filter(|w| !t.iter().any(|x| x == **w)).collect();
            expect(missing.is_empty(), "all four present", format!("missing {missing:?}"))
        }),
        step("folders", "Sort tabs A to Z alphabetizes", 100, || {
            let f = id("b_folder").unwrap();
            cmd(&format!("sort-folder:{f}"));
            let got = children(f);
            // A loaded page's own title replaces the one the tab was made with.
            let mut want = got.clone();
            want.sort_by_key(|t| t.to_lowercase());
            expect(got.len() == 3 && got == want, format!("{got:?}"), format!("order {got:?}"))
        }),
        step("folders", "Unload all tabs sleeps the folder's tabs", 600, || {
            let f = id("b_folder").unwrap();
            cmd(&format!("unload-folder:{f}"));
            let awake: Vec<_> = ctl()
                .borrow()
                .tabs_in_folder(f)
                .into_iter()
                .filter(|t| b().pages.borrow().get(*t).is_some() && ctl().borrow().selected() != Some(*t))
                .collect();
            expect(awake.is_empty(), "no tab of the folder stays loaded but the shown one", format!("{} still loaded", awake.len()))
        }),
        step("folders", "Add to folder moves a tab in", 200, || {
            let f = id("b_folder").unwrap();
            let extra = tab("extra");
            cmd(&format!("to-folder:{f}:{extra}"));
            expect(children(f).contains(&"extra".to_string()), "tab now in the folder", format!("{:?}", children(f)))
        }),
        step("folders", "Collapse all and expand all folders", 100, || {
            let f = id("b_folder").unwrap();
            cmd("expand-all");
            let open = ctl().borrow().device().open_folders.contains(&f);
            cmd("collapse-all");
            let closed = !ctl().borrow().device().open_folders.contains(&f);
            expect(open && closed, "expand opened it, collapse closed it", format!("open {open}, closed {closed}"))
        }),
        step("folders", "clean up", 100, || {
            let f = id("b_folder").unwrap();
            let _ = ctl().borrow_mut().close(f);
            let _ = space();
            pass("closed the test folder")
        }),
    ]
}
