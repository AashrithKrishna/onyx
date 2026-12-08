//! 1.2.7 system checks: the Dock menu, Services, dark mode for websites and the new shortcuts.

use serde_json::json;

use super::steps::{b, cx, eval, got};
use super::*;

pub fn steps() -> Vec<Step> {
    vec![
        step("r2 system", "the Dock menu offers New window and New private window", 100, || {
            let menu = crate::features::system::dock_menu(cx().mtm);
            let titles: Vec<String> = menu
                .map(|m| m.itemArray().iter().map(|i| i.title().to_string()).collect())
                .unwrap_or_default();
            expect(
                titles == ["New window", "New private window"],
                "two items",
                format!("{titles:?}"),
            )
        }),
        step("r2 system", "the app has a Services menu", 100, || {
            use objc2_app_kit::NSApplication;
            let has = NSApplication::sharedApplication(cx().mtm).servicesMenu().is_some();
            expect(has, "servicesMenu is set", "no Services menu")
        }),
        step("r2 system", "the shortcut keys are on the menu items", 100, || {
            let menu = objc2_app_kit::NSApplication::sharedApplication(cx().mtm).mainMenu();
            let find = |title: &str| {
                fn walk(m: &objc2_app_kit::NSMenu, title: &str) -> Option<String> {
                    for i in m.itemArray().iter() {
                        if i.title().to_string() == title {
                            return Some(format!("{:?}+{:?}", i.keyEquivalent().to_string(), i.keyEquivalentModifierMask()));
                        }
                        if let Some(s) = i.submenu()
                            && let Some(r) = walk(&s, title)
                        {
                            return Some(r);
                        }
                    }
                    None
                }
                menu.as_ref().and_then(|m| walk(m, title))
            };
            let (open, mute, clear) = (find("Open file…"), find("Mute or unmute tab"), find("Privacy cleanup…"));
            let ok = open.as_deref().is_some_and(|s| s.starts_with("\"o\""))
                && mute.as_deref().is_some_and(|s| s.starts_with("\"m\""))
                && clear.as_deref().is_some_and(|s| s.starts_with("\"\\u{8}\""));
            expect(ok, "Cmd-O, Ctrl-M and Cmd-Shift-Delete are set", format!("{open:?} {mute:?} {clear:?}"))
        }),
        step("r2 system", "dark mode: a light page is opened with it on", 100, || {
            crate::features::settings_ui::set(&cx(), "page.dark_mode", json!(true));
            b().open_urls(&[super::url("/p?t=DarkPage").to_string()]);
            pass("asked")
        }),
        step("r2 system", "dark mode: the page is dark", 3000, || {
            eval(
                "dark",
                "String(!!document.getElementById('onyx-dark-style')) + ' ' + getComputedStyle(document.documentElement).filter",
            );
            super::shot("r2-dark-mode");
            pass("asked")
        })
        .retry(2),
        step("r2 system", "dark mode: the verdict", 400, || {
            let t = got("dark");
            expect(t.starts_with("true") && t.contains("invert"), t.clone(), t)
        }),
        step("r2 system", "dark mode: off again removes it", 100, || {
            crate::features::settings_ui::set(&cx(), "page.dark_mode", json!(false));
            pass("asked")
        }),
        step("r2 system", "dark mode: the live page is light", 600, || {
            eval("light", "String(!!document.getElementById('onyx-dark-style'))");
            pass("asked")
        }),
        step("r2 system", "dark mode: light verdict", 400, || {
            let t = got("light");
            expect(t == "false", t.clone(), t)
        }),
    ]
}
