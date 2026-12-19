//! macOS detection, dispatch, and native-host sync for external download managers.

use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSEvent, NSEventModifierFlags, NSWorkspace};
use objc2_foundation::{NSString, NSURL};
use onyx_downloads::external::{
    CustomManager, ExternalConfig, HandoffRequest, ManagerKind, PRESETS, Preset, RouteDecision,
    decide_route, expand_args, expand_scheme, is_handoff_scheme, parse_custom_managers, preset,
    prism_download_payload,
};
use onyx_engine::DownloadRequest;
use onyx_extensions_mac::native::{self, ApprovedHost};
use serde_json::Value;

use crate::context::{AppContext, context};
use crate::features::window::find;

const NATIVE_HOST_TIMEOUT: Duration = Duration::from_secs(6);

thread_local! {
    /// Temporarily pauses external download handoff for the current session without changing settings.
    static PAUSED: Cell<bool> = const { Cell::new(false) };
}

pub fn is_paused() -> bool {
    PAUSED.get()
}

pub fn set_paused(paused: bool) {
    PAUSED.set(paused);
}

/// A built-in download manager detected as installed on this Mac.
#[derive(Debug, Clone)]
pub struct DetectedManager {
    pub preset: &'static Preset,
    pub path: PathBuf,
}

/// Finds a `.app` bundle on macOS by bundle identifier or standard `/Applications` paths.
fn find_app_bundle(bundle_id: Option<&str>, app_names: &[&str]) -> Option<PathBuf> {
    if let Some(bid) = bundle_id
        && let Some(url) = NSWorkspace::sharedWorkspace()
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(bid))
        && let Some(path) = url.path()
    {
        let pb = PathBuf::from(path.to_string());
        if pb.exists() {
            return Some(pb);
        }
    }
    let home = std::env::home_dir();
    for name in app_names {
        let sys = PathBuf::from("/Applications").join(name);
        if sys.exists() {
            return Some(sys);
        }
        if let Some(h) = &home {
            let user = h.join("Applications").join(name);
            if user.exists() {
                return Some(user);
            }
        }
    }
    None
}

