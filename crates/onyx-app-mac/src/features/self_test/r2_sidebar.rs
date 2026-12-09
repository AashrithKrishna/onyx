//! 1.2.7 tab list and strip checks (feature name "r2sidebar"): the unread dot, links dragged
//! out and dropped in, the strip's height and where new tabs go, and reordering spaces.

use objc2_app_kit::{NSAccessibility, NSPasteboard};
use objc2_foundation::NSString;
use uuid::Uuid;

use super::steps::{b, cx, ctl, open};
use super::*;

const F: &str = "r2sidebar";

fn layout(v: &str) {
    cx().settings.borrow_mut().set_json("layout.tabs", v.into()).expect("layout.tabs");
    let br = b();
    br.apply_layout(&cx().settings.borrow());
    br.sidebar.strip().reload();
    for _ in 0..4 {
        if let Some(v) = br.window.contentView() {
            v.layoutSubtreeIfNeeded();
            v.displayIfNeeded();
        }
    }
}

fn label(id: Uuid) -> String {
    b().sidebar
        .strip()
        .tab_view(id)
        .and_then(|t| t.accessibilityLabel())
        .map(|l| l.to_string())
        .unwrap_or_default()
}

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "a tab opened in the background is unread until selected", 100, || {
            crate::features::import_tour::welcome::dismiss();
            let opener = open("/", "Opener");
            let u1 = url("/unread");
            let id = ctl().borrow_mut().open_from_link(opener, u1).expect("opened");
            set_id("r2unread", id);
            let before = ctl().borrow().is_unread(id) && !ctl().borrow().is_unread(opener);
            ctl().borrow_mut().select(id).expect("select");
            let after = !ctl().borrow().is_unread(id);
            // Back to unread for the pictures.
            let u2 = url("/unread2");
            let second = ctl().borrow_mut().open_from_link(opener, u2).expect("opened");
            ctl().borrow_mut().select(opener).expect("select");
            set_id("r2unread2", second);
            expect(before && after, "unread then read", format!("before {before} after {after}"))
        }),
        step(F, "the sidebar picture shows the dot", 100, || {
            layout("vertical");
            // The background tabs nest under their opener: open it so the rows show.
            let opener = ctl().borrow().tree().item(id("r2unread2").expect("id")).map(|i| i.parent.clone());
            if let Some(onyx_core::model::Parent::Folder { item_id }) = opener {
                let _ = ctl().borrow_mut().toggle_folder(item_id);
            }
            b().sidebar.reload();
            pass("set")
        }),
        step(F, "picture: sidebar with an unread dot", 1200, || {
            shot("r2sidebar-dot");
            pass("taken")
        }),
        step(F, "the strip says unread and scrolls when full", 300, || {
            layout("horizontal");
            let second = id("r2unread2").expect("id");
            let said = label(second).contains("unread");
            shot("r2sidebar-strip");
            for n in 0..14 {
                let _ = open("/", &format!("Fill the strip with a long title {n}"));
            }
            layout("horizontal");
            let scrolls = b().sidebar.strip().scrolls();
            expect(said && scrolls, "unread spoken, strip scrolls", format!("said {said} scrolls {scrolls}"))
        }),
        step(F, "picture: strip with an unread dot", 1200, || {
            shot("r2sidebar-strip-full");
            pass("taken")
        }),
        step(F, "a new tab goes to the right end of the strip", 200, || {
            layout("horizontal");
            let id = open("/", "Last on the strip");
            b().sidebar.strip().reload();
            let ids = b().sidebar.strip().tab_ids();
            expect(ids.last() == Some(&id), "last", format!("{:?}", ids.iter().position(|i| *i == id)))
        }),
        step(F, "tab density changes the strip height", 100, || {
            let set = |v: &str| crate::features::settings_ui::set(&cx(), "layout.tab_density", v.into());
            set("compact");
            let c = crate::features::tab_strip::strip_height();
            set("roomy");
            let r = crate::features::tab_strip::strip_height();
            set("default");
            let d = crate::features::tab_strip::strip_height();
            expect(c < d && d < r, format!("{c} < {d} < {r}"), format!("{c} / {d} / {r}"))
        }),
        step(F, "a dragged tab carries its link and title", 100, || {
            let id = id("r2unread").expect("id");
            let item = crate::features::sidebar::tab_pasteboard_item_with(&ctl().borrow(), id, true);
            let get = |t: &str| item.stringForType(&NSString::from_str(t)).map(|s| s.to_string());
            let got_url = get("public.url");
            let name = get("public.url-name");
            let own = get(crate::features::sidebar::DRAG_TYPE);
            expect(
                got_url.as_deref() == Some(self::url("/unread").as_str())
                    && name.is_some_and(|n| !n.is_empty())
                    && own == Some(id.to_string()),
                "url, title and our own id",
                format!("{got_url:?} {own:?}"),
            )
        }),
        step(F, "a link or URL text on the pasteboard is a dropped link", 100, || {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            let text = "public.utf8-plain-text";
            pb.setString_forType(&NSString::from_str(" https://example.org/a \n"), &NSString::from_str(text));
            let link = crate::features::sidebar::dropped_url(&pb).map(|u| u.to_string());
            pb.clearContents();
            pb.setString_forType(&NSString::from_str("not a link"), &NSString::from_str(text));
            let none = crate::features::sidebar::dropped_url(&pb);
            pb.clearContents();
            pb.setString_forType(&NSString::from_str("file:///etc/passwd"), &NSString::from_str(text));
            let file = crate::features::sidebar::dropped_url(&pb);
            expect(
                link.as_deref() == Some("https://example.org/a") && none.is_none() && file.is_none(),
                "web links only",
                format!("{link:?} {none:?} {file:?}"),
            )
        }),
        step(F, "move space left and right from the shortcuts", 300, || {
            let first = ctl().borrow().current_space();
            let second = ctl().borrow_mut().new_space("R2 second", "", "#3070a0", false).expect("space");
            let order = || ctl().borrow().tree().ordered_spaces().iter().map(|s| s.id).collect::<Vec<_>>();
            let start = order();
            crate::features::dispatch_action(&cx(), "spaces.move_left");
            let left = order();
            crate::features::dispatch_action(&cx(), "spaces.move_right");
            let right = order();
            let moved = start.iter().position(|s| *s == second) != left.iter().position(|s| *s == second);
            ctl().borrow_mut().switch_space(first).expect("back");
            expect(
                moved && right.iter().position(|s| *s == second) == start.iter().position(|s| *s == second),
                "moved left then right again",
                format!("{start:?} {left:?} {right:?}"),
            )
        }),
    ]
}
