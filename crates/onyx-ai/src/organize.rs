//! "Organize tabs": the model proposes folders for the space's tabs (and, when asked, tabs to
//! close) as JSON. Nothing changes until the user applies the plan; this module only builds the
//! request and turns the reply into a checked plan.

use serde::Deserialize;

use crate::Message;

/// Tabs sent in one request.
pub const MAX_TABS: usize = 200;
/// Folders kept from one plan.
pub const MAX_FOLDERS: usize = 12;
/// Characters of a folder name.
pub const NAME_CHARS: usize = 40;

/// One tab as the model sees it: no page text, only what the sidebar shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabLine {
    pub title: String,
    pub host: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanFolder {
    pub name: String,
    /// Indexes into the tab list, from 0.
    pub tabs: Vec<usize>,
}

/// A checked plan: every index is a real tab, each tab is used at most once, and a tab put in a
/// folder is never also closed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub folders: Vec<PlanFolder>,
    pub close: Vec<usize>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.close.is_empty()
    }

    /// What applying it will do, for the user to read before choosing Apply.
    pub fn summary(&self, tabs: &[TabLine]) -> String {
        if self.is_empty() {
            return "Nothing to change: the tabs already look organized.".into();
        }
        let name = |i: usize| {
            tabs.get(i)
                .map(|t| {
                    if t.title.trim().is_empty() {
                        t.host.as_str()
                    } else {
                        t.title.trim()
                    }
                })
                .unwrap_or("")
                .to_owned()
        };
        let mut s = String::new();
        for f in &self.folders {
            s.push_str(&format!("\u{1f4c1} {} ({} tabs)\n", f.name, f.tabs.len()));
            for &i in &f.tabs {
                s.push_str(&format!("   \u{2022} {}\n", name(i)));
            }
        }
        if !self.close.is_empty() {
            s.push_str(&format!("Close {} tabs:\n", self.close.len()));
            for &i in &self.close {
                s.push_str(&format!("   \u{2022} {}\n", name(i)));
            }
        }
        s.push_str("\nChoose Apply to do this (one undo step for the folders), or Cancel.");
        s
    }
}

const RULES: &str = "You organize browser tabs. Reply with JSON only, no other text, in this \
shape: {\"folders\":[{\"name\":\"Short name\",\"tabs\":[1,4]}],\"close\":[7]}. Tab numbers are \
the numbers in the list. Put each tab in at most one folder. Use short, plain folder names. \
Leave a tab out of every folder when it fits none. Put a tab in \"close\" only when the user \
asks to close tabs, or when it is an exact duplicate of another tab; otherwise \"close\" is [].";

/// The request: the rules, what the user wants, and the numbered tabs (at most `MAX_TABS`).
pub fn messages(tabs: &[TabLine], request: &str, about_user: &str) -> Vec<Message> {
    let mut system = RULES.to_owned();
    if !about_user.trim().is_empty() {
        system.push_str(&format!("\n\nAbout the user: {}", about_user.trim()));
    }
    let request = if request.trim().is_empty() {
        "Group these tabs by topic."
    } else {
        request.trim()
    };
    let mut list = String::new();
    for (i, t) in tabs.iter().take(MAX_TABS).enumerate() {
        list.push_str(&format!(
            "{}. {} \u{2014} {}\n",
            i + 1,
            t.title.trim(),
            t.host
        ));
    }
    vec![
        Message::system(system),
        Message::user(format!("{request}\n\nTabs:\n{list}")),
    ]
}

/// The site a host belongs to: its last two labels ("docs.google.com" is "google.com"), or three
/// under a two-letter country code with a short second level ("news.bbc.co.uk" is "bbc.co.uk").
fn site(host: &str) -> String {
    let host = host.trim().trim_start_matches("www.").to_lowercase();
    let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
    let n = labels.len();
    let keep = if n >= 3 && labels[n - 1].len() == 2 && labels[n - 2].len() <= 3 {
        3
    } else {
        2
    };
    labels[n.saturating_sub(keep)..].join(".")
}

