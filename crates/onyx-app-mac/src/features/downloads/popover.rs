//! A download as a row: its text, its actions, and the popover that lists them. The model is
//! pure; the views are AppKit.

use onyx_downloads::list::{Item, State};

/// What the row needs to know besides the item.
#[derive(Debug, Clone, Copy, Default)]
pub struct RowCtx {
    /// The file is on disk now.
    pub exists: bool,
    /// The person moved it to the Trash from here.
    pub trashed: bool,
    /// A dangerous type that finished: Keep or Delete first.
    pub needs_check: bool,
    /// A failed download whose saved progress and `.part` are still there: it can continue.
    pub resumable: bool,
    pub eta: Option<f64>,
}

/// "3.1 MB": decimal units, one decimal under ten.
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if v < 10.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

/// "12 MB of 40 MB".
pub fn progress_text(received: u64, total: u64) -> String {
    format!("{} of {}", size_text(received), size_text(total))
}

pub fn eta_text(secs: f64) -> String {
    if !secs.is_finite() || secs < 5.0 {
        return "A few seconds left".into();
    }
    let s = secs.round() as u64;
    let (n, unit) = match s {
        0..=89 => (s, "sec"),
        90..=5399 => ((s as f64 / 60.0).round() as u64, "min"),
        _ => ((s as f64 / 3600.0).round() as u64, "hr"),
    };
    format!("{n} {unit} left")
}

/// The site a download came from, for the status line and the risk note.
pub fn host(i: &Item) -> String {
    i.url.host_str().unwrap_or_default().trim_start_matches("www.").to_string()
}

/// One status line: "12 MB of 40 MB \u{b7} 2 min left", "Done \u{b7} 40 MB \u{b7} example.com",
/// "Failed: reason".
pub fn state_text(i: &Item, ctx: &RowCtx) -> String {
    if ctx.trashed {
        return "Moved to Trash".into();
    }
    match &i.state {
        State::Waiting => "Starting".into(),
        State::Running | State::Paused => {
            let mut parts = vec![match i.total {
                Some(total) => progress_text(i.received, total),
                None => size_text(i.received),
            }];
            if let Some(eta) = ctx.eta {
                parts.push(eta_text(eta));
            }
            parts.join(" \u{b7} ")
        }
        State::Done if ctx.needs_check => "Needs a check".into(),
        State::Done if !ctx.exists => "File moved or deleted".into(),
        State::Done => {
            let mut parts = vec!["Done".to_string(), size_text(i.received)];
            let host = host(i);
            if !host.is_empty() {
                parts.push(host);
            }
            parts.join(" \u{b7} ")
        }
        State::Failed(why) => format!("Failed: {why}"),
        State::Cancelled => "Cancelled".into(),
    }
}

/// Why a file that needs a check is held back.
pub fn risk_text(i: &Item) -> String {
    let from = host(i);
    let from = if from.is_empty() { "this site".to_string() } else { from };
    format!("This type of file can change your Mac. Only keep it if you trust {from}.")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Cancel,
    Open,
    ShowInFinder,
    QuickLook,
    MoveToTrash,
    CopyLink,
    Remove,
    /// A dangerous file the person looked at and wants.
    Keep,
    /// A dangerous file the person does not want: to the Trash.
    Delete,
    TryAgain,
    /// Continue a stopped download from what is already on disk.
    Resume,
}

impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Action::Cancel => "Cancel",
            Action::Open => "Open",
            Action::ShowInFinder => "Show in Finder",
            Action::QuickLook => "Quick Look",
            Action::MoveToTrash => "Move to Trash",
            Action::CopyLink => "Copy link",
            Action::Remove => "Remove from list",
            Action::Keep => "Keep",
            Action::Delete => "Delete",
            Action::TryAgain => "Retry",
            Action::Resume => "Resume",
        }
    }
}

