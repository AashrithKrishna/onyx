//! The controllers' delegate: native messaging (one-shot messages and ports), popups, and the
//! app's windows. Ported from the native-messaging part of Nook's
//! `ExtensionManager+Delegate.swift`.
//!
//! Native messages go to a host only after `native::resolve` (known host, manifest that lists
//! the extension, binary signed by the host's team). With no host, Bitwarden's own extension
//! gets the biometric handler; everyone else gets Chrome's "not found" error.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use block2::{DynBlock, RcBlock};
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSError, NSJSONReadingOptions, NSJSONSerialization,
    NSJSONWritingOptions, NSLocalizedDescriptionKey, NSString,
};
use objc2_web_kit::{
    WKWebExtensionAction, WKWebExtensionContext, WKWebExtensionController,
    WKWebExtensionControllerDelegate, WKWebExtensionMessagePort,
    WKWebExtensionMessagePortErrorDomain, WKWebExtensionPermissionNativeMessaging,
    WKWebExtensionWindow,
};
use serde_json::Value;

use crate::registry::Registry;
use crate::{biometric, native, platform};

/// Chrome's error text when a host can't be reached.
pub const NOT_FOUND: &str = "Specified native messaging host not found.";
const ONE_SHOT_TIMEOUT: Duration = Duration::from_secs(5);

/// What the app shows for the extensions. Every method has a default, so a headless user (the
/// probe) needs none of them.
pub trait Ui {
    /// Show `action`'s popup web view. Return false if it can't be shown.
    fn present_popup(&self, _action: &WKWebExtensionAction) -> bool {
        false
    }
    /// The windows `controller`'s extensions can see, focused one first.
    fn windows(
        &self,
        _controller: &WKWebExtensionController,
    ) -> Vec<Retained<ProtocolObject<dyn WKWebExtensionWindow>>> {
        Vec::new()
    }
}

type ReplyBlock = RcBlock<dyn Fn(*mut AnyObject, *mut NSError)>;

thread_local! {
    static UI: RefCell<Option<Rc<dyn Ui>>> = const { RefCell::new(None) };
    static NEXT: Cell<u64> = const { Cell::new(1) };
    static REPLIES: RefCell<HashMap<u64, ReplyBlock>> = RefCell::default();
    static PORTS: RefCell<HashMap<u64, Port>> = RefCell::default();
}

/// Sets the app's UI hooks (main thread).
pub fn set_ui(ui: Rc<dyn Ui>) {
    UI.with(|u| *u.borrow_mut() = Some(ui));
}

fn ui() -> Option<Rc<dyn Ui>> {
    UI.with(|u| u.borrow().clone())
}

fn next_id() -> u64 {
    NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    })
}

fn log_store() -> &'static Mutex<Vec<String>> {
    static LOG: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    LOG.get_or_init(Mutex::default)
}

fn log(line: String) {
    eprintln!("onyx extensions: {line}");
    if let Ok(mut l) = log_store().lock() {
        l.push(line);
    }
}

/// What the delegate saw, oldest first (for the probe and diagnostics).
pub fn delegate_log() -> Vec<String> {
    log_store().lock().map(|l| l.clone()).unwrap_or_default()
}

/// Where a caller's messages for a host go.
#[derive(Clone, Debug)]
enum Route {
    Host(native::Host),
    Biometric,
    NotFound,
}

#[derive(Clone, Debug)]
struct Caller {
    extension_id: String,
    host: String,
    store_verified: bool,
}

fn route_cache() -> &'static Mutex<HashMap<(String, String), Route>> {
    static CACHE: OnceLock<Mutex<HashMap<(String, String), Route>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// Drops cached native-messaging route decisions so newly approved or revoked hosts take effect
/// immediately without restarting Onyx.
pub fn clear_route_cache() {
    if let Ok(mut m) = route_cache().lock() {
        m.clear();
    }
}

