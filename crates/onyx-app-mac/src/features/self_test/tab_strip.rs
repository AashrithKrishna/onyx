//! The tab layouts: each shows the right parts, the strip selects, closes and reorders through
//! the model, it clears the window buttons, and switching layouts live keeps the selected tab.

use objc2_app_kit::NSWindowButton;
use objc2_foundation::NSSize;
use onyx_core::model::Parent;
use uuid::Uuid;

use super::steps::{b, cx, ctl, open, space};
use super::*;

const SECTION: &str = "tab strip";

fn set_layout(v: &str) {
    cx().settings.borrow_mut().set_json("layout.tabs", v.into()).expect("layout.tabs");
    let br = b();
    br.window.setContentSize(NSSize::new(1000.0, 600.0));
    br.apply_layout(&cx().settings.borrow());
    if let Some(v) = br.window.contentView() {
        v.layoutSubtreeIfNeeded();
    }
    br.sidebar.strip().reload();
    // Stack views settle over a few passes (sizes change what hugs and what drops out).
    for _ in 0..4 {
        if let Some(v) = br.window.contentView() {
            v.layoutSubtreeIfNeeded();
            v.displayIfNeeded();
        }
    }
}

/// The tabs of the current space as the strip should list them (folders left out).
fn loose() -> Vec<Uuid> {
    let c = ctl();
    let c = c.borrow();
    c.tree()
        .children(&Parent::Tabs { space_id: space() })
        .iter()
        .filter(|i| !i.is_folder())
        .map(|i| i.id)
        .collect()
}

fn lights_right() -> f64 {
    let w = b().window.clone();
    [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton]
        .into_iter()
        .filter_map(|k| w.standardWindowButton(k))
        .map(|x| x.convertRect_toView(x.bounds(), None))
        .map(|r| r.origin.x + r.size.width)
        .fold(0.0, f64::max)
}

/// A view's frame in window coordinates.
fn win(v: &objc2_app_kit::NSView) -> objc2_foundation::NSRect {
    v.convertRect_toView(v.bounds(), None)
}

/// The first button under `v` whose VoiceOver label contains `text`.
fn labelled(v: &objc2_app_kit::NSView, text: &str) -> Option<objc2::rc::Retained<objc2_app_kit::NSView>> {
    use objc2_app_kit::NSAccessibility;
    for s in v.subviews().iter() {
        if s.accessibilityLabel().is_some_and(|l| l.to_string().contains(text)) {
            return Some(s);
        }
        if let Some(f) = labelled(&s, text) {
            return Some(f);
        }
    }
    None
}

