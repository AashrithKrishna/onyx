//! One search across every Library section. A field above the sections; while it has text,
//! the results (grouped by section, a few each) cover the section area, and choosing one opens
//! it or goes to its section. Esc clears it.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSSearchField, NSStackView, NSView,
};
use objc2_foundation::{NSMutableAttributedString, NSString};
use onyx_core::library::LibraryTab;

use super::style::{self, ink};
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;

/// Hits shown per section.
const PER_SECTION: usize = 6;

/// What choosing a hit does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Go {
    /// `Panel::activate`'s key ("history|url", "archive|id", "space|id").
    Activate(String),
    Bookmark(url::Url),
    /// Just show the section.
    Section,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub tab: LibraryTab,
    pub title: String,
    pub detail: String,
    pub go: Go,
}

/// Every word of `query` appears in one of `fields` (any case). An empty query matches nothing.
pub fn matches(query: &str, fields: &[&str]) -> bool {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return false;
    }
    let hay = fields.join(" ").to_lowercase();
    words.iter().all(|w| hay.contains(w))
}

/// Hits grouped in section order, each section capped.
pub fn group(hits: Vec<Hit>) -> Vec<(LibraryTab, Vec<Hit>)> {
    LibraryTab::ALL
        .into_iter()
        .filter_map(|tab| {
            let mine: Vec<Hit> = hits.iter().filter(|h| h.tab == tab).take(PER_SECTION).cloned().collect();
            (!mine.is_empty()).then_some((tab, mine))
        })
        .collect()
}

/// Looks in every section that may show in this window.
pub fn find(cx: &AppContext, panel: &super::Panel, query: &str) -> Vec<Hit> {
    let private = cx.controller.borrow().is_private();
    let mut out = Vec::new();
    if !private {
        for row in panel.history.search_rows(cx, query, PER_SECTION) {
            out.push(Hit {
                tab: LibraryTab::History,
                title: if row.title.is_empty() { row.url.clone() } else { row.title.clone() },
                detail: onyx_history::url_utils::host_of(&row.url).unwrap_or_default(),
                go: Go::Activate(format!("history|{}", row.url)),
            });
        }
        let c = cx.controller.borrow();
        for e in c.archive().entries.iter() {
            let host = e.host.clone().unwrap_or_default();
            let url = e.url.as_ref().map(|u| u.to_string()).unwrap_or_default();
            if matches(query, &[&e.title, &host, &url]) {
                out.push(Hit {
                    tab: LibraryTab::Archive,
                    title: if e.title.is_empty() { host.clone() } else { e.title.clone() },
                    detail: host,
                    go: Go::Activate(format!("archive|{}", e.id)),
                });
            }
        }
        for i in c.tree().items.iter().filter(|i| i.deleted_at.is_none() && !i.is_folder()) {
            let url = i.url().map(|u| u.to_string()).unwrap_or_default();
            let title = match i.display_title() {
                "" => url.clone(),
                t => t.to_owned(),
            };
            if matches(query, &[&title, &url]) {
                let space = c.tree().space_id_of(i.id).and_then(|s| c.tree().space(s)).map(|s| s.name.clone());
                out.push(Hit {
                    tab: LibraryTab::Spaces,
                    title,
                    detail: space.unwrap_or_default(),
                    go: Go::Activate(format!("space|{}", i.id)),
                });
            }
        }
        for (_, title, detail, url) in super::bookmarks::hits(cx, query) {
            out.push(Hit { tab: LibraryTab::Bookmarks, title, detail, go: Go::Bookmark(url) });
        }
    }
    for d in crate::features::downloads::store_io::items_for(private) {
        let url = d.url.to_string();
        if matches(query, &[&d.name, &url]) {
            let media = onyx_history::media::kind_of_filename(&d.name).is_some();
            out.push(Hit {
                tab: if media { LibraryTab::Media } else { LibraryTab::Downloads },
                title: d.name.clone(),
                detail: d.url.host_str().unwrap_or_default().to_owned(),
                go: Go::Section,
            });
            // A media file is also a download.
            if media {
                out.push(Hit {
                    tab: LibraryTab::Downloads,
                    title: d.name.clone(),
                    detail: d.url.host_str().unwrap_or_default().to_owned(),
                    go: Go::Section,
                });
            }
        }
    }
    for b in crate::features::boosts::store(cx).borrow().boosts() {
        if matches(query, &[&b.name, &b.host]) {
            out.push(Hit {
                tab: LibraryTab::Boosts,
                title: if b.name.trim().is_empty() { b.host.clone() } else { b.name.clone() },
                detail: b.host.clone(),
                go: Go::Section,
            });
        }
    }
    for r in crate::features::boosts::routing::load(&cx.data_dir).rules {
        if matches(query, &[&r.domain]) {
            out.push(Hit { tab: LibraryTab::SiteRules, title: r.domain.clone(), detail: "Site rule".into(), go: Go::Section });
        }
    }
    out
}

pub struct Search {
    pub field: Retained<NSSearchField>,
    pub results: Retained<NSView>,
    list: Retained<NSStackView>,
    rows: Retained<FnTarget>,
    _controls: Retained<FnTarget>,
}

