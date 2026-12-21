//! A tiny local web server for the self-test: pages that report what happened to it.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Default)]
pub struct Hit {
    pub path: String,
    pub cookie: Option<String>,
    pub at: Option<std::time::Instant>,
    /// The request method ("GET", "POST").
    pub method: String,
    /// The request body (POST), read in full by `Content-Length`.
    pub body: Vec<u8>,
    /// The port of the listener that took it (the first or the second).
    pub port: u16,
    /// The `Range` request header, if any.
    pub range: Option<String>,
}

pub type Hits = Arc<Mutex<Vec<Hit>>>;

/// Starts the server on two free 127.0.0.1 ports (two origins, for cross-origin iframe tests);
/// returns both and the shared hit log.
pub fn start() -> Option<(u16, u16, Hits)> {
    let hits: Hits = Arc::default();
    let first = listen(&hits)?;
    let second = listen(&hits)?;
    Some((first, second, hits))
}

fn listen(hits: &Hits) -> Option<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let log = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || handle(stream, &log, port));
        }
    });
    Some(port)
}

/// Reads one request: the head, then `Content-Length` bytes of body (capped at 4 MiB).
fn read_request(s: &mut TcpStream) -> (String, Vec<u8>) {
    const CAP: usize = 4 << 20;
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let mut data = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => break data.len(),
            Ok(n) => data.extend_from_slice(&chunk[..n]),
        }
        // Not HTTP (an HTTPS attempt sends a binary TLS hello): answer at once, as before, so
        // the browser fails fast instead of waiting for a request end that never comes.
        if data.first().is_some_and(|b| !b.is_ascii_uppercase()) {
            break data.len();
        }
        if data.len() > CAP {
            break data.len();
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).to_string();
    let want = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0)
        .min(CAP);
    while data.len() < head_end + want {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
        }
    }
    let body = data.get(head_end..).unwrap_or_default().to_vec();
    (head, body)
}

fn handle(mut s: TcpStream, log: &Hits, port: u16) {
    let (head, body) = read_request(&mut s);
    let method = head.split_whitespace().next().unwrap_or("GET").to_string();
    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
    let cookie = head
        .lines()
        .find_map(|l| {
            l.strip_prefix("Cookie: ")
                .or_else(|| l.strip_prefix("cookie: "))
        })
        .map(|c| c.trim().to_string());
    let header = |name: &str| {
        head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    };
    let range = header("range");
    let if_range = header("if-range");
    log.lock().unwrap().push(Hit {
        path: path.clone(),
        cookie,
        at: Some(std::time::Instant::now()),
        method,
        body: body.clone(),
        port,
        range: range.clone(),
    });
    let (route, query) = path.split_once('?').unwrap_or((&path, ""));
    if route == "/tone.wav" {
        let wav = tone();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nAccept-Ranges: none\r\nConnection: close\r\n\r\n",
            wav.len()
        );
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(&wav);
        return;
    }
    if let Some(file) = route.strip_prefix("/themes/") {
        // The shipped catalogue (`store/themes/`), served as the site would serve it.
        let reply = themes_file(file);
        let (status, ctype, body) = match reply {
            Some((c, b)) => ("200 OK", c, b),
            None => ("404 Not Found", "text/plain", Vec::new()),
        };
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(&body);
        return;
    }
    if route == "/export.docx" {
        // Like Google Docs' File > Download > Word: the same file, sent as a download.
        let body = WORD_DOCX.lock().unwrap().clone();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document\r\nContent-Disposition: attachment; filename=\"qa-export.docx\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(&body);
        return;
    }
    if route == "/sample.docx" {
        // A real Word file, made on the main thread by the "word open" steps.
        let body = WORD_DOCX.lock().unwrap().clone();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(&body);
        return;
    }
    if route == "/bigfile" || route == "/bigslow" {
        serve_big(&mut s, range.as_deref(), if_range.as_deref(), route == "/bigslow");
        return;
    }
    if route == "/slowdl" {
        // A download that takes about eight seconds: 20 chunks of 32 KiB, 400 ms apart, with
        // its size promised up front.
        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
                    Content-Disposition: attachment; filename=\"qa-slow-download.bin\"\r\n\
                    Content-Length: 655360\r\nConnection: close\r\n\r\n";
        let _ = s.write_all(head.as_bytes());
        let chunk = [0x5au8; 32 * 1024];
        for _ in 0..20 {
            if s.write_all(&chunk).is_err() || s.flush().is_err() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        return;
    }
    let (ctype, extra, body) = respond(route, query, &body);
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(reply.as_bytes());
    let _ = s.write_all(body.as_bytes());
}

