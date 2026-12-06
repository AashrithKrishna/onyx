//! "Tidy downloads…": plans (in `onyx_downloads::tidy`), shows every change in a preview, moves
//! only after a confirm, and offers one-step undo. Only files Onyx downloaded are considered.

use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2_app_kit::{NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSTextView};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_downloads::list::State;
use onyx_downloads::tidy::{self, Candidate, Move};

use super::store_io;
use crate::context::AppContext;

/// What the preview says for one move: the old name, an arrow, and the new place, relative to
/// the Downloads folder.
pub fn line(downloads: &Path, m: &Move) -> String {
    let rel = |p: &Path| p.strip_prefix(downloads).unwrap_or(p).display().to_string();
    format!("{}  \u{2192}  {}", rel(&m.from), rel(&m.to))
}

fn downloads_dir() -> Option<PathBuf> {
    crate::features::options::downloads_dir_now()
}

fn alert(cx: &AppContext, text: &str, detail: &str, buttons: &[&str]) -> Retained<NSAlert> {
    let a = NSAlert::new(cx.mtm);
    a.setMessageText(&NSString::from_str(text));
    a.setInformativeText(&NSString::from_str(detail));
    for b in buttons {
        a.addButtonWithTitle(&NSString::from_str(b));
    }
    a
}

/// Records the moves in the list (the new paths) and redraws.
fn record(moves: &[Move], back: bool) {
    store_io::with(|m| {
        for mv in moves {
            m.list.set_path(mv.id, Some(if back { mv.from.clone() } else { mv.to.clone() }));
        }
    });
    store_io::schedule_save();
    super::refresh();
}

pub fn run(cx: &AppContext) {
    let Some(dir) = downloads_dir() else { return };
    let candidates: Vec<Candidate> = store_io::items()
        .into_iter()
        .filter(|i| i.state == State::Done && !i.private)
        .filter_map(|i| i.path.map(|path| Candidate { id: i.id, path }))
        .collect();
    let moves = tidy::plan(&dir, &candidates, &|p| p.symlink_metadata().is_ok());
    if moves.is_empty() {
        crate::features::window::sheet::alert(
            &alert(cx, "Nothing to tidy", "Your downloads from Onyx are already in order.", &["OK"]),
            cx.mtm,
            |_| {},
        );
        return;
    }
    let a = alert(
        cx,
        &format!("Tidy {} {}?", moves.len(), if moves.len() == 1 { "download" } else { "downloads" }),
        "Only files Onyx downloaded move, into folders in Downloads. Nothing is overwritten or deleted, and you can undo this.",
        &["Move files", "Cancel"],
    );
    let text: Retained<NSTextView> = NSTextView::initWithFrame(
        cx.mtm.alloc(),
        NSRect::new(NSPoint::ZERO, NSSize::new(460.0, 220.0)),
    );
    text.setEditable(false);
    text.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Label, onyx_core::fonts::Weight::Regular)));
    let body: Vec<String> = moves.iter().map(|m| line(&dir, m)).collect();
    text.setString(&NSString::from_str(&body.join("\n")));
    text.setAccessibilityLabel(Some(&NSString::from_str("Changes to make")));
    a.setAccessoryView(Some(&text));
    let mtm = cx.mtm;
    crate::features::window::sheet::alert(&a, mtm, move |response| {
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let Some(cx) = crate::context::context() else { return };
        let done = tidy::apply(&moves);
        record(&done, false);
        let n = done.len();
        let u = alert(
            &cx,
            &format!("Moved {n} {}", if n == 1 { "file" } else { "files" }),
            "Undo puts them back where they were.",
            &["Done", "Undo"],
        );
        crate::features::window::sheet::alert(&u, mtm, move |response| {
            if response != NSAlertFirstButtonReturn {
                record(
                    &tidy::undo(&done).iter().map(|m| Move { id: m.id, from: m.to.clone(), to: m.from.clone() }).collect::<Vec<_>>(),
                    true,
                );
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_line_is_relative() {
        let m = Move {
            id: uuid::Uuid::nil(),
            from: "/d/a (1).png".into(),
            to: "/d/Images/a.png".into(),
        };
        assert_eq!(line(Path::new("/d"), &m), "a (1).png  \u{2192}  Images/a.png");
    }
}
