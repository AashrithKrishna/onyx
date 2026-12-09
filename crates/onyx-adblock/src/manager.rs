//! Filter list updates and the compile cache. Ports Nook's `FilterListManager.swift` and the
//! cache half of `ContentRuleListCompiler.swift`, with the HTTP client injected.
//!
//! Layout under the manager's directory:
//!   `lists/<file>`, `lists/<file>.etag`, `lists/<file>.last-modified`, `lists/<file>.checked`
//!   `cache/<sha>.rules.d/` (`meta.json`, a `CompiledFiles`, and one `<n>.json` per chunk),
//!   `cache/<sha>.cosmetic` (a `CosmeticEngine`)

use crate::{
    BUNDLED, BUNDLED_REMOVALS, ChunkStats, CosmeticEngine, Error, FilterList, apply_removals,
    preprocess, removal_lines, rules_sha, write_rule_chunks,
};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// An HTTP response, reduced to what list updates need.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// A conditional GET. Implemented by `UreqFetcher` in the app and by canned responses in tests.
pub trait Fetch {
    fn fetch(
        &self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<Response, Error>;
}

/// Largest body read from the network; the per-list size range is checked after.
const MAX_BODY: u64 = 32 * 1024 * 1024;

/// The real fetcher: blocking ureq with a 30 s overall timeout. Run it off the main thread.
pub struct UreqFetcher {
    agent: ureq::Agent,
}

impl Default for UreqFetcher {
    fn default() -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .build();
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .tls_config(tls)
            .build()
            .into();
        UreqFetcher { agent }
    }
}

impl Fetch for UreqFetcher {
    fn fetch(
        &self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<Response, Error> {
        let mut req = self.agent.get(url);
        if let Some(etag) = etag {
            req = req.header("If-None-Match", etag);
        }
        if let Some(lm) = last_modified {
            req = req.header("If-Modified-Since", lm);
        }
        let mut resp = req.call().map_err(|e| Error::Fetch(e.to_string()))?;
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let (etag, last_modified) = (header("etag"), header("last-modified"));
        let status = resp.status().as_u16();
        let body = if status == 200 {
            resp.body_mut()
                .with_config()
                .limit(MAX_BODY)
                .read_to_vec()
                .map_err(|e| Error::Fetch(e.to_string()))?
        } else {
            Vec::new()
        };
        Ok(Response {
            status,
            body,
            etag,
            last_modified,
        })
    }
}

/// Where a list comes from. `size` is the accepted byte range, to catch gross tampering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListSource {
    pub name: String,
    pub url: String,
    pub filename: String,
    pub size: (usize, usize),
    pub trusted: bool,
}

impl ListSource {
    fn new(name: &str, url: &str, filename: &str, size: (usize, usize)) -> Self {
        ListSource {
            name: name.into(),
            url: url.into(),
            filename: filename.into(),
            size,
            trusted: false,
        }
    }
}

/// The remote lists Onyx ships bundled copies of. (Nook's other defaults are not bundled.)
pub fn default_sources() -> Vec<ListSource> {
    vec![
        ListSource::new(
            "EasyList",
            "https://easylist.to/easylist/easylist.txt",
            "easylist.txt",
            (100_000, 10_000_000),
        ),
        ListSource::new(
            "EasyPrivacy",
            "https://easylist.to/easylist/easyprivacy.txt",
            "easyprivacy.txt",
            (50_000, 5_000_000),
        ),
        ListSource::new(
            "AdGuard URL Tracking Protection",
            "https://filters.adtidy.org/extension/ublock/filters/17.txt",
            "adguard-url-tracking.txt",
            (20_000, 5_000_000),
        ),
        // Extra lists with no bundled copy; they are off until the user switches them on.
        ListSource::new(
            "Fanboy Annoyances",
            "https://easylist.to/easylist/fanboy-annoyance.txt",
            "fanboy-annoyance.txt",
            (200_000, 10_000_000),
        ),
        ListSource::new(
            "Fanboy Cookie Monster",
            "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt",
            "fanboy-cookiemonster.txt",
            (50_000, 5_000_000),
        ),
        ListSource::new(
            "Fanboy Social",
            "https://easylist.to/easylist/fanboy-social.txt",
            "fanboy-social.txt",
            (20_000, 3_000_000),
        ),
    ]
}

