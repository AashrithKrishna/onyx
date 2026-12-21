//! Test HTTP/1.1 server (std only) with a deterministic pseudo-random file and fault modes.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverLimit {
    /// Extra simultaneous requests get 503.
    Reject503,
    /// Extra simultaneous requests get 200 with the whole file, ignoring Range.
    Ignore200,
}

#[derive(Clone, Debug)]
pub struct Opts {
    pub size: u64,
    pub per_conn_bps: Option<u64>,
    pub line_bps: Option<u64>,
    /// Max simultaneous in-flight requests.
    pub max_conns: Option<usize>,
    pub over_limit: OverLimit,
    pub ranges: bool,
    /// Drop the connection after `.0` bytes of a body longer than that, `.1` times in all.
    pub drop_after: Option<(u64, usize)>,
    /// This many ranged requests (start > 0) send 64 KiB, then go silent without closing.
    pub stalls: usize,
    /// The file changes (new ETag and bytes) when this many ranged GETs have been seen.
    pub change_at_range_get: Option<usize>,
    /// `/go` answers 302 to `/file`.
    pub redirect: bool,
    /// 403 unless the Cookie header contains this.
    pub cookie: Option<String>,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            size: 64 << 20,
            per_conn_bps: None,
            line_bps: None,
            max_conns: None,
            over_limit: OverLimit::Reject503,
            ranges: true,
            drop_after: None,
            stalls: 0,
            change_at_range_get: None,
            redirect: false,
            cookie: None,
        }
    }
}

/// splitmix64
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Byte `i` of the file with this seed.
pub fn byte_at(seed: u64, i: u64) -> u8 {
    mix(seed ^ (i >> 3)).to_le_bytes()[(i & 7) as usize]
}

pub fn fill(seed: u64, off: u64, buf: &mut [u8]) {
    for (k, b) in buf.iter_mut().enumerate() {
        *b = byte_at(seed, off + k as u64);
    }
}

/// Seed of the original file (version 0).
pub const SEED: u64 = 1;

/// True when `path` holds exactly the first `size` bytes of the file with `seed`.
pub fn file_matches(path: &Path, seed: u64, size: u64) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    if f.metadata().map(|m| m.len()).unwrap_or(0) != size {
        return false;
    }
    let (mut off, mut buf, mut want) = (0u64, vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    while off < size {
        let n = ((size - off) as usize).min(buf.len());
        if f.read_exact(&mut buf[..n]).is_err() {
            return false;
        }
        fill(seed, off, &mut want[..n]);
        if buf[..n] != want[..n] {
            return false;
        }
        off += n as u64;
    }
    true
}

struct Pace {
    bps: u64,
    next: Mutex<Instant>,
}

impl Pace {
    fn new(bps: u64) -> Self {
        Self {
            bps,
            next: Mutex::new(Instant::now()),
        }
    }
    fn wait(&self, n: usize) {
        let at = {
            let mut next = self.next.lock().unwrap();
            let at = (*next).max(Instant::now());
            *next = at + Duration::from_secs_f64(n as f64 / self.bps as f64);
            at
        };
        let now = Instant::now();
        if at > now {
            thread::sleep(at - now);
        }
    }
}

struct Shared {
    opts: Opts,
    version: AtomicU64,
    shutdown: AtomicBool,
    line: Option<Pace>,
    inflight: AtomicUsize,
    drops_left: AtomicUsize,
    stalls_left: AtomicUsize,
    // stats
    conns: AtomicUsize,
    requests: AtomicUsize,
    range_gets: AtomicUsize,
    peak_inflight: AtomicUsize,
    served: AtomicU64,
}

pub struct Server {
    port: u16,
    shared: Arc<Shared>,
}

impl Server {
    pub fn start(opts: Opts) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared {
            version: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            line: opts.line_bps.map(Pace::new),
            inflight: AtomicUsize::new(0),
            drops_left: AtomicUsize::new(opts.drop_after.map_or(0, |d| d.1)),
            stalls_left: AtomicUsize::new(opts.stalls),
            conns: AtomicUsize::new(0),
            requests: AtomicUsize::new(0),
            range_gets: AtomicUsize::new(0),
            peak_inflight: AtomicUsize::new(0),
            served: AtomicU64::new(0),
            opts,
        });
        let s = shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                if s.shutdown.load(SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                s.conns.fetch_add(1, SeqCst);
                let s = s.clone();
                thread::spawn(move || {
                    let _ = serve(&s, stream);
                });
            }
        });
        Server { port, shared }
    }

    pub fn url(&self) -> url::Url {
        format!("http://127.0.0.1:{}/file", self.port)
            .parse()
            .unwrap()
    }
    pub fn redirect_url(&self) -> url::Url {
        format!("http://127.0.0.1:{}/go", self.port)
            .parse()
            .unwrap()
    }
    pub fn size(&self) -> u64 {
        self.shared.opts.size
    }
    /// Seed of the bytes currently served.
    pub fn seed(&self) -> u64 {
        SEED + self.shared.version.load(SeqCst)
    }
    pub fn connections(&self) -> usize {
        self.shared.conns.load(SeqCst)
    }
    /// Body bytes written to clients so far.
    pub fn served(&self) -> u64 {
        self.shared.served.load(SeqCst)
    }
    pub fn requests(&self) -> usize {
        self.shared.requests.load(SeqCst)
    }
    /// Most requests that were being answered at the same moment.
    pub fn peak_parallel(&self) -> usize {
        self.shared.peak_inflight.load(SeqCst)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port)); // wake accept
    }
}

struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Reads one request head; `None` on close or server shutdown.
fn read_req(s: &Shared, stream: &mut TcpStream, buf: &mut Vec<u8>) -> Option<Req> {
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            buf.drain(..end + 4);
            let mut lines = head.split("\r\n");
            let mut first = lines.next()?.split(' ');
            let method = first.next()?.to_string();
            let path = first.next()?.to_string();
            let headers = lines
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .collect();
            return Some(Req {
                method,
                path,
                headers,
            });
        }
        let mut tmp = [0u8; 4096];
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if s.shutdown.load(SeqCst) {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
}

fn simple(stream: &mut TcpStream, status: &str, extra: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\n{extra}Content-Length: 0\r\n\r\n"
    )
}

/// Parses `bytes=a-b` / `bytes=a-`; `None` when malformed or unsatisfiable.
fn parse_range(v: &str, size: u64) -> Option<(u64, u64)> {
    let (a, b) = v.strip_prefix("bytes=")?.split_once('-')?;
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() {
        size - 1
    } else {
        b.parse::<u64>().ok()?.min(size - 1)
    };
    (start <= end && start < size).then_some((start, end))
}

fn serve(s: &Shared, mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    stream.set_nodelay(true)?;
    let mut buf = Vec::new();
    while let Some(req) = read_req(s, &mut stream, &mut buf) {
        s.requests.fetch_add(1, SeqCst);
        if !handle(s, &mut stream, &req)? {
            break;
        }
    }
    Ok(())
}

/// Answers one request; `Ok(false)` closes the connection.
fn handle(s: &Shared, stream: &mut TcpStream, req: &Req) -> std::io::Result<bool> {
    let o = &s.opts;
    let target = if req.path == "/go" && o.redirect {
        "/go"
    } else {
        "/file"
    };
    if req.path != target {
        simple(stream, "404 Not Found", "")?;
        return Ok(true);
    }
    if let Some(c) = &o.cookie
        && !req.header("cookie").is_some_and(|h| h.contains(c.as_str()))
    {
        simple(stream, "403 Forbidden", "")?;
        return Ok(true);
    }
    if target == "/go" {
        let host = req.header("host").unwrap_or("127.0.0.1");
        simple(
            stream,
            "302 Found",
            &format!("Location: http://{host}/file\r\n"),
        )?;
        return Ok(true);
    }
    let head_only = req.method == "HEAD";
    let range_hdr = req.header("range").filter(|_| o.ranges);
    if range_hdr.is_some() && !head_only {
        let n = s.range_gets.fetch_add(1, SeqCst) + 1;
        if o.change_at_range_get == Some(n) {
            s.version.fetch_add(1, SeqCst);
        }
    }
    let version = s.version.load(SeqCst);
    let seed = SEED + version;
    let etag = format!("\"v{version}\"");

    let now_inflight = s.inflight.fetch_add(1, SeqCst) + 1;
    s.peak_inflight.fetch_max(now_inflight, SeqCst);
    let over = o.max_conns.is_some_and(|m| now_inflight > m);
    let _guard = Guard(&s.inflight);

    let mut range = None;
    if let Some(r) = range_hdr {
        // If-Range with a stale validator: ignore Range and send the whole (new) file.
        let stale = req.header("if-range").is_some_and(|v| v != etag);
        if !stale && !(over && o.over_limit == OverLimit::Ignore200) {
            range = Some(match parse_range(r, o.size) {
                Some(x) => x,
                None => {
                    simple(stream, "416 Range Not Satisfiable", "")?;
                    return Ok(true);
                }
            });
        }
    }
    if over && o.over_limit == OverLimit::Reject503 {
        simple(stream, "503 Service Unavailable", "Retry-After: 1\r\n")?;
        return Ok(true);
    }
    let (status, start, len, extra) = match range {
        Some((a, b)) => (
            "206 Partial Content",
            a,
            b - a + 1,
            format!("Content-Range: bytes {a}-{b}/{}\r\n", o.size),
        ),
        None => ("200 OK", 0, o.size, String::new()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nETag: {etag}\r\nAccept-Ranges: {}\r\n{extra}Content-Length: {len}\r\nContent-Type: application/octet-stream\r\n\r\n",
        if o.ranges { "bytes" } else { "none" }
    )?;
    if head_only {
        return Ok(true);
    }

    let claim = |c: &AtomicUsize| c.try_update(SeqCst, SeqCst, |v| v.checked_sub(1)).is_ok();
    let drop_at = match o.drop_after {
        Some((n, _)) if len > n && claim(&s.drops_left) => Some(n),
        _ => None,
    };
    let stall_at = (range.is_some() && start > 0 && len > (256 << 10) && claim(&s.stalls_left))
        .then_some(64u64 << 10);
    let conn = o.per_conn_bps.map(Pace::new);

    let mut chunk = vec![0u8; 16 << 10];
    let mut sent = 0u64;
    while sent < len {
        if drop_at == Some(sent) {
            let _ = stream.shutdown(Shutdown::Both);
            return Ok(false);
        }
        if stall_at == Some(sent) {
            let until = Instant::now() + Duration::from_secs(30);
            while !s.shutdown.load(SeqCst) && Instant::now() < until {
                thread::sleep(Duration::from_millis(50));
            }
            return Ok(false);
        }
        let mut n = (len - sent).min(chunk.len() as u64);
        for limit in [drop_at, stall_at].into_iter().flatten() {
            if sent < limit {
                n = n.min(limit - sent);
            }
        }
        let n = n as usize;
        fill(seed, start + sent, &mut chunk[..n]);
        if let Some(p) = &conn {
            p.wait(n);
        }
        if let Some(p) = &s.line {
            p.wait(n);
        }
        stream.write_all(&chunk[..n])?;
        sent += n as u64;
        s.served.fetch_add(n as u64, SeqCst);
    }
    Ok(true)
}

struct Guard<'a>(&'a AtomicUsize);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}
