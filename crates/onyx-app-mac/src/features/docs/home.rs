//! Docs home (`onyx-doc:home`): templates, the recent-docs list and the pure helpers behind the
//! home view (`home_view.rs`) and the sidebar section (`sidebar.rs`).

use std::collections::HashMap;
use std::path::Path;

use uuid::Uuid;

use super::store;
use crate::context::AppContext;

/// A way to start a doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Blank,
    Notes,
    Letter,
    Essay,
    Todo,
}

impl Template {
    pub const ALL: [Template; 5] = [Template::Blank, Template::Notes, Template::Letter, Template::Essay, Template::Todo];

    pub fn name(self) -> &'static str {
        match self {
            Template::Blank => "Blank",
            Template::Notes => "Notes",
            Template::Letter => "Letter",
            Template::Essay => "Essay",
            Template::Todo => "To-do list",
        }
    }

    /// The SF Symbol on the template's card.
    pub fn symbol(self) -> &'static str {
        match self {
            Template::Blank => "plus",
            Template::Notes => "note.text",
            Template::Letter => "envelope",
            Template::Essay => "text.alignleft",
            Template::Todo => "checklist",
        }
    }

    /// The doc's title (`None`: Blank keeps "Untitled doc").
    pub fn title(self) -> Option<&'static str> {
        match self {
            Template::Blank => None,
            Template::Notes => Some("Meeting notes"),
            Template::Letter => Some("Letter"),
            Template::Essay => Some("Essay"),
            Template::Todo => Some("To-do list"),
        }
    }

    /// The doc's starting text as Markdown (what the Markdown importer turns into styles).
    pub fn markdown(self) -> &'static str {
        match self {
            Template::Blank => "",
            Template::Notes => "# Meeting notes\n\nDate:\n\nPeople:\n\n## Agenda\n\n- \n\n## Notes\n\n## Action items\n\n- [ ] \n",
            Template::Letter => "# Letter\n\nYour name\nYour address\n\nDate\n\nDear name,\n\nWrite your letter here.\n\nYours sincerely,\n\nYour name\n",
            Template::Essay => "# Essay title\n\n## Introduction\n\nState the question and your answer in a few lines.\n\n## Main points\n\nOne paragraph for each point, with the evidence for it.\n\n## Conclusion\n\nSum up and say why it matters.\n",
            Template::Todo => "# To-do list\n\n- [ ] First task\n- [ ] Second task\n- [ ] Third task\n",
        }
    }
}

/// One doc in the recent list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: Uuid,
    pub title: String,
    pub edited: i64,
    /// Last time it was opened (0 if never recorded).
    pub opened: i64,
}

impl Entry {
    /// When the doc was last in use: opened or edited, whichever is later.
    pub fn last_used(&self) -> i64 {
        self.opened.max(self.edited)
    }
}

/// Newest first; equal times keep a stable order by id.
pub fn sort_recent(v: &mut [Entry]) {
    v.sort_by(|a, b| b.last_used().cmp(&a.last_used()).then(a.id.cmp(&b.id)));
}

fn opened_path(cx: &AppContext) -> std::path::PathBuf {
    store::docs_dir(cx).join("opened.json")
}

fn load_opened(cx: &AppContext) -> HashMap<Uuid, i64> {
    std::fs::read(opened_path(cx)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Records that doc `id` was opened now.
pub fn touch_opened(cx: &AppContext, id: Uuid) {
    let mut m = load_opened(cx);
    m.insert(id, store::now_ms());
    let _ = std::fs::create_dir_all(store::docs_dir(cx));
    if let Ok(bytes) = serde_json::to_vec(&m) {
        let _ = onyx_store::atomic::write(&opened_path(cx), &bytes);
    }
}

pub fn forget_opened(cx: &AppContext, id: Uuid) {
    let mut m = load_opened(cx);
    if m.remove(&id).is_some()
        && let Ok(bytes) = serde_json::to_vec(&m)
    {
        let _ = onyx_store::atomic::write(&opened_path(cx), &bytes);
    }
}

/// Every doc on disk, newest first.
pub fn recent(cx: &AppContext) -> Vec<Entry> {
    let opened = load_opened(cx);
    let mut v: Vec<Entry> = std::fs::read_dir(store::docs_dir(cx))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let id = entry_id(&p)?;
            let m = store::load_meta(cx, id);
            Some(Entry { id, title: if m.title.is_empty() { "Untitled doc".into() } else { m.title }, edited: m.edited, opened: opened.get(&id).copied().unwrap_or(0) })
        })
        .collect();
    sort_recent(&mut v);
    v
}

