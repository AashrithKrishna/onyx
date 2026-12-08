//! Interpreting address-bar input and displaying URLs without misleading the user.
use unicode_script::{Script, UnicodeScript};
use url::{Host, Url};

const DISPLAY_REST_MAX: usize = 120;

#[derive(Debug, PartialEq)]
pub enum Navigation {
    Go(Url),
    Search(Url),
    Refused(RefusalReason),
}

#[derive(Debug, PartialEq, Eq)]
pub enum RefusalReason {
    JavascriptScheme,
    Empty,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DisplayWarning {
    UserinfoStripped,
    MixedScriptHost,
    NotHttps,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Display {
    pub host: String,
    pub registrable: String,
    pub rest: String,
    pub secure: bool,
    pub warning: Option<DisplayWarning>,
}

pub fn interpret(input: &str, search_template: &str) -> Navigation {
    let s = input.trim();
    if s.is_empty() {
        return Navigation::Refused(RefusalReason::Empty);
    }
    if let Some(inner) = strip_prefix_ci(s, "view-source:") {
        if let Navigation::Go(u) = interpret(inner, "")
            && matches!(u.scheme(), "http" | "https")
            && let Ok(v) = Url::parse(&format!("view-source:{u}"))
        {
            return Navigation::Go(v);
        }
        return Navigation::Search(search_url(s, search_template));
    }
    if let Some(u) = file_like(s) {
        return Navigation::Go(u);
    }
    // A web address with spaces in its path loads, the spaces encoded; `Url::parse` does that.
    if s.contains(char::is_whitespace)
        && (strip_prefix_ci(s, "http://").is_some() || strip_prefix_ci(s, "https://").is_some())
        && let Ok(u) = Url::parse(s)
    {
        return Navigation::Go(u);
    }
    if !s.contains(char::is_whitespace) {
        if let Ok(u) = Url::parse(s) {
            match u.scheme() {
                "javascript" => return Navigation::Refused(RefusalReason::JavascriptScheme),
                "http" | "https" => return Navigation::Go(u),
                "about" if s.eq_ignore_ascii_case("about:blank") => return Navigation::Go(u),
                _ => {} // data:, file:, `localhost:3000` (parsed as a scheme) etc. fall through
            }
        } else if s
            .get(..11)
            .is_some_and(|p| p.eq_ignore_ascii_case("javascript:"))
        {
            return Navigation::Refused(RefusalReason::JavascriptScheme);
        }
        if let Some(u) = host_like(s) {
            return Navigation::Go(u);
        }
    }
    Navigation::Search(search_url(s, search_template))
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())
        .filter(|p| p.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}

/// A typed `file://` address, `/absolute/path` or `~/path` as a file URL (never a search, so a
/// local path is not sent to a search engine). A path with spaces counts only when it exists.
fn file_like(s: &str) -> Option<Url> {
    if strip_prefix_ci(s, "file://").is_some() {
        return Url::parse(s).ok().filter(|u| u.scheme() == "file");
    }
    let path = if let Some(rest) = s.strip_prefix("~/") {
        std::path::Path::new(&std::env::var_os("HOME")?).join(rest)
    } else if s.starts_with('/') {
        std::path::PathBuf::from(s)
    } else {
        return None;
    };
    // A path is never sent to the search engine, even a mistyped one (it shows "not found").
    if !path.is_absolute() {
        return None;
    }
    Url::from_file_path(path).ok()
}

/// `example.com/x` -> https, `localhost:3000` / IPs -> http; anything else isn't a host.
fn host_like(s: &str) -> Option<Url> {
    if s.contains("://") || s.starts_with('/') {
        return None;
    }
    let u = Url::parse(&format!("http://{s}")).ok()?;
    if !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    match u.host()? {
        Host::Ipv4(_) | Host::Ipv6(_) => Some(u),
        Host::Domain("localhost") => Some(u),
        // `my-nas:5000`: a bare name with a port is a machine on the network.
        Host::Domain(d) if !d.contains('.') && u.port().is_some() => Some(u),
        // `.local` (mDNS) names are plain http; no dev server there has a certificate.
        Host::Domain(d)
            if ["local", "localhost"]
                .iter()
                .any(|t| d.rsplit('.').next() == Some(t) && d.contains('.')) =>
        {
            Some(u)
        }
        Host::Domain(d) if d.contains('.') && !d.ends_with('.') => {
            Url::parse(&format!("https://{s}")).ok()
        }
        Host::Domain(_) => None,
    }
}

fn search_url(q: &str, template: &str) -> Url {
    let enc: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
    Url::parse(&template.replace("{q}", &enc)).unwrap_or_else(|_| {
        Url::parse(&format!("https://www.google.com/search?q={enc}")).expect("valid default")
    })
}

pub fn display(url: &Url) -> Display {
    let ascii = url.host_str().unwrap_or("").to_string();
    let (uni, _) = idna::domain_to_unicode(&ascii);
    let mixed = uni.split('.').any(label_is_mixed_script);
    // Mixed-script hosts are shown as punycode so lookalikes can't pass for the real thing.
    let host = if mixed { ascii } else { uni };
    let registrable = psl::domain_str(&host).unwrap_or(&host).to_string();
    let secure = url.scheme() == "https";
    let has_userinfo = !url.username().is_empty() || url.password().is_some();
    // shortcut: one warning at a time, most dangerous first; show several if the UI needs it.
    let warning = if has_userinfo {
        Some(DisplayWarning::UserinfoStripped)
    } else if mixed {
        Some(DisplayWarning::MixedScriptHost)
    } else if url.scheme() == "http" {
        Some(DisplayWarning::NotHttps)
    } else {
        None
    };
    // Non-default port goes first in `rest` so it renders right after the host (Display has no port field).
    let mut rest = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    rest.push_str(url.path());
    if let Some(q) = url.query() {
        rest.push('?');
        rest.push_str(q);
    }
    if let Some(f) = url.fragment() {
        rest.push('#');
        rest.push_str(f);
    }
    Display {
        host,
        registrable,
        rest: truncate_middle(&rest, DISPLAY_REST_MAX),
        secure,
        warning,
    }
}

fn label_is_mixed_script(label: &str) -> bool {
    let mut seen = None;
    for s in label.chars().map(|c| c.script()) {
        if matches!(s, Script::Common | Script::Inherited) {
            continue;
        }
        match seen {
            None => seen = Some(s),
            Some(p) if p != s => return true,
            _ => {}
        }
    }
    false
}

/// Result is at most `max` bytes for ASCII input (the 3-byte ellipsis included).
fn truncate_middle(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let keep = (max - 3) / 2;
    let head: String = s.chars().take(keep).collect();
    let tail: String = s.chars().skip(n - keep).collect();
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: &str = "https://www.google.com/search?q={q}";
    fn go(i: &str) -> String {
        match interpret(i, T) {
            Navigation::Go(u) => u.to_string(),
            o => panic!("{o:?}"),
        }
    }
    fn search(i: &str) -> String {
        match interpret(i, T) {
            Navigation::Search(u) => u.to_string(),
            o => panic!("{o:?}"),
        }
    }
    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn bare_domain_goes_https() {
        assert_eq!(go("example.com"), "https://example.com/");
    }
    #[test]
    fn localhost_port_goes_http() {
        assert_eq!(go("localhost:3000"), "http://localhost:3000/");
    }
    #[test]
    fn ip_goes_http() {
        assert_eq!(go("192.168.1.1"), "http://192.168.1.1/");
    }
    #[test]
    fn words_search() {
        assert_eq!(search("foo bar"), "https://www.google.com/search?q=foo+bar");
    }
    #[test]
    fn about_blank_allowed() {
        assert_eq!(go("about:blank"), "about:blank");
    }
    #[test]
    fn path_and_query_kept() {
        assert_eq!(go("example.com/a?q=1"), "https://example.com/a?q=1");
    }
    #[test]
    fn javascript_refused() {
        assert!(matches!(
            interpret("javascript:alert(1)", T),
            Navigation::Refused(RefusalReason::JavascriptScheme)
        ));
    }
    #[test]
    fn javascript_mixed_case_refused() {
        assert!(matches!(
            interpret(" JaVaScRiPt:alert(1)", T),
            Navigation::Refused(RefusalReason::JavascriptScheme)
        ));
    }
    #[test]
    fn blank_refused() {
        assert!(matches!(
            interpret("   ", T),
            Navigation::Refused(RefusalReason::Empty)
        ));
    }
    #[test]
    fn data_url_is_searched_not_loaded() {
        assert!(matches!(
            interpret("data:text/html,<script>alert(1)</script>", T),
            Navigation::Search(_)
        ));
    }
    #[test]
    fn single_word_searches() {
        assert!(matches!(interpret("foo", T), Navigation::Search(_)));
    }
    #[test]
    fn userinfo_is_stripped_from_display() {
        let d = display(&u("https://google.com@evil.com/"));
        assert_eq!(d.host, "evil.com");
        assert_eq!(d.warning, Some(DisplayWarning::UserinfoStripped));
    }
    #[test]
    fn mixed_script_shows_punycode() {
        let d = display(&u("https://аpple.com/"));
        assert!(d.host.starts_with("xn--"));
        assert_eq!(d.warning, Some(DisplayWarning::MixedScriptHost));
    }
    #[test]
    fn long_path_never_hides_host() {
        let d = display(&u(&format!("https://ok.com/{}", "a".repeat(2000))));
        assert_eq!(d.host, "ok.com");
        assert!(d.rest.len() <= 120);
    }
    #[test]
    fn registrable_is_etld_plus_one() {
        assert_eq!(
            display(&u("https://docs.google.com/x")).registrable,
            "google.com"
        );
    }
    #[test]
    fn port_is_not_hidden() {
        let d = display(&u("https://example.com:8443/x"));
        assert_eq!(d.host, "example.com");
        assert_eq!(d.rest, ":8443/x");
    }

    #[test]
    fn single_script_idn_shown_unicode() {
        assert_eq!(display(&u("https://bücher.de/")).host, "bücher.de");
    }

    #[test]
    fn typed_files_open_and_never_search() {
        assert_eq!(go("file:///tmp/a.html"), "file:///tmp/a.html");
        assert_eq!(go("/tmp/nope-onyx.html"), "file:///tmp/nope-onyx.html");
        let dir = std::env::temp_dir().join("onyx url input test");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a b.html");
        std::fs::write(&f, "x").unwrap();
        let typed = f.to_str().unwrap();
        assert_eq!(go(typed), Url::from_file_path(&f).unwrap().to_string());
        assert_eq!(
            go("/tmp/nothing at all.html"),
            "file:///tmp/nothing%20at%20all.html"
        );
        if let Some(home) = std::env::var_os("HOME") {
            let name = ".onyx-url-input-test";
            let p = std::path::Path::new(&home).join(name);
            std::fs::write(&p, "x").unwrap();
            let r = go(&format!("~/{name}"));
            std::fs::remove_file(&p).unwrap();
            assert!(r.starts_with("file:///") && r.ends_with(name), "{r}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn view_source_ports_local_hosts_and_spaces() {
        assert_eq!(
            go("view-source:https://a.com/x"),
            "view-source:https://a.com/x"
        );
        assert_eq!(
            go("view-source:example.com"),
            "view-source:https://example.com/"
        );
        assert!(search("view-source:file:///etc/passwd").contains("google"));
        assert_eq!(go("my-nas:5000"), "http://my-nas:5000/");
        assert_eq!(go("foo.local:8000/x"), "http://foo.local:8000/x");
        assert_eq!(go("printer.local"), "http://printer.local/");
        assert_eq!(go("example.com"), "https://example.com/");
        assert_eq!(go("https://a.com/x y"), "https://a.com/x%20y");
        assert!(search("intranet").contains("google"));
        assert!(search("https://example.com is down").contains("google"));
    }
}