/// `native::resolve` (which runs codesign) then the biometric fallback. Blocking; cached per
/// (extension, host) so a polling extension doesn't re-check every time.
fn route(c: &Caller) -> Route {
    let cache = route_cache();
    let key = (c.extension_id.clone(), c.host.clone());
    if let Some(r) = cache.lock().ok().and_then(|m| m.get(&key).cloned()) {
        return r;
    }
    // The manifest's allowed origin names a Chrome ID; only a store install may claim one.
    let found = if c.store_verified {
        native::resolve(&c.host, &c.extension_id)
    } else {
        Err(native::HostError::NotAllowed)
    };
    let r = match found {
        Ok(h) => Route::Host(h),
        Err(e) => {
            log(format!("{} -> {}: {e}", c.extension_id, c.host));
            if c.host == biometric::APPLICATION_ID
                && biometric::allowed(&c.extension_id, c.store_verified)
            {
                Route::Biometric
            } else {
                Route::NotFound
            }
        }
    };
    log(format!("{} -> {}: {r:?}", c.extension_id, c.host));
    if let Ok(mut m) = cache.lock() {
        m.insert(key, r.clone());
    }
    r
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn origin(extension_id: &str) -> String {
    format!("chrome-extension://{extension_id}/")
}

/// Runs `f` on the main queue (from a worker thread).
fn to_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        f(MainThreadMarker::new().expect("main queue runs on the main thread"))
    });
}

/// One request and one reply, as `chrome.runtime.sendNativeMessage` does it.
fn run_once(host: &native::Host, origin: &str, msg: &Value) -> Result<Value, String> {
    let mut child = Command::new(&host.binary)
        .arg(origin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(native::read_frame(&mut stdout));
    });
    let wrote = stdin.write_all(&native::frame(msg.to_string().as_bytes()));
    drop(stdin);
    let reply = rx.recv_timeout(ONE_SHOT_TIMEOUT);
    let _ = child.kill();
    let _ = child.wait();
    wrote.map_err(|e| e.to_string())?;
    match reply {
        Ok(Ok(Some(bytes))) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Ok(Ok(None)) => Err("host closed without a reply".into()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("host timed out".into()),
    }
}

/// An open `connectNative` port.
struct Port {
    port: Retained<WKWebExtensionMessagePort>,
    /// Frames for the host's stdin; `None` while routing or for the biometric handler.
    to_host: Option<mpsc::Sender<Vec<u8>>>,
}

fn to_json(obj: &AnyObject) -> Option<Value> {
    // SAFETY: WebKit hands us JSON-serializable Foundation objects.
    let data = unsafe {
        NSJSONSerialization::dataWithJSONObject_options_error(
            obj,
            NSJSONWritingOptions::FragmentsAllowed,
        )
    }
    .ok()?;
    serde_json::from_slice(&data.to_vec()).ok()
}

fn from_json(v: &Value) -> Option<Retained<AnyObject>> {
    let data = NSData::with_bytes(v.to_string().as_bytes());
    NSJSONSerialization::JSONObjectWithData_options_error(
        &data,
        NSJSONReadingOptions::FragmentsAllowed,
    )
    .ok()
}

fn error(text: &str) -> Retained<NSError> {
    let text = NSString::from_str(text);
    let value: &AnyObject = text.as_ref();
    // SAFETY: an immutable extern static holding the key.
    let key: &NSString = unsafe { NSLocalizedDescriptionKey };
    let info = NSDictionary::<NSString, AnyObject>::from_slices(&[key], &[value]);
    // SAFETY: a valid domain and a string-valued user-info dictionary.
    unsafe {
        NSError::errorWithDomain_code_userInfo(WKWebExtensionMessagePortErrorDomain, 1, Some(&info))
    }
}

fn reply(id: u64, result: Result<Value, String>) {
    let Some(block) = REPLIES.with(|r| r.borrow_mut().remove(&id)) else {
        return;
    };
    match result.ok().and_then(|v| from_json(&v)) {
        Some(obj) => block.call((
            Retained::as_ptr(&obj) as *mut AnyObject,
            std::ptr::null_mut(),
        )),
        None => {
            let e = error(NOT_FOUND);
            block.call((std::ptr::null_mut(), Retained::as_ptr(&e) as *mut NSError));
        }
    }
}

fn send_to_port(id: u64, msg: Value) {
    let Some(port) = PORTS.with(|p| p.borrow().get(&id).map(|p| p.port.clone())) else {
        return;
    };
    if let Some(obj) = from_json(&msg) {
        // SAFETY: a JSON object from NSJSONSerialization, on the main thread.
        unsafe { port.sendMessage_completionHandler(Some(&obj), None) };
    }
}

