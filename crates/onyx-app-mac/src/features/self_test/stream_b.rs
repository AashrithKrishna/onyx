//! Checks for 1.1 stream B: tab menu and folder tools, spaces. Each drives the same command
//! strings the menus send, then asserts the tree.

use objc2::MainThreadOnly;
use objc2_app_kit::NSMenu;
use onyx_core::model::{Parent, SidebarSection};
use uuid::Uuid;

use super::steps::{b, cmd, ctl, space};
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

pub fn steps() -> Vec<Step> {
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
            let want = ["Sort tabs A to Z", "Unload all tabs", "Expand all folders", "Collapse all folders"];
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
