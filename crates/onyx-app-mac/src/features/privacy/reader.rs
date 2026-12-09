//! Reader view: Mozilla's Readability (bundled, Apache-2.0, see `THIRD_PARTY.md`) pulls the
//! article out of the page in an isolated world; the result is shown as a plain page of ours
//! under the page's own address. Leaving reader view loads the page again.

use std::rc::Rc;

use onyx_engine::PageView;
use serde::Deserialize;
use url::Url;

use crate::features::window::Browser;

pub const READER: &str = "privacy.reader";
const WORLD: &str = "onyx-reader";
const READABILITY: &str = include_str!("reader/Readability.js");
const EXTRACT: &str = include_str!("reader/extract.js");
const TEMPLATE: &str = include_str!("reader/reader.html");

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct Article {
    pub title: String,
    #[serde(default)]
    pub byline: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub minutes: u32,
    pub content: String,
}

/// The script that finds the article: Readability, then the extractor, in one function.
pub fn extract_script() -> String {
    format!("(function(){{\n{READABILITY}\n{EXTRACT}\n}})()")
}

pub fn parse_article(json: &str) -> Option<Article> {
    serde_json::from_str(json).ok().filter(|a: &Article| !a.content.trim().is_empty())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// Only `ltr` and `rtl` reach the page's `dir` attribute.
fn dir_of(dir: &str) -> &'static str {
    if dir.eq_ignore_ascii_case("rtl") { "rtl" } else { "ltr" }
}

/// The reader page for `article`, which came from `url`.
pub fn render(article: &Article, url: &Url) -> String {
    let meta = [
        (!article.byline.trim().is_empty()).then(|| article.byline.trim().to_owned()),
        (!article.site.trim().is_empty()).then(|| article.site.trim().to_owned()),
        (article.minutes > 0).then(|| format!("{} min read", article.minutes)),
    ]
    .into_iter()
    .flatten()
    .map(|m| escape(&m))
    .collect::<Vec<_>>()
    .join(" · ");
    // A fresh random value per page: only the reader's own style and script carry it.
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let head = TEMPLATE
        .replace("{{NONCE}}", &nonce)
        .replace("{{LANG}}", &escape(&article.lang))
        .replace("{{DIR}}", dir_of(&article.dir))
        .replace("{{URL}}", &escape(url.as_str()))
        .replace("{{TITLE}}", &escape(&article.title))
        .replace("{{META}}", &meta);
    // The content goes in last, so nothing in it can be mistaken for a placeholder.
    head.replacen("{{CONTENT}}", &article.content, 1)
}

/// Whether the shown page is a reader page, and the address it came from.
const IN_READER: &str = "(document.querySelector('meta[name=\"onyx-reader\"]')||{}).content||''";

thread_local! {
    /// Tabs whose reader view was just left by hand: the next load there stays as it is.
    static LEFT: std::cell::RefCell<std::collections::HashSet<uuid::Uuid>> = std::cell::RefCell::default();
}

/// `websites.reader_sites`: a finished load on a listed site opens the article in Reader, when
/// there is one (nothing is said otherwise).
pub fn auto_open(cx: &crate::context::AppContext, tab: uuid::Uuid, host: &str) {
    let listed = cx
        .settings
        .borrow()
        .value_json("websites.reader_sites")
        .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
        .is_some_and(|l| onyx_browser::sleeper::host_listed(&l, host));
    if !listed || LEFT.with(|l| l.borrow_mut().remove(&tab)) {
        return;
    }
    let Some(b) = crate::features::window::for_context(cx) else { return };
    let Some(page) = b.pages.borrow().get(tab) else { return };
    let Some(url) = b.pages.borrow().page_info(tab).and_then(|(u, _)| u).filter(|u| matches!(u.scheme(), "http" | "https")) else {
        return;
    };
    let me = page.clone();
    page.eval_in_world(
        IN_READER,
        Some(WORLD),
        Box::new(move |origin| {
            // Already in Reader.
            if origin.is_some_and(|o| !o.is_empty()) {
                return;
            }
            let page = me.clone();
            me.eval_in_world(
                &extract_script(),
                Some(WORLD),
                Box::new(move |json| {
                    if let Some(article) = json.as_deref().and_then(parse_article) {
                        page.load_html(&render(&article, &url), &url);
                    }
                }),
            );
        }),
    );
}

