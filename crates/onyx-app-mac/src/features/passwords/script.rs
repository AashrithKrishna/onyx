//! The page side of fill and save. `resources/passwords/page.js` runs at document start in every
//! frame, in its own isolated content world, and reports through one message handler: which
//! forms are there (never values), a trusted click or focus in a field ("wants fill menu"), and
//! the typed username and password once on submit. This file is the app side: a strict schema,
//! size and rate limits, the origin taken ONLY from WebKit's frame info, and the Rust callbacks
//! the UI wires up. `fill` sends values back into one frame, as call arguments.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2_web_kit::WKFrameInfo;
use onyx_engine_webkit::{FrameMessage, FrameOrigin, JsArg, TweakScripts, UserScriptSpec, WebKitPage};
use onyx_engine_webkit::{ScriptWorld, frame_origin};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use uuid::Uuid;
use zeroize::Zeroize;

/// The isolated content world the script and its message handler live in.
pub const WORLD: &str = "OnyxPasswords";
/// The message handler's name in that world.
pub const HANDLER: &str = "onyxPasswords";

const PAGE_JS: &str = include_str!("../../../resources/passwords/page.js");
const FILL_JS: &str = include_str!("../../../resources/passwords/fill.js");

/// Longest message body taken at all.
const MAX_BODY: usize = 8 * 1024;
const MAX_USER: usize = 512;
const MAX_PASS: usize = 1024;
/// Messages one frame may send per second.
const RATE_PER_SEC: u32 = 20;

/// What a form is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormKind {
    Login,
    NewPassword,
    /// A change-password form (a current and a new password).
    Change,
    /// The first step of a two-step login: a username and no password field.
    UsernameOnly,
}

/// The field a person put the cursor in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Username,
    Password,
    NewPassword,
}

/// A form on the page. No values, ever.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormInfo {
    pub kind: FormKind,
    pub has_username: bool,
    /// Where the form posts to (an origin such as "https://pay.example") when that is not the
    /// page's own site (a different scheme, port or registrable domain), else empty. The page
    /// reports the resolved action (honouring `<base>` and a button's `formaction`); the site
    /// comparison happens here, with the public suffix list.
    pub action_host: String,
}

/// A field's rectangle in the frame's viewport coordinates (CSS pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// What a person typed into a form they submitted.
#[derive(Debug)]
pub struct SaveCandidate {
    pub username: SecretString,
    /// The password to save (the new one on a change-password or sign-up form).
    pub password: SecretString,
    /// The current password of a change-password form.
    pub old_password: Option<SecretString>,
}

/// The frame a message came from: its origin as WebKit reports it, the frame itself (to fill
/// it later) and the per-document nonce its script made (to pass back to `fill`).
#[derive(Clone)]
pub struct Frame {
    pub info: Retained<WKFrameInfo>,
    pub origin: FrameOrigin,
    pub nonce: String,
}

impl Frame {
    /// `scheme://host[:port]` as `location.origin` writes it.
    pub fn origin_string(&self) -> String {
        origin_string(&self.origin)
    }
}

/// What the UI wires up. Every method does nothing by default.
#[allow(unused_variables, reason = "default no-ops name their arguments for the implementer")]
pub trait Callbacks {
    /// The frame has these login-ish forms (sent again when they change).
    fn form_present(&self, tab: Uuid, frame: &Frame, forms: &[FormInfo]) {}
    /// A person clicked or tabbed into a visible login field, or (`auto`) a sign-in form just
    /// appeared.
    fn fill_menu_wanted(&self, tab: Uuid, frame: &Frame, field: FieldKind, rect: Rect, auto: bool) {}
    /// A login form was submitted (once per submit).
    fn save_candidate(&self, tab: Uuid, frame: &Frame, candidate: SaveCandidate) {}
    /// The username of a two-step login's first step was submitted.
    fn username_step(&self, tab: Uuid, frame: &Frame, username: SecretString) {}
}

