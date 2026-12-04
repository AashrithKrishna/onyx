//! Short names for pinned tabs and favourites, without AI: the site's own name
//! (`og:site_name` or `application-name`), else the page title cleaned of unread counts and
//! " - Site" tails, else the domain without `www`. A name the user typed always wins.

use url::Url;

const SEPARATORS: [&str; 8] = [" - ", " – ", " — ", " | ", " · ", " • ", " :: ", " « "];
/// A "site name" longer than this is a sentence, not a name.
const MAX_SITE_NAME: usize = 40;

/// The name to show for a pinned tab or favourite, or `None` to show the usual title (the
/// user renamed it, or there is nothing better).
pub fn auto_name(
    custom_title: Option<&str>,
    page_title: &str,
    url: &Url,
    site_name: Option<&str>,
) -> Option<String> {
    if custom_title.is_some_and(|t| !t.is_empty()) {
        return None;
    }
    if let Some(site) = site_name.and_then(clean_site_name) {
        return Some(site);
    }
    let host = url.host_str().map(strip_www);
    let cleaned = clean_title(page_title, host.unwrap_or(""));
    if !cleaned.is_empty() {
        return Some(cleaned);
    }
    host.filter(|h| !h.is_empty()).map(str::to_owned)
}

/// The `og:site_name` or `application-name` text, tidied; `None` when it is empty, a URL or
/// too long to be a name.
pub fn clean_site_name(raw: &str) -> Option<String> {
    let s = collapse(raw);
    let looks_like_url = s.contains("://") || s.starts_with("www.");
    (!s.is_empty() && s.chars().count() <= MAX_SITE_NAME && !looks_like_url).then_some(s)
}

/// A page title without its unread count and site tail. With several parts, the one that
/// matches the domain's brand wins ("Pull requests · GitHub" on github.com is "GitHub"),
/// else the first part.
pub fn clean_title(title: &str, host: &str) -> String {
    let title = strip_unread(&collapse(title));
    let parts = split_title(&title);
    let brand = brand_of(host);
    let pick = if parts.len() > 1 {
        parts
            .iter()
            .find(|p| matches_brand(p, &brand))
            .or(parts.first())
    } else {
        parts.first()
    };
    let name = pick.map(|p| strip_unread(p)).unwrap_or_default();
    // Only punctuation left (a title of " - ") is no name.
    if name.chars().any(char::is_alphanumeric) {
        name
    } else {
        String::new()
    }
}

/// `www.example.com` to `example.com`.
pub fn strip_www(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Drops a leading or trailing unread count: `(3) Inbox`, `[12] Inbox`, `Inbox (3)`,
/// `(9+) Inbox`. A title that is only a count stays as it is.
fn strip_unread(s: &str) -> String {
    let mut s = s.trim().to_owned();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if s.starts_with(open)
            && let Some(end) = s.find(close)
            && is_count(&s[1..end])
            && !s[end + 1..].trim().is_empty()
        {
            s = s[end + 1..].trim().to_owned();
        }
        if s.ends_with(close)
            && let Some(start) = s.rfind(open)
            && is_count(&s[start + 1..s.len() - 1])
            && !s[..start].trim().is_empty()
        {
            s = s[..start].trim().to_owned();
        }
    }
    s
}

fn is_count(s: &str) -> bool {
    let digits = s.strip_suffix('+').unwrap_or(s);
    // Four digits is more likely a year than an unread count.
    !digits.is_empty() && digits.len() <= 3 && digits.chars().all(|c| c.is_ascii_digit())
}

fn split_title(title: &str) -> Vec<String> {
    let mut parts = vec![title.to_owned()];
    for sep in SEPARATORS {
        parts = parts
            .iter()
            .flat_map(|p| p.split(sep).map(str::to_owned).collect::<Vec<_>>())
            .collect();
    }
    parts
        .into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

/// The registrable name of a host, lowercased: `mail.google.com` and `www.bbc.co.uk` give
/// `google` and `bbc`. Empty for IPs and bare names without a dot.
fn brand_of(host: &str) -> String {
    let host = strip_www(host).to_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return String::new();
    }
    let n = labels.len();
    let second_level = ["co", "com", "org", "net", "ac", "gov", "edu"];
    let i = if n >= 3 && labels[n - 1].len() == 2 && second_level.contains(&labels[n - 2]) {
        n - 3
    } else {
        n - 2
    };
    labels[i].to_owned()
}