/// Resolves a CLI binary name in `$PATH` or standard Homebrew/local bin folders.
fn find_cli_binary(binary: &str) -> Option<PathBuf> {
    if binary.is_empty() {
        return None;
    }
    let p = Path::new(binary);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect())
        .unwrap_or_default();
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let pb = PathBuf::from(extra);
        if !candidates.contains(&pb) {
            candidates.push(pb);
        }
    }
    for dir in candidates {
        let full = dir.join(binary);
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

/// Resolves the stdio native messaging host binary for a preset (e.g. Prism's `prism-native-host`).
fn find_native_host_binary(preset: &Preset) -> Option<PathBuf> {
    if let Some(host_name) = preset.native_host {
        let home = std::env::home_dir().unwrap_or_default();
        for h in native::discover_hosts(&native::manifest_dirs(&home)) {
            if h.name == host_name {
                return Some(h.binary);
            }
        }
    }
    if !preset.binary.is_empty()
        && let Some(app) = find_app_bundle(preset.bundle_id, preset.app_names)
    {
        let bin = app.join(preset.binary);
        if bin.is_file() {
            return Some(bin);
        }
    }
    None
}

/// Detects all built-in external download managers currently installed on this Mac.
pub fn detect_installed() -> Vec<DetectedManager> {
    let mut out = Vec::new();
    for p in PRESETS {
        let found = match p.kind {
            ManagerKind::NativeHost => {
                find_native_host_binary(p).or_else(|| find_app_bundle(p.bundle_id, p.app_names))
            }
            ManagerKind::App | ManagerKind::Scheme => find_app_bundle(p.bundle_id, p.app_names),
            ManagerKind::Cli => find_cli_binary(p.binary),
        };
        if let Some(path) = found {
            out.push(DetectedManager { preset: p, path });
        }
    }
    out
}

/// Reads the current external download manager config from Onyx's settings registry.
pub fn config(cx: &AppContext) -> ExternalConfig {
    let s = cx.settings.borrow();
    let manager = s
        .value_json("downloads.external.manager")
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "onyx".into());
    let fallback_to_onyx = s
        .value_json("downloads.external.fallback_to_onyx")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let allow_private = s
        .value_json("downloads.external.allow_private")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let min_size_mb = s
        .value_json("downloads.external.min_size_mb")
        .and_then(|v| v.as_u64())
        .map(|n| n.min(u64::from(u32::MAX)) as u32)
        .unwrap_or(0);
    let bypass_domains = s
        .value_json("downloads.external.bypass_domains")
        .and_then(|v| {
            v.as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default();
    let custom_managers = s
        .value_json("downloads.external.custom_managers")
        .map(|v| parse_custom_managers(&v))
        .unwrap_or_default();
    ExternalConfig {
        manager,
        fallback_to_onyx,
        allow_private,
        min_size_mb,
        bypass_domains,
        custom_managers,
    }
}

/// Parses `downloads.external.allowed_native_hosts` into [`ApprovedHost`] records.
pub fn parse_approved_hosts(value: &Value) -> Vec<ApprovedHost> {
    let Some(arr) = value.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| serde_json::from_value::<ApprovedHost>(v.clone()).ok())
        .filter(|h| native::valid_host_name(&h.name) && h.binary.is_absolute())
        .collect()
}

/// Pushes the user-approved native messaging hosts from settings into `onyx-extensions-mac` and
/// clears the route cache so changes take effect immediately without restarting Onyx.
pub fn sync_approved_native_hosts(cx: &AppContext) {
    let hosts = cx
        .settings
        .borrow()
        .value_json("downloads.external.allowed_native_hosts")
        .map(|v| parse_approved_hosts(&v))
        .unwrap_or_default();
    native::set_approved_hosts(hosts);
    onyx_extensions_mac::port::clear_route_cache();
}

/// Approves a discovered native messaging host (e.g. `dev.prism.host`) in settings so both direct
/// handoff and browser extensions (like Prism Download Manager) work immediately.
pub fn approve_native_host(cx: &AppContext, host_name: &str) -> bool {
    let home = std::env::home_dir().unwrap_or_default();
    let Some(discovered) = native::discover_hosts(&native::manifest_dirs(&home))
        .into_iter()
        .find(|h| h.name == host_name)
    else {
        return false;
    };
    let team_id = native::binary_team_id(&discovered.binary);
    let mut current = cx
        .settings
        .borrow()
        .value_json("downloads.external.allowed_native_hosts")
        .map(|v| parse_approved_hosts(&v))
        .unwrap_or_default();
    current.retain(|h| h.name != host_name);
    current.push(ApprovedHost {
        name: discovered.name,
        binary: discovered.binary,
        team_id,
    });
    let val = serde_json::to_value(&current).unwrap_or_else(|_| Value::Array(Vec::new()));
    let ok = crate::features::settings_ui::set(cx, "downloads.external.allowed_native_hosts", val);
    sync_approved_native_hosts(cx);
    ok
}

/// Revokes a previously approved native messaging host.
pub fn revoke_native_host(cx: &AppContext, host_name: &str) -> bool {
    let mut current = cx
        .settings
        .borrow()
        .value_json("downloads.external.allowed_native_hosts")
        .map(|v| parse_approved_hosts(&v))
        .unwrap_or_default();
    current.retain(|h| h.name != host_name);
    let val = serde_json::to_value(&current).unwrap_or_else(|_| Value::Array(Vec::new()));
    let ok = crate::features::settings_ui::set(cx, "downloads.external.allowed_native_hosts", val);
    sync_approved_native_hosts(cx);
    ok
}

/// Activates `manager_id` as the default download handler and auto-approves its native messaging
/// host if it ships one (e.g. activating Prism also enables `dev.prism.host` for extensions).
pub fn activate_manager(cx: &AppContext, manager_id: &str) {
    set_paused(false);
    crate::features::settings_ui::set(
        cx,
        "downloads.external.manager",
        Value::String(manager_id.to_string()),
    );
    if let Some(p) = preset(manager_id)
        && let Some(host_name) = p.native_host
    {
        let _ = approve_native_host(cx, host_name);
    }
}

/// Sends a single framed JSON message to a Chromium-style stdio native messaging host.
fn send_native_host_message(binary: &Path, payload: &Value) -> Result<Value, String> {
    let mut child = Command::new(binary)
        .arg("chrome-extension://mmcdeiglkbfbicdjboocmhehodogilfl/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't start {}: {e}", binary.display()))?;
    let mut stdin = child.stdin.take().ok_or("No stdin pipe")?;
    let mut stdout = child.stdout.take().ok_or("No stdout pipe")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(native::read_frame(&mut stdout));
    });
    let wrote = stdin.write_all(&native::frame(payload.to_string().as_bytes()));
    drop(stdin);
    let reply = rx.recv_timeout(NATIVE_HOST_TIMEOUT);
    let _ = child.kill();
    let _ = child.wait();
    wrote.map_err(|e| e.to_string())?;
    match reply {
        Ok(Ok(Some(bytes))) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Ok(Ok(None)) => Err("Host closed without replying".into()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("Timed out waiting for download manager".into()),
    }
}

