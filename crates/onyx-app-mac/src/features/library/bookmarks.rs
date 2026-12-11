//! The Bookmarks section: pages saved on purpose (Cmd-D, or "Bookmark this page" here), listed
//! under their folders (A to Z, then "Other bookmarks"), with a search, open, rename, move to a
//! folder and remove, and Undo organize after the assistant sorted them. One file in the data folder; plain data lives in
//! `onyx_core::bookmarks`.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSComboBox, NSLayoutAttribute,
    NSSearchField, NSStackView, NSTextField, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::bookmarks::{Added, Bookmark, Bookmarks};
use url::Url;
use uuid::Uuid;

use super::style::{self, ink};
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::Browser;

thread_local! {
    static STORE: RefCell<Option<Bookmarks>> = const { RefCell::new(None) };
    /// One per window's Library: a change redraws every one.
    static BODIES: RefCell<Vec<Body>> = const { RefCell::new(Vec::new()) };
}

struct Body {
    list: Retained<NSStackView>,
    empty: Retained<NSView>,
    search: Retained<NSSearchField>,
    /// Shown while the assistant's last organize can be taken back.
    undo: Retained<NSButton>,
    /// Serves the rows (rebuilt on every change).
    rows: Retained<FnTarget>,
    /// Serves the search field and the add button, built once.
    _controls: Retained<FnTarget>,
}

fn file(cx: &AppContext) -> std::path::PathBuf {
    cx.data_dir.join("bookmarks.json")
}

/// Runs `f` on the bookmarks, loading them on first use. A file that isn't ours is kept aside
/// as `bookmarks.json.bad` and the list starts empty.
pub fn with<R>(cx: &AppContext, f: impl FnOnce(&mut Bookmarks) -> R) -> R {
    STORE.with(|s| {
        let mut s = s.borrow_mut();
        let store = s.get_or_insert_with(|| {
            let p = file(cx);
            match std::fs::read(&p) {
                Ok(bytes) => Bookmarks::from_json(&bytes).unwrap_or_else(|| {
                    let _ = std::fs::rename(&p, p.with_extension("json.bad"));
                    Bookmarks::default()
                }),
                Err(_) => Bookmarks::default(),
            }
        });
        f(store)
    })
}

fn save(cx: &AppContext) {
    let bytes = with(cx, |b| b.to_json());
    if let Err(e) = onyx_store::atomic::write(&file(cx), &bytes) {
        eprintln!("onyx: couldn't save bookmarks: {e}");
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Saves the page window `b` shows. Says what happened in a toast.
pub fn add_page(b: &Browser) -> Added {
    if b.controller.borrow().is_private() {
        b.toast("Private windows don't save bookmarks");
        return Added::Refused;
    }
    let Some((title, url)) = crate::features::command_bar::current_page(b) else {
        b.toast("Nothing to bookmark here");
        return Added::Refused;
    };
    let cx = &*b.cx;
    let result = with(cx, |s| s.add(url, &title, unix_now()));
    match &result {
        Added::New(_) => {
            save(cx);
            b.toast("Bookmarked");
            reload(cx);
        }
        Added::Exists(_) => b.toast("Already bookmarked"),
        Added::Refused => b.toast("Only web pages can be bookmarked"),
    }
    result
}

/// The row text for a bookmark: host and the day it was saved.
fn detail(url: &Url, added: i64) -> String {
    let off = super::history::utc_offset();
    let day = super::text::day_title(
        onyx_history::local_midnight(added, off),
        super::history::now(),
        off,
    );
    format!("{} \u{b7} {day}", url.host_str().unwrap_or(url.as_str()))
}

pub fn body(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    let controls = FnTarget::new(mtm);
    let search = NSSearchField::new(mtm);
    search.setPlaceholderString(Some(&NSString::from_str("Search bookmarks")));
    search.setAccessibilityLabel(Some(&NSString::from_str("Search bookmarks")));
    controls.bind(&search, |_| {
        if let Some(cx) = crate::context::context() {
            reload(&cx);
        }
    });
    // SAFETY: a plain push button; the target is bound below.
    let add = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str("Bookmark this page"), None, None, mtm)
    };
    add.setAccessibilityLabel(Some(&NSString::from_str("Bookmark this page")));
    controls.bind(&add, |_| {
        if let Some(b) = crate::features::window::browser() {
            add_page(&b);
        }
    });
    // SAFETY: a plain push button; the target is bound below.
    let undo = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str("Undo organize"), None, None, mtm)
    };
    undo.setAccessibilityLabel(Some(&NSString::from_str(
        "Undo organize: put bookmarks back in their earlier folders",
    )));
    controls.bind(&undo, |_| {
        if let Some(cx) = crate::context::context()
            && with(&cx, |s| s.undo_organize())
        {
            save(&cx);
            reload(&cx);
        }
    });
    let bar = style::hstack(mtm, 8.0);
    bar.addArrangedSubview(&search);
    bar.addArrangedSubview(&undo);
    bar.addArrangedSubview(&add);
    let list = style::vstack(mtm, 6.0);
    let scroll = crate::features::sidebar::PlainScroll::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    style::list_in_scroll(mtm, &scroll, &list);
    let view = NSView::new(mtm);
    let column = style::vstack(mtm, 12.0);
    column.addArrangedSubview(&bar);
    column.addArrangedSubview(&scroll);
    view.addSubview(&column);
    style::pin(&column, &view, 24.0);
    let empty = style::empty_state(
        mtm,
        "bookmark",
        "No bookmarks yet",
        "Press Command-D on a page to keep it here.",
        (&cx.typography.font(Text::Title, Weight::Bold), &cx.typography.font(Text::Body, Weight::Regular)),
        None,
    );
    empty.setHidden(true);
    view.addSubview(&empty);
    style::pin(&empty, &view, 0.0);
    BODIES.with(|b| {
        b.borrow_mut().push(Body {
            list,
            empty,
            search,
            undo,
            rows: FnTarget::new(mtm),
            _controls: controls,
        });
    });
    reload(cx);
    view
}