fn matches_brand(part: &str, brand: &str) -> bool {
    let p: String = part
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    brand.len() >= 3 && p.len() >= 3 && (p.contains(brand) || brand.contains(&p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn the_users_own_name_always_wins() {
        let url = u("https://github.com/");
        assert_eq!(
            auto_name(Some("Work code"), "GitHub", &url, Some("GitHub")),
            None
        );
    }

    #[test]
    fn an_empty_custom_title_does_not_count_as_a_rename() {
        let url = u("https://github.com/");
        assert_eq!(
            auto_name(Some(""), "t", &url, Some("GitHub")).as_deref(),
            Some("GitHub")
        );
    }

    #[test]
    fn site_name_beats_the_title() {
        let url = u("https://www.youtube.com/watch?v=1");
        assert_eq!(
            auto_name(None, "Cats - YouTube", &url, Some("  YouTube ")).as_deref(),
            Some("YouTube")
        );
    }

    #[test]
    fn unusable_site_names_fall_back_to_the_title() {
        let url = u("https://example.com/");
        for bad in [
            "",
            "   ",
            "https://example.com",
            "www.example.com",
            &"x".repeat(41),
        ] {
            assert_eq!(
                auto_name(None, "Docs | Example", &url, Some(bad)).as_deref(),
                Some("Example"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn titles_lose_their_site_tail() {
        assert_eq!(
            clean_title("Inbox - Fastmail", "app.fastmail.com"),
            "Fastmail"
        );
        assert_eq!(
            clean_title("Dashboard | Acme Cloud", "console.example.com"),
            "Dashboard"
        );
        assert_eq!(
            clean_title("Post title – My blog", "example.org"),
            "Post title"
        );
        assert_eq!(
            clean_title("Cats — Wikipedia", "en.wikipedia.org"),
            "Wikipedia"
        );
    }

    #[test]
    fn the_part_matching_the_domain_is_the_name() {
        assert_eq!(
            clean_title("Pull requests · aashrith/onyx · GitHub", "github.com"),
            "GitHub"
        );
        assert_eq!(clean_title("Notes | BBC News", "www.bbc.co.uk"), "BBC News");
    }

    #[test]
    fn unread_counts_go() {
        assert_eq!(clean_title("(3) Messenger", "messenger.com"), "Messenger");
        assert_eq!(clean_title("(12+) Inbox", "example.com"), "Inbox");
        assert_eq!(clean_title("[5] Slack | Team", "slack.com"), "Slack");
        assert_eq!(clean_title("Inbox (7)", "example.com"), "Inbox");
        assert_eq!(
            clean_title("(3) Chat - Discord (2)", "discord.com"),
            "Discord"
        );
    }

    #[test]
    fn a_title_that_is_only_a_count_is_kept() {
        assert_eq!(clean_title("(3)", "example.com"), "(3)");
    }

    #[test]
    fn years_in_brackets_are_not_counts() {
        assert_eq!(
            clean_title("Release notes (2025)", "example.com"),
            "Release notes (2025)"
        );
    }

    #[test]
    fn whitespace_is_collapsed() {
        assert_eq!(
            clean_title("  Hello \n  world ", "example.com"),
            "Hello world"
        );
    }

    #[test]
    fn an_empty_title_falls_back_to_the_domain_without_www() {
        let url = u("https://www.example.com/a");
        assert_eq!(
            auto_name(None, "", &url, None).as_deref(),
            Some("example.com")
        );
        assert_eq!(
            auto_name(None, " - ", &url, None).as_deref(),
            Some("example.com")
        );
    }

    #[test]
    fn nothing_to_show_gives_none() {
        assert_eq!(auto_name(None, "", &u("data:text/plain,hi"), None), None);
    }

    #[test]
    fn brand_of_handles_second_level_suffixes_and_ips() {
        assert_eq!(brand_of("www.bbc.co.uk"), "bbc");
        assert_eq!(brand_of("mail.google.com"), "google");
        assert_eq!(brand_of("localhost"), "");
        assert_eq!(brand_of("127.0.0.1"), "");
    }

    #[test]
    fn a_single_part_title_is_kept_whole() {
        assert_eq!(
            clean_title("Hacker News", "news.ycombinator.com"),
            "Hacker News"
        );
    }
}
