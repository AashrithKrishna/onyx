//! The Library's Site rules section: list, add, edit and delete the rules in `routing.json`
//! (the file `features/boosts` routing reads on every new tab, so a change applies at once).

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSLayoutAttribute, NSPopUpButton,
    NSStackView, NSTextField, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_tweaks::{MOST_RECENT, MatchKind, RoutingTable};
use uuid::Uuid;

use super::style::{self, ink};
use crate::context::AppContext;
use crate::features::boosts::{fn_target::FnTarget, routing};

/// One rule as a row.
#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub id: Uuid,
    pub title: String,
    pub detail: String,
}

/// Rows for `table`; `name_of` gives a space's name, or `None` when the space is gone.
pub fn rows(table: &RoutingTable, name_of: &dyn Fn(Uuid) -> Option<String>) -> Vec<Row> {
    table
        .rules
        .iter()
        .map(|r| {
            let space = if r.target_space_id == MOST_RECENT {
                "the most recent space".to_string()
            } else {
                name_of(r.target_space_id)
                    .map_or_else(|| "a space that no longer exists".to_string(), |n| format!("the space {n}"))
            };
            let kind = match r.match_kind {
                MatchKind::Domain => "",
                MatchKind::Exact => "Exact address. ",
                MatchKind::Regex => "Expression. ",
            };
            let path = r.path_prefix.as_deref().map(|p| format!(" under {p}")).unwrap_or_default();
            let off = if r.is_enabled { "" } else { " (off)" };
            Row {
                id: r.id,
                title: r.domain.clone(),
                detail: format!("{kind}Opens in {space}{path}{off}"),
            }
        })
        .collect()
}

const KINDS: [(MatchKind, &str); 3] = [
    (MatchKind::Domain, "Site and its subdomains"),
    (MatchKind::Exact, "Exact address"),
    (MatchKind::Regex, "Regular expression"),
];

struct Body {
    list: Retained<NSStackView>,
    empty: Retained<NSView>,
    target: Retained<FnTarget>,
    /// Serves "Add rule…", built once.
    _controls: Retained<FnTarget>,
}

thread_local! {
    static BODY: RefCell<Option<Body>> = const { RefCell::new(None) };
}

fn spaces(cx: &AppContext) -> Vec<(Uuid, String)> {
    let c = cx.controller.borrow();
    c.tree().ordered_spaces().iter().map(|s| (s.id, s.name.clone())).collect()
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
    let controls = FnTarget::new(mtm);
    let list = style::vstack(mtm, 6.0);
    let scroll = crate::features::sidebar::PlainScroll::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    // The list is pinned to the scroll view's width; a bare document view drew zero wide.
    style::list_in_scroll(mtm, &scroll, &list);
    // SAFETY: a plain push button; the target is bound below.
    let add = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Add rule\u{2026}"), None, None, mtm) };
    add.setAccessibilityLabel(Some(&NSString::from_str("Add a site rule")));
    controls.bind(&add, |_| {
        if let Some(cx) = crate::context::context() {
            edit_dialog(&cx, None);
        }
    });
    let bar = style::hstack(mtm, 8.0);
    bar.addArrangedSubview(&add);
    let column = style::vstack(mtm, 12.0);
    column.addArrangedSubview(&bar);
    column.addArrangedSubview(&scroll);
    let view = NSView::new(mtm);
    view.addSubview(&column);
    style::pin(&column, &view, 24.0);
    let empty = style::empty_state(
        mtm,
        "arrow.triangle.branch",
        "No site rules yet",
        "Site rules open a site in the space you choose, wherever you click its links.",
        (&cx.typography.font(Text::Title, Weight::Bold), &cx.typography.font(Text::Body, Weight::Regular)),
        None,
    );
    empty.setHidden(true);
    view.addSubview(&empty);
    style::pin(&empty, &view, 0.0);
    BODY.with(|b| *b.borrow_mut() = Some(Body { list, empty, target: FnTarget::new(mtm), _controls: controls }));
    reload(cx);
    view
}

