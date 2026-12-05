//! Debug builds only: `ONYX_DEBUG_SCRIPT="2:act settings.open:session.startup;3:snap a"` runs
//! steps on the main thread (seconds after launch), so options can be exercised and photographed
//! in a test instance without sending input to the screen. `ONYX_DEBUG_SNAP_DIR` is where
//! `snap` writes a PNG of each of the app's windows. Verbs: `act <action>`, `intent` (a new
//! tab, as Cmd-T), `cmd <sidebar command>` (`$sel` is the selected tab, `$0`, `$1`… tabs in
//! sidebar order), `menu <$sel>` (logs the tab menu's items), `url <address>` (opens a tab),
//! `snap <name>`, `alert <button title>` and `sheet ok|cancel` (answer a dialog or save sheet),
//! `quit` (as Cmd-Q) and `log <text>`.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::Message;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSButton, NSSavePanel, NSView, NSWindow,
};
use objc2_foundation::{NSDictionary, NSRunLoop, NSRunLoopCommonModes, NSTimer};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::browser;

pub fn install(cx: &AppContext) {
    let Ok(script) = std::env::var("ONYX_DEBUG_SCRIPT") else {
        return;
    };
    let _ = cx;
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
        "intent" => {
            if !crate::features::new_tab_intent(&cx) {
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
                eprintln!("onyx-debug menu: {}", titles.join(" | "));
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
                eprintln!("onyx-debug: dialog buttons {names:?}");
                if let Some(b) = all.iter().find(|b| b.title().to_string() == arg) {
                    // SAFETY: a plain action on the main thread.
                    unsafe { b.performClick(None) };
                }
            }
        }
        "sheet" => {
            let panel = browser()
                .and_then(|b| b.window.attachedSheet())
                .and_then(|s| s.downcast::<NSSavePanel>().ok());
            match (panel, arg.as_str()) {
                // SAFETY: `ok:` and `cancel:` take a sender that may be nil.
                (Some(p), "ok") => unsafe { p.ok(None) },
                (Some(p), _) => unsafe { p.cancel(None) },
                (None, _) => eprintln!("onyx-debug: no save sheet"),
            }
        }
        "quit" => NSApplication::sharedApplication(mtm).terminate(None),
        "log" => {
            let app = NSApplication::sharedApplication(mtm);
            eprintln!(
                "onyx-debug: {arg} (modal window: {}, windows: {}, active: {})",
                app.modalWindow().is_some(),
                app.windows().len(),
                app.isActive()
            );
        }
        _ => eprintln!("onyx-debug: unknown step {step}"),
    }
}
