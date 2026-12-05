//! Debug builds only: `ONYX_DEBUG_SCRIPT="2:act settings.open:session.startup;3:snap a"` runs
//! steps on the main thread (seconds after launch), so options can be exercised and photographed
//! in a test instance without sending input to the screen. `ONYX_DEBUG_SNAP_DIR` is where
//! `snap` writes a PNG of each of the app's windows. Verbs: `act <action>`, `private` (opens a private window and logs its id), `front <id>` (the window menu actions use), `intent` (a new
//! tab, as Cmd-T), `cmd <sidebar command>` (`$sel` is the selected tab, `$0`, `$1`… tabs in
//! sidebar order), `menu <$sel>` (logs the tab menu's items), `url <address>` (opens a tab),
//! `snap <name>`, `alert <button title>` and `sheet ok|cancel` (answer a dialog or save sheet),
//! `quit` (as Cmd-Q), `log <text>`, `set <key> <json>`, `state` (windows, tabs, bar),
//! `mainmenu` (the Navigate menu with its keys), `ls <dir>`, `downloads-dir`, `closebuttons`,
//! `get <key>`, `searchurl <text>`, `popup <key>`, `settings-size <height>`, `hover <row>`, `buttons` / `sclick <title>` / `fields` / `sfield <n> <text>` (the Settings
//! window's controls) and `exit`. With `ONYX_DEBUG_HEADLESS` set nothing is ever shown.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::Message;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSModalResponseCancel, NSModalResponseOK, NSBitmapImageRep, NSButton, NSSavePanel, NSView, NSWindow,
};
use objc2_app_kit::{NSTextField, NSUserInterfaceItemIdentification};
use objc2_foundation::{NSDictionary, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::browser;

/// Keeps every window the app makes offscreen and transparent while headless.
fn keep_hidden() {
    // SAFETY: the block takes the timer pointer AppKit passes; the constant is an immutable
    // extern static.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(
            0.05,
            true,
            &RcBlock::new(move |_: NonNull<NSTimer>| {
                let Some(mtm) = objc2::MainThreadMarker::new() else { return };
                for w in NSApplication::sharedApplication(mtm).windows().iter() {
                    if !w.isSheet() && (w.alphaValue() > 0.0 || w.frame().origin.x > -29000.0) {
                        super::hide_if_headless(&w);
                    }
                }
            }),
        );
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
    }
}

static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Seconds since the script started.
fn elapsed() -> f64 {
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

macro_rules! say {
    ($($a:tt)*) => {
        eprintln!("onyx-debug[{:.1}]: {}", elapsed(), format!($($a)*))
    };
}

pub fn install(cx: &AppContext) {
    // Every window's install gets here; the script runs once.
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if DONE.replace(true) {
        return;
    }
    elapsed();
    let _ = cx;
    if super::headless() {
        keep_hidden();
    }
    let Ok(script) = std::env::var("ONYX_DEBUG_SCRIPT") else {
        return;
    };
    for step in script.split(';') {
        let Some((secs, rest)) = step.trim().split_once(':') else {
            continue;
        };
        let (Ok(secs), rest) = (secs.parse::<u64>(), rest.to_string()) else {
            continue;
        };
        // A timer in the common modes, so steps still run while a dialog is up.
        // SAFETY: the block takes the timer pointer AppKit passes; the common-modes constant
        // is an immutable extern static.
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(
                secs as f64,
                false,
                &RcBlock::new(move |_: NonNull<NSTimer>| run(&rest)),
            );
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
    }
}

fn tab_ids() -> Vec<Uuid> {
    let Some(b) = browser() else { return vec![] };
    let c = b.controller.borrow();
    let parent = onyx_core::model::Parent::Tabs {
        space_id: c.current_space(),
    };
    c.tree().children(&parent).iter().map(|i| i.id).collect()
}

fn substitute(arg: &str) -> String {
    let ids = tab_ids();
    let sel = browser()
        .and_then(|b| b.controller.borrow().selected())
        .map(|u| u.to_string())
        .unwrap_or_default();
    let mut out = arg.replace("$sel", &sel);
    for (i, id) in ids.iter().enumerate().rev() {
        out = out.replace(&format!("${i}"), &id.to_string());
    }
    out
}

fn buttons(view: &NSView, out: &mut Vec<Retained<NSButton>>) {
    for v in view.subviews().iter() {
        if let Some(b) = v.downcast_ref::<NSButton>() {
            out.push(b.retain());
        }
        buttons(&v, out);
    }
}

fn snap(name: &str) {
    let Ok(dir) = std::env::var("ONYX_DEBUG_SNAP_DIR") else {
        return;
    };
    let mtm = objc2::MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    let mut windows: Vec<Retained<NSWindow>> = app.windows().iter().collect();
    let sheets: Vec<_> = windows.iter().filter_map(|w| w.attachedSheet()).collect();
    windows.extend(sheets);
    for (i, w) in windows.iter().enumerate() {
        let Some(frame) = // SAFETY: a property getter on the main thread.
            w.contentView().and_then(|c| unsafe { c.superview() }) else {
            continue;
        };
        let bounds = frame.bounds();
        let Some(rep) = frame.bitmapImageRepForCachingDisplayInRect(bounds) else {
            continue;
        };
        frame.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
        let rep: &NSBitmapImageRep = &rep;
        // SAFETY: an empty properties dictionary is valid for PNG output.
        let data = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        };
        if let Some(data) = data {
            let title = w.title().to_string().replace(' ', "_");
            let _ = std::fs::write(format!("{dir}/{name}-{i}-{title}.png"), data.to_vec());
        }
    }
}