/// Dispatches a download to `manager_id`. Blocking (runs on a worker thread).
fn dispatch_blocking(
    manager_id: &str,
    url: &url::Url,
    filename: &str,
    expected_len: Option<u64>,
    save_dir: &Path,
    private: bool,
    custom_managers: &[CustomManager],
) -> Result<(), String> {
    if !is_handoff_scheme(url) {
        return Err("Unsupported URL scheme".into());
    }
    let req = HandoffRequest {
        url,
        filename,
        expected_len,
        save_dir,
        private,
    };

    if let Some(p) = preset(manager_id) {
        return match p.kind {
            ManagerKind::NativeHost => {
                if let Some(bin) = find_native_host_binary(p) {
                    let id = format!("onyx-{}", uuid::Uuid::new_v4().simple());
                    let payload = prism_download_payload(&req, &id);
                    let reply = send_native_host_message(&bin, &payload)?;
                    if reply.get("accepted").and_then(Value::as_bool) == Some(false) {
                        let msg = reply
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Download was declined by the manager");
                        return Err(msg.to_string());
                    }
                    Ok(())
                } else {
                    Err(format!("{} isn't installed or its integration is missing", p.name))
                }
            }
            ManagerKind::App => {
                let app = find_app_bundle(p.bundle_id, p.app_names)
                    .ok_or_else(|| format!("{} isn't installed", p.name))?;
                open_app_with_url(&app, url)
            }
            ManagerKind::Scheme => {
                let scheme_url = expand_scheme(p.scheme, &req)?;
                open_url_blocking(&scheme_url)
            }
            ManagerKind::Cli => {
                let bin = find_cli_binary(p.binary)
                    .ok_or_else(|| format!("{} isn't installed", p.name))?;
                let template: Vec<String> = p.args.iter().map(|s| (*s).to_string()).collect();
                let args = expand_args(&template, &req);
                spawn_cli(&bin, &args)
            }
        };
    }

    let custom = custom_managers
        .iter()
        .find(|c| c.id == manager_id)
        .ok_or_else(|| format!("Unknown download manager \"{manager_id}\""))?;
    custom.validate().map_err(str::to_owned)?;

    match custom.kind {
        ManagerKind::NativeHost => {
            let bin = Path::new(&custom.executable);
            let id = format!("onyx-{}", uuid::Uuid::new_v4().simple());
            let payload = prism_download_payload(&req, &id);
            let _ = send_native_host_message(bin, &payload)?;
            Ok(())
        }
        ManagerKind::App => open_app_with_url(Path::new(&custom.executable), url),
        ManagerKind::Scheme => {
            let scheme_url = expand_scheme(&custom.scheme, &req)?;
            open_url_blocking(&scheme_url)
        }
        ManagerKind::Cli => {
            let bin = find_cli_binary(&custom.executable)
                .ok_or_else(|| format!("Couldn't find \"{}\"", custom.executable))?;
            let args = expand_args(&custom.args, &req);
            spawn_cli(&bin, &args)
        }
    }
}

fn open_app_with_url(app: &Path, url: &url::Url) -> Result<(), String> {
    let status = Command::new("/usr/bin/open")
        .arg("-a")
        .arg(app)
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Couldn't open {}", app.display()))
    }
}

fn open_url_blocking(url: &url::Url) -> Result<(), String> {
    let status = Command::new("/usr/bin/open")
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Couldn't open URL scheme {}", url.scheme()))
    }
}

fn spawn_cli(bin: &Path, args: &[String]) -> Result<(), String> {
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't start {}: {e}", bin.display()))
}

