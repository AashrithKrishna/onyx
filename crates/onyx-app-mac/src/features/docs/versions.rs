//! Version history: a copy of the doc when it is opened and after every 10 minutes of edits (the
//! last 20 are kept) in `<uuid>.versions/`; "Version history" previews one and restores it.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::NSAccessibility as _;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSPopUpButton, NSScrollView, NSTextView, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use uuid::Uuid;

use super::editor::Editor;
use super::format::storage_of_view;
use super::store;
use crate::context::AppContext;

/// How much editing passes between snapshots.
pub const INTERVAL_MS: i64 = 10 * 60 * 1000;
/// How many snapshots are kept.
pub const KEEP: usize = 20;

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &target)?;
        } else {
            std::fs::copy(e.path(), target)?;
        }
    }
    Ok(())
}

/// The snapshots, oldest first, as (taken at in ms, path).
pub fn list(cx: &AppContext, doc: Uuid) -> Vec<(i64, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(store::versions_dir(cx, doc)) else { return Vec::new() };
    let mut v: Vec<(i64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ms = name.strip_suffix(".rtfd")?.parse::<i64>().ok()?;
            Some((ms, e.path()))
        })
        .collect();
    v.sort_by_key(|(ms, _)| *ms);
    v
}

/// Copies the saved doc into the versions folder and drops all but the newest [`KEEP`].
pub fn snapshot(cx: &AppContext, doc: Uuid) -> bool {
    let src = store::rtfd_path(cx, doc);
    if !src.exists() {
        return false;
    }
    let dir = store::versions_dir(cx, doc);
    let mut ms = store::now_ms();
    // Two snapshots in one millisecond would share a name.
    while dir.join(format!("{ms}.rtfd")).exists() {
        ms += 1;
    }
    if copy_dir(&src, &dir.join(format!("{ms}.rtfd"))).is_err() {
        return false;
    }
    let all = list(cx, doc);
    for (_, p) in all.iter().take(all.len().saturating_sub(KEEP)) {
        let _ = std::fs::remove_dir_all(p);
    }
    true
}

/// A snapshot when the doc opens, unless nothing changed since the last one.
pub fn snapshot_on_open(cx: &AppContext, doc: Uuid) {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let latest = list(cx, doc).pop();
    let doc_time = mtime(&store::rtfd_path(cx, doc));
    let fresh = match (latest, doc_time) {
        (Some((_, p)), Some(dt)) => mtime(&p).is_some_and(|t| t >= dt),
        _ => false,
    };
    if !fresh {
        snapshot(cx, doc);
    }
}

/// Puts snapshot `n` (from `list`) back as the doc's text, keeping the current text as a new
/// snapshot first so a restore can be undone.
pub fn restore(ed: &Rc<Editor>, path: &Path) -> bool {
    let Some(text) = store::read_rtfd(path) else { return false };
    ed.save_now();
    snapshot(&ed.cx, ed.doc);
    ed.replace_all(&text);
    ed.edited();
    ed.save_now();
    true
}

fn label_for(ms: i64) -> String {
    {
        let date = objc2_foundation::NSDate::dateWithTimeIntervalSince1970(ms as f64 / 1000.0);
        let f = objc2_foundation::NSDateFormatter::new();
        f.setDateStyle(objc2_foundation::NSDateFormatterStyle::MediumStyle);
        f.setTimeStyle(objc2_foundation::NSDateFormatterStyle::ShortStyle);
        f.stringFromDate(&date).to_string()
    }
}