/// The doc id of a `<uuid>.json` meta file.
fn entry_id(p: &Path) -> Option<Uuid> {
    if p.extension()? != "json" {
        return None;
    }
    Uuid::parse_str(p.file_stem()?.to_str()?).ok()
}

/// The first `lines` non-empty lines of `plain` after the title line, each cut at `max` characters,
/// joined by newlines.
pub fn preview(plain: &str, lines: usize, max: usize) -> String {
    plain
        .lines()
        .map(|l| l.replace('\u{fffc}', " "))
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .skip(1)
        .take(lines)
        .map(|l| if l.chars().count() > max { format!("{}…", l.chars().take(max).collect::<String>().trim_end()) } else { l })
        .collect::<Vec<_>>()
        .join("\n")
}

/// "just now", "5 min ago", "3 h ago", "2 days ago", "4 weeks ago".
pub fn ago(now_ms: i64, then_ms: i64) -> String {
    let s = (now_ms - then_ms).max(0) / 1000;
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        86_400..=1_209_599 => {
            let d = s / 86_400;
            format!("{d} day{} ago", if d == 1 { "" } else { "s" })
        }
        _ => format!("{} weeks ago", s / 604_800),
    }
}

/// Whether a doc titled `title` matches the search `query` (every word, any case).
pub fn matches(title: &str, query: &str) -> bool {
    let t = title.to_lowercase();
    query.split_whitespace().all(|w| t.contains(&w.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(n: u128, edited: i64, opened: i64) -> Entry {
        Entry { id: Uuid::from_u128(n), title: n.to_string(), edited, opened }
    }

    #[test]
    fn recent_docs_come_newest_first_by_opened_or_edited() {
        let mut v = vec![e(1, 10, 0), e(2, 5, 50), e(3, 30, 20), e(4, 30, 20)];
        sort_recent(&mut v);
        let order: Vec<u128> = v.iter().map(|x| x.id.as_u128()).collect();
        assert_eq!(order, [2, 3, 4, 1]);
    }

    #[test]
    fn every_template_has_a_name_and_text_except_blank() {
        for t in Template::ALL {
            assert!(!t.name().is_empty() && !t.symbol().is_empty());
            assert_eq!(t.markdown().is_empty(), t == Template::Blank);
            assert_eq!(t.title().is_none(), t == Template::Blank);
        }
        assert_eq!(Template::ALL.len(), 5);
        assert!(Template::Notes.markdown().starts_with("# Meeting notes"));
        assert!(Template::Todo.markdown().contains("- [ ] "));
    }

    #[test]
    fn previews_skip_the_title_and_cut_long_lines() {
        let p = preview("Title\n\nfirst line\n  second \n\nthird\nfourth", 3, 8);
        assert_eq!(p, "first li…\nsecond\nthird");
        assert_eq!(preview("Only a title", 3, 20), "");
    }

    #[test]
    fn times_read_naturally() {
        assert_eq!(ago(1_000_000, 1_000_000), "just now");
        assert_eq!(ago(1_000_000, 1_000_000 - 5 * 60_000), "5 min ago");
        assert_eq!(ago(10_000_000, 10_000_000 - 3 * 3_600_000), "3 h ago");
        assert_eq!(ago(900_000_000, 900_000_000 - 86_400_000), "1 day ago");
        assert_eq!(ago(9_000_000_000, 9_000_000_000 - 3 * 604_800_000), "3 weeks ago");
    }

    #[test]
    fn search_matches_every_word_in_any_case() {
        assert!(matches("Meeting Notes", "notes meet"));
        assert!(!matches("Meeting Notes", "essay"));
        assert!(matches("Anything", ""));
    }

    #[test]
    fn meta_files_name_their_doc() {
        let id = Uuid::new_v4();
        assert_eq!(entry_id(Path::new(&format!("/x/{id}.json"))), Some(id));
        assert_eq!(entry_id(Path::new("/x/opened.json")), None);
        assert_eq!(entry_id(Path::new(&format!("/x/{id}.rtfd"))), None);
    }
}
