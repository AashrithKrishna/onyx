//! Removes what a crash report must never carry: page addresses, titles and the home folder.

use std::path::Path;

/// Characters that end a URL inside prose.
fn ends_url(c: char) -> bool {
    c.is_whitespace() || "\"')>]}<".contains(c)
}

/// Every `http(s)://...` token becomes `<url>`; the value after `title=` or `url=` is cut (to the
/// closing quote when quoted, else to the next space); the home folder becomes `~`.
pub fn scrub(text: &str, home: &Path) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = rest.find(ends_url).unwrap_or(rest.len());
            out.push_str("<url>");
            rest = &rest[end..];
            continue;
        }
        let key = ["title=", "url="].into_iter().find(|k| rest.starts_with(k));
        if let Some(k) = key {
            out.push_str(k);
            rest = &rest[k.len()..];
            let end = match rest.strip_prefix('"') {
                Some(inner) => inner.find('"').map_or(rest.len(), |i| i + 2),
                None => rest.find(char::is_whitespace).unwrap_or(rest.len()),
            };
            rest = &rest[end..];
            continue;
        }
        let c = rest.chars().next().expect("rest is not empty");
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    let home = home.to_string_lossy();
    if home.len() > 1 {
        out = out.replace(home.trim_end_matches('/'), "~");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_replaces_urls_home_and_titles() {
        let home = Path::new("/Users/someone");
        let got = scrub(
            "failed on https://secret.example/a?b=1 at /Users/someone/Library/x (http://a.b/c) title=Bank statement url=https://x.y title=\"My Private Page\" end",
            home,
        );
        assert!(!got.contains("secret.example") && !got.contains("a.b/c"));
        assert!(!got.contains("Bank") && !got.contains("Private") && !got.contains("x.y"));
        assert!(!got.contains("someone"));
        assert!(got.contains("<url>") && got.contains("~/Library/x"));
        assert!(got.ends_with("title= end"), "{got}");
    }

    #[test]
    fn scrub_leaves_plain_text() {
        let s = "index out of bounds: the len is 3 but the index is 5\nat src/main.rs:10";
        assert_eq!(scrub(s, Path::new("/Users/someone")), s);
        assert_eq!(scrub("a/b", Path::new("/")), "a/b");
    }
}