/// Lines taken out of every list at load. Fetched from Onyx's repo so one bad upstream rule
/// can be dropped without an app update; the bundled copy stands in until then.
pub fn removals_source() -> ListSource {
    ListSource::new(
        "Removals",
        "https://raw.githubusercontent.com/AashrithKrishna/onyx/main/crates/onyx-adblock/resources/nook-filter-removals.list",
        "nook-filter-removals.list",
        (0, 100_000),
    )
}

/// Update interval from a list's `! Expires: N days|hours` header (uBO semantics), in
/// seconds. Defaults to 24 h; clamped to 1 h..7 d.
pub fn update_interval(header: &str) -> u64 {
    const FALLBACK: u64 = 24 * 3600;
    for line in header.lines().take(40) {
        if !line.starts_with('!') {
            if line.starts_with('[') {
                continue;
            }
            break;
        }
        let lower = line.to_ascii_lowercase();
        let Some((_, rest)) = lower.split_once("expires:") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let (Some(n), Some(unit)) = (
            parts.next().and_then(|n| n.parse::<f64>().ok()),
            parts.next(),
        ) else {
            return FALLBACK;
        };
        let secs = if unit.starts_with("hour") {
            n * 3600.0
        } else if unit.starts_with("day") {
            n * 86400.0
        } else {
            return FALLBACK;
        };
        return (secs as u64).clamp(3600, 7 * 86400);
    }
    FALLBACK
}

/// The extra lists: off until the person switches them on.
pub const OFF_BY_DEFAULT: [&str; 3] = [
    "Fanboy Annoyances",
    "Fanboy Cookie Monster",
    "Fanboy Social",
];

/// The file in the manager's directory that names the lists the person switched off.
pub const DISABLED_FILE: &str = "disabled-lists.json";

/// Lists that are always on: the site fixes that keep pages working.
pub fn can_disable(name: &str) -> bool {
    default_sources().iter().any(|s| s.name == name)
}

/// Saves which lists are off (names from `default_sources`; others are ignored).
pub fn set_disabled(dir: &Path, names: &[String]) -> Result<(), Error> {
    let keep: Vec<&String> = names.iter().filter(|n| can_disable(n)).collect();
    fs::create_dir_all(dir)?;
    write_atomic(&dir.join(DISABLED_FILE), &serde_json::to_vec(&keep)?)
}

/// One list as the Settings window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListStatus {
    pub name: String,
    pub enabled: bool,
    /// Unix seconds of the last successful check; `None` when only the bundled copy has ever
    /// been used.
    pub checked: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateReport {
    /// Names of lists whose file changed.
    pub changed: Vec<String>,
    /// Names of lists that could not be fetched or failed validation; their old copy stays.
    pub failed: Vec<String>,
}

pub struct FilterListManager {
    dir: PathBuf,
    sources: Vec<ListSource>,
}

impl FilterListManager {
    /// `dir` is the app's `ContentBlocker` directory; `sources` usually `default_sources()`.
    pub fn new(dir: impl Into<PathBuf>, sources: Vec<ListSource>) -> Self {
        FilterListManager {
            dir: dir.into(),
            sources,
        }
    }

    fn lists_dir(&self) -> PathBuf {
        self.dir.join("lists")
    }

    fn cache_dir(&self) -> PathBuf {
        self.dir.join("cache")
    }

    fn file(&self, source: &ListSource, suffix: &str) -> PathBuf {
        self.lists_dir()
            .join(format!("{}{suffix}", source.filename))
    }

