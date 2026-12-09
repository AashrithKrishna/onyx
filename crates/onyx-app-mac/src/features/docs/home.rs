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
    Resume,
    Report,
}

impl Template {
    pub const ALL: [Template; 7] = [Template::Blank, Template::Resume, Template::Report, Template::Notes, Template::Letter, Template::Essay, Template::Todo];

    pub fn name(self) -> &'static str {
        match self {
            Template::Blank => "Blank",
            Template::Notes => "Notes",
            Template::Letter => "Letter",
            Template::Essay => "Essay",
            Template::Todo => "To-do list",
            Template::Resume => "Resume",
            Template::Report => "Report",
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
            Template::Resume => Some("Your name"),
            Template::Report => Some("Report title"),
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
            Template::Resume => "# Your name\n\nCity · phone · email\n\n## Experience\n\n### Job title, Company\n\nMonth year to month year\n\n- What you did and what came of it\n\n## Education\n\n### School\n\nYear\n\n## Skills\n\n- Skill\n",
            Template::Report => "# Report title\n\nYour name · date\n\n## Summary\n\nThe main finding in two or three lines.\n\n## Background\n\nWhy this report was written.\n\n## Findings\n\n- First finding\n- Second finding\n\n## Next steps\n\nWhat should happen now.\n",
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

/// How the recent docs are ordered (the "Last opened by me ▾" menu).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Opened,
    Modified,
    Title,
}

impl Sort {
    pub const ALL: [Sort; 3] = [Sort::Opened, Sort::Modified, Sort::Title];

    pub fn name(self) -> &'static str {
        match self {
            Sort::Opened => "Last opened by me",
            Sort::Modified => "Last modified by me",
            Sort::Title => "Title",
        }
    }
}

/// The docs ordered by `sort` (Title is A to Z, any case).
pub fn sorted(mut v: Vec<Entry>, sort: Sort) -> Vec<Entry> {
    match sort {
        Sort::Opened => sort_recent(&mut v),
        Sort::Modified => v.sort_by(|a, b| b.edited.cmp(&a.edited).then(a.id.cmp(&b.id))),
        Sort::Title => v.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then(a.id.cmp(&b.id))),
    }
    v
}

/// The time a doc is listed under for `sort` (Title has none).
pub fn listed_at(e: &Entry, sort: Sort) -> i64 {
    if sort == Sort::Modified { e.edited } else { e.last_used() }
}

const DAY_MS: i64 = 86_400_000;

/// "Today", "Previous 7 days" or "Earlier" for a doc used at `then_ms`; `offset_ms` is the local
/// time zone's offset from UTC.
pub fn group_of(now_ms: i64, then_ms: i64, offset_ms: i64) -> &'static str {
    let day = |t: i64| (t + offset_ms).div_euclid(DAY_MS);
    match day(now_ms) - day(then_ms) {
        ..=0 => "Today",
        1..=7 => "Previous 7 days",
        _ => "Earlier",
    }
}

/// "20:31" for today, "Dec 8" for another day this year, "Dec 8, 2025" for an earlier year.
pub fn when(now_ms: i64, then_ms: i64, offset_ms: i64) -> String {
    let civil = |t: i64| {
        // Howard Hinnant's days-to-civil.
        let z = (t + offset_ms).div_euclid(DAY_MS) + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        (yoe + era * 400 + i64::from(m <= 2), m, d)
    };
    let (y, m, d) = civil(then_ms);
    if group_of(now_ms, then_ms, offset_ms) == "Today" {
        let mins = (then_ms + offset_ms).rem_euclid(DAY_MS) / 60_000;
        return format!("{:02}:{:02}", mins / 60, mins % 60);
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = MONTHS[(m - 1) as usize];
    if civil(now_ms).0 == y { format!("{month} {d}") } else { format!("{month} {d}, {y}") }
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
            assert!(!t.name().is_empty());
            assert_eq!(t.markdown().is_empty(), t == Template::Blank);
            assert_eq!(t.title().is_none(), t == Template::Blank);
        }
        assert_eq!(Template::ALL.len(), 7);
        assert!(Template::Notes.markdown().starts_with("# Meeting notes"));
        assert!(Template::Todo.markdown().contains("- [ ] "));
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

    #[test]
    fn docs_group_by_local_day_and_show_a_clock_or_date() {
        let ms = |d: i64, h: i64, m: i64| d * DAY_MS + (h * 60 + m) * 60_000;
        // 2026-12-09 is day 20_796 since the epoch; zone +5:30.
        let off = 330 * 60_000;
        let now = ms(20_796, 15, 30); // 21:00 local
        assert_eq!(group_of(now, ms(20_796, 14, 0), off), "Today");
        assert_eq!(group_of(now, ms(20_795, 19, 0), off), "Today"); // 00:30 local on the 9th
        assert_eq!(group_of(now, ms(20_795, 17, 0), off), "Previous 7 days");
        assert_eq!(group_of(now, ms(20_780, 0, 0), off), "Earlier");
        assert_eq!(when(now, ms(20_796, 15, 1), off), "20:31");
        assert_eq!(when(now, ms(20_795, 0, 0), off), "Dec 8");
        assert_eq!(when(now, ms(20_301, 0, 0), off), "Aug 1, 2025");
    }

    #[test]
    fn sorting_by_title_or_modified() {
        let mut a = e(1, 10, 0);
        a.title = "banana".into();
        let mut b = e(2, 20, 0);
        b.title = "Apple".into();
        let by = |s| sorted(vec![a.clone(), b.clone()], s).iter().map(|x| x.id.as_u128()).collect::<Vec<_>>();
        assert_eq!(by(Sort::Title), [2, 1]);
        assert_eq!(by(Sort::Modified), [2, 1]);
        assert_eq!(by(Sort::Opened), [2, 1]);
    }
}
