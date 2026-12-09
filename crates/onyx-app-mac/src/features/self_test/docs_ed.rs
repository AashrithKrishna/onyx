//! The doc editor screen: the header, its menu row, the Share pill, the page, the ruler and the
//! word count are all on screen inside the window (light and dark Mac, wide and narrow window),
//! the title renames the doc, and the side panels fold away rather than overlap the page.

use std::rc::Rc;

use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSView,
};
use objc2_foundation::{NSPoint, NSRange, NSSize};

use super::steps::{b, ctl, cx};
use super::*;
use crate::features::docs::editor::Editor;
use crate::features::docs::format::{self, Style};
use crate::features::docs::{self, import};

const MD: &str = "# Trip plan\n\nGoa, 20 to 27 December\n\n## Flights\n\nLeaving Saturday morning, back the next Sunday. Book by Friday so the fares don't go up.\n\n## Packing list\n\n- [x] Passport\n- [ ] Charger and adaptor\n- [ ] Sunscreen\n";

fn tab() -> Option<Uuid> {
    id("ed doc tab")
}

fn ed() -> Option<Rc<Editor>> {
    docs::editor_of_tab(tab()?)
}

fn resize(w: f64, h: f64) {
    let br = b();
    br.window.setContentSize(NSSize::new(w, h));
    if let Some(v) = br.window.contentView() {
        v.layoutSubtreeIfNeeded();
    }
    if let Some(e) = ed() {
        for _ in 0..3 {
            e.container.layoutSubtreeIfNeeded();
            e.relayout();
        }
    }
}

fn appearance(dark: bool) {
    // SAFETY: immutable extern statics.
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    b().window
        .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
}

/// Whether `v` has a size and lies inside the window's content view.
fn inside(v: &NSView) -> Result<(), String> {
    let Some(content) = b().window.contentView() else {
        return Err("no content view".into());
    };
    let r = content.convertRect_fromView(v.bounds(), Some(v));
    let w = content.bounds();
    let ok = !v.isHiddenOrHasHiddenAncestor()
        && r.size.width > 0.0
        && r.size.height > 0.0
        && r.origin.x >= w.origin.x - 0.5
        && r.origin.y >= w.origin.y - 0.5
        && r.origin.x + r.size.width <= w.origin.x + w.size.width + 0.5
        && r.origin.y + r.size.height <= w.origin.y + w.size.height + 0.5;
    if ok {
        Ok(())
    } else {
        Err(format!(
            "frame {r:?} in window {w:?}, hidden {}",
            v.isHiddenOrHasHiddenAncestor()
        ))
    }
}

fn check_screen(e: &Editor) -> Outcome {
    let mut problems = Vec::new();
    let mut need = |name: &str, v: &NSView| {
        if let Err(m) = inside(v) {
            problems.push(format!("{name}: {m}"));
        }
    };
    need("header", &e.header.view);
    need("title", &e.header.title);
    need("share", &e.header.share);
    for (i, m) in e.header.menu_buttons.iter().enumerate() {
        need(&format!("menu {i}"), m);
    }
    // The page is fixed at 816: a narrow window scrolls it sideways, so only its visibility is checked.
    if e.text.isHiddenOrHasHiddenAncestor() {
        problems.push("page hidden".into());
    }
    let (out, com) = e.panels_visible();
    // The page never overlaps a panel.
    let page = e
        .text
        .window()
        .and_then(|w| w.contentView())
        .map(|c| c.convertRect_fromView(e.text.bounds(), Some(&e.text)));
    let scroll = e
        .scroll
        .window()
        .and_then(|w| w.contentView())
        .map(|c| c.convertRect_fromView(e.scroll.bounds(), Some(&e.scroll)));
    // The page is fixed: it either fits or the canvas scrolls (the scroll view is never narrower).
    if let (Some(p), Some(s)) = (page, scroll)
        && s.size.width >= 848.0
        && (p.origin.x < s.origin.x - 0.5 || p.origin.x + p.size.width > s.origin.x + s.size.width + 0.5)
    {
        problems.push(format!("page {p:?} sticks out of {s:?} (outline {out}, comments {com})"));
    }
    // A floating panel never overlaps the page.
    let page_c = e.container.convertRect_fromView(e.text.bounds(), Some(&e.text));
    for (name, shown, f) in [("outline", out, e.outline.view.frame()), ("comments", com, e.comments.view.frame())] {
        let over = f.origin.x < page_c.origin.x + page_c.size.width && f.origin.x + f.size.width > page_c.origin.x;
        if shown && over && !(name == "outline" && e.outline_overlaid()) {
            problems.push(format!("{name} {f:?} overlaps page {page_c:?}"));
        }
    }
    expect(
        problems.is_empty(),
        format!("all on screen (outline {out}, comments {com})"),
        problems.join("; "),
    )
}

