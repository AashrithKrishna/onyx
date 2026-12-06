//! Step 13c: live folders. Folders whose tabs follow a source (GitHub, Asana, a feed). A timer
//! that starts after launch asks the tracker which folders are due, fetches on a worker thread
//! and reconciles on the main thread. Items are ordinary tabs, so clicking one opens it.
//! Read-only: nothing is ever written back to a service. Tokens live in the Keychain.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-ai-live-app.md`.

mod model;
pub(crate) mod options_ui;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSMenu, NSMenuItem, NSSecureTextField,
    NSTextField,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::swift_codable::now;
use onyx_live::{LiveKind, fetch, forget_dismissed, reconcile};
use uuid::Uuid;

use self::model::{FEED, SOURCES, Tracker, badge, credentials_for, feed_source, feed_title_to_apply, token_for};
use crate::context::AppContext;
use crate::features::ai::keychain;
use crate::features::window::{browser, windows};
use crate::features::Feature;

pub struct Live;

pub static FEATURE: Live = Live;

/// The first refresh waits this long, so it never competes with the first frame.
const FIRST_DELAY: Duration = Duration::from_secs(5);
/// How often the tracker is asked what is due (each folder's own interval is 10 minutes).
const TICK: Duration = Duration::from_secs(60);

/// Whether the tick loop is running.
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    static TRACKER: RefCell<Tracker> = RefCell::new(Tracker::default());
    static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) };
}

impl Feature for Live {
    fn install(&self, cx: &AppContext) {
        // `install` runs for every window; the target and the tick loop are app-wide.
        TARGET.with(|t| {
            t.borrow_mut().get_or_insert_with(|| Target::new(cx.mtm));
        });
        if !STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            after(FIRST_DELAY, tick);
        }
    }

    fn space_menu(&self, cx: &AppContext, space: Uuid, menu: &NSMenu) {
        add_new_menu(cx.mtm, space, menu);
    }

    fn item_menu(&self, cx: &AppContext, item: Uuid, menu: &NSMenu) {
        let Ok(c) = cx.controller.try_borrow() else { return };
        let Some(it) = c.tree().item(item).filter(|i| i.is_folder()) else { return };
        let kind = it.live.as_ref().and_then(|l| LiveKind::parse(&l.0));
        match (kind, c.tree().space_id_of(item)) {
            (Some(kind), _) => {
                add_item(cx.mtm, menu, "Refresh now", sel!(refreshLive:), &item.to_string());
                add_item(cx.mtm, menu, "Options…", sel!(liveOptions:), &item.to_string());
                if token_for(&kind).is_some() {
                    add_item(cx.mtm, menu, "Update token…", sel!(updateToken:), &item.to_string());
                }
            }
            (None, Some(space)) => add_new_menu(cx.mtm, space, menu),
            (None, None) => {}
        }
    }

    fn row_badge(&self, cx: &AppContext, item: Uuid) -> Option<(String, String)> {
        let c = cx.controller.try_borrow().ok()?;
        c.tree().item(item)?.live.as_ref()?;
        let unread = c.unread_in(item);
        TRACKER.with(|t| badge(unread, t.borrow().error(item)))
    }
}

/// Runs after the first frame and then every minute.
fn tick() {
    run_due();
    after(TICK, tick);
}

fn after(delay: Duration, f: impl FnOnce() + Send + 'static) {
    let when = DispatchTime::try_from(delay).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, f);
}

/// Starts a worker fetch for every live folder that is due.
fn run_due() {
    let Some(cx) = crate::context::context() else { return };
    let folders: Vec<(Uuid, String)> = match cx.controller.try_borrow() {
        Ok(c) => c.live_folders(),
        Err(_) => return,
    };
    options_ui::prune_to(&cx, &folders.iter().map(|(id, _)| *id).collect());
    let intervals: Vec<(Uuid, Duration)> = folders
        .iter()
        .map(|(id, raw)| {
            let every = LiveKind::parse(raw).map_or(Duration::from_secs(600), |k| options_ui::options_for(&cx, *id, &k).interval());
            (*id, every)
        })
        .collect();
    let due = TRACKER.with(|t| t.borrow_mut().take_due(&intervals, now()));
    for (id, raw) in folders.into_iter().filter(|(id, _)| due.contains(id)) {
        let Some(kind) = LiveKind::parse(&raw) else {
            // A source from a newer build: leave the folder as it is.
            TRACKER.with(|t| t.borrow_mut().finish(id, Ok(()), now()));
            continue;
        };
        // Read here, not on the worker: the Keychain item belongs to the main app.
        let creds = credentials_for(&kind, keychain::get);
        let options = options_ui::options_for(&cx, id, &kind).to_live();
        std::thread::spawn(move || {
            let result = fetch(&kind, &options, &creds, &onyx_live::fetch::UreqFetcher::default(), now());
            DispatchQueue::main().exec_async(move || apply(id, kind, result));
        });
    }
}