pub fn toggle(b: &Rc<Browser>) {
    let Some(page) = b.shown_page() else { return };
    let url = b.current.borrow().clone();
    let id = b.id;
    let me = page.clone();
    page.eval_in_world(
        IN_READER,
        Some(WORLD),
        Box::new(move |origin| {
            let Some(b) = crate::features::window::find(id) else { return };
            if let Some(original) = origin.filter(|o| !o.is_empty()).and_then(|o| Url::parse(&o).ok()) {
                // Leaving Reader by hand on a listed site must not bounce straight back.
                if let Some(t) = b.shown() {
                    LEFT.with(|l| l.borrow_mut().insert(t));
                }
                return me.load(&original);
            }
            let Some(url) = url.filter(|u| matches!(u.scheme(), "http" | "https")) else {
                return b.toast("Reader view works on web pages.");
            };
            let page = me.clone();
            me.eval_in_world(
                &extract_script(),
                Some(WORLD),
                Box::new(move |json| match json.as_deref().and_then(parse_article) {
                    Some(article) => page.load_html(&render(&article, &url), &url),
                    None => {
                        if let Some(b) = crate::features::window::find(id) {
                            b.toast("There's no article to show in reader view on this page.");
                        }
                    }
                }),
            );
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article(content: &str) -> Article {
        Article {
            title: "A <b>title</b> & more".into(),
            byline: "Ann".into(),
            site: "example.com".into(),
            lang: "en".into(),
            dir: "bogus\" onload=\"x".into(),
            minutes: 3,
            content: content.into(),
        }
    }

    #[test]
    fn the_page_escapes_what_it_shows_and_keeps_the_content() {
        let url = Url::parse("https://example.com/a?x=1&y=\"2\"").unwrap();
        let html = render(&article("<p>Body {{URL}} text</p>"), &url);
        assert!(html.contains("A &lt;b&gt;title&lt;/b&gt; &amp; more"));
        assert!(html.contains("<p>Body {{URL}} text</p>"), "content is not templated");
        assert!(html.contains(r#"dir="ltr""#) && !html.contains("onload"));
        assert!(html.contains("Ann · example.com · 3 min read"));
        assert!(!html.contains("y=\"2\"") && html.contains("%222%22"));
        assert!(!html.contains("{{TITLE}}") && !html.contains("{{META}}") && !html.contains("{{NONCE}}"));
        // No inline allowance: a nonce for the page's own style and script, and a fresh one each time.
        assert!(!html.contains("unsafe-inline"));
        let nonce_of = |h: &str| h.split("script-src 'nonce-").nth(1).and_then(|r| r.split('\'').next()).map(str::to_owned);
        let n = nonce_of(&html).unwrap();
        assert!(n.len() >= 32 && html.contains(&format!("<script nonce=\"{n}\">")) && html.contains(&format!("<style nonce=\"{n}\">")));
        assert_ne!(nonce_of(&render(&article("<p>x</p>"), &url)), Some(n));
    }

    #[test]
    fn articles_parse_and_empty_ones_do_not() {
        assert!(parse_article(r#"{"title":"T","content":"<p>x</p>"}"#).is_some());
        assert!(parse_article(r#"{"title":"T","content":"  "}"#).is_none());
        assert!(parse_article("null").is_none());
    }

    #[test]
    fn the_script_carries_readability_and_the_extractor() {
        let s = extract_script();
        assert!(s.contains("function Readability") && s.contains("new Readability(clone"));
        assert!(s.starts_with("(function(){") && s.ends_with("})()"));
    }
}