pub fn reload(cx: &AppContext) {
    BODY.with(|b| {
        let b = b.borrow();
        let Some(body) = b.as_ref() else { return };
        let mtm = cx.mtm;
        body.target.reset();
        for v in body.list.arrangedSubviews().iter() {
            body.list.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        let table = routing::load(&cx.data_dir);
        let known = spaces(cx);
        body.empty.setHidden(!table.rules.is_empty());
        let name_of = |id: Uuid| known.iter().find(|(s, _)| *s == id).map(|(_, n)| n.clone());
        for r in rows(&table, &name_of) {
            let line = style::hstack(mtm, 10.0);
            let text = style::vstack(mtm, 2.0);
            text.addArrangedSubview(&style::label(mtm, &r.title, &cx.typography.font(Text::Body, Weight::Bold), &ink(1.0)));
            text.addArrangedSubview(&style::label(mtm, &r.detail, &cx.typography.font(Text::Caption, Weight::Regular), &ink(0.6)));
            text.setAlignment(NSLayoutAttribute::Leading);
            line.addArrangedSubview(&text);
            for (i, title) in ["Edit\u{2026}", "Delete"].into_iter().enumerate() {
                // SAFETY: a plain push button; the target is bound below.
                let button = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) };
                button.setAccessibilityLabel(Some(&NSString::from_str(&format!("{} rule for {}", title.trim_end_matches('\u{2026}'), r.title))));
                let (id, domain) = (r.id, r.title.clone());
                body.target.bind(&button, move |_| {
                    let Some(cx) = crate::context::context() else { return };
                    if i == 0 {
                        edit_dialog(&cx, Some(id));
                    } else {
                        delete(&cx, id, &domain);
                    }
                });
                line.addArrangedSubview(&button);
            }
            body.list.addArrangedSubview(&line);
        }
    });
}

fn save(cx: &AppContext, table: &RoutingTable) {
    if let Err(e) = routing::save(&cx.data_dir, table) {
        eprintln!("onyx: couldn't save site rules: {e}");
    }
    reload(cx);
}