/// Drops the closed window's body, so nothing keeps drawing into its dead views.
pub fn forget(window: &objc2_app_kit::NSWindow) {
    BODIES.with(|b| {
        b.borrow_mut()
            .retain(|body| !body.list.window().is_some_and(|w| std::ptr::eq(&*w, window)));
    });
}

pub fn reload(cx: &AppContext) {
    BODIES.with(|b| {
        for body in b.borrow().iter() {
            reload_body(cx, body);
        }
    });
}

fn reload_body(cx: &AppContext, body: &Body) {
    {
        let mtm = cx.mtm;
        body.rows.reset();
        for v in body.list.arrangedSubviews().iter() {
            body.list.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        let query = body.search.stringValue().to_string();
        let (all, shown, can_undo) = with(cx, |s| {
            (
                s.items().len(),
                s.search(&query).into_iter().cloned().collect::<Vec<_>>(),
                s.can_undo_organize(),
            )
        });
        body.empty.setHidden(all != 0);
        body.undo.setHidden(!can_undo);
        for (heading, group) in by_folder(shown) {
            if let Some(heading) = heading {
                let title = style::label(
                    mtm,
                    &heading,
                    &cx.typography.font(Text::Caption, Weight::Bold),
                    &ink(0.6),
                );
                title.setAccessibilityLabel(Some(&NSString::from_str(&format!("Folder {heading}"))));
                body.list.addArrangedSubview(&title);
            }
            for bm in group {
                body.list.addArrangedSubview(&row(cx, body, &bm));
            }
        }
    }
}

/// The bookmarks under their folders: folders A to Z, then those in none. Headings only appear
/// once some bookmark has a folder ("Other bookmarks" for the rest).
fn by_folder(shown: Vec<Bookmark>) -> Vec<(Option<String>, Vec<Bookmark>)> {
    let mut groups: Vec<(Option<String>, Vec<Bookmark>)> = vec![];
    for bm in shown {
        match groups.iter_mut().find(|(f, _)| *f == bm.folder) {
            Some((_, g)) => g.push(bm),
            None => groups.push((bm.folder.clone(), vec![bm])),
        }
    }
    groups.sort_by_key(|(f, _)| (f.is_none(), f.as_ref().map(|f| f.to_lowercase())));
    let any_folder = groups.iter().any(|(f, _)| f.is_some());
    groups
        .into_iter()
        .map(|(f, g)| {
            let heading = match f {
                Some(f) => Some(f),
                None if any_folder => Some("Other bookmarks".to_owned()),
                None => None,
            };
            (heading, g)
        })
        .collect()
}

fn row(cx: &AppContext, body: &Body, bm: &Bookmark) -> Retained<NSStackView> {
    let mtm = cx.mtm;
    let line = style::hstack(mtm, 10.0);
    let text = style::vstack(mtm, 2.0);
    text.addArrangedSubview(&style::label(
        mtm,
        bm.display_title(),
        &cx.typography.font(Text::Body, Weight::Bold),
        &ink(1.0),
    ));
    text.addArrangedSubview(&style::label(
        mtm,
        &detail(&bm.url, bm.added),
        &cx.typography.font(Text::Caption, Weight::Regular),
        &ink(0.6),
    ));
    text.setAlignment(NSLayoutAttribute::Leading);
    line.addArrangedSubview(&text);
    for (i, title) in ["Open", "Rename\u{2026}", "Move to folder\u{2026}", "Remove"]
        .into_iter()
        .enumerate()
    {
        // SAFETY: a plain push button; the target is bound below.
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm)
        };
        button.setAccessibilityLabel(Some(&NSString::from_str(&format!(
            "{} {}",
            title.trim_end_matches('\u{2026}'),
            bm.display_title()
        ))));
        let (id, url) = (bm.id, bm.url.clone());
        body.rows.bind(&button, move |_| {
            let Some(cx) = crate::context::context() else { return };
            match i {
                0 => open(&url),
                1 => rename(&cx, id),
                2 => move_to_folder(&cx, id),
                _ => {
                    with(&cx, |s| s.remove(id));
                    save(&cx);
                    reload(&cx);
                }
            }
        });
        line.addArrangedSubview(&button);
    }
    line
}

