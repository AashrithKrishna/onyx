//! The assistant (feature name "assistant"): its column opens beside the page, on the side
//! away from the sidebar, the page makes room for it and takes it back; a conversation lays out
//! as bubbles on the right and answers on the left (pictures `assistant-empty` and
//! `assistant-chat`); greetings and other jobs get their answer without a model.

use super::steps::{b, open};
use super::*;

/// A picture of the browser window itself (a fresh profile's welcome tour may be in front).
fn picture(name: &str) -> Outcome {
    let dir = with(|r| r.dir.clone());
    let path = dir.join(format!("{name}.png"));
    let Some(v) = crate::features::window::normal().and_then(|b| b.window.contentView()) else {
        return fail("no browser window");
    };
    expect(
        super::snap::view(&v, &path),
        format!("{name}.png"),
        "couldn't save the picture",
    )
}

pub fn steps() -> Vec<Step> {
    vec![
        step("assistant", "start: a page is shown and the assistant is closed", 0, || {
            // A fresh profile's welcome tour covers the window: skip it, as the person can.
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            open("/p?t=Assistant", "Assistant");
            let full = b().cx.content.frame().size.width;
            expect(
                crate::features::ai::test_frames().is_none() && full > 0.0,
                format!("page {full:.0} pt wide"),
                "the assistant was already open",
            )
        }),
        step("assistant", "it opens as a column beside the page", 300, || {
            let before = b().cx.content.frame().size.width;
            crate::features::ai::test_toggle();
            match crate::features::ai::test_frames() {
                Some((col, page)) => {
                    let gap = crate::features::window::look::gap();
                    let right = page.origin.x + page.size.width;
                    expect(
                        col.size.width >= 200.0
                            && (col.origin.x - (right + gap)).abs() < 1.0
                            && page.size.width < before,
                        format!(
                            "column {:.0} pt at x {:.0}, page {:.0} → {:.0} pt",
                            col.size.width, col.origin.x, before, page.size.width
                        ),
                        format!("column {col:?}, page {page:?}, page was {before:.0}"),
                    )
                }
                None => fail("no column after opening"),
            }
        }),
        step("assistant", "picture: empty", 300, || {
            picture("assistant-empty")
        }),
        step("assistant", "the title sits on the header buttons' centre line", 0, || {
            match crate::features::ai::test_header_offset() {
                Some(d) => expect(d.abs() < 1.5, format!("{d:.1} pt apart"), format!("title and buttons {d:.1} pt apart")),
                None => fail("no header"),
            }
        }),
        step("assistant", "the message box sits at the bottom of the column", 0, || {
            match crate::features::ai::test_composer_gap() {
                Some(gap) => expect(
                    gap < 60.0,
                    format!("{gap:.0} pt from the bottom"),
                    format!("the message box is {gap:.0} pt from the bottom"),
                ),
                None => fail("no message box"),
            }
        }),
        step("assistant", "a conversation lays out", 0, || {
            expect(
                crate::features::ai::test_seed(),
                "question, answer with a source link, and an error",
                "the transcript didn't show the answer",
            )
        }),
        step("assistant", "your message is a bubble on the right, the answer runs from the left", 0, || {
            match crate::features::ai::test_layout() {
                Some((right_gap, left_gap, bubble, width)) => expect(
                    right_gap.abs() < 1.0 && left_gap.abs() < 1.0 && bubble < width * 0.85,
                    format!("bubble {bubble:.0} of {width:.0} pt, flush right; answer flush left"),
                    format!("bubble gap {right_gap:.1}, answer gap {left_gap:.1}, bubble {bubble:.0} of {width:.0}"),
                ),
                None => fail("no bubble or answer laid out"),
            }
        }),
        step("assistant", "messages follow each other from the top, close together", 0, || {
            let Some((rows, bubble)) = crate::features::ai::test_rows() else { return fail("no rows") };
            let messages = &rows[..rows.len() - 1];
            let ordered = messages.windows(2).all(|w| (0.0..=20.0).contains(&(w[1].0 - w[0].1)));
            let ok = ordered && messages[0].0 < 20.0 && messages[0].1 - messages[0].0 <= bubble + 1.0;
            let seen = format!("rows {rows:.0?}, first bubble {bubble:.0} pt");
            expect(ok, seen.clone(), seen)
        }),
        step("assistant", "no button or box is squashed", 0, || {
            let heights = crate::features::ai::test_pill_heights();
            let seen = format!("heights {heights:.0?}");
            expect(heights.len() >= 4 && heights.iter().all(|h| *h >= 20.0), seen.clone(), seen)
        }),
        step("assistant", "picture: chat", 300, || {
            picture("assistant-chat")
        }),
        step("assistant", "a greeting and other jobs are answered without a model", 0, || {
            let hi = crate::features::ai::test_send("bro whats up");
            let poem = crate::features::ai::test_send("write me a poem");
            expect(
                hi.contains("organize your tabs and bookmarks") && poem.contains("Sorry, I can\u{2019}t help with that"),
                "a greeting says what it does; a poem gets a sorry",
                format!("transcript: {poem}"),
            )
        }),
        step("assistant", "ask to organize six bookmarks", 0, || {
            use crate::features::library::bookmarks::with;
            let c = super::steps::cx();
            let pages = [
                ("https://www.bbcgoodfood.com/recipes/butter-chicken", "Butter chicken recipe"),
                ("https://www.bbcgoodfood.com/recipes/naan", "Easy naan bread recipe"),
                ("https://www.booking.com/boston", "Boston hotels near MIT"),
                ("https://www.booking.com/cambridge", "Cambridge guesthouses for the MIT visit"),
                ("https://doc.rust-lang.org/book/ownership", "Rust book: ownership"),
                ("https://doc.rust-lang.org/std/vec", "Rust std: Vec"),
            ];
            with(&c, |s| {
                for (u, t) in pages {
                    s.add(url::Url::parse(u).unwrap(), t, 1);
                }
            });
            let said = crate::features::ai::test_send("organize my bookmarks");
            expect(said.contains("organize my bookmarks"), "asked", format!("transcript: {said}"))
        }),
        step("assistant", "the bookmarks plan groups them, and Apply files them (Undo organize takes it back)", 1000, || {
            use crate::features::library::bookmarks::with;
            let Some((bookmarks, folders)) = crate::features::ai::test_pending() else {
                return fail("no plan yet");
            };
            let c = super::steps::cx();
            let placed: usize = folders.iter().map(|(_, n)| n).sum();
            crate::features::ai::test_apply();
            let filed = with(&c, |s| s.items().iter().filter(|b| b.folder.is_some()).count());
            let undone = with(&c, |s| s.undo_organize() && s.items().iter().all(|b| b.folder.is_none()));
            with(&c, |s| {
                let ids: Vec<_> = s.items().iter().map(|b| b.id).collect();
                for id in ids {
                    s.remove(id);
                }
            });
            crate::features::library::bookmarks::reload(&c);
            expect(
                bookmarks && folders.len() >= 2 && placed >= 4 && filed == placed && undone,
                format!("folders {folders:?}; {filed} filed, then put back"),
                format!("bookmarks plan {bookmarks}; folders {folders:?}; filed {filed} of {placed}; undone {undone}"),
            )
        })
        .retry(90),
        step("assistant", "closing gives the page its room back", 300, || {
            crate::features::ai::test_toggle();
            let gap = crate::features::window::look::gap();
            // SAFETY: a plain property getter on the main thread.
            let holder = unsafe { b().cx.content.superview() }.map(|h| h.bounds().size.width);
            let w = b().cx.content.frame().size.width;
            expect(
                crate::features::ai::test_frames().is_none()
                    && holder.is_some_and(|h| (h - gap - w).abs() < 1.0),
                format!("page {w:.0} pt again"),
                format!("page {w:.0} pt, holder {holder:?}"),
            )
        }),
    ]
}