    /// The lists switched off, by name. Before the person has chosen anything, the extra lists
    /// are off (the choice is saved with `set_disabled`).
    fn disabled(&self) -> Vec<String> {
        match fs::read(self.dir.join(DISABLED_FILE)) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
            Err(_) => OFF_BY_DEFAULT.iter().map(|n| (*n).to_owned()).collect(),
        }
    }

    /// Each list, whether it is on, and when it was last checked.
    pub fn status(&self) -> Vec<ListStatus> {
        let off = self.disabled();
        self.sources
            .iter()
            .map(|s| ListStatus {
                name: s.name.clone(),
                enabled: !off.contains(&s.name),
                checked: read_trimmed(&self.file(s, ".checked")).and_then(|t| t.parse().ok()),
            })
            .collect()
    }

    /// Fetches every list (and the removals file) that is due, or all of them with `force`.
    /// `now` is Unix seconds. A failed or invalid download keeps the previous copy.
    pub fn update(&self, fetch: &dyn Fetch, now: u64, force: bool) -> Result<UpdateReport, Error> {
        fs::create_dir_all(self.lists_dir())?;
        let mut report = UpdateReport::default();
        let removals = removals_source();
        let off = self.disabled();
        for source in self.sources.iter().chain([&removals]) {
            if off.contains(&source.name) || (!force && !self.is_due(source, now)) {
                continue;
            }
            match self.update_one(fetch, source, now) {
                Ok(true) => report.changed.push(source.name.clone()),
                Ok(false) => {}
                Err(_) => report.failed.push(source.name.clone()),
            }
        }
        Ok(report)
    }

    fn update_one(&self, fetch: &dyn Fetch, source: &ListSource, now: u64) -> Result<bool, Error> {
        let path = self.file(source, "");
        // Validators describe the saved body; without a readable body, fetch unconditionally.
        let has_file = fs::read_to_string(&path).is_ok();
        let etag = has_file
            .then(|| read_trimmed(&self.file(source, ".etag")))
            .flatten();
        let last_modified = has_file
            .then(|| read_trimmed(&self.file(source, ".last-modified")))
            .flatten();
        let resp = fetch.fetch(&source.url, etag.as_deref(), last_modified.as_deref())?;
        match resp.status {
            304 => {
                self.mark_checked(source, now)?;
                return Ok(false);
            }
            200 => {}
            status => {
                // The removals file may not exist upstream yet; do not ask again every launch.
                // Other failures (5xx) may be brief, so they are retried next time.
                if status == 404 && source.filename == removals_source().filename {
                    self.mark_checked(source, now)?;
                }
                return Err(Error::Fetch(format!("HTTP {status}")));
            }
        }
        let text =
            String::from_utf8(resp.body).map_err(|_| Error::Fetch("body is not UTF-8".into()))?;
        validate(&text, source)?;
        // Old validators go first, so a failure below never pairs them with the new body.
        for suffix in [".etag", ".last-modified"] {
            let _ = fs::remove_file(self.file(source, suffix));
        }
        write_atomic(&path, text.as_bytes())?;
        // The body is published: the list changed even if a sidecar write fails (best effort;
        // a missing validator only costs one unconditional fetch).
        for (suffix, value) in [
            (".etag", &resp.etag),
            (".last-modified", &resp.last_modified),
        ] {
            if let Some(v) = value {
                let _ = write_atomic(&self.file(source, suffix), v.as_bytes());
            }
        }
        let _ = self.mark_checked(source, now);
        Ok(true)
    }

    fn mark_checked(&self, source: &ListSource, now: u64) -> Result<(), Error> {
        write_atomic(&self.file(source, ".checked"), now.to_string().as_bytes())
    }

    fn is_due(&self, source: &ListSource, now: u64) -> bool {
        let Some(text) = self.current_text(source) else {
            return true;
        };
        let checked =
            read_trimmed(&self.file(source, ".checked")).and_then(|s| s.parse::<u64>().ok());
        let header: String = text.chars().take(4096).collect();
        checked.is_none_or(|t| now.saturating_sub(t) >= update_interval(&header))
    }

    /// The downloaded copy, else the bundled one.
    fn current_text(&self, source: &ListSource) -> Option<String> {
        if let Ok(text) = fs::read_to_string(self.file(source, "")) {
            return Some(text);
        }
        if source.filename == removals_source().filename {
            return Some(BUNDLED_REMOVALS.to_owned());
        }
        BUNDLED
            .iter()
            .find(|(_, file, _, _)| *file == source.filename)
            .map(|(_, _, text, _)| (*text).to_owned())
    }

    /// Every list to block with: each source's downloaded or bundled copy, plus the
    /// bundled-only lists, preprocessed and with the removals applied.
    pub fn load(&self) -> Vec<FilterList> {
        let removals = removal_lines(&self.current_text(&removals_source()).unwrap_or_default());
        let off = self.disabled();
        let mut lists: Vec<FilterList> = self
            .sources
            .iter()
            .filter(|s| !off.contains(&s.name))
            .filter_map(|s| {
                self.current_text(s).map(|text| FilterList {
                    name: s.name.clone(),
                    text: apply_removals(&preprocess(&text), &removals),
                    trusted: s.trusted,
                })
            })
            .collect();
        for (name, file, text, trusted) in BUNDLED {
            if !self.sources.iter().any(|s| s.filename == file) && !off.contains(&name.to_string())
            {
                lists.push(FilterList {
                    name: name.into(),
                    text: apply_removals(&preprocess(text), &removals),
                    trusted,
                });
            }
        }
        lists
    }

    /// The compiled rule lists as files, from `cache/<sha>.rules.d/` when complete, else
    /// compiled and written there one chunk at a time (nothing holds a chunk's JSON as one
    /// string). Older cache entries are removed.
    pub fn compiled_files(
        &self,
        lists: &[FilterList],
        allowlist: &[String],
    ) -> Result<CompiledFiles, Error> {
        let sha = rules_sha(lists, allowlist);
        let dir = self.cache_dir().join(format!("{sha}.rules.d"));
        if let Some(c) = read_compiled_files(&dir, &sha) {
            return Ok(c);
        }
        fs::create_dir_all(self.cache_dir())?;
        let tmp = self
            .cache_dir()
            .join(format!(".{sha}.rules.d.{}.tmp", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir(&tmp)?;
        let written = (|| {
            let stats = write_rule_chunks(lists, allowlist, |n, rules| {
                let mut w =
                    std::io::BufWriter::new(fs::File::create(tmp.join(format!("{n}.json")))?);
                serde_json::to_writer(&mut w, rules)?;
                w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
                Ok(())
            })?;
            fs::write(tmp.join("meta.json"), serde_json::to_vec(&stats)?)?;
            Ok::<_, Error>(())
        })();
        if let Err(e) = written {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
        let _ = fs::remove_dir_all(&dir);
        fs::rename(&tmp, &dir)?;
        self.prune(".rules.d", &dir);
        self.prune(".rules.json", &dir);
        read_compiled_files(&dir, &sha).ok_or(Error::BadCache)
    }

    /// The cosmetic engine, from `cache/<sha>.cosmetic` when present and valid, else built
    /// and cached. Scriptlet resources are not cached; call `use_resources` after.
    pub fn cosmetic(&self, lists: &[FilterList]) -> Result<CosmeticEngine, Error> {
        let sha = rules_sha(lists, &[]);
        let path = self.cache_dir().join(format!("{sha}.cosmetic"));
        if let Some(engine) = fs::read(&path)
            .ok()
            .and_then(|b| CosmeticEngine::deserialize(&b).ok())
        {
            return Ok(engine);
        }
        let engine = CosmeticEngine::from_lists(lists);
        fs::create_dir_all(self.cache_dir())?;
        write_atomic(&path, &engine.serialize())?;
        self.prune(".cosmetic", &path);
        Ok(engine)
    }

    /// Removes cache files with `suffix` other than `keep`. Best effort.
    fn prune(&self, suffix: &str, keep: &Path) {
        let Ok(entries) = fs::read_dir(self.cache_dir()) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p != keep && p.to_string_lossy().ends_with(suffix) {
                let _ = fs::remove_file(&p).or_else(|_| fs::remove_dir_all(&p));
            }
        }
    }
}

/// The chunk files of a compile: where `FilterListManager::compiled_files` put them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledFiles {
    pub stats: ChunkStats,
    /// `stats.chunk_count` paths, in chunk order.
    pub chunks: Vec<PathBuf>,
}