/// The actions a row offers. There is no pause: a stopped download offers "Resume" when Onyx
/// kept its progress (see `resume`), else "Retry" from the start.
pub fn actions(i: &Item, ctx: &RowCtx) -> Vec<Action> {
    use Action::*;
    if ctx.trashed {
        return vec![CopyLink, Remove];
    }
    match &i.state {
        State::Waiting | State::Running | State::Paused => vec![Cancel, CopyLink],
        State::Done if ctx.needs_check && ctx.exists => vec![Keep, Delete],
        State::Done if ctx.exists => vec![Open, ShowInFinder, QuickLook, MoveToTrash, CopyLink, Remove],
        State::Done => vec![CopyLink, Remove],
        State::Failed(_) if ctx.resumable => vec![Resume, CopyLink, Remove],
        State::Failed(_) | State::Cancelled => vec![TryAgain, CopyLink, Remove],
    }
}

/// The buttons that show when the pointer is over the row. The rest are in its context menu.
pub fn hover_actions(i: &Item, ctx: &RowCtx) -> Vec<Action> {
    use Action::*;
    if ctx.trashed {
        return vec![Remove];
    }
    match &i.state {
        State::Waiting | State::Running | State::Paused => vec![Cancel],
        State::Done if ctx.needs_check && ctx.exists => vec![],
        State::Done if ctx.exists => vec![Open, ShowInFinder, Remove],
        State::Done => vec![Remove],
        State::Failed(_) if ctx.resumable => vec![Resume, Remove],
        State::Failed(_) | State::Cancelled => vec![TryAgain, Remove],
    }
}

/// Safari's list of files that are safe to open on their own: documents, pictures, text, movies
/// and sound. Never an archive, an installer or an app (and nothing `needs_check`).
pub fn safe_to_open(name: &str) -> bool {
    const SAFE: &[&str] = &[
        "pdf", "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "tiff", "tif", "bmp", "txt", "rtf",
        "mov", "mp4", "m4v", "mp3", "m4a", "wav", "aac", "aiff",
    ];
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase());
    ext.is_some_and(|e| SAFE.contains(&e.as_str())) && !super::store_io::needs_check(name)
}

// MARK: - Views

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSBezierPath, NSButton, NSColor, NSDraggingContext, NSDraggingItem,
    NSDraggingSession, NSDraggingSource, NSEvent, NSImage, NSImageView, NSLayoutAttribute,
    NSLayoutConstraintOrientation, NSMenu, NSMenuItem, NSProgressIndicator, NSProgressIndicatorStyle,
    NSStackView, NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSUserInterfaceLayoutOrientation,
    NSView, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSString, NSURL};
use uuid::Uuid;

use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::theme_look::Tone;

/// The list's row width, which the popover and the Library both give their rows.
pub const ROW_WIDTH: f64 = 360.0;
const ICON: f64 = 32.0;
const SIDE: f64 = 12.0;
const GAP: f64 = 10.0;

fn file_icon(mtm: MainThreadMarker, path: Option<&Path>, exists: bool) -> Retained<NSImageView> {
    let image: Option<Retained<NSImage>> = match path {
        Some(p) if exists => Some(NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&p.to_string_lossy()))),
        _ => NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("doc"), None),
    };
    let v = match image {
        Some(i) => NSImageView::imageViewWithImage(&i, mtm),
        None => NSImageView::new(mtm),
    };
    v.setAccessibilityElement(false);
    v.setTranslatesAutoresizingMaskIntoConstraints(false);
    v.widthAnchor().constraintEqualToConstant(ICON).setActive(true);
    v.heightAnchor().constraintEqualToConstant(ICON).setActive(true);
    v
}

impl Action {
    /// The SF Symbol of the action's button: one distinct glyph each.
    fn symbol(self) -> &'static str {
        match self {
            Action::Cancel => "xmark.circle",
            Action::Open => "arrow.up.forward.app",
            Action::ShowInFinder => "folder",
            Action::QuickLook => "eye",
            Action::MoveToTrash | Action::Delete => "trash",
            Action::CopyLink => "link",
            Action::Remove => "xmark.bin",
            Action::Keep => "checkmark",
            Action::TryAgain => "arrow.clockwise",
            Action::Resume => "arrow.down.circle",
        }
    }
}