/// Shows the page: a tab already on it, else a new tab; then the Library closes.
pub fn open(url: &Url) {
    if let Some(p) = super::panel() {
        p.activate(&format!("history|{url}"));
    }
}

fn rename(cx: &AppContext, id: Uuid) {
    let mtm = cx.mtm;
    let Some(current) = with(cx, |s| s.items().iter().find(|b| b.id == id).map(|b| b.display_title().to_owned())) else {
        return;
    };
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str("Rename bookmark"));
    a.addButtonWithTitle(&NSString::from_str("Rename"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    let field = NSTextField::new(mtm);
    field.setStringValue(&NSString::from_str(&current));
    field.setAccessibilityLabel(Some(&NSString::from_str("Name")));
    field.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(300.0, 24.0)));
    a.setAccessoryView(Some(&field));
    crate::features::window::sheet::alert(&a, mtm, move |response| {
        let Some(cx) = crate::context::context() else { return };
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let name = field.stringValue().to_string();
        if with(&cx, |s| s.rename(id, &name)) {
            save(&cx);
            reload(&cx);
        }
    });
}

/// Asks for a folder: one in use (from the list) or a new name; empty takes it out of folders.
fn move_to_folder(cx: &AppContext, id: Uuid) {
    let mtm = cx.mtm;
    let Some((title, current, folders)) = with(cx, |s| {
        let folders = s.folders();
        s.items()
            .iter()
            .find(|b| b.id == id)
            .map(|b| (b.display_title().to_owned(), b.folder.clone(), folders))
    }) else {
        return;
    };
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str(&format!("Move \u{201c}{title}\u{201d} to a folder")));
    a.setInformativeText(&NSString::from_str(
        "Pick a folder or type a new name. Leave it empty to take the bookmark out of folders.",
    ));
    a.addButtonWithTitle(&NSString::from_str("Move"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    let field = NSComboBox::new(mtm);
    field.setCompletes(true);
    for f in &folders {
        // SAFETY: an NSString is a valid object value for a combo box item.
        unsafe { field.addItemWithObjectValue(&NSString::from_str(f)) };
    }
    field.setStringValue(&NSString::from_str(current.as_deref().unwrap_or("")));
    field.setAccessibilityLabel(Some(&NSString::from_str("Folder")));
    field.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(300.0, 26.0)));
    a.setAccessoryView(Some(&field));
    crate::features::window::sheet::alert(&a, mtm, move |response| {
        let Some(cx) = crate::context::context() else { return };
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let name = field.stringValue().to_string();
        if with(&cx, |s| s.set_folder(id, Some(&name))) {
            save(&cx);
            reload(&cx);
        }
    });
}

/// The bookmarks as the assistant sees them: (id, title, host, folder).
pub fn listing(cx: &AppContext) -> Vec<(Uuid, String, String, Option<String>)> {
    with(cx, |s| {
        s.items()
            .iter()
            .map(|b| {
                let host = b.url.host_str().unwrap_or("").trim_start_matches("www.").to_owned();
                (b.id, b.display_title().to_owned(), host, b.folder.clone())
            })
            .collect()
    })
}

/// The folders in use, A to Z.
pub fn folders(cx: &AppContext) -> Vec<String> {
    with(cx, |s| s.folders())
}

/// Applies the assistant's plan (one step Undo organize takes back); how many bookmarks moved.
pub fn organize(cx: &AppContext, groups: &[(String, Vec<Uuid>)]) -> usize {
    let moved = with(cx, |s| s.organize(groups));
    if moved > 0 {
        save(cx);
        reload(cx);
    }
    moved
}

/// What the Library's search finds here: (id, title, detail, url).
pub fn hits(cx: &AppContext, query: &str) -> Vec<(Uuid, String, String, Url)> {
    with(cx, |s| {
        s.search(query)
            .into_iter()
            .take(20)
            .map(|b| (b.id, b.display_title().to_owned(), detail(&b.url, b.added), b.url.clone()))
            .collect()
    })
}