/// On the main thread: a good fetch reconciles the folder; a failure only sets the badge, so
/// the folder's tabs are never closed by an error.
fn apply(folder: Uuid, kind: LiveKind, result: Result<onyx_live::Fetched, onyx_live::LiveError>) {
    let Some(cx) = crate::context::context() else { return };
    let outcome = match result {
        Ok(fetched) => {
            let Ok(mut c) = cx.controller.try_borrow_mut() else {
                // Busy: try again on the next tick.
                TRACKER.with(|t| t.borrow_mut().finish(folder, Err(onyx_live::LiveError::Failed("busy".into())), 0.0));
                return;
            };
            let dismissed = c.live_dismissed(folder);
            let keeping: HashSet<Uuid> = c.selected().into_iter().collect();
            let entries = fetched.entries;
            let _ = c.apply_live(|tree, at| reconcile(tree, folder, &entries, &dismissed, &keeping, at));
            let kept = forget_dismissed(&dismissed, &entries);
            if kept != dismissed {
                c.set_live_dismissed(folder, kept);
            }
            let current = c.tree().item(folder).map(|i| i.display_title().to_string());
            if let Some(title) = current.and_then(|cur| feed_title_to_apply(&cur, &kind, fetched.title.as_deref())) {
                let _ = c.apply_live(|tree, at| tree.rename(folder, Some(&title), at));
            }
            Ok(())
        }
        Err(e) => Err(e),
    };
    TRACKER.with(|t| t.borrow_mut().finish(folder, outcome, now()));
    for b in windows() {
        b.sidebar.reload();
    }
}

// MARK: - Menus

fn add_item(mtm: MainThreadMarker, menu: &NSMenu, title: &str, action: objc2::runtime::Sel, represented: &str) {
    let Some(target) = TARGET.with(|t| t.borrow().clone()) else { return };
    // SAFETY: `Target` implements every action passed here.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(""),
        )
    };
    let rep = NSString::from_str(represented);
    // SAFETY: the actions read the represented object back as an NSString; the target lives for
    // the app's life.
    unsafe {
        item.setTarget(Some(&*target as &AnyObject));
        item.setRepresentedObject(Some(&rep as &AnyObject));
    }
    menu.addItem(&item);
}

/// "New live folder" with one entry per source, for the space `space`.
fn add_new_menu(mtm: MainThreadMarker, space: Uuid, menu: &NSMenu) {
    let sub = NSMenu::new(mtm);
    for (raw, title) in SOURCES.iter().chain([&(FEED, "RSS or Atom feed…")]) {
        add_item(mtm, &sub, title, sel!(newLive:), &format!("{space}|{raw}"));
    }
    let holder = NSMenuItem::new(mtm);
    holder.setTitle(&NSString::from_str("New live folder"));
    holder.setSubmenu(Some(&sub));
    menu.addItem(&holder);
}

// MARK: - Making a folder

fn represented(sender: Option<&NSMenuItem>) -> Option<String> {
    sender?
        .representedObject()?
        .downcast::<NSString>()
        .ok()
        .map(|s| s.to_string())
}

/// The menu's "New live folder > <source>": asks for what is missing (a feed address, a token),
/// then makes the folder and fetches it.
fn new_folder(space: Uuid, raw: &str) {
    if raw == FEED {
        prompt(
            "Add an RSS or Atom feed",
            "Enter the address of the feed. Onyx checks it for new items every ten minutes.",
            "Feed address",
            false,
            "Add",
            move |text| match feed_source(&text) {
                Some(source) => create(space, &source),
                None => toast("That isn't a feed address"),
            },
        );
        return;
    }
    let Some(kind) = LiveKind::parse(raw) else { return };
    match token_for(&kind) {
        Some((account, service)) if keychain::get(account).is_none() => {
            let raw = raw.to_string();
            ask_token(account, service, move || create(space, &raw));
        }
        _ => create(space, raw),
    }
}