fn label(mtm: MainThreadMarker, text: &str, size: onyx_core::fonts::Text, secondary: bool) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    t.setFont(Some(&crate::context::Typography.font(size, onyx_core::fonts::Weight::Regular)));
    if secondary {
        t.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    t.setAlignment(objc2_app_kit::NSTextAlignment::Left);
    t.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    t.setContentCompressionResistancePriority_forOrientation(250.0, NSLayoutConstraintOrientation::Horizontal);
    t
}

#[derive(Default)]
pub struct RowIvars {
    hover: Cell<bool>,
    /// A click opens the file, and the file can be dragged out.
    file: RefCell<Option<PathBuf>>,
    on_open: RefCell<Option<Rc<dyn Fn()>>>,
    /// The hover buttons, shown only while the pointer is over the row.
    buttons: RefCell<Option<Retained<NSView>>>,
    down: Cell<Option<NSPoint>>,
    dragged: Cell<bool>,
}

define_class!(
    /// A download's row: highlights under the pointer, shows its buttons then, opens the file on
    /// a click and lets a finished file be dragged out.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDownloadRow"]
    #[ivars = RowIvars]
    pub struct RowView;

    unsafe impl NSObjectProtocol for RowView {}

    unsafe impl NSDraggingSource for RowView {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn source_mask(&self, _s: &NSDraggingSession, _c: NSDraggingContext) -> objc2_app_kit::NSDragOperation {
            objc2_app_kit::NSDragOperation::Copy
        }
    }

    impl RowView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            if self.ivars().hover.get() {
                crate::features::window::look::color(Tone::Hover).setFill();
                let b = self.bounds();
                let r = NSRect::new(NSPoint::new(b.origin.x + 4.0, b.origin.y + 1.0), objc2_foundation::NSSize::new(b.size.width - 8.0, b.size.height - 2.0));
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 8.0, 8.0).fill();
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _e: &NSEvent) {
            self.set_hover(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &NSEvent) {
            self.set_hover(false);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            self.ivars().down.set(Some(self.convertPoint_fromView(e.locationInWindow(), None)));
            self.ivars().dragged.set(false);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) {
            let iv = self.ivars();
            let Some(from) = iv.down.get().filter(|_| !iv.dragged.get()) else { return };
            let at = self.convertPoint_fromView(e.locationInWindow(), None);
            if (at.x - from.x).hypot(at.y - from.y) < 4.0 {
                return;
            }
            let Some(path) = iv.file.borrow().clone().filter(|p| p.exists()) else { return };
            iv.dragged.set(true);
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            let writer = ProtocolObject::from_retained(url);
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
            let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&path.to_string_lossy()));
            // SAFETY: an NSImage is a valid drag image.
            unsafe { item.setDraggingFrame_contents(NSRect::new(at, objc2_foundation::NSSize::new(ICON, ICON)), Some(&icon)) };
            let source = ProtocolObject::from_ref(self);
            self.beginDraggingSessionWithItems_event_source(&objc2_foundation::NSArray::from_retained_slice(&[item]), e, source);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _e: &NSEvent) {
            let iv = self.ivars();
            if iv.down.take().is_some() && !iv.dragged.get() {
                let open = iv.on_open.borrow().clone();
                if iv.file.borrow().is_some() && let Some(f) = open {
                    f();
                }
            }
        }
    }
);

impl RowView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RowIvars::default());
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        // SAFETY: tracking areas hold their owner weakly; the row owns the area through its view.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveAlways
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(&*this as &objc2::runtime::AnyObject),
                None,
            )
        };
        this.addTrackingArea(&area);
        this
    }

    fn set_hover(&self, on: bool) {
        self.ivars().hover.set(on);
        if let Some(b) = self.ivars().buttons.borrow().as_ref() {
            b.setAlphaValue(if on { 1.0 } else { 0.0 });
        }
        self.setNeedsDisplay(true);
    }
}

/// Shows the hover buttons of the first row under `root`, as if the pointer were on it (self-test).
pub fn hover_first_row(root: &NSView) -> bool {
    if let Some(r) = root.downcast_ref::<RowView>() {
        r.set_hover(true);
        return true;
    }
    root.subviews().iter().any(|s| hover_first_row(&s))
}

