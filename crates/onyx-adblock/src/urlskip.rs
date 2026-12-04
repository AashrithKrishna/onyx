//! uBlock Origin's `urlskip=`: a navigation to a known redirector goes straight to the URL it
//! carries. Ports `urlskip_ffi.rs` and `URLSkipper.swift`. adblock-rust does not parse the
//! option, so each rule is split here: the filter without it goes into a small debug engine,
//! which reports the line that matched, and that line's steps extract the destination.
//! Steps follow uBO's `urlskip.js`.

use crate::oauth::is_oauth_flow;
use adblock::lists::ParseOptions;
use adblock::request::Request;
use adblock::{Engine, FilterSet};
use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use percent_encoding::percent_decode_str;
use regex::Regex;
use std::sync::{LazyLock, OnceLock};
use url::Url;

enum Step {
    /// `?name`: the value of query parameter `name`.
    Param(String),
    /// `/regex/`: the first capture group.
    Capture(Regex),
    /// `+https`: the current string with `https://` in front.
    Https,
    /// `-uricomponent`
    UriComponent,
    /// `-base64`, `-safebase64`
    Base64 { url_safe: bool },
    /// `-blocked`: in uBO, lets a strict-blocked page be skipped. Changes nothing here.
    Blocked,
}

struct Rule {
    steps: Vec<Step>,
    /// `to=` domains, `~` ones negated. adblock-rust 0.13 parses the option but never checks
    /// it, and a rule carrying it never matches, so it is taken out and checked here.
    to: Vec<(bool, String)>,
}

impl Rule {
    fn allows(&self, url: &Url) -> bool {
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return false;
        };
        let covers = |d: &String| {
            host == *d
                || host
                    .strip_suffix(d.as_str())
                    .is_some_and(|r| r.ends_with('.'))
        };
        let mut wanted = self
            .to
            .iter()
            .filter(|(neg, _)| !neg)
            .map(|(_, d)| d)
            .peekable();
        (wanted.peek().is_none() || wanted.any(covers))
            && !self.to.iter().any(|(neg, d)| *neg && covers(d))
    }
}

pub struct UrlSkipper {
    engine: Engine,
    /// By line of the engine's one list.
    rules: Vec<Rule>,
}

impl UrlSkipper {
    /// Reads the `urlskip=` rules out of filter list text; other lines are ignored.
    pub fn new(text: &str) -> Self {
        let (lines, rules): (Vec<String>, Vec<Rule>) = text
            .lines()
            .filter(|l| l.contains("urlskip="))
            .filter_map(split_rule)
            .unzip();
        let mut set = FilterSet::new(true);
        set.add_filter_list(lines.join("\n"), ParseOptions::default());
        UrlSkipper {
            engine: Engine::new_with_filter_set_no_optimize(set),
            rules,
        }
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// Where a navigation to `url` from a page at `source` (the URL itself when `None`)
    /// should go instead. OAuth URLs are never skipped.
    pub fn target(&self, url: &Url, source: Option<&Url>) -> Option<Url> {
        if !is_web(url) || is_oauth_flow(url) {
            return None;
        }
        let source = source.filter(|s| is_web(s)).unwrap_or(url);
        let request = Request::new(url.as_str(), source.as_str(), "document", "GET").ok()?;
        let line = self
            .engine
            .check_network_request(&request)
            .filter?
            .source_location?
            .line_number;
        let rule = self.rules.get(line as usize).filter(|r| r.allows(url))?;
        apply(&rule.steps, url.as_str())
            .and_then(|t| Url::parse(&t).ok())
            .filter(|t| t != url)
    }
}

fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// `url`'s destination by the `urlskip=` rules in the bundled lists (built once).
pub fn skip_redirect(url: &Url) -> Option<Url> {
    static BUNDLED: OnceLock<UrlSkipper> = OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            let text: Vec<String> = crate::bundled_lists().into_iter().map(|l| l.text).collect();
            UrlSkipper::new(&text.join("\n"))
        })
        .target(url, None)
}