/// The page is centred in what shows, starts one gutter and a ruler from the top, and the
/// ruler lies exactly above it.
fn check_zoomed(e: &Editor) -> Result<String, String> {
    let bounds = e.scroll.contentView().bounds();
    let (page, ruler) = (e.text.frame(), e.ruler_frame());
    let visible_mid = bounds.origin.x + bounds.size.width / 2.0;
    let page_mid = page.origin.x + page.size.width / 2.0;
    let mut bad = Vec::new();
    // A window narrower than the page scrolls instead of centring it.
    if bounds.size.width >= 816.0 + 32.0 && (page_mid - visible_mid).abs() > 2.0 {
        bad.push(format!(
            "page midX {page_mid} vs visible midX {visible_mid}"
        ));
    }
    if (ruler.origin.x - page.origin.x).abs() > 2.0
        || (ruler.size.width - page.size.width).abs() > 2.0
    {
        bad.push(format!("ruler {ruler:?} vs page {page:?}"));
    }
    if (ruler.origin.y - bounds.origin.y.max(0.0)).abs() > 2.0 || (ruler.size.height - 24.0).abs() > 0.5 {
        bad.push(format!("ruler {ruler:?} is not 24 tall at the top of what shows ({bounds:?})"));
    }
    if bad.is_empty() {
        Ok(format!(
            "magnification {:.2}: page midX {page_mid} = visible {visible_mid}",
            e.scroll.magnification()
        ))
    } else {
        Err(bad.join("; "))
    }
}

