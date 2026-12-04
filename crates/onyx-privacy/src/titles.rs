//! Tidy tab titles and screenshot file names.

/// A moment, local time, as the screenshot name needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

const SEPARATORS: [&str; 4] = [" - ", " | ", " – ", " — "];

fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `suffix` names the site: its first label (`github` for `www.github.com`) or the
/// whole host, ignoring case and punctuation.
fn is_site_name(suffix: &str, host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let s = squash(suffix);
    if s.is_empty() {
        return false;
    }
    let first = host.split('.').next().unwrap_or("");
    s == squash(first) || s == squash(host)
}

pub fn tidy_title(title: &str, host: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .collect();
    let mut t = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    for sep in SEPARATORS {
        if let Some((head, tail)) = t.rsplit_once(sep)
            && !head.trim().is_empty()
            && is_site_name(tail, host)
        {
            t = head.trim().to_owned();
            break;
        }
    }
    t.chars().take(120).collect()
}

pub fn screenshot_name(host: &str, now: Stamp) -> String {
    let mut h: String = host
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if h.is_empty() {
        h = "page".into();
    }
    format!(
        "Onyx {h} {:04}-{:02}-{:02} at {:02}.{:02}.{:02}.png",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidy_strips_site_suffix_only_when_it_is_the_site() {
        assert_eq!(tidy_title("Issues - GitHub", "github.com"), "Issues");
        assert_eq!(tidy_title("Issues | GitHub", "www.github.com"), "Issues");
        assert_eq!(tidy_title("Cats – example.com", "example.com"), "Cats");
        assert_eq!(tidy_title("Tom - Jerry", "github.com"), "Tom - Jerry");
        assert_eq!(tidy_title("GitHub", "github.com"), "GitHub");
        assert_eq!(tidy_title(" - GitHub", "github.com"), "- GitHub");
    }

    #[test]
    fn tidy_caps_and_cleans() {
        assert_eq!(tidy_title("  a \n\t b\u{7}c  ", "x.test"), "a bc");
        assert_eq!(tidy_title(&"é".repeat(300), "x.test").chars().count(), 120);
    }

    #[test]
    fn screenshot_name_format_and_sanitised_host() {
        let s = Stamp {
            year: 2026,
            month: 12,
            day: 5,
            hour: 9,
            minute: 3,
            second: 7,
        };
        assert_eq!(
            screenshot_name("Example.com", s),
            "Onyx example.com 2026-12-05 at 09.03.07.png"
        );
        assert_eq!(
            screenshot_name("a/b c:d", s),
            "Onyx a-b-c-d 2026-12-05 at 09.03.07.png"
        );
        assert!(screenshot_name("", s).starts_with("Onyx page "));
    }
}