fn ask_token(account: &'static str, service: &'static str, then: impl FnOnce() + 'static) {
    prompt(
        &format!("{service} access token"),
        &format!("Paste a personal access token. It is kept in your Keychain and sent only to {service}."),
        &format!("{service} access token"),
        true,
        "Save",
        move |token| match keychain::set(account, token.trim()) {
            Ok(()) if !token.trim().is_empty() => then(),
            Ok(()) => toast("No token was saved"),
            Err(_) => toast("Couldn't save the token to your Keychain"),
        },
    );
}

fn create(space: Uuid, raw: &str) {
    let (Some(cx), Some(kind)) = (crate::context::context(), LiveKind::parse(raw)) else { return };
    let made = cx
        .controller
        .try_borrow_mut()
        .map(|mut c| c.create_live_folder(raw, &kind.placeholder_title(), space));
    if let Ok(Ok(id)) = made {
        refresh(id);
    } else {
        toast("Couldn't make the live folder");
    }
}

fn refresh(folder: Uuid) {
    TRACKER.with(|t| t.borrow_mut().request(folder));
    run_due();
}

fn toast(text: &str) {
    if let Some(b) = browser() {
        b.toast(text);
    }
}

/// A sheet with one text field. `done` runs with the text when the person chooses the first
/// button; Cancel does nothing.
fn prompt(
    title: &str,
    info: &str,
    label: &str,
    secure: bool,
    ok: &str,
    done: impl FnOnce(String) + 'static,
) {
    let (Some(cx), Some(b)) = (crate::context::context(), browser()) else { return };
    let mtm = cx.mtm;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(info));
    let field: Retained<NSTextField> = if secure {
        NSSecureTextField::new(mtm).into_super()
    } else {
        NSTextField::new(mtm)
    };
    field.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(280.0, 24.0)));
    field.setAccessibilityLabel(Some(&NSString::from_str(label)));
    alert.setAccessoryView(Some(&field));
    for t in [ok, "Cancel"] {
        let button = alert.addButtonWithTitle(&NSString::from_str(t));
        button.setAccessibilityLabel(Some(&NSString::from_str(t)));
    }
    alert.window().setInitialFirstResponder(Some(&field));
    let done = Cell::new(Some(done));
    let read = field.clone();
    let handler = RcBlock::new(move |response: isize| {
        if response == NSAlertFirstButtonReturn
            && let Some(done) = done.take()
        {
            done(read.stringValue().to_string());
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&b.window, Some(&handler));
}

define_class!(
    /// The menu items' actions.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxLiveTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(newLive:))]
        fn new_live(&self, sender: Option<&NSMenuItem>) {
            let Some(rep) = represented(sender) else { return };
            if let Some((space, raw)) = rep.split_once('|')
                && let Ok(space) = Uuid::parse_str(space)
            {
                new_folder(space, raw);
            }
        }

        #[unsafe(method(refreshLive:))]
        fn refresh_live(&self, sender: Option<&NSMenuItem>) {
            if let Some(id) = represented(sender).and_then(|s| Uuid::parse_str(&s).ok()) {
                refresh(id);
            }
        }

        #[unsafe(method(liveOptions:))]
        fn live_options(&self, sender: Option<&NSMenuItem>) {
            let Some(id) = represented(sender).and_then(|s| Uuid::parse_str(&s).ok()) else { return };
            let kind = crate::context::context().and_then(|cx| {
                let c = cx.controller.try_borrow().ok()?;
                LiveKind::parse(&c.tree().item(id)?.live.as_ref()?.0)
            });
            if let Some(kind) = kind {
                options_ui::show(id, kind);
            }
        }

        #[unsafe(method(updateToken:))]
        fn update_token(&self, sender: Option<&NSMenuItem>) {
            let Some(id) = represented(sender).and_then(|s| Uuid::parse_str(&s).ok()) else { return };
            let kind = crate::context::context().and_then(|cx| {
                let c = cx.controller.try_borrow().ok()?;
                LiveKind::parse(&c.tree().item(id)?.live.as_ref()?.0)
            });
            if let Some((account, service)) = kind.as_ref().and_then(token_for) {
                ask_token(account, service, move || refresh(id));
            }
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: a plain NSObject subclass with no ivars.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}