/// `pattern$options,urlskip=steps,options` as the filter without `urlskip=`, typed as a
/// document, plus its steps. `None` when it is not a urlskip rule or a step is unknown.
fn split_rule(line: &str) -> Option<(String, Rule)> {
    let line = line.trim();
    if line.starts_with('!') || line.starts_with("@@") {
        return None;
    }
    let at = line.find("urlskip=")?;
    let dollar = line[..at].rfind('$')?;
    let mut options: Vec<&str> = line[dollar + 1..at]
        .split(',')
        .filter(|o| !o.is_empty())
        .collect();
    let mut steps = Vec::new();
    for token in line[at + "urlskip=".len()..]
        .split(' ')
        .filter(|t| !t.is_empty())
    {
        // A regex step ends at its last slash, so a comma inside {0,2} stays in the regex.
        let regex_end = if token.starts_with('/') {
            token.rfind('/').filter(|&i| i > 0).map(|i| i + 1)
        } else {
            None
        };
        let from = regex_end.unwrap_or(0);
        let (step, rest) = match token[from..].find(',') {
            Some(i) => (&token[..from + i], Some(&token[from + i + 1..])),
            None => (token, None),
        };
        steps.push(parse_step(step)?);
        if let Some(rest) = rest {
            options.extend(rest.split(',').filter(|o| !o.is_empty()));
            break;
        }
    }
    if steps.is_empty() {
        return None;
    }
    let mut to = Vec::new();
    options.retain(|o| match o.strip_prefix("to=") {
        Some(domains) => {
            to.extend(domains.split('|').map(|d| match d.strip_prefix('~') {
                Some(d) => (true, d.to_ascii_lowercase()),
                None => (false, d.to_ascii_lowercase()),
            }));
            false
        }
        None => true,
    });
    if !options.iter().any(|o| *o == "doc" || *o == "document") {
        options.push("doc");
    }
    Some((
        format!("{}${}", &line[..dollar], options.join(",")),
        Rule { steps, to },
    ))
}

fn parse_step(step: &str) -> Option<Step> {
    Some(match step {
        "+https" => Step::Https,
        "-uricomponent" => Step::UriComponent,
        "-base64" => Step::Base64 { url_safe: false },
        "-safebase64" => Step::Base64 { url_safe: true },
        "-blocked" => Step::Blocked,
        _ if step.len() > 1 && step.starts_with('?') => Step::Param(step[1..].to_string()),
        _ if step.len() > 2 && step.starts_with('/') && step.ends_with('/') => {
            Step::Capture(Regex::new(&step[1..step.len() - 1]).ok()?)
        }
        _ => return None,
    })
}

static SCHEME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w-]+://").expect("static regex"));

