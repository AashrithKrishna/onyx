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
        self.summary_of(tabs, "tab")
    }

    /// `summary` for any kind of item: `noun` is "tab" or "bookmark".
    pub fn summary_of(&self, tabs: &[TabLine], noun: &str) -> String {
        let count = |n: usize| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
        if self.is_empty() {
            return format!("Nothing to change: the {noun}s already look organized.");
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
            s.push_str(&format!("\u{1f4c1} {} ({})\n", f.name, count(f.tabs.len())));
            for &i in &f.tabs {
                s.push_str(&format!("   \u{2022} {}\n", name(i)));
            }
        }
        if !self.close.is_empty() {
            s.push_str(&format!("Close {}:\n", count(self.close.len())));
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

/// Rules for a small on-device model, which labels tabs one by one far better than it writes
/// lists of tab numbers: for each tab, in order, its title and the folder it goes in.
const LABEL_RULES: &str = "You sort browser tabs into folders. For every tab in the list, in \
order, copy its title, say in two or three words what it is about, then name the folder it \
belongs in. Tabs about the same subject, project or \
trip share one folder name: short and plain, one to three words, broad like Coding, Travel, \
Shopping or Recipes rather than a site's name. Reuse a folder name you already gave when a tab \
fits it. Code, GitHub and programming docs all go in Coding. Write None as the folder when a \
tab fits no folder.";

/// Whether the request asks to close tabs ("close the youtube ones", "get rid of old tabs").
pub fn asks_to_close(request: &str) -> bool {
    let r = request.to_lowercase().replace('\u{2019}', "'");
    let words: Vec<&str> = r
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect();
    words.iter().enumerate().any(|(i, w)| {
        let verb = matches!(
            *w,
            "close" | "closing" | "remove" | "removing" | "delete" | "deleting"
        ) || (matches!(*w, "get" | "getting") && words.get(i + 1) == Some(&"rid"));
        // "Don't close any" asks for the opposite.
        let refused = words[i.saturating_sub(3)..i]
            .iter()
            .any(|w| matches!(*w, "don't" | "dont" | "not" | "never" | "without"));
        verb && !refused
    })
}

/// The request for `parse_labels`: the rules, what the user wants, and the numbered tabs. A
/// request to close tabs is sent as plain grouping: closing is `close_messages`'s second step.
pub fn label_messages(tabs: &[TabLine], request: &str, about_user: &str) -> Vec<Message> {
    let request = if asks_to_close(request) { "" } else { request };
    let mut m = messages(tabs, request, about_user);
    let mut rules = LABEL_RULES.to_owned();
    let about = about_user.trim();
    if !about.is_empty() {
        rules.push_str(&format!("\n\nAbout the user: {about}"));
    }
    m[0] = Message::system(rules);
    m
}

#[derive(Deserialize)]
struct RawLabel {
    #[serde(default)]
    title: String,
    #[serde(default)]
    folder: String,
}

#[derive(Deserialize)]
struct RawLabels {
    #[serde(default)]
    tabs: Vec<RawLabel>,
}

/// A title reduced to its letters and digits, for matching the model's copy to the tab.
fn title_key(t: &str) -> String {
    t.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Every labelled topic in the reply (`{"tabs":[{"title":…,"folder":…}]}`, in list order), with
/// its tabs, in the order the names first appear; tabs labelled "None" are left out. A label goes
/// to the tab at its place in the list when the title matches (or was left out), else to the
/// unused tab with that title, else to the tab at its place. Names match in any case. `Err` when
/// the reply holds no JSON.
pub fn topics(reply: &str, tabs: &[TabLine]) -> Result<Vec<PlanFolder>, String> {
    let json = json_object(reply).ok_or("The reply had no plan in it.")?;
    let raw: RawLabels =
        serde_json::from_str(json).map_err(|e| format!("The plan couldn't be read: {e}"))?;
    let count = tabs.len().min(MAX_TABS);
    let keys: Vec<String> = tabs[..count].iter().map(|t| title_key(&t.title)).collect();
    let mut used = vec![false; count];
    let mut groups: Vec<PlanFolder> = vec![];
    for (k, label) in raw.tabs.iter().enumerate() {
        let key = title_key(&label.title);
        let at_place = k < count && !used[k];
        let i = if at_place && (key.is_empty() || keys[k] == key) {
            Some(k)
        } else {
            (0..count)
                .find(|&i| !used[i] && !key.is_empty() && keys[i] == key)
                .or(at_place.then_some(k))
        };
        let Some(i) = i else { continue };
        used[i] = true;
        let name: String = label
            .folder
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(NAME_CHARS)
            .collect();
        let name = name.trim().trim_matches(|c: char| c == '"' || c == '.');
        let lower = name.to_lowercase();
        if matches!(
            lower.as_str(),
            "" | "none" | "no folder" | "n/a" | "-" | "close"
        ) {
            continue;
        }
        match groups.iter_mut().find(|g| g.name.to_lowercase() == lower) {
            Some(g) => g.tabs.push(i),
            None => groups.push(PlanFolder {
                name: name.to_owned(),
                tabs: vec![i],
            }),
        }
    }
    Ok(groups)
}

/// The labelled reply as a checked plan of folders (nothing is closed here: see
/// `close_messages`). With no request (group by topic) a folder needs two tabs; a request may
/// name a folder for one. At most `MAX_FOLDERS`. `Err` when the reply holds no JSON.
pub fn parse_labels(reply: &str, tabs: &[TabLine], request: &str) -> Result<Plan, String> {
    Ok(plan_from_topics(topics(reply, tabs)?, request))
}

/// Topics from one batch of a long list (`topics` of `reply` for the items starting at
/// `offset`) added to those so far: a name already there (any case) gathers its items.
pub fn merge_topics(acc: &mut Vec<PlanFolder>, more: Vec<PlanFolder>, offset: usize) {
    for g in more {
        let tabs = g.tabs.iter().map(|i| i + offset);
        let lower = g.name.to_lowercase();
        match acc.iter_mut().find(|a| a.name.to_lowercase() == lower) {
            Some(a) => a.tabs.extend(tabs),
            None => acc.push(PlanFolder {
                name: g.name,
                tabs: tabs.collect(),
            }),
        }
    }
}

/// The items (out of `count`) that no topic took, for a second try.
pub fn unlabelled(groups: &[PlanFolder], count: usize) -> Vec<usize> {
    let mut used = vec![false; count];
    for g in groups {
        for &i in &g.tabs {
            if i < count {
                used[i] = true;
            }
        }
    }
    (0..count).filter(|&i| !used[i]).collect()
}

const MERGE_RULES: &str = "You tidy folder names. For every folder in the list, in order, copy \
its name, say in two or three words what it holds, then give the folder it should become: its \
own name when it stands alone, or one broader name it shares with folders on the same subject \
(like School for Biology and Math, or Games for Minecraft and Steam). Folders on the same subject \
must end up with the same name. Never write None.";

/// The folders as items to rename, so names from different batches that mean the same thing
/// become one: each folder's name with a few of its titles.
fn folder_lines(groups: &[PlanFolder], tabs: &[TabLine]) -> Vec<TabLine> {
    groups
        .iter()
        .map(|g| {
            let titles: Vec<&str> = g
                .tabs
                .iter()
                .take(3)
                .map(|&i| tabs[i].title.trim())
                .collect();
            TabLine {
                title: g.name.clone(),
                host: titles.join("; "),
            }
        })
        .collect()
}

/// The request to merge folder names: `existing` folders are preferred when they fit. Send
/// with `groups.len()` items.
pub fn merge_messages(
    groups: &[PlanFolder],
    tabs: &[TabLine],
    existing: &[String],
) -> Vec<Message> {
    let mut rules = MERGE_RULES.to_owned();
    if !existing.is_empty() {
        rules.push_str(&format!(
            " These folders already exist; use one when a folder clearly belongs in it: {}.",
            existing.join(", ")
        ));
    }
    let lines = folder_lines(groups, tabs);
    let mut list = String::new();
    for (i, l) in lines.iter().enumerate() {
        list.push_str(&format!("{}. {} \u{2014} {}\n", i + 1, l.title, l.host));
    }
    vec![
        Message::system(rules),
        Message::user(format!("Folders:\n{list}")),
    ]
}

/// The renames the merge reply proposes: (group, new name) for each group whose name it changed
/// (any case counts as the same). Each is checked with `rename_check_messages` before use.
pub fn renames(
    reply: &str,
    groups: &[PlanFolder],
    tabs: &[TabLine],
) -> Result<Vec<(usize, String)>, String> {
    let lines = folder_lines(groups, tabs);
    let mut out = vec![];
    for r in topics(reply, &lines)? {
        for k in r.tabs {
            if groups[k].name.to_lowercase() != r.name.to_lowercase() {
                out.push((k, r.name.clone()));
            }
        }
    }
    out.sort_by_key(|(k, _)| *k);
    Ok(out)
}

const RENAME_CHECK_RULES: &str = "You check one change to browser folders. Reply Yes if the \
items belong in the proposed folder, otherwise No. Reply with one word.";

/// The check for one rename: do the group's items belong under `name`, next to whatever the
/// other groups going there hold?
pub fn rename_check_messages(
    groups: &[PlanFolder],
    k: usize,
    name: &str,
    proposed: &[(usize, String)],
    tabs: &[TabLine],
) -> Vec<Message> {
    let sample = |g: &PlanFolder| -> String {
        let titles: Vec<&str> = g
            .tabs
            .iter()
            .take(3)
            .map(|&i| tabs[i].title.trim())
            .collect();
        titles.join("; ")
    };
    let lower = name.to_lowercase();
    let mut with: Vec<String> = groups
        .iter()
        .enumerate()
        .filter(|(j, g)| {
            *j != k
                && (g.name.to_lowercase() == lower
                    || proposed
                        .iter()
                        .any(|(p, n)| p == j && n.to_lowercase() == lower))
        })
        .map(|(_, g)| sample(g))
        .collect();
    with.retain(|w| !w.is_empty());
    let also = if with.is_empty() {
        String::new()
    } else {
        format!("\nThat folder would also hold: {}", with.join("; "))
    };
    vec![
        Message::system(RENAME_CHECK_RULES.to_owned()),
        Message::user(format!(
            "Items now in \u{201c}{}\u{201d}: {}\nProposed folder: \u{201c}{name}\u{201d}{also}",
            groups[k].name,
            sample(&groups[k])
        )),
    ]
}

/// The groups with the accepted renames: groups that end up with the same name become one.
pub fn apply_renames(groups: Vec<PlanFolder>, accepted: &[(usize, String)]) -> Vec<PlanFolder> {
    let mut out = vec![];
    for (k, mut g) in groups.into_iter().enumerate() {
        if let Some((_, n)) = accepted.iter().find(|(j, _)| *j == k) {
            g.name = n.clone();
        }
        merge_topics(&mut out, vec![g], 0);
    }
    out
}

/// Topics as a plan of folders: with no request (group by topic) a folder needs two items; a
/// request may name a folder for one. At most `MAX_FOLDERS`, the biggest kept.
pub fn plan_from_topics(mut groups: Vec<PlanFolder>, request: &str) -> Plan {
    let keep_single = !request.trim().is_empty();
    groups.retain(|g| keep_single || g.tabs.len() > 1);
    if groups.len() > MAX_FOLDERS {
        groups.sort_by_key(|g| std::cmp::Reverse(g.tabs.len()));
        groups.truncate(MAX_FOLDERS);
    }
    Plan {
        folders: groups,
        close: vec![],
    }
}

/// Tabs gathered for "close …": each topic the model gave (one tab or more), then each tab it
/// left without one, under its own title.
pub fn close_groups(reply: &str, tabs: &[TabLine]) -> Result<Vec<PlanFolder>, String> {
    Ok(add_singles(topics(reply, tabs)?, tabs))
}

/// `groups` (topics for `tabs`) followed by each tab in none, under its own title.
pub fn add_singles(mut groups: Vec<PlanFolder>, tabs: &[TabLine]) -> Vec<PlanFolder> {
    let mut used = vec![false; tabs.len()];
    for g in &groups {
        for &i in &g.tabs {
            used[i] = true;
        }
    }
    for (i, t) in tabs.iter().enumerate() {
        if !used[i] {
            let name = if t.title.trim().is_empty() {
                &t.host
            } else {
                &t.title
            };
            groups.push(PlanFolder {
                name: name.trim().chars().take(NAME_CHARS).collect(),
                tabs: vec![i],
            });
        }
    }
    groups
}

const CHOOSE_RULES: &str = "You help close browser tabs. You get what the person asked and a \
list of groups of their tabs. Reply with only the groups that match what they asked to close: \
each group's name, copied exactly, one per line. Leave out every group that doesn't match; \
usually only one group matches. Reply None when no group matches.";

/// The second step of "close …": which groups the request means.
pub fn close_messages(groups: &[PlanFolder], tabs: &[TabLine], request: &str) -> Vec<Message> {
    let mut list = String::new();
    for g in groups {
        // A few titles say what a group is; all of them could overflow the small model.
        let titles: Vec<&str> = g
            .tabs
            .iter()
            .take(5)
            .map(|&i| tabs[i].title.trim())
            .collect();
        let more = g.tabs.len().saturating_sub(5);
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        list.push_str(&format!("- {}: {}{more}\n", g.name, titles.join("; ")));
    }
    vec![
        Message::system(CHOOSE_RULES.to_owned()),
        Message::user(format!("{}\n\nGroups:\n{list}", request.trim())),
    ]
}

const CONFIRM_RULES: &str = "You check one group of browser tabs against what the person asked \
to close. Reply Yes if they meant to close this group, otherwise No. Reply with one word.";

/// The check for one group the choice named: does the request really mean it?
pub fn confirm_messages(group: &PlanFolder, tabs: &[TabLine], request: &str) -> Vec<Message> {
    let titles: Vec<String> = group
        .tabs
        .iter()
        .map(|&i| format!("{} ({})", tabs[i].title.trim(), tabs[i].host))
        .collect();
    vec![
        Message::system(CONFIRM_RULES.to_owned()),
        Message::user(format!(
            "They asked: {}\n\nGroup: {}\nTabs: {}",
            request.trim(),
            group.name,
            titles.join("; ")
        )),
    ]
}

/// Whether a check's reply is yes.
pub fn is_yes(reply: &str) -> bool {
    reply.trim_start().to_lowercase().starts_with("yes")
}

/// The groups the choice named, in order, each once.
pub fn chosen_groups(reply: &str, groups: &[PlanFolder]) -> Vec<usize> {
    let mut chosen = vec![];
    for line in reply.lines() {
        let line = line.trim_start_matches(['-', '*', ' ']);
        let key = title_key(line.split(':').next().unwrap_or(""));
        if let Some(g) = groups
            .iter()
            .position(|g| !key.is_empty() && title_key(&g.name) == key)
            && !chosen.contains(&g)
        {
            chosen.push(g);
        }
    }
    chosen
}

/// A plan that closes the tabs of `groups[k]` for each `k` in `chosen`.
pub fn close_plan(chosen: &[usize], groups: &[PlanFolder]) -> Plan {
    let mut close = vec![];
    for &k in chosen {
        for &i in &groups[k].tabs {
            if !close.contains(&i) {
                close.push(i);
            }
        }
    }
    Plan {
        folders: vec![],
        close,
    }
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
        assert!(s.contains("Close 1 tab:\n   \u{2022} Tab 3\n"));
        assert!(s.ends_with("or Cancel."));
    }

    #[test]
    fn labels_become_folders_matched_by_title() {
        let t = |title: &str| TabLine {
            title: title.into(),
            host: "x.test".into(),
        };
        let tabs = vec![
            t("Rust book"),
            t("Flights"),
            t("Cargo guide"),
            t("Hotels"),
            t("Lofi"),
        ];
        // The model skipped "Flights": the rest still land on the right tabs by title.
        let reply = r#"Sure: {"tabs":[{"title":"Rust book","folder":"Coding"},
            {"title":"Cargo guide","folder":"coding"},{"title":"Hotels","folder":"Trip"},
            {"title":"Lofi","folder":"None"},{"title":"Flights","folder":"Trip."}]}"#;
        let plan = parse_labels(reply, &tabs, "").unwrap();
        assert_eq!(plan.folders.len(), 2);
        assert_eq!(plan.folders[0].name, "Coding");
        assert_eq!(plan.folders[0].tabs, [0, 2]);
        assert_eq!(plan.folders[1].name, "Trip");
        assert_eq!(plan.folders[1].tabs, [3, 1]);
        assert!(plan.close.is_empty());
    }

    #[test]
    fn labels_never_close_and_keep_single_folders_only_when_asked() {
        let tabs = tabs(3);
        let reply = r#"{"tabs":[{"title":"Tab 1","folder":"Music"},{"title":"","folder":"Close"},
            {"title":"Tab 3","folder":"None"},{"title":"Tab 9","folder":"Extra"}]}"#;
        // By topic: a one-tab folder is dropped, and labels never close anything.
        assert!(parse_labels(reply, &tabs, "").unwrap().is_empty());
        let plan = parse_labels(reply, &tabs, "put music in its own folder").unwrap();
        assert_eq!(plan.folders[0].tabs, [0]);
        assert!(plan.close.is_empty());
        assert!(parse_labels("no json", &tabs, "").is_err());
        let m = label_messages(&tabs, "", "I code");
        assert_eq!(m[0].content.matches("I code").count(), 1);
        // A close request is grouped by topic first.
        let m = label_messages(&tabs, "Get rid of tab 2", "");
        assert!(m[1].content.starts_with("Group these tabs by topic."));
    }

    #[test]
    fn closing_picks_whole_groups_by_name() {
        let t = |title: &str| TabLine {
            title: title.into(),
            host: "x.test".into(),
        };
        let tabs = vec![
            t("Tikka masala"),
            t("Flights"),
            t("Naan"),
            t("Lofi"),
            t("Hotels"),
        ];
        let reply = r#"{"tabs":[{"title":"Tikka masala","folder":"Recipes"},
            {"title":"Flights","folder":"Travel"},{"title":"Naan","folder":"recipes"},
            {"title":"Lofi","folder":"None"},{"title":"Hotels","folder":"Travel"}]}"#;
        let groups = close_groups(reply, &tabs).unwrap();
        let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Recipes", "Travel", "Lofi"]);
        let m = close_messages(&groups, &tabs, "close the cooking tabs");
        assert!(m[1].content.contains("- Recipes: Tikka masala; Naan"));
        assert_eq!(chosen_groups("Recipes", &groups), [0]);
        assert_eq!(
            chosen_groups("- recipes: Naan\n* Lofi\nrecipes", &groups),
            [0, 2]
        );
        assert!(chosen_groups("None", &groups).is_empty());
        assert_eq!(close_plan(&[0, 2], &groups).close, [0, 2, 3]);
        let m = confirm_messages(&groups[1], &tabs, "close the cooking tabs");
        assert!(
            m[1].content
                .contains("Group: Travel\nTabs: Flights (x.test); Hotels (x.test)")
        );
        assert!(is_yes(" Yes.") && !is_yes("No"));
        assert!(asks_to_close("Get rid of the old ones") && !asks_to_close("tidy up"));
        assert!(asks_to_close("close tabs I don\u{2019}t need"));
        assert!(!asks_to_close("sort them, don\u{2019}t close any"));
        assert!(!asks_to_close("group my closet ideas"));
    }

    #[test]
    fn batches_merge_by_name_and_the_plan_keeps_the_biggest() {
        let a = |name: &str, tabs: &[usize]| PlanFolder {
            name: name.into(),
            tabs: tabs.to_vec(),
        };
        let mut acc = vec![];
        merge_topics(&mut acc, vec![a("Coding", &[0]), a("Travel", &[1, 2])], 0);
        merge_topics(&mut acc, vec![a("coding", &[0, 3]), a("Music", &[1])], 60);
        assert_eq!(acc[0].tabs, [0, 60, 63]);
        assert_eq!(acc[2].tabs, [61]);
        let plan = plan_from_topics(acc.clone(), "");
        let names: Vec<&str> = plan.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Coding", "Travel"]);
        assert_eq!(plan_from_topics(acc, "by genre").folders.len(), 3);
        let many: Vec<PlanFolder> = (0..15)
            .map(|i| a(&format!("F{i}"), &vec![0; 2 + i]))
            .collect();
        let plan = plan_from_topics(many, "");
        assert_eq!(plan.folders.len(), MAX_FOLDERS);
        assert_eq!(plan.folders[0].name, "F14");
        let tabs = tabs(2);
        let one = Plan {
            folders: vec![a("Saved", &[0])],
            close: vec![],
        };
        assert!(
            one.summary_of(&tabs, "bookmark")
                .starts_with("\u{1f4c1} Saved (1 bookmark)")
        );
    }

    #[test]
    fn folder_names_merge_and_leftovers_are_found() {
        let t = |title: &str| TabLine {
            title: title.into(),
            host: "x.test".into(),
        };
        let tabs = vec![t("Bio 1"), t("Rust 1"), t("Math 1"), t("Rust 2"), t("Odd")];
        let g = |name: &str, i: usize| PlanFolder {
            name: name.into(),
            tabs: vec![i],
        };
        let groups = vec![
            g("Biology", 0),
            g("Programming", 1),
            g("Math", 2),
            g("Coding", 3),
        ];
        assert_eq!(unlabelled(&groups, 5), [4]);
        let m = merge_messages(&groups, &tabs, &["School".into()]);
        assert!(m[0].content.contains("clearly belongs in it: School."));
        assert!(m[1].content.contains("2. Programming \u{2014} Rust 1\n"));
        let reply = r#"{"tabs":[{"title":"Biology","folder":"School"},{"title":"Programming","folder":"Coding"},
            {"title":"Math","folder":"school"},{"title":"Coding","folder":"coding"}]}"#;
        let proposed = renames(reply, &groups, &tabs).unwrap();
        assert_eq!(
            proposed,
            [
                (0, "School".into()),
                (1, "Coding".into()),
                (2, "School".into())
            ]
        );
        let m = rename_check_messages(&groups, 1, "Coding", &proposed, &tabs);
        assert!(m[1].content.ends_with(
            "Proposed folder: \u{201c}Coding\u{201d}\nThat folder would also hold: Rust 2"
        ));
        // Math's move is refused: it keeps its name.
        let merged = apply_renames(groups, &[(0, "School".into()), (1, "Coding".into())]);
        let got: Vec<(&str, &[usize])> = merged
            .iter()
            .map(|g| (g.name.as_str(), g.tabs.as_slice()))
            .collect();
        assert_eq!(
            got,
            [
                ("School", &[0][..]),
                ("Coding", &[1, 3][..]),
                ("Math", &[2][..])
            ]
        );
    }
}
