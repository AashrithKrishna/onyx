//! The element picker and the Zap bar. A session runs `ZAP_PICKER` in the Boost's own world on
//! the shown page; each pick arrives as a message on the `onyxTweaks` handler, which only
//! answers for the page and host of the Boost being edited.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSBox, NSButton, NSColor, NSStackView, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSWorkspace,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use onyx_tweaks::boost::Boost;
use uuid::Uuid;

use super::fn_target::FnTarget;
use super::zap::{self, Kind, Message};
use super::{PICKER_WORLD, editor, keys};
use crate::features::window::find;

struct Session {
    window: u64,
    tab: Uuid,
    host: String,
    include_subdomains: bool,
    kind: Kind,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    static BARS: RefCell<HashMap<u64, Rc<Bar>>> = RefCell::default();
}

/// Whether a message from `host` on `tab` of `window` is for the running session.
pub fn host_ok(window: u64, tab: Uuid, host: &str) -> bool {
    SESSION.with(|s| {
        s.borrow().as_ref().is_some_and(|s| {
            s.window == window && s.tab == tab && zap::host_matches(&s.host, s.include_subdomains, host)
        })
    })
}

/// Starts picking on the window's shown page for `boost` (it must be the page's site).
pub fn start(window: u64, boost: Boost, kind: Kind) {
    let Some(b) = find(window) else { return };
    let (Some(tab), Some(page)) = (b.shown(), b.shown_page()) else {
        return;
    };
    let on_site = onyx_engine::PageView::current_url(&*page)
        .is_some_and(|u| boost.matches(&u) || boost.host == u.host_str().unwrap_or_default());
    if !on_site {
        return b.toast("Open the site this Boost is for first.");
    }
    SESSION.with(|s| {
        *s.borrow_mut() = Some(Session {
            window,
            tab,
            host: boost.host.clone(),
            include_subdomains: boost.include_subdomains,
            kind,
        });
    });
    run(&page);
    if let Some(bar) = bar(window) {
        bar.show(kind == Kind::Zap);
    }
}

fn run(page: &onyx_engine_webkit::WebKitPage) {
    let script = SESSION.with(|s| s.borrow().as_ref().map(|s| zap::picker_script(onyx_tweaks::resources::ZAP_PICKER, s.kind)));
    if let Some(script) = script {
        page.eval_in_world(&script, Some(PICKER_WORLD), Box::new(|_| {}));
    }
}

/// Ends the session: cancels the page's picker and hides the bar.
pub fn stop() {
    let session = SESSION.with(|s| s.borrow_mut().take());
    let Some(s) = session else { return };
    if let Some(page) = find(s.window).and_then(|b| b.pages.borrow().get(s.tab)) {
        page.eval_in_world(zap::CANCEL_SCRIPT, Some(PICKER_WORLD), Box::new(|_| {}));
    }
    if let Some(bar) = bar(s.window) {
        bar.hide();
    }
}

/// A message from the handler of `tab` in `window`.
pub fn on_message(window: u64, tab: Uuid, body: &str) {
    let Some(msg) = zap::parse(body) else { return };
    let active = SESSION.with(|s| s.borrow().as_ref().is_some_and(|s| s.window == window && s.tab == tab));
    if !active {
        return;
    }
    match msg {
        Message::Cancel => stop(),
        Message::Pick { kind, selector } => pick(window, tab, kind, selector),
    }
}

fn pick(window: u64, tab: Uuid, kind: Kind, selector: String) {
    let (Some(b), Some(ed)) = (find(window), editor::current()) else {
        return stop();
    };
    let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    let dissolve = zap::should_dissolve(b.cx.settings.borrow().get(&keys().dissolve_on_zap), &ed.boost(), reduce);
    let shown = selector.clone();
    let finish = move || {
        let Some(ed) = editor::current() else { return };
        ed.add_pick(kind, &selector);
        // Zap goes on until Esc or Done; focus is one pick.
        if kind == Kind::Zap {
            if let Some(page) = find(window).and_then(|b| b.pages.borrow().get(tab)) {
                run(&page);
            }
        } else {
            stop();
        }
    };
    if dissolve && kind == Kind::Zap {
        if let Some(page) = b.pages.borrow().get(tab) {
            page.eval_in_world(&zap::dissolve_script(&shown), Some(PICKER_WORLD), Box::new(|_| {}));
        }
        let _ = DispatchQueue::main().after(
            DispatchTime::try_from(Duration::from_millis(zap::DISSOLVE_MS)).expect("a small duration"),
            finish,
        );
    } else {
        finish();
    }
}

// MARK: - The Zap bar

pub struct Bar {
    view: Retained<NSView>,
    _target: Retained<FnTarget>,
}

impl Bar {
    fn new(mtm: MainThreadMarker) -> Bar {
        let t = FnTarget::new(mtm);
        let text = NSTextField::labelWithString(&NSString::from_str(zap::ZAP_BAR_TEXT), mtm);
        text.setAccessibilityLabel(Some(&NSString::from_str(zap::ZAP_BAR_TEXT)));
        // SAFETY: plain push buttons; the target is bound below.
        let undo = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Undo"), None, None, mtm) };
        let done = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Done"), None, None, mtm) };
        undo.setAccessibilityLabel(Some(&NSString::from_str("Undo last zap")));
        done.setAccessibilityLabel(Some(&NSString::from_str("Finish zapping")));
        t.bind(&undo, |_| {
            if let Some(e) = editor::current() {
                e.undo_zap();
            }
        });
        t.bind(&done, |_| stop());
        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        stack.setSpacing(10.0);
        stack.setEdgeInsets(NSEdgeInsets { top: 6.0, left: 12.0, bottom: 6.0, right: 12.0 });
        for v in [&*text as &NSView, &undo, &done] {
            stack.addArrangedSubview(v);
        }
        let bx = NSBox::new(mtm);
        bx.setBoxType(objc2_app_kit::NSBoxType::Custom);
        bx.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
        bx.setCornerRadius(10.0);
        bx.setFillColor(&NSColor::windowBackgroundColor());
        bx.setContentView(Some(&stack));
        bx.setFrame(NSRect::new(NSPoint::new(0.0, 40.0), NSSize::new(430.0, 36.0)));
        bx.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin);
        bx.setHidden(true);
        bx.setAccessibilityLabel(Some(&NSString::from_str("Zap bar")));
        Bar { view: Retained::into_super(bx), _target: t }
    }

    fn show(&self, on: bool) {
        self.view.setHidden(!on);
    }

    fn hide(&self) {
        self.view.setHidden(true);
    }
}

fn bar(window: u64) -> Option<Rc<Bar>> {
    BARS.with(|b| b.borrow().get(&window).cloned())
}

/// Adds the window's Zap bar (hidden) to its page area. Not an overlay: overlays are stretched
/// over the whole page, and the bar is a small card.
pub fn install_bar(window: u64, mtm: MainThreadMarker, content: &NSView) {
    let bar = BARS.with(|b| {
        b.borrow_mut()
            .entry(window)
            .or_insert_with(|| Rc::new(Bar::new(mtm)))
            .clone()
    });
    bar.view.setFrame(NSRect::new(
        NSPoint::new((content.bounds().size.width - 430.0) / 2.0, 40.0),
        NSSize::new(430.0, 36.0),
    ));
    content.addSubview(&bar.view);
}