/// `dir`'s compile when its meta matches `sha` and every chunk file is there.
fn read_compiled_files(dir: &Path, sha: &str) -> Option<CompiledFiles> {
    let stats: ChunkStats = serde_json::from_slice(&fs::read(dir.join("meta.json")).ok()?).ok()?;
    let chunks: Vec<PathBuf> = (0..stats.chunk_count)
        .map(|n| dir.join(format!("{n}.json")))
        .collect();
    (stats.sha == sha && chunks.iter().all(|c| c.is_file()))
        .then_some(CompiledFiles { stats, chunks })
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Write a temp file, fsync, rename over `path`.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // A temp name unique to this write, so concurrent writers never share one.
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Lines that should not appear outside scriptlet rules in a filter list.
const SUSPICIOUS: [&str; 11] = [
    "eval(",
    "Function(",
    "new Function",
    "document.cookie",
    "localStorage.",
    "sessionStorage.",
    "XMLHttpRequest",
    "fetch(",
    ".send(",
    "window.location =",
    "window.location.href =",
];

fn validate(text: &str, source: &ListSource) -> Result<(), Error> {
    let bad = |why: &str| Err(Error::Fetch(format!("{}: {why}", source.name)));
    let (min, max) = source.size;
    if text.len() < min || text.len() > max {
        return bad("size out of range");
    }
    if text.is_empty() {
        return bad("empty");
    }
    // A few lines by design, and it can only remove rules.
    if source.filename == removals_source().filename {
        return if text.starts_with('!') {
            Ok(())
        } else {
            bad("not a removals file")
        };
    }
    if text.lines().count() <= 10 {
        return bad("too few lines");
    }
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    if !["[Adblock", "!", "#"].iter().any(|h| first.starts_with(h)) {
        return bad("not a filter list");
    }
    let suspicious: usize = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('!') && !l.starts_with('#') && !l.contains("#+js("))
        .map(|l| SUSPICIOUS.iter().filter(|p| l.contains(*p)).count())
        .sum();
    if suspicious > 50 {
        return bad("suspicious content");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// One request: URL, If-None-Match, If-Modified-Since.
    type Seen = (String, Option<String>, Option<String>);

    /// Canned responses by URL; records each request's validators.
    #[derive(Default)]
    struct Canned {
        responses: HashMap<String, Response>,
        seen: RefCell<Vec<Seen>>,
    }

    impl Fetch for Canned {
        fn fetch(
            &self,
            url: &str,
            etag: Option<&str>,
            lm: Option<&str>,
        ) -> Result<Response, Error> {
            self.seen
                .borrow_mut()
                .push((url.into(), etag.map(Into::into), lm.map(Into::into)));
            self.responses
                .get(url)
                .cloned()
                .ok_or_else(|| Error::Fetch("offline".into()))
        }
    }

    fn list_body(rule: &str) -> Vec<u8> {
        let mut s = String::from("! Title: Test\n! Expires: 2 days\n");
        for i in 0..20 {
            s.push_str(&format!("||{rule}{i}.test^\n"));
        }
        s.into_bytes()
    }

    fn source() -> ListSource {
        ListSource::new("Test", "https://lists.test/a.txt", "a.txt", (10, 100_000))
    }

    fn ok(body: Vec<u8>) -> Response {
        Response {
            status: 200,
            body,
            etag: Some("\"v1\"".into()),
            last_modified: Some("Wed, 02 Dec 2026 10:00:00 GMT".into()),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onyx-adblock-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn manager(name: &str) -> FilterListManager {
        FilterListManager::new(temp_dir(name), vec![source()])
    }

    fn canned(body: Response) -> Canned {
        let mut c = Canned::default();
        c.responses.insert(source().url, body);
        c
    }

    #[test]
    fn first_update_writes_list_and_validators() {
        let m = manager("first");
        let report = m
            .update(&canned(ok(list_body("ads"))), 1000, false)
            .unwrap();
        assert_eq!(report.changed, ["Test"]);
        assert_eq!(report.failed, ["Removals"]); // offline in the canned fetcher
        assert!(
            fs::read_to_string(m.file(&source(), ""))
                .unwrap()
                .contains("||ads0.test^")
        );
        assert_eq!(read_trimmed(&m.file(&source(), ".etag")).unwrap(), "\"v1\"");
        assert_eq!(
            read_trimmed(&m.file(&source(), ".checked")).unwrap(),
            "1000"
        );
    }

    #[test]
    fn sends_etag_and_last_modified() {
        let m = manager("validators");
        let c = canned(ok(list_body("ads")));
        m.update(&c, 1000, false).unwrap();
        m.update(&c, 1000, true).unwrap();
        let seen = c.seen.borrow();
        let ours: Vec<_> = seen.iter().filter(|s| s.0 == source().url).collect();
        assert_eq!(ours[0].1, None);
        assert_eq!(ours[1].1.as_deref(), Some("\"v1\""));
        assert_eq!(ours[1].2.as_deref(), Some("Wed, 02 Dec 2026 10:00:00 GMT"));
    }

    #[test]
    fn not_modified_keeps_file_and_marks_checked() {
        let m = manager("304");
        m.update(&canned(ok(list_body("ads"))), 1000, false)
            .unwrap();
        let not_modified = canned(Response {
            status: 304,
            ..Response::default()
        });
        let report = m.update(&not_modified, 2000, true).unwrap();
        assert!(report.changed.is_empty());
        assert!(
            fs::read_to_string(m.file(&source(), ""))
                .unwrap()
                .contains("||ads0.test^")
        );
        assert_eq!(
            read_trimmed(&m.file(&source(), ".checked")).unwrap(),
            "2000"
        );
    }

    #[test]
    fn not_due_is_not_fetched_until_expiry() {
        let m = manager("due");
        let c = canned(ok(list_body("ads")));
        m.update(&c, 1000, false).unwrap();
        let before = c.seen.borrow().len();
        m.update(&c, 1000 + 3600, false).unwrap();
        let ours = |c: &Canned| {
            c.seen
                .borrow()
                .iter()
                .filter(|s| s.0 == source().url)
                .count()
        };
        assert_eq!(ours(&c), 1, "fetched before the 2-day expiry");
        m.update(&c, 1000 + 2 * 86400, false).unwrap();
        assert_eq!(ours(&c), 2);
        assert!(c.seen.borrow().len() > before);
    }

    #[test]
    fn force_fetches_everything() {
        let m = manager("force");
        let c = canned(ok(list_body("ads")));
        m.update(&c, 1000, false).unwrap();
        m.update(&c, 1001, true).unwrap();
        assert_eq!(
            c.seen
                .borrow()
                .iter()
                .filter(|s| s.0 == source().url)
                .count(),
            2
        );
    }

    #[test]
    fn rejects_bad_bodies_and_keeps_previous_file() {
        let m = manager("reject");
        m.update(&canned(ok(list_body("good"))), 1000, false)
            .unwrap();
        let mut huge = list_body("x");
        huge.resize(200_000, b'a');
        let mut suspicious = String::from("! Title: x\n");
        for _ in 0..60 {
            suspicious.push_str("document.cookie\n");
        }
        for body in [
            vec![0xff, 0xfe, 0x00],
            b"! tiny\n||a.test^\n".to_vec(),
            huge,
            [b"<html>".to_vec(), list_body("x")].concat(),
            suspicious.into_bytes(),
        ] {
            let report = m.update(&canned(ok(body)), 2000, true).unwrap();
            assert!(report.failed.contains(&"Test".to_string()));
            assert!(
                fs::read_to_string(m.file(&source(), ""))
                    .unwrap()
                    .contains("||good0.test^")
            );
        }
        let server_error = canned(Response {
            status: 500,
            ..Response::default()
        });
        assert!(
            m.update(&server_error, 3000, true)
                .unwrap()
                .failed
                .contains(&"Test".to_string())
        );
    }

    #[test]
    fn load_prefers_download_over_bundled_and_applies_removals() {
        let dir = temp_dir("load");
        let easylist = ListSource {
            size: (10, 10_000_000),
            ..default_sources().remove(0)
        };
        let m = FilterListManager::new(&dir, vec![easylist.clone()]);
        let bundled = m.load();
        // EasyList from the bundle plus the bundled-only lists.
        assert_eq!(bundled.len(), 4);
        assert!(bundled[0].text.len() > 100_000);

        let mut c = Canned::default();
        let mut body = list_body("fresh");
        body.extend_from_slice(b"||removed.test^\n");
        c.responses.insert(easylist.url.clone(), ok(body));
        c.responses.insert(
            removals_source().url,
            ok(b"! Title: removals\n||removed.test^\n".to_vec()),
        );
        let report = m.update(&c, 1000, false).unwrap();
        assert_eq!(report.changed, ["EasyList", "Removals"]);
        let lists = m.load();
        assert!(lists[0].text.contains("||fresh0.test^"));
        assert!(!lists[0].text.contains("||removed.test^"));
        assert!(lists.iter().any(|l| l.trusted));
    }

    fn chunk_texts(c: &CompiledFiles) -> Vec<String> {
        c.chunks
            .iter()
            .map(|p| fs::read_to_string(p).unwrap())
            .collect()
    }

    #[test]
    fn compile_cache_hits_on_second_call() {
        let m = manager("cache");
        let lists = vec![FilterList {
            name: "t".into(),
            text: "||ads.test^\n".into(),
            trusted: false,
        }];
        let first = m.compiled_files(&lists, &[]).unwrap();
        assert_eq!(first.stats.rule_count, 1);
        // Tamper with a cached chunk: a hit returns the cached files untouched.
        fs::write(&first.chunks[0], "[]").unwrap();
        let second = m.compiled_files(&lists, &[]).unwrap();
        assert_eq!(second, first);
        assert_eq!(chunk_texts(&second), ["[]"]);
        // A missing chunk file is a miss: it is rebuilt.
        fs::remove_file(&first.chunks[0]).unwrap();
        let third = m.compiled_files(&lists, &[]).unwrap();
        assert!(chunk_texts(&third)[0].contains("ads"));
    }

    #[test]
    fn chunk_files_match_the_in_memory_compile_byte_for_byte() {
        let m = manager("identical");
        let mut text: String = (0..65_000).map(|i| format!("||ads{i}.test^\n")).collect();
        text.push_str(
            "@@||cdn.test/ok.js\nexample.com##.sponsored\n##.generic\nsite.test#@#.generic\n",
        );
        let lists = vec![FilterList {
            name: "t".into(),
            text,
            trusted: false,
        }];
        let allow = vec!["Allowed.example".to_string()];
        let files = m.compiled_files(&lists, &allow).unwrap();
        let mem = crate::compile_rule_lists(&lists, &allow);
        assert_eq!(files.chunks.len(), 3);
        assert_eq!(chunk_texts(&files), mem.chunks);
        assert_eq!(files.stats.sha, mem.sha);
        assert_eq!(files.stats.rule_count, mem.rule_count);
        assert_eq!(files.stats.skipped, mem.skipped);
        assert_eq!(files.stats.unconverted, mem.unconverted);
    }

    #[test]
    fn cache_key_changes_when_a_list_changes() {
        let m = manager("cache-key");
        let mk = |t: &str| {
            vec![FilterList {
                name: "t".into(),
                text: t.into(),
                trusted: false,
            }]
        };
        let a = m.compiled_files(&mk("||a.test^"), &[]).unwrap();
        let b = m.compiled_files(&mk("||b.test^"), &[]).unwrap();
        assert_ne!(a.stats.sha, b.stats.sha);
        let files: Vec<_> = fs::read_dir(m.cache_dir()).unwrap().flatten().collect();
        assert_eq!(files.len(), 1, "old cache entries are pruned");
    }

    #[test]
    fn cosmetic_cache_round_trips_and_survives_garbage() {
        let m = manager("cosmetic");
        let lists = vec![FilterList {
            name: "t".into(),
            text: "google.*##.ad\n".into(),
            trusted: false,
        }];
        let built = m.cosmetic(&lists).unwrap();
        let cached = m.cosmetic(&lists).unwrap();
        assert_eq!(
            cached.selectors_for("https://google.fr/"),
            built.selectors_for("https://google.fr/")
        );
        let path = m
            .cache_dir()
            .join(format!("{}.cosmetic", rules_sha(&lists, &[])));
        fs::write(&path, b"garbage").unwrap();
        assert_eq!(
            m.cosmetic(&lists)
                .unwrap()
                .selectors_for("https://google.fr/"),
            [".ad"]
        );
    }

    #[test]
    fn expires_header_parsing() {
        assert_eq!(
            update_interval("! Title: x\n! Expires: 4 days (update frequency)\n"),
            4 * 86400
        );
        assert_eq!(
            update_interval("[Adblock Plus 2.0]\n! Expires: 8 hours\n"),
            8 * 3600
        );
        assert_eq!(
            update_interval("! Title: x\n||a.test^\n! Expires: 1 hours"),
            86400
        );
        assert_eq!(update_interval("! Expires: 30 days"), 7 * 86400);
        assert_eq!(update_interval("! Expires: 10 minutes"), 86400);
        assert_eq!(update_interval("! Expires: 0.1 hours"), 3600);
    }

    #[test]
    fn removals_outage_is_retried_but_404_is_throttled() {
        let m = FilterListManager::new(temp_dir("removals"), vec![]);
        let mut c = Canned::default();
        c.responses.insert(
            removals_source().url,
            Response {
                status: 503,
                ..Response::default()
            },
        );
        m.update(&c, 1000, false).unwrap();
        m.update(&c, 1001, false).unwrap();
        assert_eq!(c.seen.borrow().len(), 2, "a 503 is retried");
        c.responses.insert(
            removals_source().url,
            Response {
                status: 404,
                ..Response::default()
            },
        );
        m.update(&c, 1002, false).unwrap();
        m.update(&c, 1003, false).unwrap();
        assert_eq!(c.seen.borrow().len(), 3, "a 404 waits for the interval");
    }

    #[test]
    fn unreadable_body_is_fetched_without_validators() {
        let m = manager("unreadable");
        let c = canned(ok(list_body("ads")));
        m.update(&c, 1000, false).unwrap();
        fs::write(m.file(&source(), ""), [0xff, 0xfe]).unwrap();
        m.update(&c, 1001, true).unwrap();
        let seen = c.seen.borrow();
        let last = seen.iter().rfind(|s| s.0 == source().url).unwrap();
        assert_eq!((last.1.as_deref(), last.2.as_deref()), (None, None));
    }

    #[test]
    fn a_list_switched_off_is_not_fetched_loaded_or_called_enabled() {
        let m = manager("off");
        let c = canned(ok(list_body("ads")));
        m.update(&c, 1000, false).unwrap();
        assert!(m.load().iter().any(|l| l.name == "Test"));
        assert_eq!(
            m.status(),
            [ListStatus {
                name: "Test".into(),
                enabled: true,
                checked: Some(1000)
            }]
        );
        fs::write(m.dir.join(DISABLED_FILE), br#"["Test"]"#).unwrap();
        assert!(!m.load().iter().any(|l| l.name == "Test"));
        assert!(!m.status()[0].enabled);
        let before = c.seen.borrow().len();
        m.update(&c, 5_000_000, true).unwrap();
        assert!(
            c.seen.borrow()[before..]
                .iter()
                .all(|s| s.0 != source().url),
            "no fetch of a disabled list"
        );
    }

    #[test]
    fn only_the_downloadable_lists_can_be_switched_off() {
        assert!(can_disable("EasyList") && can_disable("EasyPrivacy"));
        assert!(!can_disable("Nook filters"), "the site fixes stay on");
        let dir = temp_dir("setoff");
        set_disabled(
            &dir,
            &["EasyList".into(), "Nook filters".into(), "junk".into()],
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(DISABLED_FILE)).unwrap(),
            r#"["EasyList"]"#
        );
        let m = FilterListManager::new(&dir, default_sources());
        assert!(!m.load().iter().any(|l| l.name == "EasyList"));
        assert!(m.load().iter().any(|l| l.name == "EasyPrivacy"));
        assert!(m.load().iter().any(|l| l.name == "Nook filters"));
    }
}