/// A parsed, validated message (secrets already wrapped).
#[derive(Debug)]
pub enum Event {
    Forms(Vec<FormInfo>),
    Menu(FieldKind, Rect, bool),
    Save(SaveCandidate),
    Step(SecretString),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FormMsg {
    k: String,
    u: bool,
    a: String,
}

#[derive(Deserialize)]
#[serde(tag = "t", deny_unknown_fields)]
enum Msg {
    #[serde(rename = "forms")]
    Forms { o: String, n: String, forms: Vec<FormMsg> },
    #[serde(rename = "menu")]
    Menu { o: String, n: String, f: String, x: f64, y: f64, w: f64, h: f64, #[serde(default)] auto: bool },
    #[serde(rename = "save")]
    Save { o: String, n: String, u: String, p: String, op: Option<String> },
    #[serde(rename = "step")]
    Step { o: String, n: String, u: String },
}

/// `scheme://host[:port]` as `location.origin` writes it (the default port is left out).
pub fn origin_string(o: &FrameOrigin) -> String {
    let host = if o.host.contains(':') { format!("[{}]", o.host) } else { o.host.clone() };
    if o.port > 0 { format!("{}://{host}:{}", o.scheme, o.port) } else { format!("{}://{host}", o.scheme) }
}

/// The action origin the page reported, shown only if it is not the page's own site. Same
/// scheme and port with the same registrable domain (or the same host) is the same site; an
/// http action from an https page, another port or another domain is cross-site. A value that
/// is not an http(s) origin is refused. The shown text is the parsed origin, never the raw string.
fn cross_site_action(page: &FrameOrigin, action: &str) -> Result<String, Refused> {
    if action.is_empty() {
        return Ok(String::new());
    }
    let act = onyx_passwords::origin::Origin::parse(action).map_err(|_| Refused::Schema)?;
    let me = onyx_passwords::origin::Origin::from_parts(&page.scheme, &page.host, page.port).map_err(|_| Refused::Opaque)?;
    Ok(if onyx_passwords::origin::match_tier(&me, &act).is_some() { String::new() } else { act.to_string() })
}

/// Why a message was dropped.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Opaque,
    TooBig,
    Schema,
    OriginMismatch,
}

/// Validates `body` from the frame whose origin WebKit says is `origin`. Returns the event and
/// the frame's nonce.
pub fn parse(body: &str, origin: &FrameOrigin) -> Result<(Event, String), Refused> {
    if !matches!(origin.scheme.as_str(), "http" | "https") || origin.host.is_empty() {
        return Err(Refused::Opaque);
    }
    if body.len() > MAX_BODY {
        return Err(Refused::TooBig);
    }
    let msg: Msg = serde_json::from_str(body).map_err(|_| Refused::Schema)?;
    let (claimed, nonce, event) = match msg {
        Msg::Forms { o, n, forms } => {
            if forms.len() > 8 {
                return Err(Refused::Schema);
            }
            let mut out = Vec::new();
            for f in forms {
                let kind = match f.k.as_str() {
                    "login" => FormKind::Login,
                    "new_password" => FormKind::NewPassword,
                    "change" => FormKind::Change,
                    "username_only" => FormKind::UsernameOnly,
                    _ => return Err(Refused::Schema),
                };
                if f.a.len() > 255 {
                    return Err(Refused::Schema);
                }
                out.push(FormInfo { kind, has_username: f.u, action_host: cross_site_action(origin, &f.a)? });
            }
            (o, n, Event::Forms(out))
        }
        Msg::Menu { o, n, f, x, y, w, h, auto } => {
            let field = match f.as_str() {
                "user" => FieldKind::Username,
                "pass" => FieldKind::Password,
                "new_pass" => FieldKind::NewPassword,
                _ => return Err(Refused::Schema),
            };
            if ![x, y, w, h].iter().all(|v| v.is_finite() && v.abs() < 1.0e6) || w < 0.0 || h < 0.0 {
                return Err(Refused::Schema);
            }
            (o, n, Event::Menu(field, Rect { x, y, w, h }, auto))
        }
        Msg::Save { o, n, u, p, op } => {
            let old = op.filter(|s| !s.is_empty());
            if u.len() > MAX_USER || p.is_empty() || p.len() > MAX_PASS || old.as_ref().is_some_and(|s| s.len() > MAX_PASS) {
                return Err(Refused::Schema);
            }
            let candidate = SaveCandidate {
                username: SecretString::from(u),
                password: SecretString::from(p),
                old_password: old.map(SecretString::from),
            };
            (o, n, Event::Save(candidate))
        }
        Msg::Step { o, n, u } => {
            if u.is_empty() || u.len() > MAX_USER {
                return Err(Refused::Schema);
            }
            (o, n, Event::Step(SecretString::from(u)))
        }
    };
    // The page's own claim must agree with WebKit's; the nonce is 32 hex characters.
    if claimed != origin_string(origin) {
        return Err(Refused::OriginMismatch);
    }
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Refused::Schema);
    }
    Ok((event, nonce))
}

/// A per-frame message budget: at most `RATE_PER_SEC` in any second.
#[derive(Default)]
pub struct RateLimit {
    frames: HashMap<String, (Instant, u32)>,
}

