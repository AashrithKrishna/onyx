//! The network and disk half of fast downloads: the probe request and the worker threads that
//! drive a `Plan`.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ureq::Agent;
use ureq::http::{HeaderMap, header};

use super::part_path;
use super::plan::{Plan, Span, Tuning, Worker};
use super::{Event, MIN_SIZE, NotRanged, Probe, Request};

const CHUNK: usize = 256 << 10;
const MAX_FAILURES: u32 = 8;

type Callback = Arc<dyn Fn(Event) + Send + Sync>;

fn agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        // Redirects are followed by hand so the page's cookie goes along on the same site.
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(20)))
        .max_idle_connections(64)
        .max_idle_connections_per_host(32)
        .build()
        .into()
}

/// Headers sent with every request, so the server answers as it did for the page.
fn page_headers(req: &Request) -> Vec<(&'static str, &str)> {
    let mut h = vec![("Accept-Encoding", "identity")];
    if let Some(v) = &req.cookies {
        h.push(("Cookie", v));
    }
    if let Some(v) = &req.referrer {
        h.push(("Referer", v));
    }
    if let Some(v) = &req.user_agent {
        h.push(("User-Agent", v));
    }
    h
}

fn get(
    agent: &Agent,
    url: &str,
    req: &Request,
    range: &str,
    if_range: Option<&str>,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let mut r = agent.get(url).header("Range", range);
    for (k, v) in page_headers(req) {
        r = r.header(k, v);
    }
    if let Some(v) = if_range {
        r = r.header("If-Range", v);
    }
    r.call()
}

/// `(first, last, total)` from `Content-Range: bytes 0-0/1234`; total is None for `*`.
fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (a, b) = range.split_once('-')?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?, total))
}

/// Strong ETag, else Last-Modified. A weak ETag cannot guarantee identical bytes.
fn pick_validator(headers: &HeaderMap) -> Option<String> {
    let text = |name| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
    };
    match text(header::ETAG) {
        Some(e) if !e.is_empty() && !e.starts_with("W/") => Some(e),
        _ => text(header::LAST_MODIFIED).filter(|s| !s.is_empty()),
    }
}

/// Whether a full answer is still the probed file: its validator matches, or there was none to
/// compare (then the If-Range can't tell either, so treat it as a refusal).
fn same_file(headers: &HeaderMap, validator: Option<&str>) -> bool {
    validator.is_none_or(|v| {
        [header::ETAG, header::LAST_MODIFIED]
            .iter()
            .any(|h| headers.get(h).and_then(|x| x.to_str().ok()).map(str::trim) == Some(v))
    })
}

fn is_encoded(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().is_empty() && !v.trim().eq_ignore_ascii_case("identity"))
}

pub fn probe(req: &Request) -> Result<Probe, NotRanged> {
    let mut url = req
        .url
        .clone()
        .ok_or_else(|| NotRanged::Failed("no address".into()))?;
    let agent = agent();
    let mut hop = req.clone();
    let mut redirects = 0;
    let resp = loop {
        let resp = get(&agent, url.as_str(), &hop, "bytes=0-0", None)
            .map_err(|e| NotRanged::Failed(e.to_string()))?;
        let status = resp.status().as_u16();
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            break resp;
        }
        redirects += 1;
        let next = resp
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|l| url.join(l).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https"));
        let Some(next) = next.filter(|_| redirects <= 10) else {
            return Err(NotRanged::Failed("too many or bad redirects".into()));
        };
        // The page's cookie belongs to its own site: never send it to another one.
        if next.host_str() != url.host_str()
            || (url.scheme() == "https" && next.scheme() != "https")
        {
            hop.cookies = None;
        }
        url = next;
    };
    match resp.status().as_u16() {
        206 if !is_encoded(resp.headers()) => {}
        200 | 206 => return Err(NotRanged::NoRanges),
        s => return Err(NotRanged::Failed(format!("the server answered {s}"))),
    }
    let total = resp
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range)
        .and_then(|(a, b, t)| (a == 0 && b == 0).then_some(t).flatten())
        .ok_or(NotRanged::NoRanges)?;
    if total < MIN_SIZE {
        return Err(NotRanged::TooSmall);
    }
    let final_url = url;
    Ok(Probe {
        final_url,
        total,
        validator: pick_validator(resp.headers()),
    })
}

#[cfg(unix)]
fn write_at(f: &File, buf: &[u8], off: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(f, buf, off)
}

#[cfg(windows)]
fn write_at(f: &File, mut buf: &[u8], mut off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = f.seek_write(buf, off)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        off += n as u64;
    }
    Ok(())
}