fn apply(steps: &[Step], url: &str) -> Option<String> {
    // atob() is forgiving about padding; so is this.
    let forgiving =
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
    let mut current = url.to_string();
    for step in steps {
        current = match step {
            Step::Param(name) => Url::parse(&current)
                .ok()?
                .query_pairs()
                .find(|(k, _)| k == name)?
                .1
                .replace(' ', "%20"),
            Step::Capture(re) => re.captures(&current)?.get(1)?.as_str().to_string(),
            Step::Https => {
                let rest = current
                    .strip_prefix("https://")
                    .or_else(|| current.strip_prefix("http://"))
                    .unwrap_or(current.as_str());
                if SCHEME.is_match(rest) {
                    return None;
                }
                format!("https://{rest}")
            }
            Step::UriComponent => percent_decode_str(&current)
                .decode_utf8()
                .ok()?
                .into_owned(),
            Step::Base64 { url_safe } => {
                let alphabet = if *url_safe {
                    &alphabet::URL_SAFE
                } else {
                    &alphabet::STANDARD
                };
                let bytes = GeneralPurpose::new(alphabet, forgiving)
                    .decode(current.trim())
                    .ok()?;
                String::from_utf8(bytes).ok()?
            }
            Step::Blocked => current,
        };
    }
    let target = Url::parse(&current).ok()?;
    matches!(target.scheme(), "http" | "https").then_some(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skip(rules: &str, url: &str) -> Option<String> {
        UrlSkipper::new(rules)
            .target(&Url::parse(url).unwrap(), None)
            .map(String::from)
    }

    #[test]
    fn param_step() {
        let rules = "||go.redirectingat.com/*^url=http$doc,urlskip=?url\n";
        assert_eq!(
            skip(
                rules,
                "https://go.redirectingat.com/?id=1&url=https%3A%2F%2Fshop.example%2Fa%3Fb%3D1"
            )
            .as_deref(),
            Some("https://shop.example/a?b=1")
        );
        assert_eq!(skip(rules, "https://go.redirectingat.com/?id=1"), None);
        assert_eq!(
            skip(rules, "https://example.com/?url=https%3A%2F%2Fshop.example"),
            None
        );
    }

    #[test]
    fn regex_step_keeps_its_commas_and_options_after_it() {
        let rules = "||click.pstmrk.it^$doc,urlskip=/\\.pstmrk\\.it\\/[23][mst]{0,2}\\/([^\\/?#]+)/ -uricomponent +https\n";
        assert_eq!(
            skip(
                rules,
                "https://click.pstmrk.it/3s/shop.example%2Fitem/abc/def"
            )
            .as_deref(),
            Some("https://shop.example/item")
        );
        let (rule, parsed) =
            split_rule("||a.test/$urlskip=/x(y)/,doc,to=a.test|~b.a.test,1p").unwrap();
        assert_eq!(rule, "||a.test/$doc,1p");
        assert_eq!(parsed.steps.len(), 1);
        assert!(parsed.allows(&Url::parse("https://c.a.test/").unwrap()));
        assert!(!parsed.allows(&Url::parse("https://b.a.test/").unwrap()));
    }

    #[test]
    fn base64_steps() {
        let rules = "||mail.test/click/$doc,urlskip=/\\/click\\/(aHR0c[^\\/]+)/ -base64\n\
                     ||bing.com/ck/a*u=a1$doc,urlskip=?u /^a1(.*)$/ -safebase64\n";
        assert_eq!(
            skip(
                rules,
                "https://mail.test/click/aHR0cHM6Ly9zaG9wLmV4YW1wbGUv"
            )
            .as_deref(),
            Some("https://shop.example/")
        );
        assert_eq!(
            skip(
                rules,
                "https://www.bing.com/ck/a?!&&p=1&u=a1aHR0cHM6Ly9zaG9wLmV4YW1wbGUv"
            )
            .as_deref(),
            Some("https://shop.example/")
        );
    }

    #[test]
    fn refuses_other_schemes_and_unknown_steps() {
        assert_eq!(
            skip(
                "||r.test^$doc,urlskip=?u\n",
                "https://r.test/?u=javascript%3Aalert(1)"
            ),
            None
        );
        assert_eq!(
            skip(
                "||r.test^$doc,urlskip=?u &2\n",
                "https://r.test/?u=https%3A%2F%2Fa.test"
            ),
            None
        );
    }

    #[test]
    fn bundled_meta_redirectors() {
        for (from, to) in [
            (
                "https://l.facebook.com/l.php?u=https%3A%2F%2Fshop.example%2Fa%3Ffbclid%3D1&h=AT1",
                "https://shop.example/a?fbclid=1",
            ),
            (
                "https://lm.facebook.com/l.php?u=https%3A%2F%2Fshop.example%2Fa&h=AT1",
                "https://shop.example/a",
            ),
            (
                "https://l.instagram.com/?u=https%3A%2F%2Fshop.example%2Fa&e=AT2",
                "https://shop.example/a",
            ),
            (
                "https://l.messenger.com/l.php?u=https%3A%2F%2Fshop.example%2Fa&h=AT3",
                "https://shop.example/a",
            ),
        ] {
            assert_eq!(
                skip_redirect(&Url::parse(from).unwrap()).map(String::from),
                Some(to.to_string()),
                "{from}"
            );
        }
        // A share dialog carries a URL but is not a redirect.
        let share = "https://www.facebook.com/sharer/sharer.php?u=https%3A%2F%2Fshop.example";
        assert_eq!(skip_redirect(&Url::parse(share).unwrap()), None);
    }

    #[test]
    fn oauth_urls_are_never_skipped() {
        let rules = "||login.microsoftonline.com^$doc,urlskip=?u\n";
        assert_eq!(
            skip(
                rules,
                "https://login.microsoftonline.com/x?u=https%3A%2F%2Fshop.example"
            ),
            None
        );
    }

    #[test]
    fn a_target_equal_to_the_url_is_no_skip() {
        assert_eq!(
            skip(
                "||r.test^$doc,urlskip=/^(https:\\/\\/[^\\/]+)/\n",
                "https://r.test/"
            ),
            None
        );
    }
}