/// Organize tabs without a model: each site with two or more tabs gets a folder named after it,
/// the biggest first (at most `MAX_FOLDERS`); nothing is closed.
pub fn by_site(tabs: &[TabLine]) -> Plan {
    let mut groups: Vec<(String, Vec<usize>)> = vec![];
    for (i, t) in tabs.iter().take(MAX_TABS).enumerate() {
        let s = site(&t.host);
        if s.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(name, _)| *name == s) {
            Some((_, list)) => list.push(i),
            None => groups.push((s, vec![i])),
        }
    }
    groups.retain(|(_, list)| list.len() >= 2);
    // Stable: equal sizes keep the order the sites first appear in.
    groups.sort_by_key(|(_, list)| std::cmp::Reverse(list.len()));
    Plan {
        folders: groups
            .into_iter()
            .take(MAX_FOLDERS)
            .map(|(name, tabs)| PlanFolder {
                name: name.chars().take(NAME_CHARS).collect(),
                tabs,
            })
            .collect(),
        close: vec![],
    }
}

#[derive(Deserialize)]
struct RawFolder {
    #[serde(default)]
    name: String,
    #[serde(default)]
    tabs: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawPlan {
    #[serde(default)]
    folders: Vec<RawFolder>,
    #[serde(default)]
    close: Vec<serde_json::Value>,
}

/// The first `{ … }` in the reply (models sometimes wrap JSON in a code fence or a sentence).
fn json_object(reply: &str) -> Option<&str> {
    let start = reply.find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in reply[start..].char_indices() {
        if in_string {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&reply[start..start + i + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

/// A 1-based tab number from the model, as a 0-based index into `count` tabs.
fn index(v: &serde_json::Value, count: usize) -> Option<usize> {
    let n = v
        .as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))?;
    let n = usize::try_from(n).ok()?;
    (1..=count.min(MAX_TABS)).contains(&n).then(|| n - 1)
}

/// Turns the model's reply into a plan for `count` tabs, dropping anything that doesn't fit:
/// unknown numbers, a tab used twice (its first use wins), a tab both in a folder and closed
/// (it stays), empty or nameless folders, folders past `MAX_FOLDERS`. Folder names are cut to
/// `NAME_CHARS`. `Err` when the reply holds no JSON plan at all.
pub fn parse_plan(reply: &str, count: usize) -> Result<Plan, String> {
    let json = json_object(reply).ok_or("The reply had no plan in it.")?;
    let raw: RawPlan =
        serde_json::from_str(json).map_err(|e| format!("The plan couldn't be read: {e}"))?;
    let mut used = vec![false; count];
    let mut plan = Plan::default();
    for f in raw.folders {
        if plan.folders.len() == MAX_FOLDERS {
            break;
        }
        let name: String = f
            .name
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(NAME_CHARS)
            .collect();
        let name = name.trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let mut tabs = vec![];
        for v in &f.tabs {
            if let Some(i) = index(v, count)
                && !used[i]
            {
                used[i] = true;
                tabs.push(i);
            }
        }
        if !tabs.is_empty() {
            plan.folders.push(PlanFolder { name, tabs });
        }
    }
    for v in &raw.close {
        if let Some(i) = index(v, count)
            && !used[i]
        {
            used[i] = true;
            plan.close.push(i);
        }
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Role;

    fn tabs(n: usize) -> Vec<TabLine> {
        (1..=n)
            .map(|i| TabLine {
                title: format!("Tab {i}"),
                host: format!("site{i}.test"),
            })
            .collect()
    }

    #[test]
    fn by_site_groups_sites_with_two_or_more_tabs() {
        let t = |title: &str, host: &str| TabLine {
            title: title.into(),
            host: host.into(),
        };
        let tabs = vec![
            t("Repo", "github.com"),
            t("Doc", "docs.google.com"),
            t("News", "news.bbc.co.uk"),
            t("Issues", "github.com"),
            t("Sheet", "sheets.google.com"),
            t("Sport", "bbc.co.uk"),
            t("PR", "www.github.com"),
            t("Alone", "example.com"),
            t("Blank", ""),
        ];
        let plan = by_site(&tabs);
        let names: Vec<&str> = plan.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["github.com", "google.com", "bbc.co.uk"]);
        assert_eq!(plan.folders[0].tabs, [0, 3, 6]);
        assert!(plan.close.is_empty());
        assert!(by_site(&tabs[7..]).is_empty());
    }

    #[test]
    fn request_lists_numbered_tabs_and_the_users_wish() {
        let m = messages(
            &tabs(3),
            " by project ",
            "IB student working on a PFAS enzyme",
        );
        assert_eq!(m[0].role, Role::System);
        assert!(m[0].content.contains("JSON only"));
        assert!(
            m[0].content
                .ends_with("About the user: IB student working on a PFAS enzyme")
        );
        assert!(
            m[1].content
                .starts_with("by project\n\nTabs:\n1. Tab 1 \u{2014} site1.test\n2. Tab 2")
        );
        let m = messages(&tabs(1), "", "");
        assert!(m[1].content.starts_with("Group these tabs by topic."));
        assert!(!m[0].content.contains("About the user"));
        let m = messages(&tabs(MAX_TABS + 5), "", "");
        assert!(
            m[1].content.contains(&format!("{MAX_TABS}. "))
                && !m[1].content.contains(&format!("{}. ", MAX_TABS + 1))
        );
    }

    #[test]
    fn plan_from_a_fenced_reply() {
        let reply = "Here you go:\n```json\n{\"folders\":[{\"name\":\"PFAS {research}\",\"tabs\":[1,3]},{\"name\":\"Music\",\"tabs\":[\"2\"]}],\"close\":[4]}\n```";
        let p = parse_plan(reply, 4).unwrap();
        assert_eq!(
            p,
            Plan {
                folders: vec![
                    PlanFolder {
                        name: "PFAS {research}".into(),
                        tabs: vec![0, 2]
                    },
                    PlanFolder {
                        name: "Music".into(),
                        tabs: vec![1]
                    },
                ],
                close: vec![3],
            }
        );
    }

    #[test]
    fn bad_numbers_duplicates_and_conflicts_are_dropped() {
        let reply = r#"{"folders":[{"name":"A","tabs":[1,1,0,9,-2,2.5,"x"]},{"name":"B","tabs":[1,2]},{"name":"  ","tabs":[3]},{"name":"Empty","tabs":[]}],"close":[2,3,3,99]}"#;
        let p = parse_plan(reply, 3).unwrap();
        assert_eq!(
            p.folders,
            vec![
                PlanFolder {
                    name: "A".into(),
                    tabs: vec![0]
                },
                PlanFolder {
                    name: "B".into(),
                    tabs: vec![1]
                }
            ]
        );
        assert_eq!(
            p.close,
            vec![2],
            "tab 2 is in a folder so it stays; tab 3 is closed once"
        );
    }

    #[test]
    fn names_are_tidied_and_cut_and_folders_capped() {
        let long = "x".repeat(100);
        let folders: Vec<String> = (1..=20)
            .map(|i| format!(r#"{{"name":"{long}\n{i}","tabs":[{i}]}}"#))
            .collect();
        let reply = format!(r#"{{"folders":[{}]}}"#, folders.join(","));
        let p = parse_plan(&reply, 20).unwrap();
        assert_eq!(p.folders.len(), MAX_FOLDERS);
        assert_eq!(p.folders[0].name.chars().count(), NAME_CHARS);
        assert!(p.close.is_empty());
    }

    #[test]
    fn no_json_is_an_error_and_empty_plan_says_so() {
        assert!(parse_plan("I can't do that.", 3).is_err());
        assert!(parse_plan("{not json}", 3).is_err());
        let p = parse_plan("{}", 3).unwrap();
        assert!(p.is_empty());
        assert!(p.summary(&tabs(3)).starts_with("Nothing to change"));
    }

    #[test]
    fn summary_lists_folders_and_closes() {
        let p = parse_plan(
            r#"{"folders":[{"name":"Work","tabs":[2,1]}],"close":[3]}"#,
            3,
        )
        .unwrap();
        let s = p.summary(&tabs(3));
        assert!(s.contains("Work (2 tabs)\n   \u{2022} Tab 2\n   \u{2022} Tab 1\n"));
        assert!(s.contains("Close 1 tabs:\n   \u{2022} Tab 3\n"));
        assert!(s.ends_with("or Cancel."));
    }
}