struct Shared {
    plan: Mutex<Plan>,
    file: File,
    agent: Agent,
    req: Request,
    probe: Probe,
    cancelled: Arc<AtomicBool>,
    /// Set when the download is over (done, failed or cancelled): workers stop.
    stop: AtomicBool,
    /// (message, whether the `.part` can still be resumed)
    fatal: Mutex<Option<(String, bool)>>,
    active: AtomicUsize,
    /// Bytes written by all workers; a failure after progress does not count against the retries.
    progress: AtomicU64,
    failures: AtomicUsize,
}

impl Shared {
    fn plan(&self) -> MutexGuard<'_, Plan> {
        self.plan.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fail(&self, msg: String, keep: bool) {
        let mut f = self.fatal.lock().unwrap_or_else(|e| e.into_inner());
        f.get_or_insert((msg, keep));
        self.stop.store(true, Relaxed);
    }

    fn halted(&self) -> bool {
        self.stop.load(Relaxed) || self.cancelled.load(Relaxed)
    }
}

enum Outcome {
    Done,
    Failed {
        throttled: bool,
    },
    /// The span's connection was dropped because the download is over.
    Halted,
}

fn run_span(sh: &Shared, worker: Worker, span: Span, buf: &mut [u8]) -> Outcome {
    let range = format!("bytes={}-{}", span.start, span.end - 1);
    let resp = match get(
        &sh.agent,
        sh.probe.final_url.as_str(),
        &sh.req,
        &range,
        sh.probe.validator.as_deref(),
    ) {
        Ok(r) => r,
        Err(_) => return Outcome::Failed { throttled: false },
    };
    match resp.status().as_u16() {
        206 => {}
        429 | 503 => return Outcome::Failed { throttled: true },
        // Some servers answer an extra connection with the whole file instead of a part: the
        // same file means "too many connections"; a different one means it changed.
        200 if same_file(resp.headers(), sh.probe.validator.as_deref()) => {
            return Outcome::Failed { throttled: true };
        }
        200 | 412 | 416 => {
            sh.fail(
                "The server changed the file or stopped allowing parts mid-download".into(),
                false,
            );
            return Outcome::Halted;
        }
        _ => return Outcome::Failed { throttled: false },
    }
    let start_ok = resp
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range)
        .is_some_and(|(a, _, t)| a == span.start && t.is_none_or(|t| t == sh.probe.total));
    if !start_ok || is_encoded(resp.headers()) {
        sh.fail("The server sent the wrong part of the file".into(), false);
        return Outcome::Halted;
    }
    let mut body = resp.into_body();
    let mut reader = body.as_reader();
    let (mut pos, mut end) = (span.start, span.end);
    while pos < end {
        if sh.halted() {
            return Outcome::Halted;
        }
        let want = ((end - pos) as usize).min(buf.len());
        let n = match reader.read(&mut buf[..want]) {
            Ok(0) | Err(_) => return Outcome::Failed { throttled: false },
            Ok(n) => n,
        };
        if let Err(e) = write_at(&sh.file, &buf[..n], pos) {
            sh.fail(format!("Could not write the file: {e}"), true);
            return Outcome::Halted;
        }
        pos += n as u64;
        sh.progress.fetch_add(n as u64, Relaxed);
        end = sh.plan().wrote(worker, n as u64, Instant::now());
    }
    Outcome::Done
}

fn worker_thread(sh: Arc<Shared>, worker: Worker, span: Span) {
    let mut buf = vec![0u8; CHUNK];
    let before = sh.progress.load(Relaxed);
    let outcome = run_span(&sh, worker, span, &mut buf);
    let (result, throttled) = match outcome {
        Outcome::Done => (Ok(()), false),
        Outcome::Failed { throttled } => (Err(()), throttled),
        Outcome::Halted => (Err(()), false),
    };
    sh.plan().ended(worker, result, throttled, Instant::now());
    match outcome {
        Outcome::Done => sh.failures.store(0, Relaxed),
        Outcome::Failed { throttled } => {
            // A refused extra connection is the server's limit, not a failure: the planner
            // lowers the connection count instead.
            let n = if throttled {
                1
            } else if sh.progress.load(Relaxed) > before {
                sh.failures.store(1, Relaxed);
                1
            } else {
                sh.failures.fetch_add(1, Relaxed) + 1
            };
            if n >= MAX_FAILURES as usize {
                sh.fail("The connection kept failing".into(), true);
            } else {
                // Backoff 0.5 s, 1 s, 2 s ...; the span is reassigned only after it.
                let until = Instant::now() + Duration::from_millis(500u64 << (n - 1).min(4));
                while Instant::now() < until && !sh.halted() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        Outcome::Halted => {}
    }
    sh.active.fetch_sub(1, Relaxed);
}

/// An error and whether the `.part` file is worth keeping for a resume.
struct Fail {
    msg: String,
    keep: bool,
}

fn drop_fail(msg: String) -> Fail {
    Fail { msg, keep: false }
}

#[allow(clippy::too_many_arguments)]
pub fn start(
    req: Request,
    probe: Probe,
    dest: PathBuf,
    tuning: Tuning,
    resume: Vec<Span>,
    on_event: Callback,
    cancelled: Arc<AtomicBool>,
    suspended: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let part = part_path(&dest);
        let result = run(
            req, probe, &dest, &part, tuning, resume, &on_event, cancelled, suspended,
        );
        if let Err(f) = &result
            && !f.keep
        {
            let _ = std::fs::remove_file(&part);
        }
        on_event(Event::Finished(result.map(|_| dest).map_err(|f| f.msg)));
    });
}