/// The "Version history" sheet: pick a version, see it, restore it.
pub fn show(ed: &Rc<Editor>) {
    let cx = ed.cx.clone();
    let mtm = cx.mtm;
    ed.save_now();
    let versions = list(&cx, ed.doc);
    if versions.is_empty() {
        if let Some(b) = crate::features::window::find(ed.window) {
            b.toast("No earlier versions yet. They are saved as you edit.");
        }
        return;
    }
    let holder = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(460.0, 300.0)));
    let pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::new(NSPoint::new(0.0, 274.0), NSSize::new(460.0, 26.0)), false);
    pop.setAccessibilityLabel(Some(&NSString::from_str("Version")));
    for (ms, _) in versions.iter().rev() {
        {
            let name = ed.extra.borrow().named.iter().find(|(m, _)| m == ms).map(|(_, n)| format!(" ({n})")).unwrap_or_default();
            pop.addItemWithTitle(&NSString::from_str(&format!("{}{name}", label_for(*ms))));
        }
    }
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(460.0, 262.0)));
    scroll.setHasVerticalScroller(true);
    scroll.setBorderType(objc2_app_kit::NSBorderType::BezelBorder);
    let preview = NSTextView::initWithFrame(NSTextView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(440.0, 262.0)));
    preview.setEditable(false);
    preview.setRichText(true);
    preview.setAccessibilityLabel(Some(&NSString::from_str("Version preview")));
    scroll.setDocumentView(Some(&preview));
    holder.addSubview(&pop);
    holder.addSubview(&scroll);
    let newest_first: Vec<PathBuf> = versions.iter().rev().map(|(_, p)| p.clone()).collect();
    let show_it = {
        let (preview, paths) = (preview.clone(), newest_first.clone());
        move |i: usize| {
            if let Some(t) = paths.get(i).and_then(|p| store::read_rtfd(p))
                && let Some(s) = storage_of_view(&preview)
            {
                s.setAttributedString(&t);
            }
        }
    };
    show_it(0);
    // The preview follows the popup without another target class: the popup's own action block.
    set_popup_action(&pop, {
        let pop2 = pop.clone();
        move || show_it(pop2.indexOfSelectedItem().max(0) as usize)
    });
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Version history"));
    alert.setInformativeText(&NSString::from_str("Pick an earlier version to preview. Restoring keeps the current text as a version."));
    alert.setAccessoryView(Some(&holder));
    for t in ["Restore this version", "Close"] {
        let b = alert.addButtonWithTitle(&NSString::from_str(t));
        b.setAccessibilityLabel(Some(&NSString::from_str(t)));
    }
    let (tab, pop3) = (ed.tab, pop.clone());
    let done = move |r: isize| {
        if r == NSAlertFirstButtonReturn
            && let Some(e) = super::editor_of(tab)
            && let Some(p) = newest_first.get(pop3.indexOfSelectedItem().max(0) as usize)
        {
            restore(&e, p);
        }
    };
    match crate::features::window::for_context(&cx) {
        Some(b) => crate::features::window::sheet::alert_on(&alert, &b.window, done),
        None => crate::features::window::sheet::alert(&alert, mtm, done),
    }
}

mod popup_action {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};

    pub struct Ivars {
        pub f: RefCell<Option<Box<dyn Fn()>>>,
    }

    define_class!(
        /// Runs a closure when a popup changes.
        // SAFETY: NSObject may be subclassed; the closure is dropped with the object.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "OnyxDocPopupAction"]
        #[ivars = Ivars]
        pub struct Runner;

        // SAFETY: NSObjectProtocol has no extra requirements.
        unsafe impl NSObjectProtocol for Runner {}

        impl Runner {
            #[unsafe(method(run:))]
            fn run(&self, _sender: Option<&AnyObject>) {
                if let Some(f) = &*self.ivars().f.borrow() {
                    f();
                }
            }
        }
    );

    pub fn make(mtm: MainThreadMarker, f: Box<dyn Fn()>) -> Retained<Runner> {
        let this = Runner::alloc(mtm).set_ivars(Ivars { f: RefCell::new(Some(f)) });
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    static RUNNERS: std::cell::RefCell<Vec<Retained<popup_action::Runner>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn set_popup_action(pop: &NSPopUpButton, f: impl Fn() + 'static) {
    let mtm = objc2::MainThreadMarker::new().expect("main thread");
    let r = popup_action::make(mtm, Box::new(f));
    // SAFETY: the runner is kept alive in a thread local (a few small objects per sheet).
    unsafe {
        pop.setTarget(Some(&r));
        pop.setAction(Some(objc2::sel!(run:)));
    }
    RUNNERS.with(|v| {
        let mut v = v.borrow_mut();
        if v.len() > 8 {
            v.remove(0);
        }
        v.push(r);
    });
}

#[allow(dead_code)]
fn _t(_: Option<Retained<NSTextView>>) {}

#[cfg(test)]
mod tests {
    #[test]
    fn keep_is_twenty() {
        assert_eq!(super::KEEP, 20);
    }
}