thread_local! {
    /// The last hit set, by row tag, for the self-test.
    static LAST: RefCell<Vec<Hit>> = const { RefCell::new(Vec::new()) };
}

pub fn last_hits() -> Vec<Hit> {
    LAST.with(|l| l.borrow().clone())
}

impl Search {
    pub fn new(cx: &AppContext) -> Search {
        let mtm = cx.mtm;
        let controls = FnTarget::new(mtm);
        let field = NSSearchField::new(mtm);
        field.setPlaceholderString(Some(&NSString::from_str("Search the Library")));
        field.setAccessibilityLabel(Some(&NSString::from_str("Search the Library")));
        controls.bind(&field, |_| {
            if let Some(p) = super::panel() {
                p.search.refresh();
            }
        });
        let list = style::vstack(mtm, 4.0);
        let scroll = crate::features::sidebar::PlainScroll::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        style::list_in_scroll(mtm, &scroll, &list);
        let results = NSView::new(mtm);
        results.addSubview(&scroll);
        style::pin(&scroll, &results, 24.0);
        results.setHidden(true);
        Search { field, results, list, rows: FnTarget::new(mtm), _controls: controls }
    }

    pub fn query(&self) -> String {
        self.field.stringValue().to_string()
    }

    pub fn is_active(&self) -> bool {
        !self.query().trim().is_empty()
    }

    /// Empties the field and shows the section again.
    pub fn clear(&self) {
        self.field.setStringValue(&NSString::from_str(""));
        self.refresh();
    }

    /// Redraws the results for the field's text (or hides them when it is empty).
    pub fn refresh(&self) {
        let (Some(cx), Some(p)) = (crate::context::context(), super::panel()) else { return };
        let q = self.query();
        self.rows.reset();
        for v in self.list.arrangedSubviews().iter() {
            self.list.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        let active = !q.trim().is_empty();
        self.results.setHidden(!active);
        for (t, view) in &p.bodies {
            view.setHidden(active || *t != p.tab.get());
        }
        if !active {
            LAST.with(|l| l.borrow_mut().clear());
            return;
        }
        let hits = find(&cx, &p, &q);
        LAST.with(|l| *l.borrow_mut() = hits.clone());
        let mtm = cx.mtm;
        let groups = group(hits);
        if groups.is_empty() {
            self.list.addArrangedSubview(&style::label(
                mtm,
                "Nothing in the Library matches.",
                &cx.typography.font(Text::Body, Weight::Regular),
                &ink(0.75),
            ));
        }
        for (tab, hits) in groups {
            self.list.addArrangedSubview(&style::label(
                mtm,
                tab.title(),
                &cx.typography.font(Text::Label, Weight::Bold),
                &ink(0.6),
            ));
            for hit in hits {
                let text = NSMutableAttributedString::new();
                text.appendAttributedString(&crate::features::window::colored(
                    &hit.title,
                    &cx.typography.font(Text::Body, Weight::Bold),
                    &ink(1.0),
                ));
                if !hit.detail.is_empty() {
                    text.appendAttributedString(&crate::features::window::colored(
                        &format!("  {}", hit.detail),
                        &cx.typography.font(Text::Caption, Weight::Regular),
                        &ink(0.6),
                    ));
                }
                // SAFETY: a plain push button; the target is bound below.
                let button = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(&hit.title), None, None, mtm) };
                button.setBordered(false);
                button.setAttributedTitle(&text);
                button.setAlignment(objc2_app_kit::NSTextAlignment::Left);
                button.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                    "{}, {}, in {}",
                    hit.title,
                    hit.detail,
                    tab.title()
                ))));
                self.rows.bind(&button, move |_| choose(tab, &hit));
                self.list.addArrangedSubview(&button);
            }
        }
    }
}

fn choose(tab: LibraryTab, hit: &Hit) {
    let Some(p) = super::panel() else { return };
    match &hit.go {
        Go::Activate(key) => p.activate(key),
        Go::Bookmark(url) => super::bookmarks::open(url),
        Go::Section => {
            p.search.clear();
            super::select(tab);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(tab: LibraryTab, title: &str) -> Hit {
        Hit { tab, title: title.into(), detail: String::new(), go: Go::Section }
    }

    #[test]
    fn every_word_must_match_in_any_case_and_empty_matches_nothing() {
        assert!(!matches("rust  BOOK", &["The Rust Programming Language", "doc.rust-lang.org"]));
        assert!(matches("rust lang", &["The Rust Programming Language"]));
        assert!(matches("RUST", &["a", "rust-lang.org"]));
        assert!(!matches("", &["anything"]));
        assert!(!matches("   ", &["anything"]));
    }

    #[test]
    fn hits_group_in_section_order_and_each_section_is_capped() {
        let mut hits = vec![hit(LibraryTab::Bookmarks, "b"), hit(LibraryTab::History, "h")];
        hits.extend((0..10).map(|i| hit(LibraryTab::Downloads, &format!("d{i}"))));
        let g = group(hits);
        let tabs: Vec<_> = g.iter().map(|(t, _)| *t).collect();
        assert_eq!(tabs, [LibraryTab::History, LibraryTab::Downloads, LibraryTab::Bookmarks]);
        assert_eq!(g[1].1.len(), PER_SECTION);
        assert!(group(vec![]).is_empty());
    }
}