fn close_port(id: u64, why: Option<&str>) {
    let Some(p) = PORTS.with(|p| p.borrow_mut().remove(&id)) else {
        return;
    };
    // SAFETY: main-thread calls on a live port.
    unsafe {
        match why {
            Some(text) => p.port.disconnectWithError(Some(&error(text))),
            None => p.port.disconnect(),
        }
    }
}

/// Starts the host for port `id` and pumps its stdout into the port. Worker thread.
fn start_host(id: u64, host: &native::Host, origin: &str) -> Result<mpsc::Sender<Vec<u8>>, String> {
    let mut child = Command::new(&host.binary)
        .arg(origin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    // Writer: owns the child, so closing the port (dropping the sender) ends the host.
    std::thread::spawn(move || {
        for msg in rx {
            if stdin.write_all(&native::frame(&msg)).is_err() {
                break;
            }
        }
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
    });
    std::thread::spawn(move || {
        loop {
            match native::read_frame(&mut stdout) {
                Ok(Some(bytes)) => match serde_json::from_slice::<Value>(&bytes) {
                    Ok(v) => to_main(move |_| send_to_port(id, v)),
                    Err(e) => log(format!("host sent bad JSON: {e}")),
                },
                Ok(None) => break,
                Err(e) => {
                    log(format!("host read failed: {e}"));
                    break;
                }
            }
        }
        to_main(move |_| close_port(id, None));
    });
    Ok(tx)
}

/// A biometric command off the main thread (Touch ID blocks), answered on the main thread.
fn biometric_reply(msg: Value, done: impl FnOnce(Option<Value>) + Send + 'static) {
    std::thread::spawn(move || {
        let r = biometric::handle(&msg, &platform::TouchId, now_ms());
        to_main(move |_| done(r));
    });
}

pub struct Ivars {
    registry: Rc<RefCell<Registry>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxExtensionDelegate"]
    #[ivars = Ivars]
    pub struct OnyxExtensionDelegate;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for OnyxExtensionDelegate {}

    // SAFETY: the method signatures match WKWebExtensionControllerDelegate.
    unsafe impl WKWebExtensionControllerDelegate for OnyxExtensionDelegate {
        #[unsafe(method(webExtensionController:sendMessage:toApplicationWithIdentifier:forExtensionContext:replyHandler:))]
        fn send_message(
            &self,
            _controller: &WKWebExtensionController,
            message: &AnyObject,
            application: Option<&NSString>,
            context: &WKWebExtensionContext,
            reply_handler: &DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>,
        ) {
            let id = next_id();
            REPLIES.with(|r| r.borrow_mut().insert(id, reply_handler.copy()));
            let (Some(caller), Some(msg)) = (self.caller(context, application), to_json(message))
            else {
                reply(id, Err(NOT_FOUND.into()));
                return;
            };
            log(format!(
                "sendNativeMessage {} -> {}",
                caller.extension_id, caller.host
            ));
            std::thread::spawn(move || {
                let result = match route(&caller) {
                    Route::Host(h) => run_once(&h, &origin(&caller.extension_id), &msg),
                    Route::Biometric => biometric::handle(&msg, &platform::TouchId, now_ms())
                        .ok_or_else(|| "unknown biometric command".to_owned()),
                    Route::NotFound => Err(NOT_FOUND.into()),
                };
                if let Err(e) = &result {
                    log(format!("{} -> {}: {e}", caller.extension_id, caller.host));
                }
                to_main(move |_| reply(id, result));
            });
        }

        #[unsafe(method(webExtensionController:connectUsingMessagePort:forExtensionContext:completionHandler:))]
        fn connect(
            &self,
            _controller: &WKWebExtensionController,
            port: &WKWebExtensionMessagePort,
            context: &WKWebExtensionContext,
            completion: &DynBlock<dyn Fn(*mut NSError)>,
        ) {
            // SAFETY: property getter on a live port, on the main thread.
            let application = unsafe { port.applicationIdentifier() };
            let Some(caller) = self.caller(context, application.as_deref()) else {
                let e = error(NOT_FOUND);
                completion.call((Retained::as_ptr(&e) as *mut NSError,));
                return;
            };
            log(format!(
                "connectNative {} -> {}",
                caller.extension_id, caller.host
            ));
            let id = next_id();
            PORTS.with(|p| {
                p.borrow_mut().insert(
                    id,
                    Port {
                        port: port.retain(),
                        to_host: None,
                    },
                )
            });
            let handler = RcBlock::new(move |msg: *mut AnyObject, _err: *mut NSError| {
                // SAFETY: WebKit passes a valid message object or nil.
                let Some(msg) = (unsafe { msg.as_ref() }).and_then(to_json) else {
                    return;
                };
                let to_host = PORTS.with(|p| p.borrow().get(&id).map(|p| p.to_host.clone()));
                match to_host {
                    Some(Some(tx)) => {
                        let _ = tx.send(msg.to_string().into_bytes());
                    }
                    Some(None) => biometric_reply(msg, move |r| match r {
                        Some(v) => send_to_port(id, v),
                        None => log("biometric handler: unknown command on port".into()),
                    }),
                    None => {}
                }
            });
            let closed = RcBlock::new(move |_err: *mut NSError| {
                PORTS.with(|p| p.borrow_mut().remove(&id));
            });
            // SAFETY: setters on a live port, on the main thread; WebKit copies the blocks.
            unsafe {
                port.setMessageHandler(Some(&handler));
                port.setDisconnectHandler(Some(&closed));
            }
            // The port is usable at once; a missing host disconnects it with Chrome's error.
            completion.call((std::ptr::null_mut(),));
            std::thread::spawn(move || {
                let started = match route(&caller) {
                    Route::Host(h) => start_host(id, &h, &origin(&caller.extension_id)).map(Some),
                    Route::Biometric => Ok(None),
                    Route::NotFound => Err(NOT_FOUND.to_owned()),
                };
                to_main(move |_| match started {
                    Ok(tx) => PORTS.with(|p| {
                        if let Some(p) = p.borrow_mut().get_mut(&id) {
                            p.to_host = tx;
                        }
                    }),
                    Err(e) => {
                        log(format!("connectNative failed: {e}"));
                        close_port(id, Some(NOT_FOUND));
                    }
                });
            });
        }

        #[unsafe(method(webExtensionController:presentPopupForAction:forExtensionContext:completionHandler:))]
        fn present_popup(
            &self,
            _controller: &WKWebExtensionController,
            action: &WKWebExtensionAction,
            _context: &WKWebExtensionContext,
            completion: &DynBlock<dyn Fn(*mut NSError)>,
        ) {
            if ui().is_some_and(|u| u.present_popup(action)) {
                completion.call((std::ptr::null_mut(),));
            } else {
                let e = error("Popups aren't available here.");
                completion.call((Retained::as_ptr(&e) as *mut NSError,));
            }
        }

        #[unsafe(method_id(webExtensionController:openWindowsForExtensionContext:))]
        fn open_windows(
            &self,
            controller: &WKWebExtensionController,
            _context: &WKWebExtensionContext,
        ) -> Retained<NSArray<ProtocolObject<dyn WKWebExtensionWindow>>> {
            let windows = ui().map(|u| u.windows(controller)).unwrap_or_default();
            NSArray::from_retained_slice(&windows)
        }

        #[unsafe(method_id(webExtensionController:focusedWindowForExtensionContext:))]
        fn focused_window(
            &self,
            controller: &WKWebExtensionController,
            _context: &WKWebExtensionContext,
        ) -> Option<Retained<ProtocolObject<dyn WKWebExtensionWindow>>> {
            ui().and_then(|u| u.windows(controller).into_iter().next())
        }
    }
);

impl OnyxExtensionDelegate {
    pub fn new(mtm: MainThreadMarker, registry: Rc<RefCell<Registry>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars { registry });
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }

    /// Who's calling which host, or `None` if the extension may not use native messaging.
    fn caller(
        &self,
        context: &WKWebExtensionContext,
        application: Option<&NSString>,
    ) -> Option<Caller> {
        // SAFETY: main-thread getters on a live context; the permission constant is a static.
        let (permitted, extension_id) = unsafe {
            let permission = WKWebExtensionPermissionNativeMessaging?;
            (
                context
                    .webExtension()
                    .requestedPermissions()
                    .containsObject(permission),
                context.uniqueIdentifier().to_string(),
            )
        };
        let host = application?.to_string();
        if !permitted {
            log(format!(
                "{extension_id} -> {host}: no nativeMessaging permission"
            ));
            return None;
        }
        let store_verified = self.ivars().registry.borrow().store_verified(&extension_id);
        Some(Caller {
            extension_id,
            host,
            store_verified,
        })
    }
}