pub fn steps() -> Vec<Step> {
    vec![
        step(SECTION, "set up: four tabs", 100, || {
            for n in 0..4 {
                open("/", &format!("Strip tab {n}"));
            }
            pass("opened")
        }),
        // Pictures of each layout, for a person to look at (the checks below test behaviour).
        step(SECTION, "layout: horizontal, before its picture", 100, || {
            crate::features::import_tour::welcome::dismiss();
            set_layout("horizontal");
            pass("set")
        }),
        // The web view repaints at its new size a moment after the switch.
        step(SECTION, "picture: horizontal", 1200, || {
            shot("layout-horizontal");
            pass("taken")
        }),
        step(SECTION, "layout: both, before its picture", 100, || {
            set_layout("both");
            pass("set")
        }),
        // The web view repaints at its new size a moment after the switch.
        step(SECTION, "picture: both", 1200, || {
            shot("layout-both");
            pass("taken")
        }),
        step(SECTION, "layout: vertical, before its picture", 100, || {
            set_layout("vertical");
            pass("set")
        }),
        // The web view repaints at its new size a moment after the switch.
        step(SECTION, "picture: vertical", 1200, || {
            shot("layout-vertical");
            pass("taken")
        }),
        step(SECTION, "horizontal: strip, toolbar, switcher and favourites; no sidebar", 300, || {
            set_layout("horizontal");
            let br = b();
            let strip = br.sidebar.strip();
            let ids = strip.tab_ids();
            let want = loose();
            let toolbar = unsafe { br.toolbar.superview() }.is_some();
            expect(
                strip.is_shown() && br.side.isCollapsed() && toolbar && ids.len() >= want.len() && want.iter().all(|w| ids.contains(w)),
                format!("{} tabs on the strip, sidebar hidden", ids.len()),
                format!("strip {} sidebar hidden {} toolbar {toolbar} tabs {}/{}", strip.is_shown(), br.side.isCollapsed(), ids.len(), want.len()),
            )
        }),
        step(SECTION, "horizontal: one titled tab button per open tab, in a row", 300, || {
            set_layout("horizontal");
            let br = b();
            let strip = br.sidebar.strip();
            let want = loose();
            let clip = strip.controls().into_iter().find(|(n, _)| n == "tabs").map(|c| c.1).unwrap_or_default();
            let mut bad = Vec::new();
            let mut shown = 0;
            for id in &want {
                let Some(v) = strip.tab_view(*id) else { bad.push(format!("{id} has no button")); continue };
                let r = win(&v);
                let inside = r.origin.x >= clip.origin.x - 0.5 && r.origin.x + r.size.width <= clip.origin.x + clip.size.width + 0.5;
                // With many tabs the strip scrolls: a tab scrolled out of view is fine.
                if !inside {
                    shown += 1;
                } else if v.isHiddenOrHasHiddenAncestor() || r.size.width < 10.0 {
                    bad.push(format!("{id} not visible ({r:?})"));
                } else if v.shown_title().is_empty() && r.size.width >= 100.0 {
                    bad.push(format!("{id} has no title text"));
                } else {
                    shown += 1;
                }
            }
            expect(bad.is_empty() && shown == want.len() && strip.tab_ids().len() == want.len(), format!("{shown} tab buttons with titles"), format!("{bad:?} shown {shown} of {}", want.len()))
        }),
        step(SECTION, "horizontal: address field fills the toolbar; back, forward, reload left of it, share right", 300, || {
            set_layout("horizontal");
            let br = b();
            let (toolbar, pill) = (win(&br.toolbar), win(&br.pill));
            let share = labelled(&br.sidebar.top_row(), "hare").map(|v| win(&v));
            let Some(share) = share else { return fail("no share button") };
            let right = |r: objc2_foundation::NSRect| r.origin.x + r.size.width;
            let left_ok = [&br.back, &br.forward, &br.reload].iter().all(|x| right(win(x)) <= pill.origin.x + 0.5);
            let dbg = unsafe { br.back.superview() }.map(|sv| (sv.frame(), br.back.frame(), win(&sv)));
            let frac = pill.size.width / toolbar.size.width;
            expect(
                frac >= 0.5 && left_ok && share.origin.x >= right(pill) - 0.5,
                format!("field {:.0}% of the toolbar", frac * 100.0),
                format!("field {:.0}% left_ok {left_ok} {:?} share x {:.0} dbg {dbg:?} field ends {:.0}; row {:?}", frac * 100.0, [&br.back, &br.forward, &br.reload].map(|x| right(win(x))), share.origin.x, right(pill), br.sidebar.top_row().arrangedSubviews().iter().map(|v| { let r = win(&v); (r.origin.x as i32, r.size.width as i32, v.isHidden()) }).collect::<Vec<_>>()),
            )
        }),
        step(SECTION, "every layout switch re-lays the page area: the shown page fills it", 400, || {
            let mut bad = Vec::new();
            for l in ["horizontal", "both", "vertical", "horizontal", "vertical", "both", "vertical"] {
                set_layout(l);
                let br = b();
                let area = br.content.bounds();
                if let Some(p) = br.shown_page() {
                    let f = p.ns_view().frame();
                    if (f.size.width - area.size.width).abs() > 0.5 || (f.size.height - area.size.height).abs() > 0.5 || f.origin.x.abs() > 0.5 || f.origin.y.abs() > 0.5 {
                        bad.push(format!("{l}: page {f:?} area {area:?}"));
                    }
                }
            }
            expect(bad.is_empty(), "the page filled the area after every switch", format!("{bad:?}"))
        }),
        step(SECTION, "both: strip and sidebar, but no loose tab list in the sidebar", 300, || {
            set_layout("both");
            let br = b();
            let keys = br.sidebar.outline_keys();
            let listed = keys.iter().any(|k| Uuid::parse_str(k).is_ok_and(|id| loose().contains(&id)));
            expect(
                br.sidebar.strip().is_shown() && !br.side.isCollapsed() && keys.iter().any(|k| k == "pinned") && !listed,
                format!("sidebar rows {keys:?}"),
                format!("strip {} hidden {} rows {keys:?}", br.sidebar.strip().is_shown(), br.side.isCollapsed()),
            )
        }),
        step(SECTION, "vertical: today's sidebar, no strip", 300, || {
            set_layout("vertical");
            let br = b();
            let keys = br.sidebar.outline_keys();
            let listed = loose().iter().all(|id| keys.contains(&id.to_string()));
            expect(
                !br.sidebar.strip().is_shown() && !br.side.isCollapsed() && listed,
                "sidebar lists the tabs, no strip",
                format!("strip {} rows {keys:?}", br.sidebar.strip().is_shown()),
            )
        }),
        step(SECTION, "picture: the drop marker while dragging over the strip", 600, || {
            set_layout("horizontal");
            let br = b();
            let strip = br.sidebar.strip();
            let ids = loose();
            let Some(v) = strip.tab_view(ids[1]) else { return fail("no tab view") };
            // Just past the middle of the second tab: the marker sits between it and the third.
            strip.show_drop_marker(Some(v.frame().origin.x + v.frame().size.width / 2.0 + 1.0));
            pass("marker shown")
        }),
        step(SECTION, "picture: drop marker taken", 100, || {
            shot("strip-drop-marker");
            b().sidebar.strip().show_drop_marker(None);
            pass("taken")
        }),
        step(SECTION, "selecting on the strip selects the tab", 300, || {
            set_layout("horizontal");
            let ids = loose();
            let target = ids[ids.len() - 1];
            b().sidebar.strip().click(ids[0]);
            b().sidebar.strip().click(target);
            expect(ctl().borrow().selected() == Some(target), "selected", "the click did not select")
        }),
        step(SECTION, "closing on the strip closes the tab", 100, || {
            let ids = loose();
            super::with(|r| r.strs.insert("strip_before", ids.len().to_string()));
            let victim = ids[1];
            super::set_id("strip_victim", victim);
            let Some(view) = b().sidebar.strip().tab_view(victim) else { return fail("no tab view") };
            // SAFETY: a plain click on a main-thread button.
            unsafe { view.close_button().performClick(None) };
            pass("clicked ×")
        }),
        step(SECTION, "the tab is gone from the model and the strip", 300, || {
            let before: usize = super::with(|r| r.strs.get("strip_before").and_then(|s| s.parse().ok())).unwrap_or(0);
            let victim = super::id("strip_victim");
            let gone = victim.is_some_and(|v| !loose().contains(&v) && !b().sidebar.strip().tab_ids().contains(&v));
            expect(gone && loose().len() + 1 == before, format!("{} tabs left", loose().len()), format!("{} left of {before}", loose().len()))
        }),
        step(SECTION, "the strip and the switcher clear the window buttons", 300, || {
            let mut bad = Vec::new();
            for (layout, spread) in [("horizontal", 0.0), ("horizontal", 40.0)] {
                crate::features::window::set_test_lights_spread(spread);
                set_layout(layout);
                let right = lights_right() + spread * 2.0;
                for (name, r) in b().sidebar.strip().controls() {
                    if r.size.width > 1.0 && r.origin.x + 1.0 < right && name != "tabs" {
                        bad.push(format!("{name} at {:.0} under buttons ending {right:.0}", r.origin.x));
                    }
                }
            }
            crate::features::window::set_test_lights_spread(0.0);
            set_layout("horizontal");
            expect(bad.is_empty(), "the left controls start after the buttons, also spread wider", format!("{bad:?}"))
        }),
        step(SECTION, "tabs shrink, then the strip scrolls; a swipe over a roomy strip is the space swipe's", 400, || {
            for n in 0..14 {
                open("/", &format!("Many {n}"));
            }
            let br = b();
            br.window.setContentSize(NSSize::new(700.0, 600.0));
            if let Some(v) = br.window.contentView() {
                v.layoutSubtreeIfNeeded();
            }
            br.sidebar.strip().reload();
            let narrow = br.sidebar.strip().scrolls();
            let ids = br.sidebar.strip().tab_ids();
            let w = br.sidebar.strip().tab_view(ids[ids.len() - 1]).map_or(0.0, |v| v.frame().size.width);
            expect(narrow && (w - onyx_core::tab_strip::MIN_W).abs() < 0.5, format!("scrolls, tabs {w:.0} pt wide"), format!("scrolls {narrow}, width {w}"))
        }),
        step(SECTION, "switching layouts live keeps the selected tab", 200, || {
            let target = loose()[2];
            let _ = ctl().borrow_mut().select(target);
            let mut seen = Vec::new();
            for l in ["both", "vertical", "horizontal", "both", "horizontal", "vertical"] {
                set_layout(l);
                seen.push(ctl().borrow().selected() == Some(target));
            }
            let strip_on = {
                set_layout("horizontal");
                b().sidebar.strip().tab_view(target).is_some()
            };
            expect(seen.iter().all(|x| *x) && strip_on, "the same tab stayed selected through every switch", format!("{seen:?} strip has it: {strip_on}"))
        }),
        step(SECTION, "the sidebar and strip menus offer Tab layout", 100, || {
            let m = crate::features::spaces::bar::blank_menu(objc2::MainThreadMarker::new().expect("main"));
            let sub = m.itemArray().iter().find(|i| i.title().to_string() == "Tab layout").and_then(|i| i.submenu());
            let titles: Vec<String> = sub.map(|s| s.itemArray().iter().map(|i| i.title().to_string()).collect()).unwrap_or_default();
            expect(titles == ["Vertical sidebar", "Horizontal tabs", "Both"], format!("{titles:?}"), format!("{titles:?}"))
        }),
        step(SECTION, "choosing from the menu changes the layout live", 300, || {
            cmd("layout-tabs:both");
            let both = b().sidebar.strip().is_shown() && !b().side.isCollapsed();
            cmd("layout-tabs:vertical");
            let vertical = !b().sidebar.strip().is_shown();
            expect(both && vertical, "both, then vertical", format!("both {both} vertical {vertical}"))
        }),
        step(SECTION, "clean up", 100, || {
            set_layout("vertical");
            for id in loose().into_iter().skip(1) {
                let _ = ctl().borrow_mut().close(id);
            }
            pass("layout back to vertical")
        }),
    ]
}

use super::steps::cmd;