/// A row's views: kept so a progress event changes them in place.
pub struct RowViews {
    pub view: Retained<NSView>,
    state: Retained<NSTextField>,
    bar: Option<Retained<NSProgressIndicator>>,
}

#[derive(PartialEq, Debug)]
enum BarKind {
    None,
    Known,
    Unknown,
}

fn bar_kind(item: &Item) -> BarKind {
    match (&item.state, item.total) {
        (State::Running | State::Waiting, Some(t)) if t > 0 => BarKind::Known,
        (State::Running | State::Waiting, _) => BarKind::Unknown,
        _ => BarKind::None,
    }
}

/// What gives a row its shape: its buttons, its bar and its icon. A change rebuilds the row;
/// anything else (the numbers) updates it in place.
pub fn row_key(item: &Item, ctx: &RowCtx) -> String {
    format!(
        "{:?}|{:?}|{}|{}|{}",
        actions(item, ctx),
        bar_kind(item),
        ctx.exists,
        item.path.is_some(),
        item.name
    )
}

impl RowViews {
    /// Sets the text and the bar from the item's numbers.
    pub fn update(&self, item: &Item, ctx: &RowCtx) {
        let text = state_text(item, ctx);
        if self.state.stringValue().to_string() != text {
            self.state.setStringValue(&NSString::from_str(&text));
            self.view
                .setAccessibilityLabel(Some(&NSString::from_str(&format!("{}, {}", item.name, text))));
        }
        if let (Some(bar), Some(t)) = (&self.bar, item.total.filter(|t| *t > 0)) {
            bar.setMaxValue(t as f64);
            bar.setDoubleValue(item.received as f64);
        }
    }
}

/// A 24 pt button with one glyph, labelled for VoiceOver and with a tooltip.
fn icon_button(
    mtm: MainThreadMarker,
    target: &FnTarget,
    a: Action,
    name: &str,
    f: impl Fn() + 'static,
) -> Retained<NSButton> {
    let title = a.title();
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(a.symbol()),
        Some(&NSString::from_str(title)),
    );
    // SAFETY: a plain button; the target is bound below.
    let b = unsafe {
        match &image {
            Some(i) => NSButton::buttonWithImage_target_action(i, None, None, mtm),
            None => NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm),
        }
    };
    b.setBordered(false);
    b.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    for anchor in [b.widthAnchor(), b.heightAnchor()] {
        anchor.constraintEqualToConstant(24.0).setActive(true);
    }
    b.setToolTip(Some(&NSString::from_str(title)));
    b.setAccessibilityLabel(Some(&NSString::from_str(&format!("{title} {name}"))));
    target.bind(&b, move |_| f());
    b
}