#[allow(clippy::too_many_arguments)]
fn run(
    req: Request,
    probe: Probe,
    dest: &Path,
    part: &Path,
    tuning: Tuning,
    resume: Vec<Span>,
    on_event: &Callback,
    cancelled: Arc<AtomicBool>,
    suspended: Arc<AtomicBool>,
) -> Result<(), Fail> {
    let total = probe.total;
    let mut req = req;
    // Parts come from where the probe ended up; the page's cookie only goes to the same site.
    let origin = req
        .url
        .as_ref()
        .map(|u| (u.scheme().to_string(), u.host_str().map(str::to_string)));
    if origin
        != Some((
            probe.final_url.scheme().to_string(),
            probe.final_url.host_str().map(str::to_string),
        ))
    {
        req.cookies = None;
    }
    let file = if resume.is_empty() {
        let f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(part)
            .map_err(|e| drop_fail(format!("Could not create the file: {e}")))?;
        f.set_len(total)
            .map_err(|e| drop_fail(format!("Could not reserve disk space: {e}")))?;
        f
    } else {
        // Nothing is deleted here: a wrong-size file may be the user's only copy of the bytes.
        OpenOptions::new()
            .write(true)
            .open(part)
            .ok()
            .filter(|f| f.metadata().is_ok_and(|m| m.len() == total))
            .ok_or_else(|| Fail {
                msg: "The partial file is missing or the wrong size".into(),
                keep: true,
            })?
    };
    let sh = Arc::new(Shared {
        plan: Mutex::new(Plan::new(total, &resume, tuning)),
        file,
        agent: agent(),
        req,
        probe,
        cancelled,
        stop: AtomicBool::new(false),
        fatal: Mutex::new(None),
        active: AtomicUsize::new(0),
        progress: AtomicU64::new(0),
        failures: AtomicUsize::new(0),
    });

    let mut last_progress = Instant::now() - Duration::from_secs(1);
    let mut last_checkpoint = Instant::now();
    let mut saved = sh.plan().done_spans();
    // Reports the spans on disk when they changed; synced first so a record never claims more
    // than the file holds.
    let checkpoint = |saved: &mut Vec<Span>| {
        let spans = sh.plan().done_spans();
        if spans != *saved && sh.file.sync_data().is_ok() {
            *saved = spans.clone();
            on_event(Event::Checkpoint(spans));
        }
    };
    let outcome = loop {
        if sh.cancelled.load(Relaxed) {
            break Err(drop_fail("Cancelled".to_string()));
        }
        if suspended.load(Relaxed) {
            break Err(Fail {
                msg: "Interrupted".into(),
                keep: true,
            });
        }
        if let Some((msg, keep)) = sh.fatal.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            break Err(Fail { msg, keep });
        }
        let now = Instant::now();
        let received = {
            let mut plan = sh.plan();
            if plan.is_complete() {
                break Ok(());
            }
            while sh.active.load(Relaxed) < plan.wanted_connections() {
                let Some((worker, span)) = plan.assign(now) else {
                    break;
                };
                sh.active.fetch_add(1, Relaxed);
                let shared = sh.clone();
                if std::thread::Builder::new()
                    .spawn(move || worker_thread(shared, worker, span))
                    .is_err()
                {
                    sh.active.fetch_sub(1, Relaxed);
                    plan.ended(worker, Err(()), false, now);
                    break;
                }
            }
            plan.received()
        };
        if now.duration_since(last_progress) >= Duration::from_millis(100) {
            last_progress = now;
            on_event(Event::Progress { received, total });
        }
        if now.duration_since(last_checkpoint) >= Duration::from_secs(2) {
            last_checkpoint = now;
            checkpoint(&mut saved);
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    sh.stop.store(true, Relaxed);
    // Let workers drop their connections; a worker stuck in a read is left to time out.
    let until = Instant::now() + Duration::from_secs(2);
    while sh.active.load(Relaxed) > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    if let Err(f) = outcome {
        if f.keep {
            checkpoint(&mut saved);
        }
        return Err(f);
    }
    on_event(Event::Progress {
        received: total,
        total,
    });
    sh.file.sync_all().map_err(|e| Fail {
        msg: format!("Could not save the file: {e}"),
        keep: true,
    })?;
    std::fs::rename(part, dest).map_err(|e| Fail {
        msg: format!("Could not move the file into place: {e}"),
        keep: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    #[test]
    fn content_range() {
        assert_eq!(
            parse_content_range("bytes 0-0/1234"),
            Some((0, 0, Some(1234)))
        );
        assert_eq!(parse_content_range("bytes 5-9/*"), Some((5, 9, None)));
        assert_eq!(parse_content_range("bytes */1234"), None);
        assert_eq!(parse_content_range("items 0-0/3"), None);
        assert_eq!(parse_content_range("bytes 0-0/x"), None);
    }

    #[test]
    fn validator_prefers_strong_etag() {
        let mut h = HeaderMap::new();
        h.insert(
            header::LAST_MODIFIED,
            "Wed, 01 Jan 2025 00:00:00 GMT".parse().unwrap(),
        );
        assert_eq!(
            pick_validator(&h).as_deref(),
            Some("Wed, 01 Jan 2025 00:00:00 GMT")
        );
        h.insert(header::ETAG, "W/\"a\"".parse().unwrap());
        assert_eq!(
            pick_validator(&h).as_deref(),
            Some("Wed, 01 Jan 2025 00:00:00 GMT")
        );
        h.insert(header::ETAG, "\"abc\"".parse().unwrap());
        assert_eq!(pick_validator(&h).as_deref(), Some("\"abc\""));
        assert_eq!(pick_validator(&HeaderMap::new()), None);
    }

    #[test]
    fn page_headers_are_forwarded() {
        let req = Request {
            url: None,
            cookies: Some("a=b".into()),
            referrer: Some("https://x/".into()),
            user_agent: Some("UA".into()),
        };
        let h = page_headers(&req);
        assert!(h.contains(&("Accept-Encoding", "identity")));
        assert!(h.contains(&("Cookie", "a=b")));
        assert!(h.contains(&("Referer", "https://x/")));
        assert!(h.contains(&("User-Agent", "UA")));
        assert_eq!(page_headers(&Request::default()).len(), 1);
    }

    #[test]
    fn part_name() {
        assert_eq!(
            part_path(Path::new("/a/b.zip")),
            PathBuf::from("/a/b.zip.part")
        );
    }

    /// Tiny range server: serves `len` bytes of `i % 251`, one request per connection.
    fn serve(len: usize) -> Url {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut r = BufReader::new(s.try_clone().unwrap());
                    let mut s = s;
                    let mut range = None;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            let (a, b) = v.trim().split_once('-').unwrap();
                            range =
                                Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
                        }
                    }
                    let (a, b) = range.unwrap_or((0, len - 1));
                    let body: Vec<u8> = (a..=b).map(|i| (i % 251) as u8).collect();
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{len}\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s
                        .write_all(head.as_bytes())
                        .and_then(|_| s.write_all(&body));
                });
            }
        });
        Url::parse(&format!("http://127.0.0.1:{port}/f.bin")).unwrap()
    }

    #[test]
    fn probe_and_download_end_to_end() {
        let len = 6 << 20;
        let req = Request {
            url: Some(serve(len)),
            ..Default::default()
        };
        let p = super::probe(&req).unwrap();
        assert_eq!(
            (p.total, p.validator.as_deref()),
            (len as u64, Some("\"v1\""))
        );
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        super::super::start(req, p, dest.clone(), Tuning::default(), vec![], move |e| {
            let _ = tx.lock().unwrap().send(e);
        });
        let done = loop {
            if let Event::Finished(r) = rx.recv_timeout(Duration::from_secs(60)).unwrap() {
                break r;
            }
        };
        assert_eq!(done.unwrap(), dest);
        let got = std::fs::read(&dest).unwrap();
        assert!(got.len() == len && got.iter().enumerate().all(|(i, b)| *b == (i % 251) as u8));
        assert!(!part_path(&dest).exists());
    }
}