pub fn steps() -> Vec<Step> {
    vec![
        step(
            "docs editor",
            "a new doc is made for the editor screen checks",
            700,
            || {
                crate::features::import_tour::welcome::dismiss();
                crate::features::dispatch_action(&cx(), docs::NEW);
                pass("asked for a new doc")
            },
        ),
        step(
            "docs editor",
            "set up a wide window (light Mac)",
            600,
            || {
                let Some(t) = b().shown() else {
                    return fail("no tab shown");
                };
                set_id("ed doc tab", t);
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                appearance(false);
                e.replace_all(&import::from_markdown(MD));
                for (text, style) in [
                    ("Trip plan", Style::Heading(1)),
                    ("Flights", Style::Heading(2)),
                    ("Packing list", Style::Heading(2)),
                ] {
                    let all = e.text.string().to_string();
                    if let Some(byte) = all.find(text) {
                        let at = all[..byte].encode_utf16().count();
                        e.text
                            .setSelectedRange(NSRange::new(at, text.encode_utf16().count()));
                        format::set_style(&e, style);
                    }
                }
                e.text.setSelectedRange(NSRange::new(0, 0));
                e.relayout();
                e.show_comments(false);
                resize(1280.0, 800.0);
                pass("1280x800")
            },
        ),
        step(
            "docs editor",
            "the whole editor screen is on screen in a wide window (light Mac)",
            100,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                shot("docs-ed-1280-light");
                check_screen(&e)
            },
        ),
        step("docs editor", "set up a dark Mac", 600, || {
            appearance(true);
            resize(1280.0, 800.0);
            pass("dark")
        }),
        step(
            "docs editor",
            "the same screen in a dark Mac keeps the light page and header",
            100,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                shot("docs-ed-1280-dark");
                check_screen(&e)
            },
        ),
        step("docs editor", "set up a narrow window", 600, || {
            let Some(e) = ed() else {
                return fail("no editor");
            };
            appearance(false);
            e.show_comments(true);
            resize(1000.0, 700.0);
            pass("1000x700")
        }),
        step(
            "docs editor",
            "in a narrow window the panels fold away and nothing overlaps the page",
            100,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                shot("docs-ed-1000-narrow");
                let r = check_screen(&e);
                let (_, com) = e.panels_visible();
                e.show_comments(false);
                resize(1280.0, 800.0);
                if com {
                    fail("comments still shown in a narrow window")
                } else {
                    r
                }
            },
        ),
        step(
            "docs editor",
            "typing a title renames the doc and its tab, and editing the text keeps it",
            300,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                e.rename("Goa trip");
                e.replace_all(&import::from_markdown("# Something else\n\nbody"));
                let c = ctl();
                let c = c.borrow();
                let t = tab().unwrap_or_default();
                let tab_title = c
                    .device()
                    .open_pages
                    .get(&t)
                    .map(|p| p.title.clone())
                    .or_else(|| {
                        c.tree()
                            .item(t)
                            .and_then(|i| i.page_title().map(str::to_owned))
                    })
                    .unwrap_or_default();
                let meta = e.meta.borrow().title.clone();
                expect(
                    meta == "Goa trip" && tab_title == "Goa trip",
                    "renamed and kept",
                    format!("meta {meta:?}, tab {tab_title:?}"),
                )
            },
        ),
        step(
            "docs editor",
            "imported Markdown and Word headings appear in the outline",
            200,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                let md = "# Big\n\ntext\n\n## Medium\n\nmore\n\n### Small\n\nend\n";
                e.replace_all(&import::from_markdown(md));
                let from_md: Vec<(u8, String)> = e
                    .outline
                    .headings
                    .borrow()
                    .iter()
                    .map(|h| (h.level, h.title.clone()))
                    .collect();
                let bytes = match crate::features::docs::export::to_docx(&import::from_markdown(md))
                {
                    Ok(b) => b,
                    Err(err) => return fail(err),
                };
                let path = std::env::temp_dir().join("onyx-docs-ed-outline.docx");
                if std::fs::write(&path, bytes).is_err() {
                    return fail("couldn't write the temp .docx");
                }
                let docx = import::from_docx(&path);
                let _ = std::fs::remove_file(&path);
                let Ok(docx) = docx else {
                    return fail("the .docx would not import");
                };
                e.replace_all(&docx.attr);
                let from_docx: Vec<(u8, String)> = e
                    .outline
                    .headings
                    .borrow()
                    .iter()
                    .map(|h| (h.level, h.title.clone()))
                    .collect();
                let want = vec![
                    (1, "Big".to_owned()),
                    (2, "Medium".to_owned()),
                    (3, "Small".to_owned()),
                ];
                expect(
                    from_md == want && from_docx == want,
                    "both imports list 3 headings",
                    format!("markdown {from_md:?}, word {from_docx:?}"),
                )
            },
        ),
        step("docs editor", "zoom 50 percent", 500, || {
            let Some(e) = ed() else {
                return fail("no editor");
            };
            crate::features::docs::toolbar::zoom::apply(&e, 0);
            pass("zoomed to 50%")
        }),
        step(
            "docs editor",
            "at 50 percent the page is centred, top-aligned and the ruler sits on it",
            100,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                shot("docs-ed-zoom50");
                let r = check_zoomed(&e);
                // Typing keeps it centred.
                e.replace_all(&import::from_markdown(
                    "# Zoomed\n\nmore text after the zoom",
                ));
                let again = check_zoomed(&e);
                match (r, again) {
                    (Ok(m), Ok(_)) => pass(m),
                    (Err(m), _) | (_, Err(m)) => fail(m),
                }
            },
        ),
        step("docs editor", "zoom 150 percent", 500, || {
            let Some(e) = ed() else {
                return fail("no editor");
            };
            crate::features::docs::toolbar::zoom::apply(&e, 5);
            pass("zoomed to 150%")
        }),
        step(
            "docs editor",
            "at 150 percent the page is centred, top-aligned and the ruler sits on it",
            100,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                shot("docs-ed-zoom150");
                let r = check_zoomed(&e);
                crate::features::docs::toolbar::zoom::apply(&e, 3);
                match r {
                    Ok(m) => pass(m),
                    Err(m) => fail(m),
                }
            },
        ),
        step("docs editor", "set up three pages in a 1440 window (light)", 700, || {
            let Some(e) = ed() else {
                return fail("no editor");
            };
            appearance(false);
            e.show_comments(false);
            resize(1440.0, 900.0);
            // Enough lines for three sheets, whatever the line height is.
            for n in (60..600).step_by(6) {
                let text: String = (1..=n).map(|i| format!("Line {i} of the three page check\n\n")).collect();
                e.replace_all(&import::from_markdown(&text));
                if e.sheet_frames().len() >= 3 {
                    break;
                }
            }
            e.show_ruler(true);
            e.relayout();
            pass("1440x900")
        }),
        step(
            "docs editor",
            "three pages of text make three sheets 12 px apart, centred, with no line in a page break",
            200,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                if let Some(d) = e.scroll.documentView() {
                    d.scrollPoint(NSPoint::new(0.0, 0.0));
                }
                e.stick_ruler();
                shot("docs-ed-1440-3pages-light");
                let sheets = e.sheet_frames();
                let mut bad = Vec::new();
                if sheets.len() != 3 {
                    bad.push(format!("{} sheets, wanted 3", sheets.len()));
                }
                for w in sheets.windows(2) {
                    let gap = w[1].origin.y - (w[0].origin.y + w[0].size.height);
                    if (gap - 12.0).abs() > 0.5 {
                        bad.push(format!("gap {gap}"));
                    }
                }
                if sheets.iter().any(|s| (s.size.width - 816.0).abs() > 0.5 || (s.size.height - 1056.0).abs() > 0.5) {
                    bad.push("a sheet is not 816x1056".into());
                }
                // The word count is off by default and shows from View.
                let hidden = e.status_view().isHidden();
                e.show_words(true);
                if !hidden || inside(&e.status_view()).is_err() {
                    bad.push("the word count is not hidden by default or does not show".into());
                }
                e.show_words(false);
                let n = e.lines_in_bands();
                if n > 0 {
                    bad.push(format!("{n} lines inside a page break"));
                }
                let b = e.scroll.contentView().bounds();
                let (page, visible_mid) = (e.text.frame(), b.origin.x + b.size.width / 2.0);
                if (page.origin.x + page.size.width / 2.0 - visible_mid).abs() > 2.0 {
                    bad.push(format!("page {page:?} is not centred in {b:?}"));
                }
                // The outline floats in the margin if it clears the page, else hides behind its button.
                let (out, _) = e.panels_visible();
                let page_c = e.container.convertRect_fromView(e.text.bounds(), Some(&e.text));
                let o = e.outline.view.frame();
                if out && o.origin.x + o.size.width > page_c.origin.x {
                    bad.push(format!("outline {o:?} overlaps page {page_c:?}"));
                }
                // Scrolled down, the ruler stays on top and the gap between sheets shows.
                if let Some(d) = e.scroll.documentView() {
                    d.scrollPoint(NSPoint::new(0.0, 900.0));
                }
                e.stick_ruler();
                shot("docs-ed-1440-3pages-scrolled");
                if (e.ruler_frame().origin.y - e.scroll.contentView().bounds().origin.y).abs() > 2.0 {
                    bad.push("the ruler did not stay on top".into());
                }
                if let Some(d) = e.scroll.documentView() {
                    d.scrollPoint(NSPoint::new(0.0, 0.0));
                }
                expect(bad.is_empty(), "3 sheets, gaps 12, no line in a break, centred, outline clear", bad.join("; "))
            },
        ),
        step(
            "docs editor",
            "a table, a checklist and a bulleted list that reach a page break never put text in it",
            1500,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                let mut bad = Vec::new();
                for (what, k) in [("table", 0), ("checklist", 1), ("bullets", 2)] {
                    // Vary where the block starts so some start, and some run over, the break.
                    for lead in (28..44).step_by(2) {
                        let mut md: String = (1..=lead).map(|i| format!("Line {i}\n\n")).collect();
                        let items = |m: &str| (1..=14).map(|i| format!("{m} item {i}\n")).collect::<String>();
                        match k {
                            1 => md.push_str(&items("- [ ]")),
                            2 => md.push_str(&items("-")),
                            _ => {}
                        }
                        if k != 0 {
                            md.push_str("\nafter");
                        }
                        e.replace_all(&import::from_markdown(&md));
                        if k == 0 {
                            let end = e.text.string().to_string().encode_utf16().count();
                            e.text.setSelectedRange(NSRange::new(end, 0));
                            format::insert_table(&e, 8, 2);
                        }
                        e.relayout();
                        if lead == 34 {
                            if let Some(d) = e.scroll.documentView() {
                                d.scrollPoint(NSPoint::new(0.0, 650.0));
                            }
                            e.stick_ruler();
                            shot(&format!("docs-ed-break-{what}"));
                            if let Some(d) = e.scroll.documentView() {
                                d.scrollPoint(NSPoint::new(0.0, 0.0));
                            }
                        }
                        let n = e.lines_in_bands();
                        if n > 0 {
                            bad.push(format!("{what} after {lead} lines: {n} lines in a break"));
                        }
                    }
                }
                e.replace_all(&import::from_markdown("x"));
                expect(bad.is_empty(), "no table, checklist or bullet text in a page break", bad.join("; "))
            },
        ),
        step("docs editor", "the three pages in a dark Mac and a 1280 and a 1000 window", 900, || {
            let Some(e) = ed() else {
                return fail("no editor");
            };
            appearance(true);
            shot("docs-ed-1440-3pages-dark");
            resize(1280.0, 800.0);
            shot("docs-ed-1280-3pages-dark");
            appearance(false);
            shot("docs-ed-1280-3pages-light");
            resize(1000.0, 700.0);
            shot("docs-ed-1000-3pages-light");
            let r = check_screen(&e);
            resize(1280.0, 800.0);
            r
        }),
        step(
            "docs editor",
            "the ruler can be hidden from View",
            200,
            || {
                let Some(e) = ed() else {
                    return fail("no editor");
                };
                e.show_ruler(false);
                let hidden = !e.ruler_shown();
                e.show_ruler(true);
                expect(
                    hidden && e.ruler_shown(),
                    "ruler toggles",
                    "ruler did not toggle",
                )
            },
        ),
    ]
}