fn delete(cx: &AppContext, id: Uuid, domain: &str) {
    let a = NSAlert::new(cx.mtm);
    a.setMessageText(&NSString::from_str(&format!("Delete the rule for {domain}?")));
    a.setInformativeText(&NSString::from_str("Links to this site open in the current space again."));
    a.addButtonWithTitle(&NSString::from_str("Delete"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    crate::features::window::sheet::alert(&a, cx.mtm, move |response| {
        let Some(cx) = crate::context::context() else { return };
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let mut table = routing::load(&cx.data_dir);
        routing::delete_rule(&mut table, id);
        save(&cx, &table);
    });
}

/// Asks for a site and a space, then adds the rule (or edits rule `id`).
fn edit_dialog(cx: &AppContext, id: Option<Uuid>) {
    let mtm = cx.mtm;
    let known = spaces(cx);
    if known.is_empty() {
        return;
    }
    let current = id.and_then(|id| routing::load(&cx.data_dir).rules.iter().find(|r| r.id == id).cloned());
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str(if current.is_some() { "Edit site rule" } else { "Add site rule" }));
    a.setInformativeText(&NSString::from_str("Links that match open in the space you choose. A site covers its subdomains; an exact address or a regular expression is matched against the whole address."));
    a.addButtonWithTitle(&NSString::from_str("Save"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    let site = NSTextField::new(mtm);
    site.setPlaceholderString(Some(&NSString::from_str("example.com")));
    site.setAccessibilityLabel(Some(&NSString::from_str("Site")));
    if let Some(r) = &current {
        site.setStringValue(&NSString::from_str(&r.domain));
    }
    let kind = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    for (_, label) in KINDS {
        kind.addItemWithTitle(&NSString::from_str(label));
    }
    if let Some(i) = current.as_ref().and_then(|r| KINDS.iter().position(|(k, _)| *k == r.match_kind)) {
        kind.selectItemAtIndex(i as isize);
    }
    kind.setAccessibilityLabel(Some(&NSString::from_str("Match")));
    let space = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    space.addItemWithTitle(&NSString::from_str("Most recent space"));
    for (_, name) in &known {
        space.addItemWithTitle(&NSString::from_str(name));
    }
    match current.as_ref().map(|r| r.target_space_id) {
        Some(t) if t != MOST_RECENT => {
            if let Some(i) = known.iter().position(|(s, _)| *s == t) {
                space.selectItemAtIndex(i as isize + 1);
            }
        }
        Some(_) => space.selectItemAtIndex(0),
        None => space.selectItemAtIndex(1.min(known.len() as isize)),
    }
    space.setAccessibilityLabel(Some(&NSString::from_str("Space")));
    let stack = style::vstack(mtm, 8.0);
    stack.addArrangedSubview(&site);
    stack.addArrangedSubview(&kind);
    stack.addArrangedSubview(&space);
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(300.0, 88.0)));
    a.setAccessoryView(Some(&stack));
    crate::features::window::sheet::alert(&a, mtm, move |response| {
        let Some(cx) = crate::context::context() else { return };
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let target = match usize::try_from(space.indexOfSelectedItem()) {
            Ok(0) => Some(MOST_RECENT),
            Ok(i) => known.get(i - 1).map(|(s, _)| *s),
            Err(_) => None,
        };
        let match_kind = usize::try_from(kind.indexOfSelectedItem()).ok().and_then(|i| KINDS.get(i)).map_or(MatchKind::Domain, |(k, _)| *k);
        let (domain, Some(target)) = (site.stringValue().to_string(), target) else { return };
        // The table as it is now: a rule changed in another window while the sheet was up stays.
        let mut table = routing::load(&cx.data_dir);
        let ok = match id.filter(|id| table.rules.iter().any(|r| r.id == *id)) {
            Some(id) => routing::edit_rule(&mut table, id, match_kind, &domain, target),
            None => routing::add_rule(&mut table, match_kind, &domain, target),
        };
        if ok.is_none() {
            crate::features::window::sheet::notice(
                mtm,
                "That doesn't work as a rule",
                Some("Enter a site such as example.com, a full web address, or a valid regular expression."),
            );
            return;
        }
        save(&cx, &table);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_tweaks::RoutingRule;

    #[test]
    fn rows_say_the_kind_and_the_most_recent_target() {
        let a = Uuid::new_v4();
        let mut t = RoutingTable::default();
        t.rules.push(RoutingRule::with_kind(MatchKind::Exact, "https://a.test/x", a).unwrap());
        t.rules.push(RoutingRule::with_kind(MatchKind::Regex, "a", MOST_RECENT).unwrap());
        let r = rows(&t, &|_| Some("Work".into()));
        assert_eq!(r[0].detail, "Exact address. Opens in the space Work");
        assert_eq!(r[1].detail, "Expression. Opens in the most recent space");
    }

    #[test]
    fn rows_name_the_space_and_flag_a_missing_one() {
        let (a, gone) = (Uuid::new_v4(), Uuid::new_v4());
        let mut off = RoutingRule::new("b.test", Some("/x"), a).unwrap();
        off.is_enabled = false;
        let t = RoutingTable {
            rules: vec![RoutingRule::new("a.test", None, a).unwrap(), RoutingRule::new("c.test", None, gone).unwrap(), off],
        };
        let r = rows(&t, &|s| (s == a).then(|| "Work".to_string()));
        assert_eq!(r[0].title, "a.test");
        assert_eq!(r[0].detail, "Opens in the space Work");
        assert_eq!(r[1].detail, "Opens in a space that no longer exists");
        assert_eq!(r[2].detail, "Opens in the space Work under /x (off)");
        assert!(rows(&RoutingTable::default(), &|_| None).is_empty());
    }
}
