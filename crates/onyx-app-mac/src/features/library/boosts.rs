//! The Library's Boosts section: every Boost with Edit and Delete, "New boost for this site"
//! and "Load Boost…". Rebuilt whenever the section is shown.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSLayoutAttribute,
    NSStackView, NSView,
};
use objc2_foundation::NSString;
use onyx_tweaks::boost::Boost;
use uuid::Uuid;

use super::style::{self, ink};
use crate::context::AppContext;
use crate::features::boosts::{self, editor, fn_target::FnTarget, share_file};

/// One Boost as a row.
#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub id: Uuid,
    pub title: String,
    pub detail: String,
    pub actions: [&'static str; 2],
}

pub fn rows(boosts: &[Boost]) -> Vec<Row> {
    boosts
        .iter()
        .map(|b| {
            let mut bits = vec![if b.is_enabled { "On" } else { "Off" }.to_string()];
            if !b.zaps.is_empty() {
                bits.push(format!("{} zapped", b.zaps.len()));
            }
            if b.script_enabled {
                bits.push("Script on".into());
            }
            Row {
                id: b.id,
                title: if b.name.trim().is_empty() { b.host.clone() } else { b.name.clone() },
                detail: format!("{} · {}", b.host, bits.join(" · ")),
                actions: ["Edit…", "Delete"],
            }
        })
        .collect()
}

struct Body {
    list: Retained<NSStackView>,
    empty: Retained<NSView>,
    target: Retained<FnTarget>,
}

thread_local! {
    static BODY: RefCell<Option<Body>> = const { RefCell::new(None) };
}

/// Drops the body of a Library that is being thrown away, so its views are freed.
pub fn forget(window: &objc2_app_kit::NSWindow) {
    BODY.with(|b| {
        let mine = b.borrow().as_ref().is_some_and(|body| body.list.window().is_some_and(|w| std::ptr::eq(&*w, window)));
        if mine {
            *b.borrow_mut() = None;
        }
    });
}

pub fn body(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    let target = FnTarget::new(mtm);
    let list = style::vstack(mtm, 6.0);
    let scroll = crate::features::sidebar::PlainScroll::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    // The list is pinned to the scroll view's width; a bare document view drew zero wide.
    style::list_in_scroll(mtm, &scroll, &list);
    let new = {
        // SAFETY: a plain push button; the target is bound below.
        let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("New boost for this site"), None, None, mtm) };
        b.setAccessibilityLabel(Some(&NSString::from_str("New boost for this site")));
        target.bind(&b, |_| {
            if let Some(cx) = crate::context::context() {
                editor::new_for_page(&cx);
            }
        });
        b
    };
    let load = {
        // SAFETY: as above.
        let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Load Boost…"), None, None, mtm) };
        b.setAccessibilityLabel(Some(&NSString::from_str("Load Boost from a file")));
        target.bind(&b, |_| {
            if let Some(cx) = crate::context::context() {
                share_file::load(&cx);
                reload(&cx);
            }
        });
        b
    };
    let bar = style::hstack(mtm, 8.0);
    bar.addArrangedSubview(&new);
    bar.addArrangedSubview(&load);
    let view = NSView::new(mtm);
    let column = style::vstack(mtm, 12.0);
    column.addArrangedSubview(&bar);
    column.addArrangedSubview(&scroll);
    view.addSubview(&column);
    style::pin(&column, &view, 24.0);
    let empty = style::empty_state(
        mtm,
        "wand.and.stars",
        "No boosts yet",
        "Boosts restyle a site the way you like. Make one from any page.",
        (&cx.typography.font(Text::Title, Weight::Bold), &cx.typography.font(Text::Body, Weight::Regular)),
        None,
    );
    empty.setHidden(true);
    view.addSubview(&empty);
    style::pin(&empty, &view, 0.0);
    BODY.with(|b| *b.borrow_mut() = Some(Body { list, empty, target }));
    reload(cx);
    view
}

pub fn reload(cx: &AppContext) {
    BODY.with(|b| {
        let b = b.borrow();
        let Some(body) = b.as_ref() else { return };
        let mtm = cx.mtm;
        for v in body.list.arrangedSubviews().iter() {
            body.list.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        let all = boosts::store(cx).borrow().boosts().to_vec();
        body.empty.setHidden(!all.is_empty());
        for r in rows(&all) {
            let line = style::hstack(mtm, 10.0);
            let text = style::vstack(mtm, 2.0);
            text.addArrangedSubview(&style::label(mtm, &r.title, &cx.typography.font(Text::Body, Weight::Bold), &ink(1.0)));
            text.addArrangedSubview(&style::label(mtm, &r.detail, &cx.typography.font(Text::Caption, Weight::Regular), &ink(0.6)));
            text.setAlignment(NSLayoutAttribute::Leading);
            line.addArrangedSubview(&text);
            for (i, title) in r.actions.iter().enumerate() {
                // SAFETY: a plain push button; the target is bound below.
                let button = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) };
                button.setAccessibilityLabel(Some(&NSString::from_str(&format!("{} {}", title.trim_end_matches('…'), r.title))));
                let id = r.id;
                body.target.bind(&button, move |_| {
                    let Some(cx) = crate::context::context() else { return };
                    if i == 0 {
                        editor::edit(&cx, id);
                    } else {
                        delete(&cx, id);
                        reload(&cx);
                    }
                });
                line.addArrangedSubview(&button);
            }
            body.list.addArrangedSubview(&line);
        }
    });
}

fn delete(cx: &AppContext, id: Uuid) {
    let st = boosts::store(cx);
    let Some(host) = st.borrow().boosts().iter().find(|b| b.id == id).map(|b| b.host.clone()) else {
        return;
    };
    let a = NSAlert::new(cx.mtm);
    a.setMessageText(&NSString::from_str(&format!("Delete the Boost for {host}?")));
    a.setInformativeText(&NSString::from_str("This can't be undone. Share it as a file first to keep a copy."));
    a.addButtonWithTitle(&NSString::from_str("Delete"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    crate::features::window::sheet::alert(&a, cx.mtm, move |response| {
        let Some(cx) = crate::context::context() else { return };
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let st = boosts::store(&cx);
        st.borrow_mut().remove(id);
        if let Err(e) = st.borrow().save() {
            eprintln!("onyx: couldn't save Boosts: {e}");
        }
        crate::features::settings_ui::broadcast(&cx, "boosts.changed");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_menu_item_present_in_library_row() {
        let mut b = Boost::new("example.com");
        b.zaps = vec![".ad".into()];
        let r = rows(&[b]);
        assert_eq!(r[0].actions, ["Edit…", "Delete"]);
        assert_eq!(r[0].title, "example.com");
        assert!(r[0].detail.contains("1 zapped"));
        assert!(rows(&[]).is_empty());
    }
}