fn run(step: &str) {
    let (verb, arg) = step.split_once(' ').unwrap_or((step, ""));
    let arg = substitute(arg);
    let Some(cx) = crate::context::context() else {
        return;
    };
    let mtm = cx.mtm;
    match verb {
        "act" => {
            crate::features::dispatch_action(&cx, &arg);
        }
        "private" => {
            let b = crate::features::shell::open_private_window(mtm);
            say!("private window is {}", b.id);
        }
        "front" => crate::features::window::debug_set_front(arg.parse().ok()),
        "intent" => {
            // The front window's context, as Cmd-T uses.
            let front = browser().map(|b| b.cx.clone());
            let cx = front.as_deref().unwrap_or(&cx);
            if !crate::features::new_tab_intent(cx) {
                crate::features::command_bar::open_bar();
            }
        }
        "cmd" => crate::features::spaces::bar::run(&arg),
        "menu" => {
            if let Ok(id) = Uuid::parse_str(&arg) {
                let m = crate::features::spaces::bar::row_menu(mtm, id);
                let titles: Vec<String> = m
                    .itemArray()
                    .iter()
                    .map(|i| {
                        if i.isSeparatorItem() {
                            "-".to_string()
                        } else {
                            i.title().to_string()
                        }
                    })
                    .collect();
                say!("menu: {}", titles.join(" | "));
            }
        }
        "url" => {
            if let (Some(b), Ok(u)) = (browser(), url::Url::parse(&arg)) {
                b.open_tab(u);
            }
        }
        "snap" => snap(&arg),
        "alert" => {
            let app = NSApplication::sharedApplication(mtm);
            if let Some(w) = app.modalWindow().or_else(|| app.keyWindow())
                && let Some(content) = w.contentView()
            {
                let mut all = Vec::new();
                buttons(&content, &mut all);
                let names: Vec<_> = all.iter().map(|b| b.title().to_string()).collect();
                say!("dialog buttons {names:?}");
                if let Some(b) = all.iter().find(|b| b.title().to_string() == arg) {
                    // SAFETY: a plain action on the main thread.
                    unsafe { b.performClick(None) };
                }
            }
        }
        "sheet" => {
            let window = browser().map(|b| b.window.clone());
            let sheet = window.as_ref().and_then(|w| w.attachedSheet());
            let panel = sheet.as_ref().and_then(|s| s.downcast_ref::<NSSavePanel>());
            match (window, panel, arg.as_str()) {
                (Some(_), Some(p), "info") => say!(
                    "save sheet: name {:?}, folder {:?}",
                    p.nameFieldStringValue().to_string(),
                    p.directoryURL().and_then(|u| u.path()).map(|p| p.to_string())
                ),
                (Some(w), Some(p), "ok") => w.endSheet_returnCode(p, NSModalResponseOK),
                (Some(w), Some(p), _) => w.endSheet_returnCode(p, NSModalResponseCancel),
                _ => say!("no save sheet"),
            }
        }
        "quit" => NSApplication::sharedApplication(mtm).terminate(None),
        "exit" => std::process::exit(0),
        "set" => {
            let (key, json) = arg.split_once(' ').unwrap_or((&arg, "null"));
            let ok = serde_json::from_str(json)
                .map(|v| crate::features::settings_ui::set(&cx, key, v))
                .unwrap_or(false);
            say!("set {key} = {json}: {}", if ok { "ok" } else { "refused" });
        }
        "state" => state(),
        "get" => say!("{arg} = {}", cx.settings.borrow().value_json(&arg).unwrap_or_default()),
        "searchurl" => {
            use onyx_core::url_input::Navigation;
            match crate::features::window::interpret_typed(&arg) {
                Navigation::Go(u) => say!("{arg:?} opens {u}"),
                Navigation::Search(u) => say!("{arg:?} searches {u}"),
                Navigation::Refused(r) => say!("{arg:?} refused {r:?}"),
            }
        }
        "mainmenu" => main_menu(mtm),
        "ls" => {
            let mut names: Vec<String> = std::fs::read_dir(&arg)
                .map(|d| {
                    d.filter_map(Result::ok)
                        .map(|e| {
                            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
                            format!("{} ({len} bytes)", e.file_name().to_string_lossy())
                        })
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            say!("ls {arg}: [{}]", names.join(", "));
        }
        "downloads-dir" => {
            say!(
                "downloads dir = {}",
                crate::features::options::downloads_dir(&cx).display()
            );
        }
        "closebuttons" => {
            if let Some(b) = browser() {
                say!("close buttons visible (row, visible) = {:?}", b.sidebar.debug_close_buttons());
            }
        }
        "hover" => {
            if let (Some(b), Ok(row)) = (browser(), arg.parse::<isize>()) {
                b.sidebar.debug_hover(row);
            }
        }
        "popup" => {
            let mut found = None;
            if let Some(c) = settings_window().and_then(|w| w.contentView()) {
                popups(&c, &arg, &mut found);
            }
            match found {
                Some(p) => say!(
                    "popup {arg}: {:?} selected {:?}",
                    p.itemTitles().iter().map(|t| t.to_string()).collect::<Vec<_>>(),
                    p.titleOfSelectedItem().map(|t| t.to_string())
                ),
                None => say!("no popup {arg}"),
            }
        }
        "settings-size" => {
            if let (Some(w), Ok(h)) = (settings_window(), arg.parse::<f64>()) {
                let mut f = w.frame();
                f.size.height = h;
                w.setFrame_display(f, true);
            }
        }
        "buttons" => {
            let names: Vec<_> = settings_buttons().iter().map(|b| b.title().to_string()).collect();
            say!("settings buttons {names:?}");
        }
        "sclick" => match settings_buttons().into_iter().find(|b| b.title().to_string() == arg) {
            // SAFETY: a plain action on the main thread.
            Some(b) => unsafe { b.performClick(None) },
            None => say!("no settings button {arg:?}"),
        },
        "fields" => {
            let list: Vec<_> = settings_fields()
                .iter()
                .enumerate()
                .map(|(i, f)| format!("{i}:{:?}/{:?}", placeholder(f), f.stringValue().to_string()))
                .collect();
            say!("settings fields [{}]", list.join(", "));
        }
        "sfield" => {
            let (n, text) = arg.split_once(' ').unwrap_or((&arg, ""));
            let fields = settings_fields();
            match n.parse::<usize>().ok().and_then(|n| fields.get(n)) {
                Some(f) => {
                    f.setStringValue(&NSString::from_str(text));
                    // SAFETY: sends the field's own action to its own target.
                    unsafe { f.sendAction_to(f.action(), f.target().as_deref()) };
                }
                None => say!("no settings field {n}"),
            }
        }
        "stab" => crate::features::settings_ui::window::debug_tab(&arg),
        "ssize" => crate::features::settings_ui::window::debug_size(&arg),
        "sdump" => crate::features::settings_ui::window::debug_dump(),
        "saudit" => crate::features::settings_ui::window::debug_audit(),
        "ssearch" => crate::features::settings_ui::window::debug_search(&arg),
        "log" => {
            let app = NSApplication::sharedApplication(mtm);
            say!(
                "{arg} (modal window: {}, windows: {}, active: {})",
                app.modalWindow().is_some(),
                app.windows().len(),
                app.isActive()
            );
        }
        _ => say!("unknown step {step}"),
    }
}

fn settings_window() -> Option<Retained<NSWindow>> {
    let mtm = objc2::MainThreadMarker::new()?;
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .find(|w| w.title().to_string() == "Settings")
}

fn popups(view: &NSView, key: &str, out: &mut Option<Retained<objc2_app_kit::NSPopUpButton>>) {
    for v in view.subviews().iter() {
        if let Some(p) = v.downcast_ref::<objc2_app_kit::NSPopUpButton>()
            && p.identifier().is_some_and(|i| i.to_string() == key)
        {
            *out = Some(p.retain());
        }
        popups(&v, key, out);
    }
}

fn settings_buttons() -> Vec<Retained<NSButton>> {
    let mut out = Vec::new();
    if let Some(c) = settings_window().and_then(|w| w.contentView()) {
        buttons(&c, &mut out);
    }
    out
}

fn text_fields(view: &NSView, out: &mut Vec<Retained<NSTextField>>) {
    for v in view.subviews().iter() {
        if let Some(f) = v.downcast_ref::<NSTextField>()
            && f.isEditable()
        {
            out.push(f.retain());
        }
        text_fields(&v, out);
    }
}

fn settings_fields() -> Vec<Retained<NSTextField>> {
    let mut out = Vec::new();
    if let Some(c) = settings_window().and_then(|w| w.contentView()) {
        text_fields(&c, &mut out);
    }
    out
}

fn placeholder(f: &NSTextField) -> String {
    f.placeholderString().map(|s| s.to_string()).unwrap_or_default()
}

fn state() {
    for b in crate::features::window::windows() {
        let c = b.controller.borrow();
        let space = c.current_space();
        let line = |parent: onyx_core::model::Parent| -> Vec<String> {
            c.tree()
                .children(&parent)
                .iter()
                .filter(|i| !i.is_folder())
                .map(|i| {
                    let url = b
                        .page_url(i.id)
                        .or_else(|| i.url().cloned())
                        .map(|u| u.to_string())
                        .unwrap_or_default();
                    format!(
                        "{}{}@{url}{}",
                        if c.selected() == Some(i.id) { "*" } else { "" },
                        i.display_title(),
                        match b.pages.borrow().get(i.id) {
                            Some(p) => format!(
                                " [live muted={:?} playing={:?}]",
                                onyx_engine_webkit::private::is_audio_muted(p.web_view()),
                                onyx_engine_webkit::private::is_playing_audio(p.web_view())
                            ),
                            None => String::new(),
                        }
                    )
                })
                .collect()
        };
        say!(
            "window {} ({:?}) pinned=[{}] tabs=[{}] bar_open={}",
            b.id,
            b.kind,
            line(onyx_core::model::Parent::Pinned { space_id: space }).join(", "),
            line(onyx_core::model::Parent::Tabs { space_id: space }).join(", "),
            crate::features::command_bar::bar_is_open()
        );
    }
}

fn main_menu(mtm: objc2::MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let nav = app.mainMenu().and_then(|m| {
        m.itemArray()
            .iter()
            .filter_map(|i| i.submenu())
            .find(|sub| sub.title().to_string() == "Navigate")
    });
    let Some(nav) = nav else {
        return say!("no Navigate menu");
    };
    let items: Vec<String> = nav
        .itemArray()
        .iter()
        .filter(|i| !i.isSeparatorItem())
        .map(|i| {
            format!(
                "{} [{:?} {:?}]",
                i.title(),
                i.keyEquivalent().to_string(),
                i.keyEquivalentModifierMask()
            )
        })
        .collect();
    say!("Navigate menu: {}", items.join(" | "));
}

/// Headless: every window is made transparent and moved offscreen as it is ordered in, so none
/// is ever visible, even for a frame. Swizzles `-[NSWindow orderWindow:relativeTo:]`, which
/// `orderFront:`, `makeKeyAndOrderFront:` and modal panels all go through.
pub fn hide_windows_when_ordered() {
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use std::sync::OnceLock;

    static ORIGINAL: OnceLock<usize> = OnceLock::new();
    type Order = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, isize, isize);

    unsafe extern "C-unwind" fn hidden(this: *mut AnyObject, cmd: Sel, mode: isize, other: isize) {
        // SAFETY: `this` is the NSWindow receiving the message.
        let window = unsafe { &*(this as *const NSWindow) };
        window.setAlphaValue(0.0);
        if !window.isSheet() {
            window.setFrameOrigin(objc2_foundation::NSPoint::new(-30000.0, 100.0));
        }
        if let Some(&original) = ORIGINAL.get() {
            // SAFETY: the original implementation has this signature.
            let original: Order = unsafe { std::mem::transmute(original) };
            // SAFETY: forwards the same receiver and arguments.
            unsafe { original(this, cmd, mode, other) };
        }
    }

    let Some(class) = AnyClass::get(c"NSWindow") else { return };
    let Some(method) = class.instance_method(objc2::sel!(orderWindow:relativeTo:)) else { return };
    // SAFETY: the replacement has the same signature as the method it replaces.
    let old: Imp = unsafe { method.set_implementation(std::mem::transmute::<Order, Imp>(hidden)) };
    let _ = ORIGINAL.set(old as usize);
}