impl RateLimit {
    pub fn allow(&mut self, key: &str, now: Instant) -> bool {
        if self.frames.len() > 256 {
            self.frames.clear();
        }
        let e = self.frames.entry(key.to_owned()).or_insert((now, 0));
        if now.duration_since(e.0) >= Duration::from_secs(1) {
            *e = (now, 0);
        }
        e.1 += 1;
        e.1 <= RATE_PER_SEC
    }
}

/// Installs the page script and its handler on `page` (the tab `tab`). Keep the returned table.
pub fn install(page: &WebKitPage, tab: Uuid, callbacks: Rc<dyn Callbacks>) -> TweakScripts {
    let scripts = page.tweak_scripts();
    scripts.set(&[UserScriptSpec {
        id: "passwords".into(),
        source: PAGE_JS.into(),
        world: ScriptWorld::Isolated(WORLD.into()),
        at_start: true,
        main_frame_only: false,
    }]);
    let limit = RefCell::new(RateLimit::default());
    page.install_frame_message_handler(
        HANDLER,
        WORLD,
        Rc::new(move |m: FrameMessage| {
            let Some(body) = m.body else { return };
            let origin = frame_origin(&m.frame);
            let key = format!("{}#{}", origin_string(&origin), origin.is_main_frame);
            if !limit.borrow_mut().allow(&key, Instant::now()) {
                return;
            }
            let Ok((event, nonce)) = parse(&body, &origin) else { return };
            let frame = Frame { info: m.frame, origin, nonce };
            match event {
                Event::Forms(f) => callbacks.form_present(tab, &frame, &f),
                Event::Menu(field, rect, auto) => callbacks.fill_menu_wanted(tab, &frame, field, rect, auto),
                Event::Save(c) => callbacks.save_candidate(tab, &frame, c),
                Event::Step(u) => callbacks.username_step(tab, &frame, u),
            }
        }),
    );
    scripts
}

/// What a fill attempt did. Never holds a value.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct FillOutcome {
    pub ok: bool,
    /// Why it was refused: "origin", "nonce", "no_form", "action_host", "nothing", "no_script"
    /// or "script_error".
    pub reason: Option<String>,
    /// The host the form posts to, when `reason` is "action_host".
    pub action_host: Option<String>,
    /// "user" and/or "pass".
    #[serde(default)]
    pub filled: Vec<String>,
}