/// One row: icon, name, one status line (and a thin bar while it runs), the hover buttons, and
/// a context menu with every action. A dangerous file keeps its two buttons and a plain reason.
pub fn row_view(
    mtm: MainThreadMarker,
    target: &FnTarget,
    item: &Item,
    ctx: &RowCtx,
    on_action: impl Fn(Action, Uuid) + Clone + 'static,
) -> RowViews {
    let text = state_text(item, ctx);
    let row = RowView::new(mtm);
    row.setTranslatesAutoresizingMaskIntoConstraints(false);
    let icon = file_icon(mtm, item.path.as_deref(), ctx.exists);
    row.addSubview(&icon);
    icon.leadingAnchor().constraintEqualToAnchor_constant(&row.leadingAnchor(), SIDE).setActive(true);
    icon.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()).setActive(true);

    // The hover buttons, at the trailing edge.
    let hover = hover_actions(item, ctx);
    let buttons = NSStackView::new(mtm);
    buttons.setSpacing(2.0);
    buttons.setTranslatesAutoresizingMaskIntoConstraints(false);
    for a in &hover {
        let (id, f, a) = (item.id, on_action.clone(), *a);
        buttons.addArrangedSubview(&icon_button(mtm, target, a, &item.name, move || f(a, id)));
    }
    // The buttons keep exactly their own width; the text takes the rest.
    let n = hover.len() as f64;
    buttons.widthAnchor().constraintEqualToConstant((n * 24.0 + (n - 1.0).max(0.0) * 2.0).max(1.0)).setActive(true);
    buttons.setAlphaValue(0.0);
    row.addSubview(&buttons);
    buttons.trailingAnchor().constraintEqualToAnchor_constant(&row.trailingAnchor(), -8.0).setActive(true);
    buttons.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()).setActive(true);

    // The text column.
    let col = NSStackView::new(mtm);
    col.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    col.setAlignment(NSLayoutAttribute::Leading);
    col.setSpacing(2.0);
    col.setTranslatesAutoresizingMaskIntoConstraints(false);
    let name = label(mtm, &item.name, onyx_core::fonts::Text::Body, false);
    name.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingMiddle);
    let state = label(mtm, &text, onyx_core::fonts::Text::Caption, true);
    if matches!(item.state, State::Failed(_)) {
        state.setTextColor(Some(&NSColor::systemRedColor()));
        state.setToolTip(Some(&NSString::from_str(&text)));
    }
    col.addArrangedSubview(&name);
    col.addArrangedSubview(&state);
    let mut bar_out = None;
    match bar_kind(item) {
        BarKind::None => {}
        kind => {
            let bar = NSProgressIndicator::new(mtm);
            bar.setStyle(NSProgressIndicatorStyle::Bar);
            if kind == BarKind::Known {
                bar.setIndeterminate(false);
                bar.setMinValue(0.0);
                bar.setMaxValue(item.total.unwrap_or(1) as f64);
                bar.setDoubleValue(item.received as f64);
            } else {
                bar.setIndeterminate(true);
                // SAFETY: starting a spinner on the main thread.
                unsafe { bar.startAnimation(None) };
            }
            bar.setControlSize(objc2_app_kit::NSControlSize::Mini);
            bar.setAccessibilityLabel(Some(&NSString::from_str(&format!("{} progress", item.name))));
            col.addArrangedSubview(&bar);
            bar.widthAnchor().constraintEqualToAnchor(&col.widthAnchor()).setActive(true);
            bar_out = Some(bar);
        }
    }
    if ctx.needs_check && ctx.exists && item.state == State::Done {
        let why = label(mtm, &risk_text(item), onyx_core::fonts::Text::Caption, true);
        why.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByWordWrapping);
        why.setMaximumNumberOfLines(3);
        why.setPreferredMaxLayoutWidth(ROW_WIDTH - SIDE * 2.0 - ICON - GAP);
        col.addArrangedSubview(&why);
        let ask = NSStackView::new(mtm);
        ask.setSpacing(8.0);
        for a in [Action::Keep, Action::Delete] {
            // SAFETY: a plain push button; the target is bound below.
            let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(a.title()), None, None, mtm) };
            b.setControlSize(objc2_app_kit::NSControlSize::Small);
            b.setAccessibilityLabel(Some(&NSString::from_str(&format!("{} {}", a.title(), item.name))));
            let (id, f) = (item.id, on_action.clone());
            target.bind(&b, move |_| f(a, id));
            ask.addArrangedSubview(&b);
        }
        col.addArrangedSubview(&ask);
        col.setCustomSpacing_afterView(6.0, &state);
    }
    row.addSubview(&col);
    col.leadingAnchor().constraintEqualToAnchor_constant(&icon.trailingAnchor(), GAP).setActive(true);
    let end = if hover.is_empty() { row.trailingAnchor() } else { buttons.leadingAnchor() };
    col.trailingAnchor().constraintEqualToAnchor_constant(&end, if hover.is_empty() { -SIDE } else { -6.0 }).setActive(true);
    col.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()).setActive(true);
    col.topAnchor().constraintGreaterThanOrEqualToAnchor_constant(&row.topAnchor(), 8.0).setActive(true);
    col.bottomAnchor().constraintLessThanOrEqualToAnchor_constant(&row.bottomAnchor(), -8.0).setActive(true);
    row.heightAnchor().constraintGreaterThanOrEqualToConstant(52.0).setActive(true);
    row.widthAnchor().constraintEqualToConstant(ROW_WIDTH).setActive(true);

    // A finished file: click opens it, drag takes it out. Right-click has every action.
    let iv = row.ivars();
    if item.state == State::Done && ctx.exists && !ctx.needs_check && !ctx.trashed {
        *iv.file.borrow_mut() = item.path.clone();
        let (id, f) = (item.id, on_action.clone());
        *iv.on_open.borrow_mut() = Some(Rc::new(move || f(Action::Open, id)));
    }
    *iv.buttons.borrow_mut() = Some(Retained::into_super(buttons));
    let menu = NSMenu::new(mtm);
    for a in actions(item, ctx) {
        let mi = NSMenuItem::new(mtm);
        mi.setTitle(&NSString::from_str(a.title()));
        let (id, f) = (item.id, on_action.clone());
        target.bind_item(&mi, move || f(a, id));
        menu.addItem(&mi);
    }
    // SAFETY: a menu whose items are bound to `target`, which the list keeps alive.
    unsafe { row.setMenu(Some(&menu)) };
    // VoiceOver reads the row as one: name, then the state.
    let view: Retained<NSView> = Retained::into_super(row);
    view.setAccessibilityLabel(Some(&NSString::from_str(&format!("{}, {}", item.name, text))));
    RowViews { view, state, bar: bar_out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;
    use uuid::Uuid;

    fn item(state: State, received: u64, total: Option<u64>) -> Item {
        Item {
            id: Uuid::new_v4(),
            url: Url::parse("https://example.com/a.zip").unwrap(),
            name: "a.zip".into(),
            path: Some("/tmp/a.zip".into()),
            received,
            total,
            state,
            started: 0.0,
            finished: None,
            private: false,
            quarantined: None,
        }
    }

    #[test]
    fn a_failed_download_with_saved_progress_offers_resume_not_retry() {
        let failed = item(State::Failed("Interrupted".into()), 5, Some(10));
        let c = RowCtx { resumable: true, ..ctx() };
        assert_eq!(actions(&failed, &c), [Action::Resume, Action::CopyLink, Action::Remove]);
        assert_eq!(hover_actions(&failed, &c), [Action::Resume, Action::Remove]);
        assert!(actions(&failed, &ctx()).contains(&Action::TryAgain));
        // A cancel deletes its progress, so it never offers Resume.
        assert!(actions(&item(State::Cancelled, 0, None), &c).contains(&Action::TryAgain));
    }

    fn ctx() -> RowCtx {
        RowCtx { exists: true, ..RowCtx::default() }
    }

    #[test]
    fn row_state_text_variants() {
        let running = item(State::Running, 12_000_000, Some(40_000_000));
        let c = RowCtx { eta: Some(120.0), ..ctx() };
        assert_eq!(state_text(&running, &c), "12 MB of 40 MB \u{b7} 2 min left");
        let unknown = item(State::Running, 3_100_000, None);
        assert_eq!(state_text(&unknown, &ctx()), "3.1 MB");
        assert_eq!(state_text(&item(State::Waiting, 0, None), &ctx()), "Starting");
        assert_eq!(
            state_text(&item(State::Done, 40_000_000, Some(40_000_000)), &ctx()),
            "Done \u{b7} 40 MB \u{b7} example.com"
        );
        assert_eq!(
            state_text(&item(State::Failed("disk full".into()), 0, None), &ctx()),
            "Failed: disk full"
        );
        assert_eq!(state_text(&item(State::Cancelled, 0, None), &ctx()), "Cancelled");
        let check = RowCtx { needs_check: true, ..ctx() };
        assert_eq!(state_text(&item(State::Done, 5, Some(5)), &check), "Needs a check");
        assert!(risk_text(&item(State::Done, 5, Some(5))).contains("example.com"));
        let trashed = RowCtx { trashed: true, ..ctx() };
        assert_eq!(state_text(&item(State::Done, 5, Some(5)), &trashed), "Moved to Trash");
        let gone = RowCtx { exists: false, ..ctx() };
        assert_eq!(state_text(&item(State::Done, 5, Some(5)), &gone), "File moved or deleted");
    }

    #[test]
    fn hover_buttons_by_state() {
        let done = item(State::Done, 1, Some(1));
        assert_eq!(hover_actions(&done, &ctx()), [Action::Open, Action::ShowInFinder, Action::Remove]);
        assert_eq!(hover_actions(&item(State::Running, 1, Some(2)), &ctx()), [Action::Cancel]);
        assert_eq!(hover_actions(&item(State::Cancelled, 0, None), &ctx()), [Action::TryAgain, Action::Remove]);
        assert_eq!(hover_actions(&done, &RowCtx { exists: false, ..ctx() }), [Action::Remove]);
        // Distinct glyphs, so no two buttons look alike.
        let mut glyphs: Vec<&str> = [
            Action::Cancel, Action::Open, Action::ShowInFinder, Action::TryAgain, Action::Remove,
            Action::QuickLook, Action::MoveToTrash, Action::CopyLink,
        ]
        .iter()
        .map(|a| a.symbol())
        .collect();
        glyphs.sort_unstable();
        glyphs.dedup();
        assert_eq!(glyphs.len(), 8);
    }

    #[test]
    fn only_safe_kinds_open_by_themselves() {
        for ok in ["a.pdf", "b.PNG", "c.mp4", "d.txt", "e.m4a"] {
            assert!(safe_to_open(ok), "{ok}");
        }
        for no in ["a.zip", "b.dmg", "c.pkg", "d.app", "e.sh", "f.exe", "noext", "g.svg", "h.pdf.zip"] {
            assert!(!safe_to_open(no), "{no}");
        }
    }

    #[test]
    fn sizes_and_etas_read_naturally() {
        assert_eq!(size_text(512), "512 bytes");
        assert_eq!(size_text(1_500), "1.5 KB");
        assert_eq!(size_text(25_000_000), "25 MB");
        assert_eq!(progress_text(900_000, 12_000_000), "900 KB of 12 MB");
        assert_eq!(progress_text(3_100_000, 12_000_000), "3.1 MB of 12 MB");
        assert_eq!(eta_text(1.0), "A few seconds left");
        assert_eq!(eta_text(40.0), "40 sec left");
        assert_eq!(eta_text(120.0), "2 min left");
        assert_eq!(eta_text(3600.0 * 2.0), "2 hr left");
        assert_eq!(eta_text(f64::NAN), "A few seconds left");
    }

    #[test]
    fn pause_not_offered() {
        for s in [
            State::Waiting,
            State::Running,
            State::Done,
            State::Cancelled,
            State::Failed("x".into()),
        ] {
            for c in [ctx(), RowCtx { exists: false, ..ctx() }, RowCtx { needs_check: true, ..ctx() }] {
                for a in actions(&item(s.clone(), 1, Some(2)), &c) {
                    assert!(!a.title().contains("Pause") && !a.title().contains("Resume"));
                }
            }
        }
        // A stopped download is retried, not resumed.
        assert!(actions(&item(State::Cancelled, 0, None), &ctx()).contains(&Action::TryAgain));
    }

    #[test]
    fn dangerous_item_shows_keep_and_delete_only() {
        let c = RowCtx { needs_check: true, ..ctx() };
        assert_eq!(actions(&item(State::Done, 1, Some(1)), &c), [Action::Keep, Action::Delete]);
    }

    #[test]
    fn trash_action_marks_record_and_disables_file_actions() {
        let c = RowCtx { trashed: true, ..ctx() };
        let a = actions(&item(State::Done, 1, Some(1)), &c);
        assert_eq!(a, [Action::CopyLink, Action::Remove]);
    }

    #[test]
    fn missing_file_disables_open_and_preview() {
        let c = RowCtx { exists: false, ..ctx() };
        let a = actions(&item(State::Done, 1, Some(1)), &c);
        assert!(!a.contains(&Action::Open) && !a.contains(&Action::QuickLook));
        assert!(!a.contains(&Action::ShowInFinder) && !a.contains(&Action::MoveToTrash));
        assert!(a.contains(&Action::Remove));
    }

    #[test]
    fn a_running_item_can_be_cancelled() {
        assert_eq!(
            actions(&item(State::Running, 1, Some(10)), &ctx()),
            [Action::Cancel, Action::CopyLink]
        );
    }
}