/// Entry point called by the security download host before Onyx saves a file.
/// Calls `reply(true)` if an external manager took the download, or `reply(false)` to continue in Onyx.
pub fn try_handoff(
    window_id: u64,
    req: &DownloadRequest,
    sanitized_name: &str,
    save_dir: &Path,
    private: bool,
    reply: Box<dyn FnOnce(bool)>,
) {
    let Some(b) = find(window_id) else {
        return reply(false);
    };
    if is_paused() {
        return reply(false);
    }
    let cfg = config(&b.cx);
    let option_held = NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Option);
    let first_detected = if option_held && (cfg.manager.is_empty() || cfg.manager == "onyx") {
        detect_installed().first().map(|d| d.preset.id.to_string())
    } else {
        None
    };

    let handoff_req = HandoffRequest {
        url: &req.url,
        filename: sanitized_name,
        expected_len: req.expected_len,
        save_dir,
        private,
    };
    let decision = decide_route(&handoff_req, &cfg, option_held, first_detected.as_deref());
    match decision {
        RouteDecision::Onyx => reply(false),
        RouteDecision::Ask => {
            let target_id = detect_installed()
                .first()
                .map(|d| d.preset.id.to_string())
                .or_else(|| cfg.custom_managers.first().map(|c| c.id.clone()));
            let Some(manager_id) = target_id else {
                return reply(false);
            };
            ask_handoff(
                window_id,
                &b.cx,
                manager_id,
                cfg,
                req.url.clone(),
                sanitized_name.to_string(),
                req.expected_len,
                save_dir.to_path_buf(),
                private,
                reply,
            );
        }
        RouteDecision::External { manager_id } => {
            dispatch_async(
                window_id,
                manager_id,
                cfg,
                req.url.clone(),
                sanitized_name.to_string(),
                req.expected_len,
                save_dir.to_path_buf(),
                private,
                reply,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn ask_handoff(
    window_id: u64,
    cx: &AppContext,
    manager_id: String,
    cfg: ExternalConfig,
    url: url::Url,
    filename: String,
    expected_len: Option<u64>,
    save_dir: PathBuf,
    private: bool,
    reply: Box<dyn FnOnce(bool)>,
) {
    let mtm = cx.mtm;
    let manager_name = cfg.display_name(&manager_id).to_string();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&format!(
        "Download \"{filename}\" with {manager_name}?"
    )));
    alert.setInformativeText(&NSString::from_str(
        "You can change the default download manager anytime in Settings > General > Downloads.",
    ));
    alert.addButtonWithTitle(&NSString::from_str(&format!("Send to {manager_name}")));
    alert.addButtonWithTitle(&NSString::from_str("Download in Onyx"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    crate::features::options::hide_if_headless(&alert.window());

    let reply = std::cell::RefCell::new(Some(reply));
    crate::features::window::sheet::alert(&alert, mtm, move |response| {
        let Some(reply) = reply.borrow_mut().take() else {
            return;
        };
        if response == NSAlertFirstButtonReturn {
            dispatch_async(
                window_id,
                manager_id,
                cfg,
                url,
                filename,
                expected_len,
                save_dir,
                private,
                reply,
            );
        } else if response == NSAlertSecondButtonReturn {
            reply(false);
        } else {
            // User chose Cancel: tell security host not to save in Onyx either.
            reply(true);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn dispatch_async(
    window_id: u64,
    manager_id: String,
    cfg: ExternalConfig,
    url: url::Url,
    filename: String,
    expected_len: Option<u64>,
    save_dir: PathBuf,
    private: bool,
    reply: Box<dyn FnOnce(bool)>,
) {
    let manager_name = cfg.display_name(&manager_id).to_string();
    let fallback = cfg.fallback_to_onyx;
    let custom = cfg.custom_managers;
    // Keep the FnOnce callback on the main thread (it captures non-Send AppKit/WebKit handles).
    let cb_id = store_callback(reply);

    std::thread::spawn(move || {
        let res = dispatch_blocking(
            &manager_id,
            &url,
            &filename,
            expected_len,
            &save_dir,
            private,
            &custom,
        );
        DispatchQueue::main().exec_async(move || {
            let _mtm = MainThreadMarker::new();
            let cb = take_callback(cb_id);
            match res {
                Ok(()) => {
                    if let Some(b) = find(window_id) {
                        b.toast(&format!("Sent to {manager_name}"));
                    }
                    if let Some(reply) = cb {
                        reply(true);
                    }
                }
                Err(err) => {
                    eprintln!("onyx: external download handoff to {manager_name} failed: {err}");
                    if let Some(b) = find(window_id) {
                        if fallback {
                            b.toast(&format!(
                                "Couldn't reach {manager_name} — downloading in Onyx instead"
                            ));
                        } else {
                            b.toast(&format!("Couldn't reach {manager_name}: {err}"));
                        }
                    }
                    if let Some(reply) = cb {
                        reply(!fallback);
                    }
                }
            }
        });
    });
}

/// Sends a lightweight status/launch check or test open for `manager_id` from Settings.
pub fn test_manager(manager_id: String) {
    let Some(cx) = context() else { return };
    let cfg = config(&cx);
    let manager_name = cfg.display_name(&manager_id).to_string();
    let custom = cfg.custom_managers;
    std::thread::spawn(move || {
        let result: Result<String, String> = if let Some(p) = preset(&manager_id) {
            match p.kind {
                ManagerKind::NativeHost => {
                    if let Some(bin) = find_native_host_binary(p) {
                        let ping = serde_json::json!({
                            "id": "onyx-ping",
                            "type": "status",
                            "noLaunch": true
                        });
                        match send_native_host_message(&bin, &ping) {
                            Ok(_) => Ok(format!("{manager_name} is connected and ready.")),
                            Err(_) => {
                                // Native host exists; Prism may simply not be open yet.
                                if let Some(app) = find_app_bundle(p.bundle_id, p.app_names) {
                                    let _ = Command::new("/usr/bin/open").arg("-a").arg(&app).status();
                                    Ok(format!("Launched {manager_name} — ready for downloads."))
                                } else {
                                    Ok(format!("{manager_name} integration found."))
                                }
                            }
                        }
                    } else {
                        Err(format!("{manager_name} isn't installed."))
                    }
                }
                ManagerKind::App | ManagerKind::Scheme => {
                    if let Some(app) = find_app_bundle(p.bundle_id, p.app_names) {
                        let _ = Command::new("/usr/bin/open").arg("-a").arg(&app).status();
                        Ok(format!("Opened {manager_name}."))
                    } else {
                        Err(format!("{manager_name} isn't installed."))
                    }
                }
                ManagerKind::Cli => {
                    if let Some(bin) = find_cli_binary(p.binary) {
                        Ok(format!("Found {} at {}.", p.name, bin.display()))
                    } else {
                        Err(format!("{} wasn't found in PATH.", p.name))
                    }
                }
            }
        } else if let Some(c) = custom.iter().find(|c| c.id == manager_id) {
            match c.kind {
                ManagerKind::Cli | ManagerKind::NativeHost => {
                    if find_cli_binary(&c.executable).is_some() {
                        Ok(format!("Found {} at {}.", c.name, c.executable))
                    } else {
                        Err(format!("Couldn't find \"{}\".", c.executable))
                    }
                }
                ManagerKind::App => {
                    if Path::new(&c.executable).exists() {
                        Ok(format!("Found {} at {}.", c.name, c.executable))
                    } else {
                        Err(format!("Couldn't find \"{}\".", c.executable))
                    }
                }
                ManagerKind::Scheme => {
                    let ok = NSURL::URLWithString(&NSString::from_str(&c.scheme.replace("{url_encoded}", "https%3A%2F%2Fexample.com").replace("{url}", "https://example.com"))).is_some();
                    if ok {
                        Ok(format!("{} URL scheme looks valid.", c.name))
                    } else {
                        Err("URL scheme template isn't a valid URL.".into())
                    }
                }
            }
        } else {
            Err("Select an external download manager first.".into())
        };

        DispatchQueue::main().exec_async(move || {
            if let Some(b) = crate::features::window::browser() {
                match result {
                    Ok(msg) => b.toast(&msg),
                    Err(err) => b.toast(&err),
                }
            }
        });
    });
}

type HandoffCallback = Box<dyn FnOnce(bool)>;

thread_local! {
    static NEXT_CB: Cell<u64> = const { Cell::new(1) };
    static CALLBACKS: std::cell::RefCell<std::collections::HashMap<u64, HandoffCallback>> =
        std::cell::RefCell::default();
}

fn store_callback(f: Box<dyn FnOnce(bool)>) -> u64 {
    let id = NEXT_CB.get();
    NEXT_CB.set(id + 1);
    CALLBACKS.with(|c| c.borrow_mut().insert(id, f));
    id
}

fn take_callback(id: u64) -> Option<Box<dyn FnOnce(bool)>> {
    CALLBACKS.with(|c| c.borrow_mut().remove(&id))
}