/// The size of `/bigfile`: over the 4 MiB the fast downloader needs, never held in memory.
pub const BIG_LEN: u64 = 9 << 20;
const BIG_ETAG: &str = "\"qa-big-1\"";

/// The byte at `offset` of `/bigfile`.
pub fn big_byte(offset: u64) -> u8 {
    (offset.wrapping_mul(31) ^ (offset >> 8)) as u8
}

/// `/bigfile` with `Range` and `ETag` support, its bytes made from the offset.
/// `slow` is `/bigslow`: the same bytes under another file name, paced (200 ms per 64 KiB) so a
/// download lasts several seconds.
fn serve_big(s: &mut TcpStream, range: Option<&str>, if_range: Option<&str>, slow: bool) {
    let parsed = range
        .and_then(|r| r.strip_prefix("bytes="))
        .and_then(|r| r.split_once('-'))
        .and_then(|(a, b)| {
            let a: u64 = a.parse().ok()?;
            let b = if b.is_empty() { BIG_LEN - 1 } else { b.parse::<u64>().ok()?.min(BIG_LEN - 1) };
            (a <= b).then_some((a, b))
        })
        // A changed validator means the whole file again.
        .filter(|_| if_range.is_none_or(|v| v == BIG_ETAG));
    let (status, from, to, extra) = match parsed {
        Some((a, b)) => ("206 Partial Content", a, b, format!("Content-Range: bytes {a}-{b}/{BIG_LEN}\r\n")),
        None => ("200 OK", 0, BIG_LEN - 1, String::new()),
    };
    let name = if slow { "qa-slow-resume.bin" } else { "qa-fast-download.bin" };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\n\
         Content-Disposition: attachment; filename=\"{name}\"\r\n\
         Accept-Ranges: bytes\r\nETag: {BIG_ETAG}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
        to - from + 1
    );
    if s.write_all(head.as_bytes()).is_err() {
        return;
    }
    let mut at = from;
    let mut buf = vec![0u8; 64 * 1024];
    while at <= to {
        let n = (to - at + 1).min(buf.len() as u64) as usize;
        for (i, b) in buf[..n].iter_mut().enumerate() {
            *b = big_byte(at + i as u64);
        }
        if s.write_all(&buf[..n]).is_err() {
            return;
        }
        at += n as u64;
        if slow {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

/// The bytes `/sample.docx` serves.
pub static WORD_DOCX: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Theme ids whose `.onyxtheme` is served with one byte changed (the tamper check).
pub static TAMPERED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn themes_file(name: &str) -> Option<(&'static str, Vec<u8>)> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.')) || name.contains("..") {
        return None;
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../store/themes");
    let mut bytes = std::fs::read(dir.join(name)).ok()?;
    let ctype = match name.rsplit_once('.')?.1 {
        "json" => "application/json",
        "png" => "image/png",
        _ => "application/zip",
    };
    let id = name.strip_suffix(".onyxtheme");
    if id.is_some_and(|id| TAMPERED.lock().unwrap().iter().any(|t| t == id)) {
        bytes.push(b' ');
    }
    Some((ctype, bytes))
}

const LOGIN_FORM: &str = "<form id=f method=post action=/login-post>\
    <p><input name=username autocomplete=username placeholder=Username></p>\
    <p><input type=password name=password autocomplete=current-password placeholder=Password></p>\
    <button>Sign in</button></form>";

/// Sign-in pages whose script does the request itself and then navigates (or shows an error).
/// `kind`: assign = form + fetch + location.assign; formless = no form + location.replace;
/// error = fetch then a visible error, no navigation; empty = like assign, plus an always-present
/// empty error container.
fn xhr_login(kind: &str) -> String {
    let inputs = "<p><input name=username autocomplete=username placeholder=Username></p>\
        <p><input type=password name=password autocomplete=current-password placeholder=Password></p>";
    let go = |after: &str| format!("fetch('/login-post',{{method:'POST',body:'username=x'}}).then(()=>{{{after}}})");
    let (after, formless) = match kind {
        "formless" => ("location.replace('/welcome')", true),
        "error" => ("document.getElementById('e').textContent='Wrong password'", false),
        _ => ("location.assign('/welcome')", false),
    };
    let err = match kind {
        "empty" => "<div class=error-container></div>",
        "error" => "<p id=e class=error></p>",
        _ => "",
    };
    if formless {
        format!("{inputs}<button id=b onclick=\"{}\">Sign in</button>", go(after))
    } else {
        format!("<form id=f onsubmit=\"event.preventDefault();{}\">{inputs}<button>Sign in</button></form>{err}", go(after))
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `key`'s value in a urlencoded body (no %-decoding beyond `+`; the test values are plain).
fn form_value(body: &[u8], key: &str) -> String {
    String::from_utf8_lossy(body)
        .split('&')
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
        .unwrap_or_default()
        .replace('+', " ")
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=utf-8><title>{title}</title></head>\
         <body style=\"font:20px sans-serif;padding:30px\"><h1>{title}</h1>{body}</body></html>"
    )
}

fn respond(route: &str, query: &str, post: &[u8]) -> (&'static str, String, String) {
    let html = "text/html; charset=utf-8";
    match route {
        "/setck" => (
            html,
            format!("Set-Cookie: qa={query}; Path=/; Max-Age=3600\r\n"),
            page("Cookie set", &format!("<p>qa={query}</p>")),
        ),
        // Wake-from-disk-cache probe pages: how a site's cache headers meet a woken tab.
        "/cache-nc" => (
            html,
            "Cache-Control: no-cache\r\nETag: \"v1\"\r\n".into(),
            page("Cache NC", "<p>revalidate always</p>"),
        ),
        "/cache-60" => (
            html,
            "Cache-Control: max-age=60\r\n".into(),
            page("Cache 60", "<p>fresh for a minute</p>"),
        ),
        "/readck" => (html, String::new(), page("Cookie read", "<p>reading</p>")),
        "/p" => {
            let t = query.strip_prefix("t=").unwrap_or("Page");
            (
                html,
                String::new(),
                page(
                    t,
                    &format!(
                        "<p>needle-{t} zebracrossing{t}</p><script>fetch('/b?loaded='+document.title+'&cookie='+encodeURIComponent(document.cookie))</script>"
                    ),
                ),
            )
        }
        "/ads" => (
            html,
            String::new(),
            page(
                "Ad test",
                "<script>const o={};let n=0;const u={ga:'https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js',dc:'https://securepubads.g.doubleclick.net/tag/js/gpt.js',ok:'/okscript.js'};\
                 function d(){if(++n==3)fetch('/b?ads='+encodeURIComponent(JSON.stringify(o)))}\
                 for(const k in u){const s=document.createElement('script');s.src=u[k];s.onload=()=>{o[k]='loaded';d()};s.onerror=()=>{o[k]='blocked';d()};document.body.appendChild(s)}</script>",
            ),
        ),
        "/article" => {
            let para = "Reading mode strips the menus, the banners and the sidebars from a page so that the words are all that is left, which is the point of the feature and the reason people ask for it. ";
            let body = format!(
                "<nav><a href=/>Home</a> <a href=/p>Other</a></nav><div class=banner>Subscribe now! Buy things!</div>\
                 <article><h1>The long read</h1><p class=byline>By Ada Writer</p><p>{para}{para}</p><p>{para}{para}</p><p>{para}{para}</p>\
                 <script>window.__ranInReader = 1</script><p onclick=\"alert(1)\">{para}{para}</p>\
                 <p>{para}<a id=l1 href=\"java&#9;script:alert(1)\">tab</a> <a id=l2 href=\"JaVaScRiPt:alert(2)\">case</a> <a id=l3 href=\"data:text/html,x\">data</a> <a id=l4 href=\"/p?t=Rel\">relative</a> <a id=l5 href=\"mailto:a@b.test\">mail</a> <img id=i1 src=\"java&#10;script:alert(3)\"> <img id=i2 src=\"/tone.wav\"> <img id=i3 src=\"data:image/png;base64,iVBORw0KGgo=\"> <img id=i4 src=\"data:image/svg+xml,<svg onload=alert(4)>\"> <a id=l6 href=\"data:image/png;base64,iVBORw0KGgo=\">pic</a></p></article><footer>Copyright junk</footer>"
            );
            (html, String::new(), page("The long read", &body))
        }
        "/doc.pdf" => ("application/pdf", String::new(), sample_pdf(5, 1)),
        "/big.pdf" => ("application/pdf", String::new(), sample_pdf(150, 45)),
        // The mix a real set of tabs has: long text, many large pictures, a script that holds
        // memory and keeps timers running.
        "/text" => {
            let para = "Memory tests need pages with real weight, so this one is a long article with plenty of words in plenty of paragraphs. ";
            let body: String = (0..1500).map(|i| format!("<p>{i} {para}{para}</p>")).collect();
            (html, String::new(), page("Long text", &body))
        }
        // Tall enough to scroll (picture-first wake test).
        "/tall" => (
            html,
            String::new(),
            page("Tall", "<div style=\"height:12000px;background:linear-gradient(#fc6,#36c)\">tall</div>"),
        ),
        "/imgs" => (
            html,
            String::new(),
            page(
                "Pictures",
                "<script>for(let i=0;i<10;i++){const c=document.createElement('canvas');c.width=1600;c.height=1000;c.style.width='320px';const g=c.getContext('2d');for(let y=0;y<1000;y+=20)for(let x=0;x<1600;x+=20){g.fillStyle='hsl('+((x+y+i*40)%360)+',60%,50%)';g.fillRect(x,y,20,20)}const im=new Image();im.src=c.toDataURL('image/png');document.body.appendChild(im)}</script>",
            ),
        ),
        // A page that grows on demand (`grow(mb)` keeps that many MB of touched memory): the
        // invisible-restart test. Its fresh copy starts small.
        "/leak" => (
            html,
            String::new(),
            page(
                "Leaky",
                "<form id=f method=post action=\"/leak\"><input name=a value=1></form><input id=t value=\"\"><div style=\"height:9000px;background:linear-gradient(#cfc,#36c)\">leaky</div><script>window.keep=[new Uint8Array(8<<20).fill(1)];window.grow=mb=>{for(let i=0;i<mb;i++)keep.push(new Uint8Array(1<<20).fill(i%250+1));return keep.length};document.title='Leaky'</script>",
            ),
        ),
        "/heavy" => (
            html,
            String::new(),
            page(
                "Heavy script",
                "<script>window.big=[];for(let i=0;i<6;i++)big.push(new Float64Array(2_000_000).fill(i));window.o=[];for(let i=0;i<150000;i++)o.push({i,s:'item'+i});setInterval(()=>{let t=0;for(let i=0;i<big.length;i++)t+=big[i][i];document.title='Heavy '+t},200);requestAnimationFrame(function f(){document.body.dataset.t=performance.now();requestAnimationFrame(f)})</script>",
            ),
        ),
        // Pop-up checks: the opener opens the child, the child writes back and closes on request.
        "/popup-opener" => (
            html,
            String::new(),
            page(
                "Opener",
                "<button id=b onclick=\"window.w=window.open('/popup-child','x','width=500,height=600')\">Sign in</button> <button id=b2 onclick=\"window.w=window.open('/popup-child')\">Open tab</button> \
                 <a id=t target=_blank href=/popup-child>Open</a>\
                 <script>addEventListener('message',e=>{document.title='got:'+e.data})</script>",
            ),
        ),
        // Text boxes as chat widgets build them: plain, in an open and in a closed shadow tree.
        "/typing" => (
            html,
            String::new(),
            page(
                "Typing",
                "<textarea id=plain></textarea><chat-open></chat-open><chat-closed></chat-closed><script>\
                 window.boxes={plain:document.getElementById('plain')};\
                 for(const m of ['open','closed']){const r=document.querySelector('chat-'+m).attachShadow({mode:m});r.innerHTML='<textarea></textarea>';boxes[m]=r.firstChild}</script>",
            ),
        ),
        "/keys" => (
            html,
            String::new(),
            page("Keys", "<script>window.__keys='';addEventListener('keydown',e=>{window.__keys+=e.key})</script>"),
        ),
        "/popup-child" => (
            html,
            String::new(),
            page(
                "Popup",
                "<p>Sign in to continue</p><script>document.title='child opener='+(window.opener?'yes':'no');\
                 if(window.opener)window.opener.postMessage('hello','*');\
                 addEventListener('message',e=>{if(e.data=='bye')window.close()})</script>",
            ),
        ),
        // Lighter pages: five YouTube-like frames (the other listener's `/embed/ytN`), a chat
        // widget snippet, a long feed and a Gmail-like page (see `lighter.rs`).
        "/embeds" => {
            let p: u16 = query.strip_prefix("p=").and_then(|p| p.parse().ok()).unwrap_or(0);
            let frames: String = (1..=5)
                .map(|i| format!("<iframe src=\"http://127.0.0.1:{p}/embed/yt{i}\" width=420 height=236></iframe>"))
                .collect();
            let snippet = "<script>setTimeout(()=>{const s=document.createElement('script');s.src='/chat-widget.js';document.head.appendChild(s)},50)</script>";
            (html, String::new(), page("Embeds", &format!("<p>An article with videos.</p>{frames}{snippet}")))
        }
        // A player stand-in: a few MB of script state, like a real player's.
        "/embed" | "/embed/yt1" | "/embed/yt2" | "/embed/yt3" | "/embed/yt4" | "/embed/yt5" => (
            html,
            String::new(),
            page("Player", &format!("<script>window.big=new Float64Array(2_500_000).fill(1);window.o=[];for(let i=0;i<40000;i++)o.push({{i,s:'frame'+i}});fetch('/b?frame={route}')</script>")),
        ),
        "/chat-widget.js" => (
            "text/javascript",
            String::new(),
            "window.__chatLoaded=1;window.big2=new Float64Array(1_500_000).fill(2);window.o2=[];for(let i=0;i<30000;i++)o2.push({i,s:'chat'+i});fetch('/b?chat=1')".into(),
        ),
        "/feed" => {
            let items: String = (0..2000)
                .map(|i| format!("<div class=item style=\"height:{}px;margin:8px;padding:8px;border:1px solid #ccc\"><h3>Post {i}</h3><p>{}</p></div>", 200 + (i % 5) * 40, "Some feed text that a real post would carry. ".repeat(8)))
                .collect();
            (html, String::new(), page("Feed", &items))
        }
        "/gmail" => (
            html,
            String::new(),
            page(
                "Mail",
                "<div role=navigation><div id=meet aria-label=Meet>Meet</div><div id=mail aria-label=Inbox>Inbox</div></div>\
                 <script>window.addChat=()=>{for(let i=0;i<2;i++){const f=document.createElement('iframe');f.src='/chat-frame'+i;document.body.appendChild(f)}}</script>",
            ),
        ),
        "/chat-frame0" | "/chat-frame1" => (
            html,
            String::new(),
            page("Chat", &format!("<script>window.big=new Float64Array(2_500_000).fill(1);fetch('/b?chatframe={route}')</script>")),
        ),
        "/okscript.js" => ("text/javascript", String::new(), "/* ok */".into()),
        "/dl" => (
            "application/octet-stream",
            "Content-Disposition: attachment; filename=\"qa-download.txt\"\r\n".into(),
            "onyx self test download\n".into(),
        ),
        "/media" => (
            html,
            String::new(),
            page(
                "Media",
                "<audio id=a src=/tone.wav loop></audio><script>const a=document.getElementById('a');a.play().catch(e=>fetch('/b?playerr='+e.name));</script>",
            ),
        ),
        // Password manager test pages (see `pw_skeleton.rs`). Forms post to their own origin.
        "/login-form" => (html, String::new(), page("Sign in", LOGIN_FORM)),
        "/login-xhr" => (html, String::new(), page("Sign in", &xhr_login("assign"))),
        "/login-formless" => (html, String::new(), page("Sign in", &xhr_login("formless"))),
        "/login-xhr-error" => (html, String::new(), page("Sign in", &xhr_login("error"))),
        "/login-empty-error" => (html, String::new(), page("Sign in", &xhr_login("empty"))),
        // Same as /login-xhr, but navigates to the other listener as `localhost` (another site, so WebKit swaps the web process) (`?p=<its port>`).
        "/login-xhr-cross" => {
            let p: u16 = query.strip_prefix("p=").and_then(|p| p.parse().ok()).unwrap_or(0);
            let body = xhr_login("assign").replace("location.assign('/welcome')", &format!("location.assign('http://localhost:{p}/welcome')"));
            (html, String::new(), page("Sign in", &body))
        }
        "/welcome" => (html, String::new(), page("Welcome", "<p>welcome</p>")),
        "/login-post" => {
            let user = form_value(post, "username");
            (html, String::new(), page("Signed in", &format!("<p id=who>welcome {}</p>", escape(&user))))
        }
        // The other listener's login form in an iframe: `?p=<its port>`.
        "/login-iframe" => {
            let p: u16 = query.strip_prefix("p=").and_then(|p| p.parse().ok()).unwrap_or(0);
            let body = format!("<iframe id=f src=\"http://127.0.0.1:{p}/login-form\" width=500 height=300></iframe>");
            (html, String::new(), page("Framed sign in", &body))
        }
        // A visible form plus password fields a person cannot see: they must never be filled.
        "/hidden-trap" => (
            html,
            String::new(),
            page(
                "Hidden trap",
                "<form id=f method=post action=/login-post>\
                 <input name=username autocomplete=username> <input type=password name=password autocomplete=current-password>\
                 <input type=password name=trap1 style=\"display:none\">\
                 <input type=password name=trap2 style=\"position:absolute;left:-9999px\">\
                 <input type=password name=trap3 style=\"opacity:0;width:0;height:0\">\
                 <button>Sign in</button></form>",
            ),
        ),
        "/state" => (
            html,
            String::new(),
            page(
                "State",
                "<input id=t type=text><textarea id=ta></textarea><div id=ce contenteditable style=\"min-height:30px;border:1px solid\"></div>\
                 <input id=pw type=password><input id=cc autocomplete=cc-number>\
                 <input id=sp type=password><input id=cvv type=tel><input id=off autocomplete=off>\
                 <input id=pre type=email value=\"a@b.test\">\
                 <audio id=a src=/tone.wav preload=auto controls></audio>",
            ),
        ),
        "/zoom" => (
            html,
            String::new(),
            page("Zoom", "<script>fetch('/b?dpr='+devicePixelRatio)</script>"),
        ),
        _ => (html, String::new(), page("Self test", "<p>ok</p>")),
    }
}

/// A plain PDF of `pages` pages, each with `lines` lines of text ("needle-pdf page N line M"),
/// ASCII only, with a correct cross-reference table.
pub fn sample_pdf(pages: usize, lines: usize) -> String {
    let mut objects: Vec<String> = Vec::new();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
    objects.push(format!("<< /Type /Pages /Kids [{}] /Count {pages} >>", kids.join(" ")));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for i in 0..pages {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
            5 + 2 * i
        ));
        let mut text = String::from("BT /F1 14 Tf 16 TL 72 740 Td\n");
        for l in 0..lines {
            text.push_str(&format!("(needle-pdf page {} line {l}) Tj T*\n", i + 1));
        }
        text.push_str("ET");
        objects.push(format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()));
    }
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (n, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{body}\nendobj\n", n + 1));
    }
    let xref = out.len();
    out.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
    for o in offsets {
        out.push_str(&format!("{o:010} 00000 n \n"));
    }
    out.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1));
    out
}

/// Two seconds of silence, 8-bit mono at 8 kHz. WebKit reports a playing audio element as
/// playing audio whatever its samples are, so the media checks still work, and a page whose
/// mute a check flips (or that slips past the harness's mute) can never be heard.
fn tone() -> Vec<u8> {
    let n = 16_000u32;
    let mut v = Vec::with_capacity(44 + n as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + n).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&8000u32.to_le_bytes());
    v.extend_from_slice(&8000u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&8u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&n.to_le_bytes());
    // 128 is the zero line of 8-bit audio.
    v.resize(44 + n as usize, 128);
    v
}