/// Fills `frame` only, and only if its own `location.origin` is `origin_expected` and its
/// document's nonce is `nonce`. Fills visible fields only. A form that posts to another host is
/// reported (`action_host`) and left alone unless `allow_cross_action`.
#[allow(clippy::too_many_arguments, reason = "one call carries everything the page re-checks")]
pub fn fill(
    page: &WebKitPage,
    frame: &WKFrameInfo,
    origin_expected: &str,
    nonce: &str,
    username: &SecretString,
    password: &SecretString,
    allow_cross_action: bool,
    done: Box<dyn FnOnce(FillOutcome)>,
) {
    let mut args = [
        ("expected", JsArg::Str(origin_expected.into())),
        ("nonce", JsArg::Str(nonce.into())),
        ("username", JsArg::Str(username.expose_secret().into())),
        ("password", JsArg::Str(password.expose_secret().into())),
        ("allowCross", JsArg::Bool(allow_cross_action)),
    ];
    page.call_async_js_in_frame(
        frame,
        WORLD,
        FILL_JS,
        &args,
        Box::new(move |r| {
            let out = r.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| FillOutcome {
                reason: Some("script_error".into()),
                ..Default::default()
            });
            done(out);
        }),
    );
    for (_, a) in &mut args {
        if let JsArg::Str(s) = a {
            s.zeroize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: &str = "0123456789abcdef0123456789abcdef";

    fn origin(port: i64) -> FrameOrigin {
        FrameOrigin { scheme: "http".into(), host: "127.0.0.1".into(), port, is_main_frame: true }
    }

    fn msg(rest: &str) -> String {
        format!(r#"{{"o":"http://127.0.0.1:80","n":"{N}",{rest}}}"#)
    }

    #[test]
    fn forms_parse_and_carry_no_values() {
        let b = msg(r#""t":"forms","forms":[{"k":"login","u":true,"a":""}]"#);
        let (e, n) = parse(&b, &origin(80)).unwrap();
        assert_eq!(n, N);
        let Event::Forms(f) = e else { panic!() };
        assert_eq!(f, vec![FormInfo { kind: FormKind::Login, has_username: true, action_host: String::new() }]);
        // A value smuggled into a forms message is refused by the schema.
        let b = msg(r#""t":"forms","forms":[{"k":"login","u":true,"a":"","v":"secret"}]"#);
        assert_eq!(parse(&b, &origin(80)).unwrap_err(), Refused::Schema);
        let b = msg(r#""t":"forms","forms":[],"p":"secret""#);
        assert_eq!(parse(&b, &origin(80)).unwrap_err(), Refused::Schema);
    }

    #[test]
    fn action_site_check_treats_scheme_port_and_domain_changes_as_cross_site() {
        let page = FrameOrigin { scheme: "https".into(), host: "www.example.com".into(), port: 0, is_main_frame: true };
        let act = |a: &str| {
            let b = format!(r#"{{"o":"https://www.example.com","n":"{N}","t":"forms","forms":[{{"k":"login","u":true,"a":"{a}"}}]}}"#);
            let Event::Forms(f) = parse(&b, &page).unwrap().0 else { panic!() };
            f[0].action_host.clone()
        };
        assert_eq!(act(""), "");
        assert_eq!(act("https://www.example.com"), "");
        assert_eq!(act("https://login.example.com"), "", "same registrable domain");
        assert_eq!(act("http://www.example.com"), "http://www.example.com", "downgrade");
        assert_eq!(act("https://www.example.com:8443"), "https://www.example.com:8443", "port change");
        assert_eq!(act("https://evil.test"), "https://evil.test");
        let b = format!(r#"{{"o":"https://www.example.com","n":"{N}","t":"forms","forms":[{{"k":"login","u":true,"a":"javascript:x"}}]}}"#);
        assert_eq!(parse(&b, &page).unwrap_err(), Refused::Schema);
    }

    #[test]
    fn origin_comes_from_webkit_not_the_page() {
        let b = msg(r#""t":"menu","f":"pass","x":1,"y":2,"w":3,"h":4"#);
        assert!(parse(&b, &origin(80)).is_ok());
        assert_eq!(parse(&b, &origin(81)).unwrap_err(), Refused::OriginMismatch);
    }

    #[test]
    fn opaque_origins_are_refused() {
        let b = msg(r#""t":"step","u":"ash""#);
        for (scheme, host) in [("", ""), ("about", ""), ("data", ""), ("http", ""), ("file", "x")] {
            let o = FrameOrigin { scheme: scheme.into(), host: host.into(), port: 80, is_main_frame: true };
            assert_eq!(parse(&b, &o).unwrap_err(), Refused::Opaque, "{scheme}");
        }
    }

    #[test]
    fn size_limits_and_bad_values() {
        let big = "x".repeat(MAX_PASS + 1);
        let b = msg(&format!(r#""t":"save","u":"a","p":"{big}""#));
        assert_eq!(parse(&b, &origin(80)).unwrap_err(), Refused::Schema);
        let b = msg(r#""t":"save","u":"a","p":"""#);
        assert_eq!(parse(&b, &origin(80)).unwrap_err(), Refused::Schema);
        assert_eq!(parse(&"y".repeat(MAX_BODY + 1), &origin(80)).unwrap_err(), Refused::TooBig);
        let b = msg(r#""t":"menu","f":"pass","x":1e9,"y":2,"w":3,"h":4"#);
        assert_eq!(parse(&b, &origin(80)).unwrap_err(), Refused::Schema);
        let b = r#"{"o":"http://127.0.0.1:80","n":"short","t":"step","u":"a"}"#.to_owned();
        assert_eq!(parse(&b, &origin(80)).unwrap_err(), Refused::Schema);
        let b = msg(r#""t":"nope""#);
        assert_eq!(parse(&b, &origin(80)).unwrap_err(), Refused::Schema);
    }

    #[test]
    fn save_values_are_secret_in_debug() {
        let b = msg(r#""t":"save","u":"ash","p":"pw-test-1","op":"old-pw""#);
        let (e, _) = parse(&b, &origin(80)).unwrap();
        let shown = format!("{e:?}");
        assert!(!shown.contains("pw-test-1") && !shown.contains("old-pw"), "{shown}");
    }

    #[test]
    fn origin_strings_match_location_origin() {
        assert_eq!(origin_string(&origin(0)), "http://127.0.0.1");
        assert_eq!(origin_string(&origin(8080)), "http://127.0.0.1:8080");
        let v6 = FrameOrigin { scheme: "https".into(), host: "::1".into(), port: 0, is_main_frame: false };
        assert_eq!(origin_string(&v6), "https://[::1]");
    }

    #[test]
    fn rate_limit_is_per_frame_per_second() {
        let mut r = RateLimit::default();
        let t = Instant::now();
        assert!((0..RATE_PER_SEC).all(|_| r.allow("a", t)));
        assert!(!r.allow("a", t));
        assert!(r.allow("b", t));
        assert!(r.allow("a", t + Duration::from_secs(1)));
    }
}
