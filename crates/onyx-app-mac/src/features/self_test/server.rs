//! A tiny local web server for the self-test: pages that report what happened to it.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Default)]
pub struct Hit {
    pub path: String,
    pub cookie: Option<String>,
    pub at: Option<std::time::Instant>,
}

pub type Hits = Arc<Mutex<Vec<Hit>>>;

/// Starts the server on a free 127.0.0.1 port; returns it and the shared hit log.
pub fn start() -> Option<(u16, Hits)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let hits: Hits = Arc::default();
    let log = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || handle(stream, &log));
        }
    });
    Some((port, hits))
}

fn handle(mut s: TcpStream, log: &Hits) {
    let mut buf = [0u8; 8192];
    let n = s.read(&mut buf).unwrap_or(0);
    let head = String::from_utf8_lossy(&buf[..n]).to_string();
    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
    let cookie = head
        .lines()
        .find_map(|l| {
            l.strip_prefix("Cookie: ")
                .or_else(|| l.strip_prefix("cookie: "))
        })
        .map(|c| c.trim().to_string());
    log.lock().unwrap().push(Hit {
        path: path.clone(),
        cookie,
        at: Some(std::time::Instant::now()),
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
    let (ctype, extra, body) = respond(route, query);
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(reply.as_bytes());
    let _ = s.write_all(body.as_bytes());
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=utf-8><title>{title}</title></head>\
         <body style=\"font:20px sans-serif;padding:30px\"><h1>{title}</h1>{body}</body></html>"
    )
}

fn respond(route: &str, query: &str) -> (&'static str, String, String) {
    let html = "text/html; charset=utf-8";
    match route {
        "/setck" => (
            html,
            format!("Set-Cookie: qa={query}; Path=/; Max-Age=3600\r\n"),
            page("Cookie set", &format!("<p>qa={query}</p>")),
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
        "/imgs" => (
            html,
            String::new(),
            page(
                "Pictures",
                "<script>for(let i=0;i<10;i++){const c=document.createElement('canvas');c.width=1600;c.height=1000;c.style.width='320px';const g=c.getContext('2d');for(let y=0;y<1000;y+=20)for(let x=0;x<1600;x+=20){g.fillStyle='hsl('+((x+y+i*40)%360)+',60%,50%)';g.fillRect(x,y,20,20)}const im=new Image();im.src=c.toDataURL('image/png');document.body.appendChild(im)}</script>",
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

/// Two seconds of 440 Hz, 8-bit mono at 8 kHz.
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
    for i in 0..n {
        let x = (f64::from(i) * 440.0 * std::f64::consts::TAU / 8000.0).sin();
        v.push((128.0 + 100.0 * x) as u8);
    }
    v
}
