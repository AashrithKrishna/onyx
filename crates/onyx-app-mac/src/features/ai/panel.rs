//! The panel: a column beside the page, the sidebar's twin (the same backdrop, tint, scrim and
//! inks), built the first time it opens. The page makes room for it (`layout::SIDE_PANEL`).
//!
//! It reads like a chat: what the person typed sits in a bubble on the right; the assistant's
//! thinking and answers run full width on the left. It does two jobs (`model::intent`):
//! Organize tabs (or bookmarks) proposes folders and changes nothing until Apply (one undo step),
//! and everything else is looked for in what the person read, answered with links that open the
//! page at the passage. Apple Intelligence answers on this Mac (`apple.rs`); without it, tabs are
//! grouped by site and the passages found are listed.
//!
//! The settings card (the sliders button) holds the provider Translate and Look it up use, and
//! its API key, which goes in the Keychain.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    sel,
};
use objc2_app_kit::{
    NSAccessibility, NSAppearanceCustomization, NSBezierPath, NSButton, NSComboBox, NSControl,
    NSControlSize, NSEvent, NSFont, NSImage,
    NSImageSymbolConfiguration, NSLayoutAttribute, NSLayoutConstraintOrientation, NSLineBreakMode,
    NSMutableParagraphStyle, NSPopUpButton, NSProgressIndicator, NSProgressIndicatorStyle,
    NSScrollView, NSSecureTextField, NSStackView, NSTextAlignment, NSTextField, NSTrackingArea,
    NSTrackingAreaOptions, NSUserInterfaceItemIdentification, NSUserInterfaceLayoutOrientation,
    NSView, NSWorkspace,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSEdgeInsets, NSMutableAttributedString, NSPoint, NSRect,
    NSSize, NSString, NSURL, ns_string,
};
use onyx_ai::library::Source;
use onyx_ai::organize::{self, Plan, PlanFolder, TabLine};
use onyx_ai::{Client, ProviderConfig, ProviderKind, UreqTransport};
use onyx_core::fonts::{Text, Weight};
use onyx_core::model::SidebarSection;
use uuid::Uuid;

use super::apple::{self, Failure, Job, Status};
use super::keychain;
use super::model::{self, Block, Chat, Intent, SourceLine, Style};
use super::provider::{self, PROVIDERS, Prefs};
use crate::context::Typography;
use crate::features::sidebar::hover_box::HoverBox;
use crate::features::window::layout::{SIDE_PANEL, SIDE_PANEL_WIDTH};
use crate::features::window::look::{accent, color};
use crate::features::window::theme_look::Tone;
use crate::features::window::{Browser, WindowKind};

/// Padding inside the column.
const PAD: f64 = 14.0;
/// Width of the settings' row labels.
const LABEL_WIDTH: f64 = 62.0;
/// A bubble's widest, as a share of the column's inner width.
const BUBBLE_SHARE: f64 = 0.8;
/// Pages a question is looked for in, at most.
const RECALL: usize = 6;
/// Where System Settings turns Apple Intelligence on.
const APPLE_INTELLIGENCE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.Siri-Settings.extension";

struct Panel {
    root: Retained<Column>,
    /// What answers: Apple Intelligence, or how it works without it.
    availability: Retained<NSTextField>,
    /// "Turn on Apple Intelligence", shown while it is off.
    turn_on: Retained<Pill>,
    settings: Retained<Pill>,
    provider: Retained<NSPopUpButton>,
    model: Retained<NSComboBox>,
    server_row: Retained<NSStackView>,
    base_url: Retained<NSTextField>,
    key_row: Retained<NSStackView>,
    key_buttons: Retained<NSStackView>,
    key: Retained<NSSecureTextField>,
    status: Retained<NSTextField>,
    scroll: Retained<NSScrollView>,
    /// The conversation, top to bottom.
    thread: Retained<NSStackView>,
    /// The streaming answer's text, updated in place while it arrives.
    streaming: Option<Retained<NSTextField>>,
    /// Blocks laid out in `thread`, and the inner width they were laid out for.
    shown: (usize, f64),
    /// The source links' addresses, by button tag.
    links: Vec<String>,
    input: Retained<NSTextField>,
    send: Retained<NSButton>,
    /// Apply and Cancel for a proposed plan; hidden when there is none.
    plan_row: Retained<NSStackView>,
    plan: Option<Pending>,
    /// The page each tab showed when it was last offered for organizing.
    offered: HashMap<Uuid, Option<url::Url>>,
    target: Retained<Target>,
    chat: Chat,
    /// Bumped by Stop and New chat, so a cancelled reply's late callbacks are dropped.
    generation: u64,
    job: Option<Job>,
}

/// What a plan sorts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Tabs,
    Bookmarks,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Tabs => "tab",
            Kind::Bookmarks => "bookmark",
        }
    }
}

/// An organize plan waiting for Apply, with the tabs or bookmarks it numbered.
struct Pending {
    plan: Plan,
    ids: Vec<Uuid>,
    kind: Kind,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Panel) -> R) -> Option<R> {
    PANEL.with(|p| p.borrow_mut().as_mut().map(f))
}

/// The View menu item and shortcut.
pub fn toggle() {
    let Some(b) = crate::features::window::front_normal() else { return };
    if crate::features::window::browser().is_some_and(|f| f.kind != WindowKind::Normal) {
        if let Some(front) = crate::features::window::browser() {
            front.toast("The assistant is off in private windows");
        }
        return;
    }
    if PANEL.with(|p| p.borrow().is_none()) {
        let Some(panel) = build(&b) else { return };
        PANEL.with(|p| *p.borrow_mut() = Some(panel));
        show(&b, true);
        // Only when Ollama is the chosen provider (choosing it in the picker looks too).
        if super::prefs(&b.cx).kind == ProviderKind::Ollama {
            detect_ollama();
        }
        return;
    }
    let hidden = with(|p| p.root.isHidden()).unwrap_or(true);
    let moved = attach(&b);
    show(&b, hidden || moved);
}

/// The window the panel is in; the front one before there is a panel, or once that window closed.
fn home() -> Option<std::rc::Rc<Browser>> {
    let window = with(|p| p.root.window()).flatten();
    window
        .and_then(|w| {
            crate::features::window::windows()
                .into_iter()
                .find(|b| b.kind == WindowKind::Normal && std::ptr::eq(&*b.window, &*w))
        })
        .or_else(crate::features::window::front_normal)
}

/// Brings the panel, with its conversation, to `b`'s window. Whether it was in another one.
fn attach(b: &Browser) -> bool {
    if with(|p| p.root.window().is_some_and(|w| std::ptr::eq(&*w, &*b.window))).unwrap_or(true) {
        return false;
    }
    let old = home();
    // SAFETY: a plain property getter on the main thread.
    let Some(holder) = (unsafe { b.cx.content.superview() }) else { return false };
    let Some(root) = with(|p| p.root.clone()) else { return false };
    root.removeFromSuperview();
    let size = holder.bounds().size;
    root.setFrame(NSRect::new(
        NSPoint::new(size.width - SIDE_PANEL_WIDTH, 0.0),
        NSSize::new(SIDE_PANEL_WIDTH, size.height),
    ));
    holder.addSubview(&root);
    if let Some(old) = old {
        old.update_insets();
    }
    true
}

fn show(b: &Browser, visible: bool) {
    with(|p| {
        p.root.setHidden(!visible);
        if visible {
            refresh_availability(p);
        }
        follow(p);
    });
    // The page makes room for the column, or takes it back.
    b.update_insets();
    // Moving the focus can end an edit, whose action borrows the panel: never from inside `with`.
    let input = with(|p| {
        render(p);
        p.input.clone()
    });
    if visible {
        b.window.makeFirstResponder(input.as_ref().map(|i| &***i as &objc2_app_kit::NSResponder));
    } else {
        // The message box's editor goes first, so typing lands in the page again.
        b.window.makeFirstResponder(None);
        b.focus_page();
    }
}

/// The theme changed: take the sidebar's light or dark and repaint.
pub fn follow_theme() {
    with(follow);
}

fn follow(p: &mut Panel) {
    let (_, appearance) = crate::features::themes::sidebar_backing();
    p.root.setAppearance(appearance.as_deref());
    redraw(&p.root);
    // Colours are baked into the laid-out text: lay it out again.
    p.shown = (usize::MAX, 0.0);
    render(p);
}

fn redraw(view: &NSView) {
    view.setNeedsDisplay(true);
    for v in view.subviews().iter() {
        redraw(&v);
    }
}

/// Apple Intelligence's state, under the title, with a way to turn it on when it is off.
fn refresh_availability(p: &Panel) {
    let status = apple::status();
    p.availability
        .setStringValue(&NSString::from_str(model::status_line(status)));
    p.turn_on.setHidden(status != Status::NotEnabled);
}

// MARK: - Look

fn font(text: Text, weight: Weight) -> Retained<NSFont> {
    Typography.font(text, weight)
}

fn label(mtm: MainThreadMarker, text: &str, size: Text, tone: Tone) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&font(size, Weight::Regular)));
    l.setTextColor(Some(&color(tone)));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l.setContentCompressionResistancePriority_forOrientation(
        250.0,
        NSLayoutConstraintOrientation::Horizontal,
    );
    l
}

fn symbol(name: &str, label: &str, points: f64) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(label)),
    )?;
    // SAFETY: an immutable extern static.
    let weight = unsafe { objc2_app_kit::NSFontWeightRegular };
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(points, weight);
    Some(image.imageWithSymbolConfiguration(&cfg).unwrap_or(image))
}

fn with_target(t: &Target, c: &NSControl, action: objc2::runtime::Sel) {
    // SAFETY: `Target` implements every action passed here and lives as long as the panel.
    unsafe {
        c.setTarget(Some(t as &AnyObject));
        c.setAction(Some(action));
    }
}

/// A borderless symbol button in the sidebar's ink, in the top row's hover square.
fn icon(
    mtm: MainThreadMarker,
    t: &Target,
    name: &str,
    title: &str,
    action: objc2::runtime::Sel,
) -> (Retained<HoverBox>, Retained<NSButton>) {
    let b = NSButton::new(mtm);
    b.setBordered(false);
    if let Some(img) = symbol(name, title, 14.0) {
        b.setImage(Some(&img));
    } else {
        b.setTitle(&NSString::from_str(title));
    }
    b.setContentTintColor(Some(&color(Tone::Ink2)));
    b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    b.setToolTip(Some(&NSString::from_str(title)));
    with_target(t, &b, action);
    let boxed = HoverBox::wrap(mtm, &b);
    // Square: the row's slack goes to its spacer, not to the buttons.
    boxed.setContentHuggingPriority_forOrientation(1000.0, NSLayoutConstraintOrientation::Horizontal);
    boxed
        .widthAnchor()
        .constraintEqualToConstant(crate::features::sidebar::hover_box::BUTTON)
        .setActive(true);
    (boxed, b)
}

/// A title in `tone`, for a borderless button.
fn titled(text: &str, size: Text, weight: Weight, tone: &objc2_app_kit::NSColor) -> Retained<NSAttributedString> {
    let attrs = attributes(&font(size, weight), tone, None);
    // SAFETY: the dictionary holds attribute values of the types AppKit expects.
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&attrs),
        )
    }
}

/// A rounded glass chip with a symbol and a title.
fn chip(
    mtm: MainThreadMarker,
    t: &Target,
    name: &str,
    title: &str,
    action: objc2::runtime::Sel,
) -> Retained<Pill> {
    let b = NSButton::new(mtm);
    b.setBordered(false);
    if let Some(img) = symbol(name, title, 12.0) {
        b.setImage(Some(&img));
        b.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeading);
    }
    b.setAttributedTitle(&titled(title, Text::Label, Weight::Medium, &color(Tone::Ink2)));
    b.setContentTintColor(Some(&color(Tone::Ink2)));
    b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    with_target(t, &b, action);
    Pill::wrap(mtm, &b, PillStyle::Chip)
}

/// Apply: a chip filled with the theme's accent.
fn primary(mtm: MainThreadMarker, t: &Target, title: &str, action: objc2::runtime::Sel) -> Retained<Pill> {
    let b = NSButton::new(mtm);
    b.setBordered(false);
    b.setAttributedTitle(&titled(
        title,
        Text::Label,
        Weight::Semibold,
        &objc2_app_kit::NSColor::whiteColor(),
    ));
    b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    with_target(t, &b, action);
    Pill::wrap(mtm, &b, PillStyle::Accent)
}

/// A borderless text field in the sidebar's ink, for a glass well.
fn field(f: &NSTextField, placeholder: &str, label: &str) {
    f.setBezeled(false);
    f.setBordered(false);
    f.setDrawsBackground(false);
    f.setFocusRingType(objc2_app_kit::NSFocusRingType::None);
    f.setFont(Some(&font(Text::Body, Weight::Regular)));
    f.setTextColor(Some(&color(Tone::Ink)));
    f.setPlaceholderAttributedString(Some(&titled(
        placeholder,
        Text::Body,
        Weight::Regular,
        &color(Tone::Ink3),
    )));
    f.setAccessibilityLabel(Some(&NSString::from_str(label)));
    f.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    // SAFETY: a text field's cell is an NSTextFieldCell.
    unsafe {
        if let Some(cell) = f.cell() {
            let () = msg_send![&*cell, setScrollable: true];
            let () = msg_send![&*cell, setWraps: false];
        }
    }
}

fn hstack(mtm: MainThreadMarker, views: &[&NSView], spacing: f64) -> Retained<NSStackView> {
    let r = NSStackView::new(mtm);
    r.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    r.setAlignment(NSLayoutAttribute::CenterY);
    r.setSpacing(spacing);
    for v in views {
        r.addArrangedSubview(v);
    }
    r
}

fn vstack(mtm: MainThreadMarker, spacing: f64) -> Retained<NSStackView> {
    let s = NSStackView::new(mtm);
    s.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    s.setAlignment(NSLayoutAttribute::Leading);
    s.setSpacing(spacing);
    s
}

fn spacer(mtm: MainThreadMarker) -> Retained<NSView> {
    let v = NSView::new(mtm);
    v.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    // Without a height of its own it could stretch its row down the whole column. A weak wish:
    // a firm one squashes the buttons beside it.
    let low = v.heightAnchor().constraintEqualToConstant(1.0);
    low.setPriority(40.0);
    low.setActive(true);
    v
}

/// Arranges `view` in `stack` at the stack's full inner width.
fn add_full(stack: &NSStackView, view: &NSView) {
    stack.addArrangedSubview(view);
    let insets = stack.edgeInsets();
    view.widthAnchor()
        .constraintEqualToAnchor_constant(&stack.widthAnchor(), -(insets.left + insets.right))
        .setActive(true);
}

/// A settings row: a quiet label of fixed width, then the control.
fn setting_row(mtm: MainThreadMarker, name: &str, control: &[&NSView]) -> Retained<NSStackView> {
    let l = label(mtm, name, Text::Caption, Tone::Ink3);
    l.widthAnchor().constraintEqualToConstant(LABEL_WIDTH).setActive(true);
    let mut views: Vec<&NSView> = vec![&l];
    views.extend_from_slice(control);
    hstack(mtm, &views, 6.0)
}


/// A wrapping, selectable label for the conversation, laid out `width` wide.
fn wrapping(mtm: MainThreadMarker, text: &NSAttributedString, width: f64) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
    l.setAttributedStringValue(text);
    l.setSelectable(true);
    l.setDrawsBackground(false);
    l.setPreferredMaxLayoutWidth(width.max(40.0));
    l.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    l.setContentCompressionResistancePriority_forOrientation(
        1000.0,
        NSLayoutConstraintOrientation::Vertical,
    );
    l
}

define_class!(
    /// The conversation's document view: flipped, so the thread starts at the top.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAiThreadDocument"]
    struct Document;

    impl Document {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl Document {
    fn new(mtm: MainThreadMarker) -> Retained<Document> {
        // SAFETY: NSView's `init`.
        unsafe { msg_send![Document::alloc(mtm), init] }
    }
}

// MARK: - Building

fn build(b: &Browser) -> Option<Panel> {
    let mtm = b.window.mtm();
    // SAFETY: NSObject's `init`.
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
    // SAFETY: a plain property getter on the main thread.
    let holder = unsafe { b.cx.content.superview() }?;

    let root = Column::new(mtm);
    root.setIdentifier(Some(&NSString::from_str(SIDE_PANEL)));
    root.setFrame(NSRect::new(
        NSPoint::new(holder.bounds().size.width - SIDE_PANEL_WIDTH, 0.0),
        NSSize::new(SIDE_PANEL_WIDTH, holder.bounds().size.height),
    ));
    root.setAccessibilityLabel(Some(ns_string!("Assistant")));
    // SAFETY: an immutable extern static.
    root.setAccessibilityRole(Some(unsafe { objc2_app_kit::NSAccessibilityGroupRole }));

    let stack = vstack(mtm, 10.0);
    // Fill: the conversation takes the spare height, so the message box stays at the bottom
    // (gravity areas would put the slack between rows).
    stack.setDistribution(objc2_app_kit::NSStackViewDistribution::Fill);
    stack.setEdgeInsets(NSEdgeInsets {
        top: 10.0,
        left: PAD,
        bottom: PAD,
        right: PAD,
    });
    stack.setFrame(root.bounds());
    stack.setAutoresizingMask(
        objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
            | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    root.addSubview(&stack);

    // Header: the title and the panel's three buttons, then what answers.
    let title = label(mtm, "Assistant", Text::Title, Tone::Ink);
    title.setFont(Some(&font(Text::Title, Weight::Semibold)));
    let (new_chat, _) = icon(mtm, &target, "square.and.pencil", "New chat", sel!(clear:));
    let (gear, _) = icon(
        mtm,
        &target,
        "slider.horizontal.3",
        "Translate and Look it up settings",
        sel!(toggleSettings:),
    );
    let (close, _) = icon(mtm, &target, "xmark", "Close assistant", sel!(closePanel:));
    let header_row = hstack(mtm, &[&title, &spacer(mtm), &new_chat, &gear, &close], 0.0);
    // As tall as the buttons, so the title sits on their centre line.
    header_row
        .heightAnchor()
        .constraintEqualToConstant(crate::features::sidebar::hover_box::BUTTON)
        .setActive(true);
    add_full(&stack, &header_row);
    let header = stack.arrangedSubviews().lastObject()?;
    stack.setCustomSpacing_afterView(4.0, &header);
    let availability = label(mtm, "", Text::Caption, Tone::Ink3);
    add_full(&stack, &availability);
    let turn_on = chip(mtm, &target, "apple.intelligence", "Turn on Apple Intelligence", sel!(turnOn:));
    turn_on.setHidden(true);
    stack.addArrangedSubview(&turn_on);

    // Settings for Translate and Look it up: provider, model, server, API key. A glass card,
    // closed until asked for.
    let form = vstack(mtm, 8.0);
    let about = label(
        mtm,
        "Translate and Look it up use this provider. The assistant uses Apple Intelligence.",
        Text::Caption,
        Tone::Ink3,
    );
    about.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    about.setMaximumNumberOfLines(3);
    form.addArrangedSubview(&about);
    let provider = NSPopUpButton::new(mtm);
    for (_, name) in PROVIDERS {
        provider.addItemWithTitle(&NSString::from_str(name));
    }
    provider.setControlSize(NSControlSize::Small);
    provider.setFont(Some(&font(Text::Label, Weight::Regular)));
    provider.setAccessibilityLabel(Some(ns_string!("Provider")));
    with_target(&target, &provider, sel!(providerChanged:));
    form.addArrangedSubview(&setting_row(mtm, "Provider", &[&provider]));
    let model = NSComboBox::new(mtm);
    model.setCompletes(true);
    model.setControlSize(NSControlSize::Small);
    model.setFont(Some(&font(Text::Label, Weight::Regular)));
    model.setAccessibilityLabel(Some(ns_string!("Model")));
    model.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    with_target(&target, &model, sel!(settingsChanged:));
    let (load, _) = icon(mtm, &target, "arrow.clockwise", "Load models", sel!(loadModels:));
    form.addArrangedSubview(&setting_row(mtm, "Model", &[&model, &load]));
    let base_url = NSTextField::new(mtm);
    field(&base_url, "Default", "Server address");
    with_target(&target, &base_url, sel!(settingsChanged:));
    let url_well = Pill::wrap(mtm, &base_url, PillStyle::Well);
    let server_row = setting_row(mtm, "Server", &[&url_well]);
    form.addArrangedSubview(&server_row);
    let key = NSSecureTextField::new(mtm);
    field(&key, "Paste an API key", "API key");
    let key_well = Pill::wrap(mtm, &key, PillStyle::Well);
    let key_row = setting_row(mtm, "API key", &[&key_well]);
    form.addArrangedSubview(&key_row);
    let save_key = chip(mtm, &target, "key", "Save key", sel!(saveKey:));
    let remove_key = chip(mtm, &target, "trash", "Remove key", sel!(removeKey:));
    let indent = NSView::new(mtm);
    indent.widthAnchor().constraintEqualToConstant(LABEL_WIDTH).setActive(true);
    let key_buttons = hstack(mtm, &[&indent, &save_key, &remove_key], 6.0);
    form.addArrangedSubview(&key_buttons);
    let status = label(mtm, "", Text::Caption, Tone::Ink3);
    status.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    status.setMaximumNumberOfLines(3);
    form.addArrangedSubview(&status);
    for row in form.arrangedSubviews().iter() {
        row.widthAnchor().constraintEqualToAnchor(&form.widthAnchor()).setActive(true);
    }
    let settings = Pill::wrap(mtm, &form, PillStyle::Card);
    settings.setHidden(true);
    add_full(&stack, &settings);

    // The conversation: a thread of bubbles and answers in a scroll view.
    let scroll = NSScrollView::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setBorderType(objc2_app_kit::NSBorderType::NoBorder);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
    scroll.setContentCompressionResistancePriority_forOrientation(
        1.0,
        NSLayoutConstraintOrientation::Vertical,
    );
    let doc = Document::new(mtm);
    doc.setTranslatesAutoresizingMaskIntoConstraints(false);
    scroll.setDocumentView(Some(&doc));
    let clip = scroll.contentView();
    let thread = vstack(mtm, 14.0);
    thread.setDistribution(objc2_app_kit::NSStackViewDistribution::Fill);
    thread.setTranslatesAutoresizingMaskIntoConstraints(false);
    thread.setEdgeInsets(NSEdgeInsets {
        top: 6.0,
        left: 0.0,
        bottom: 6.0,
        right: 0.0,
    });
    thread.setAccessibilityLabel(Some(ns_string!("Conversation")));
    doc.addSubview(&thread);
    for c in [
        doc.leadingAnchor().constraintEqualToAnchor(&clip.leadingAnchor()),
        doc.trailingAnchor().constraintEqualToAnchor(&clip.trailingAnchor()),
        doc.topAnchor().constraintEqualToAnchor(&clip.topAnchor()),
        thread.leadingAnchor().constraintEqualToAnchor(&doc.leadingAnchor()),
        thread.trailingAnchor().constraintEqualToAnchor(&doc.trailingAnchor()),
        thread.topAnchor().constraintEqualToAnchor(&doc.topAnchor()),
        thread.bottomAnchor().constraintEqualToAnchor(&doc.bottomAnchor()),
    ] {
        c.setActive(true);
    }
    // A short thread still fills the view, so the empty state can sit in the middle.
    let fill = doc.heightAnchor().constraintGreaterThanOrEqualToAnchor(&clip.heightAnchor());
    fill.setActive(true);
    add_full(&stack, &scroll);

    // A plan waiting for Apply.
    let apply = primary(mtm, &target, "Apply", sel!(applyPlan:));
    let cancel_plan = chip(mtm, &target, "xmark", "Cancel", sel!(cancelPlan:));
    let plan_row = hstack(mtm, &[&apply, &cancel_plan, &spacer(mtm)], 6.0);
    plan_row.setHidden(true);
    add_full(&stack, &plan_row);

    // The message box: a glass well with the field and a round send button.
    let input = NSTextField::new(mtm);
    field(&input, "Find something you read, or organize tabs", "Message");
    with_target(&target, &input, sel!(send:));
    let send = NSButton::new(mtm);
    send.setBordered(false);
    with_target(&target, &send, sel!(send:));
    let ask = hstack(mtm, &[&input, &send], 6.0);
    input.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    let composer = Pill::wrap(mtm, &ask, PillStyle::Composer);
    add_full(&stack, &composer);
    let organize = chip(mtm, &target, "folder", "Organize tabs", sel!(organizeTabs:));
    add_full(&stack, &hstack(mtm, &[&organize, &spacer(mtm)], 6.0));

    // The conversation takes the column's spare height; every other row keeps its own. A
    // scroll view has no height of its own to hug, so it asks for all of it, weakly.
    for row in stack.arrangedSubviews().iter() {
        if let Some(r) = row.downcast_ref::<NSStackView>() {
            r.setHuggingPriority_forOrientation(750.0, NSLayoutConstraintOrientation::Vertical);
        } else {
            row.setContentHuggingPriority_forOrientation(750.0, NSLayoutConstraintOrientation::Vertical);
        }
    }
    let grow = scroll.heightAnchor().constraintEqualToConstant(10_000.0);
    grow.setPriority(200.0);
    grow.setActive(true);
    scroll
        .heightAnchor()
        .constraintGreaterThanOrEqualToConstant(80.0)
        .setActive(true);

    holder.addSubview(&root);
    let mut panel = Panel {
        root,
        availability,
        turn_on,
        settings,
        provider,
        model,
        server_row,
        base_url,
        key_row,
        key_buttons,
        key,
        status,
        scroll,
        thread,
        streaming: None,
        shown: (usize::MAX, 0.0),
        links: vec![],
        input,
        send,
        plan_row,
        plan: None,
        offered: HashMap::new(),
        target,
        chat: Chat::default(),
        generation: 0,
        job: None,
    };
    fill_settings(&mut panel, &super::prefs(&b.cx));
    refresh_availability(&panel);
    render(&mut panel);
    Some(panel)
}

/// Shows `p` in the settings controls.
fn fill_settings(panel: &mut Panel, p: &Prefs) {
    let index = PROVIDERS.iter().position(|(k, _)| *k == p.kind).unwrap_or(0);
    panel.provider.selectItemAtIndex(index as isize);
    set_models(panel, provider::suggested_models(p.kind).iter().map(|s| s.to_string()));
    panel.model.setStringValue(&NSString::from_str(&p.model));
    panel.base_url.setStringValue(&NSString::from_str(&p.base_url));
    // Only what this provider uses: a key for the cloud ones, a server for local ones.
    let needs_key = p.kind.requires_key();
    panel.key_row.setHidden(!needs_key);
    panel.key_buttons.setHidden(!needs_key);
    panel
        .server_row
        .setHidden(!matches!(p.kind, ProviderKind::Ollama | ProviderKind::OpenAiCompatible));
    let note = if !needs_key {
        match p.kind {
            ProviderKind::Ollama => "Runs on this Mac with Ollama. Nothing leaves it.",
            _ => "Uses the server above.",
        }
    } else if keychain::get(&provider::key_account(p.kind)).is_some() {
        "A key is saved in the Keychain."
    } else {
        "No key saved."
    };
    panel.status.setStringValue(&NSString::from_str(note));
}

fn set_models(panel: &Panel, ids: impl Iterator<Item = String>) {
    panel.model.removeAllItems();
    for id in ids.filter(|id| provider::allowed_model(id)) {
        let s = NSString::from_str(&id);
        // SAFETY: a combo box's items are strings.
        unsafe { panel.model.addItemWithObjectValue(&s) };
    }
}

fn read_settings(panel: &Panel) -> Prefs {
    let i = panel.provider.indexOfSelectedItem().max(0) as usize;
    Prefs {
        kind: PROVIDERS.get(i).map_or(PROVIDERS[0].0, |(k, _)| *k),
        model: panel.model.stringValue().to_string().trim().to_string(),
        base_url: panel.base_url.stringValue().to_string().trim().to_string(),
    }
}

// MARK: - The conversation

fn attributes(
    f: &NSFont,
    c: &objc2_app_kit::NSColor,
    paragraph: Option<&NSMutableParagraphStyle>,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: the attribute names are immutable extern statics.
    let (font_key, color_key, para_key) = unsafe {
        (
            objc2_app_kit::NSFontAttributeName,
            objc2_app_kit::NSForegroundColorAttributeName,
            objc2_app_kit::NSParagraphStyleAttributeName,
        )
    };
    let mut keys: Vec<&NSString> = vec![font_key, color_key];
    let mut values: Vec<&AnyObject> = vec![f.as_ref(), c.as_ref()];
    if let Some(p) = paragraph {
        keys.push(para_key);
        values.push(p.as_ref());
    }
    NSDictionary::from_slices(&keys, &values)
}

fn paragraph(after: f64, align: NSTextAlignment) -> Retained<NSMutableParagraphStyle> {
    let p = NSMutableParagraphStyle::new();
    p.setParagraphSpacing(after);
    p.setLineSpacing(2.0);
    p.setAlignment(align);
    p
}

fn append(out: &NSMutableAttributedString, text: &str, attrs: &NSDictionary<NSString, AnyObject>) {
    if text.is_empty() {
        return;
    }
    // SAFETY: the dictionary holds attribute values of the types AppKit expects.
    let piece = unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(attrs),
        )
    };
    out.appendAttributedString(&piece);
}

fn plain(text: &str, size: Text, weight: Weight, tone: Tone) -> Retained<NSAttributedString> {
    let out = NSMutableAttributedString::new();
    let para = paragraph(0.0, NSTextAlignment::Natural);
    append(&out, text, &attributes(&font(size, weight), &color(tone), Some(&para)));
    Retained::into_super(out)
}

/// An answer's Markdown as styled text.
fn styled(text: &str) -> Retained<NSAttributedString> {
    let out = NSMutableAttributedString::new();
    let para = paragraph(3.0, NSTextAlignment::Natural);
    let ink = color(Tone::Ink);
    let body = font(Text::Body, Weight::Regular);
    for (run, style) in model::markdown_runs(text) {
        let f = match style {
            Style::Plain => body.clone(),
            Style::Bold => font(Text::Body, Weight::Semibold),
            Style::Italic => Typography.italic(Text::Body),
            Style::Code => Typography.code(Text::Label),
            Style::Heading => font(Text::Title, Weight::Semibold),
        };
        append(&out, &run, &attributes(&f, &ink, Some(&para)));
    }
    Retained::into_super(out)
}

/// The column's inner width, which the thread is laid out for.
fn inner_width(p: &Panel) -> f64 {
    (p.root.frame().size.width - 2.0 * PAD).max(120.0)
}

/// Lays the conversation out again when it changed shape (or the width did); while an answer
/// streams, only its text changes.
fn render(p: &mut Panel) {
    let blocks = p.chat.blocks();
    let width = inner_width(p);
    let same_shape = p.shown == (blocks.len(), width);
    match (same_shape, blocks.last(), &p.streaming) {
        (true, Some(Block::Thinking(partial)), Some(label)) if !partial.is_empty() => {
            label.setAttributedStringValue(&styled(partial));
        }
        _ => rebuild(p, &blocks, width),
    }
    p.thread
        .setAccessibilityValueDescription(Some(&NSString::from_str(&p.chat.transcript())));
    scroll_to_end(p);
    let busy = p.chat.busy();
    let (name, title) = if busy {
        ("stop.circle.fill", "Stop")
    } else {
        ("arrow.up.circle.fill", "Send")
    };
    if let Some(img) = symbol(name, title, 20.0) {
        p.send.setImage(Some(&img));
    }
    p.send.setContentTintColor(Some(&color(Tone::Ink)));
    p.send.setAccessibilityLabel(Some(&NSString::from_str(title)));
    p.send.setToolTip(Some(&NSString::from_str(title)));
}

fn rebuild(p: &mut Panel, blocks: &[Block], width: f64) {
    let mtm = p.root.mtm();
    for v in p.thread.arrangedSubviews().iter() {
        p.thread.removeArrangedSubview(&v);
        v.removeFromSuperview();
    }
    p.streaming = None;
    p.links.clear();
    p.shown = (blocks.len(), width);
    if blocks.is_empty() {
        empty_state(p, mtm, width);
        return add_tail(p, mtm);
    }
    for (i, b) in blocks.iter().enumerate() {
        let last = i + 1 == blocks.len();
        match b {
            Block::Question(q) => {
                let bubble_width = (width * BUBBLE_SHARE).floor();
                let (mx, _) = PillStyle::Bubble.margins();
                let text = wrapping(mtm, &plain(q, Text::Body, Weight::Regular, Tone::Ink), bubble_width - 2.0 * mx);
                text.setAccessibilityLabel(Some(&NSString::from_str(&format!("You: {q}"))));
                let bubble = Pill::wrap(mtm, &text, PillStyle::Bubble);
                bubble
                    .widthAnchor()
                    .constraintLessThanOrEqualToConstant(bubble_width)
                    .setActive(true);
                add_full(&p.thread, &hstack(mtm, &[&spacer(mtm), &bubble], 0.0));
            }
            Block::Thinking(partial) if partial.is_empty() => {
                let spinner = NSProgressIndicator::new(mtm);
                spinner.setStyle(NSProgressIndicatorStyle::Spinning);
                spinner.setControlSize(NSControlSize::Small);
                spinner.setDisplayedWhenStopped(false);
                // SAFETY: starts the spinner's own animation on the main thread.
                unsafe { spinner.startAnimation(None) };
                let thinking = label(mtm, "Thinking\u{2026}", Text::Body, Tone::Ink3);
                thinking.setFont(Some(&Typography.italic(Text::Body)));
                add_full(&p.thread, &hstack(mtm, &[&spinner, &thinking, &spacer(mtm)], 8.0));
            }
            Block::Thinking(partial) => {
                let text = wrapping(mtm, &styled(partial), width);
                add_full(&p.thread, &text);
                if last {
                    p.streaming = Some(text);
                }
            }
            Block::Answer { text, sources } => {
                let answer = vstack(mtm, 6.0);
                let body = wrapping(mtm, &styled(text), width);
                body.setAccessibilityLabel(Some(&NSString::from_str(&format!("Assistant: {text}"))));
                answer.addArrangedSubview(&body);
                for s in sources {
                    answer.addArrangedSubview(&source_view(p, mtm, s, width));
                }
                add_full(&p.thread, &answer);
            }
            Block::Error(e) => {
                let error = vstack(mtm, 2.0);
                let head = label(mtm, "Couldn\u{2019}t answer", Text::Caption, Tone::Ink2);
                head.setFont(Some(&font(Text::Caption, Weight::Semibold)));
                head.setTextColor(Some(&objc2_app_kit::NSColor::systemOrangeColor()));
                error.addArrangedSubview(&head);
                error.addArrangedSubview(&wrapping(mtm, &plain(e, Text::Body, Weight::Regular, Tone::Ink2), width));
                add_full(&p.thread, &error);
            }
        }
    }
    add_tail(p, mtm);
}

/// The room under a short conversation: it takes the spare height, so the messages keep theirs
/// and stay at the top.
fn add_tail(p: &Panel, mtm: MainThreadMarker) {
    for row in p.thread.arrangedSubviews().iter() {
        if let Some(s) = row.downcast_ref::<NSStackView>() {
            s.setHuggingPriority_forOrientation(751.0, NSLayoutConstraintOrientation::Vertical);
        }
        row.setContentHuggingPriority_forOrientation(751.0, NSLayoutConstraintOrientation::Vertical);
    }
    let tail = NSView::new(mtm);
    tail.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
    let height = tail.heightAnchor().constraintGreaterThanOrEqualToConstant(0.0);
    height.setActive(true);
    p.thread.addArrangedSubview(&tail);
}

/// A page the answer came from: a link that opens it at the passage, and what it said.
fn source_view(p: &mut Panel, mtm: MainThreadMarker, s: &SourceLine, width: f64) -> Retained<NSView> {
    let link = NSButton::new(mtm);
    link.setBordered(false);
    if let Some(img) = symbol("doc.text", "Page", 11.0) {
        link.setImage(Some(&img));
        link.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeading);
    }
    link.setContentTintColor(Some(&color(Tone::Ink2)));
    link.setAttributedTitle(&titled(&s.label, Text::Caption, Weight::Medium, &color(Tone::Ink2)));
    link.setAccessibilityLabel(Some(&NSString::from_str(&format!("Open {}", s.label))));
    link.setToolTip(Some(&NSString::from_str(&s.open_url)));
    // SAFETY: a cell's line break mode; the title is cut, not wrapped.
    if let Some(cell) = link.cell() {
        cell.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    }
    link.setContentCompressionResistancePriority_forOrientation(
        250.0,
        NSLayoutConstraintOrientation::Horizontal,
    );
    link.setTag(p.links.len() as isize);
    p.links.push(s.open_url.clone());
    with_target(&p.target, &link, sel!(openSource:));
    let Some(detail) = &s.detail else {
        return Retained::into_super(Retained::into_super(link));
    };
    let v = vstack(mtm, 1.0);
    v.addArrangedSubview(&link);
    v.addArrangedSubview(&wrapping(
        mtm,
        &plain(detail, Text::Caption, Weight::Regular, Tone::Ink3),
        width,
    ));
    Retained::into_super(v)
}

/// What the panel says before the first message.
fn empty_state(p: &Panel, mtm: MainThreadMarker, width: f64) {
    let v = vstack(mtm, 6.0);
    v.setAlignment(NSLayoutAttribute::CenterX);
    let center = paragraph(0.0, NSTextAlignment::Center);
    let title = NSMutableAttributedString::new();
    append(
        &title,
        "What can I help you find?",
        &attributes(&font(Text::Title, Weight::Semibold), &color(Tone::Ink), Some(&center)),
    );
    let note = NSMutableAttributedString::new();
    append(
        &note,
        "I can organize your tabs and bookmarks into folders and find anything you\u{2019}ve read, with links \
         back to the passage.",
        &attributes(&font(Text::Caption, Weight::Regular), &color(Tone::Ink3), Some(&center)),
    );
    v.addArrangedSubview(&wrapping(mtm, &title, width));
    v.addArrangedSubview(&wrapping(mtm, &note, width * 0.85));
    let top = NSView::new(mtm);
    top.heightAnchor().constraintEqualToConstant(48.0).setActive(true);
    p.thread.addArrangedSubview(&top);
    add_full(&p.thread, &v);
}

fn scroll_to_end(p: &Panel) {
    let Some(doc) = p.scroll.documentView() else { return };
    doc.layoutSubtreeIfNeeded();
    let clip = p.scroll.contentView();
    let y = (doc.frame().size.height - clip.bounds().size.height).max(0.0);
    clip.scrollToPoint(NSPoint::new(0.0, y));
    p.scroll.reflectScrolledClipView(&clip);
}

// MARK: - The two jobs

/// A typed message goes to the job it asks for; anything else gets a short answer at once.
fn send_message(message: String) {
    match model::intent(&message) {
        Intent::Organize(request) => organize_tabs(Some((message, request))),
        Intent::OrganizeBookmarks(request) => organize_bookmarks(message, request),
        Intent::Greeting => say(&message, model::GREETING),
        Intent::OutOfScope => say(&message, model::OUT_OF_SCOPE),
        Intent::Recall => recall(message),
    }
}

/// Answers at once, without the model.
fn say(asked: &str, text: &str) {
    with(|p| {
        if p.chat.busy() {
            return;
        }
        p.chat.say(asked, text);
        p.input.setStringValue(ns_string!(""));
        set_plan(p, None);
        render(p);
    });
}

/// Starts a turn; the generation it belongs to, or `None` while another is in flight.
fn begin(asked: &str) -> Option<u64> {
    with(|p| {
        if p.chat.busy() {
            return None;
        }
        p.chat.ask(asked);
        p.input.setStringValue(ns_string!(""));
        set_plan(p, None);
        render(p);
        Some(p.generation)
    })
    .flatten()
}

/// Runs `f` on the panel on the main thread, if the turn of `generation` is still the current one.
fn on_main(generation: u64, f: impl FnOnce(&mut Panel) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        with(|p| {
            if p.generation == generation {
                f(p);
            }
        });
    });
}

fn finish(p: &mut Panel, text: &str, sources: Vec<SourceLine>) {
    p.job = None;
    p.chat.answer(text, sources);
    render(p);
    announce(&p.thread, text);
}

/// VoiceOver says the finished answer or plan.
fn announce(view: &NSView, text: &str) {
    let value = NSString::from_str(text);
    let value: &AnyObject = &value;
    // SAFETY: immutable extern statics; the dictionary maps the announcement key to a string.
    unsafe {
        let info = NSDictionary::from_slices(&[objc2_app_kit::NSAccessibilityAnnouncementKey], &[value]);
        objc2_app_kit::NSAccessibilityPostNotificationWithUserInfo(
            view,
            objc2_app_kit::NSAccessibilityAnnouncementRequestedNotification,
            Some(&info),
        );
    }
}

/// Looks the question up in what the person read; Apple Intelligence answers from the passages
/// found, or they are listed.
fn recall(question: String) {
    let Some(generation) = begin(&question) else { return };
    let service = crate::features::command_bar::remembering()
        .then(crate::features::command_bar::history_service)
        .flatten();
    let Some(service) = service else {
        return on_main(generation, |p| finish(p, model::NOT_REMEMBERING, vec![]));
    };
    let q = question.clone();
    service.recall(
        question,
        RECALL,
        Box::new(move |hits| {
            let sources: Vec<Source> = hits
                .into_iter()
                .map(|h| Source {
                    open_url: h.open_url(),
                    text: h.passage.unwrap_or(h.snippet),
                    title: h.title,
                    url: h.url,
                })
                .collect();
            DispatchQueue::main().exec_async(move || answer_from(generation, q, sources));
        }),
    );
}

fn answer_from(generation: u64, question: String, mut sources: Vec<Source>) {
    sources.retain(|s| crate::features::command_bar::may_show(&s.url));
    if with(|p| p.generation != generation).unwrap_or(true) {
        return;
    }
    if sources.is_empty() {
        return on_main(generation, |p| finish(p, model::NOT_FOUND, vec![]));
    }
    if apple::status() != Status::Available {
        return on_main(generation, move |p| {
            finish(p, model::FOUND_WITHOUT_MODEL, model::found_sources(&sources))
        });
    }
    let (prompt, kept) = model::recall_prompt(&question, sources);
    let job = apple::respond(
        model::RECALL_RULES,
        &prompt,
        Box::new(move |partial| on_main(generation, move |p| {
            p.chat.update(&partial);
            render(p);
        })),
        Box::new(move |result| {
            on_main(generation, move |p| match result {
                Ok(text) if model::is_no_answer(&text) => finish(p, model::NOT_FOUND, vec![]),
                Ok(text) => {
                    let cited = model::cited_sources(&text, &kept);
                    finish(p, &text, cited);
                }
                // The model went away between the check and the question: list what was found.
                Err(Failure::Unavailable | Failure::NotReady) => {
                    finish(p, model::FOUND_WITHOUT_MODEL, model::found_sources(&kept));
                }
                Err(e) => {
                    p.job = None;
                    p.chat.fail(&model::failure_text(&e));
                    render(p);
                }
            });
        }),
    );
    with(|p| {
        if p.generation == generation && p.chat.busy() {
            p.job = job;
        }
    });
}

fn set_plan(p: &mut Panel, plan: Option<Pending>) {
    p.plan_row.setHidden(plan.is_none());
    p.plan = plan;
}

/// Organize tabs: the space's tab titles and hosts go to Apple Intelligence with what the person
/// asked for ("by project"); without it, tabs are grouped by site. The plan waits for Apply.
/// `typed` is the message and its request when it was typed, else the button was used.
fn organize_tabs(typed: Option<(String, String)>) {
    let Some(b) = home() else { return };
    let (asked, request) = typed.unwrap_or_else(|| ("Organize my tabs".to_string(), String::new()));
    let mut tabs = b.controller.borrow().space_tabs();
    let all = tabs.len();
    // Tabs already in a folder were put there on purpose; only a request to close looks at them.
    if !organize::asks_to_close(&request) {
        let c = b.controller.borrow();
        tabs.retain(|(id, ..)| {
            !matches!(c.tree().item(*id).map(|i| &i.parent), Some(onyx_core::model::Parent::Folder { .. }))
        });
    }
    let lines: Vec<TabLine> = tabs
        .iter()
        .map(|(_, title, url)| {
            line(title, url.as_ref().and_then(|u| u.host_str()).unwrap_or(""))
        })
        .collect();
    let ids: Vec<Uuid> = tabs.iter().map(|(id, _, _)| *id).collect();
    if lines.len() < 2 {
        return say(
            &asked,
            if all < 2 {
                "There aren\u{2019}t enough tabs in this space to organize."
            } else {
                "The other tabs in this space are already in folders."
            },
        );
    }
    let pages = tabs.iter().map(|(id, _, url)| (*id, shown_url(&b, *id).or_else(|| url.clone()))).collect();
    with(|p| p.offered = pages);
    let about = super::about_user(&b.cx);
    start_labelling(&asked, Labelling::new(Kind::Tabs, lines, ids, request, about, vec![]));
}

/// The page `tab` shows now, or the one it will load.
fn shown_url(b: &Browser, tab: Uuid) -> Option<url::Url> {
    let c = b.controller.borrow();
    let open = c.device().open_pages.get(&tab).map(|p| p.url.clone());
    open.or_else(|| c.tree().item(tab)?.url().cloned())
}

/// Organize bookmarks: like tabs, into the bookmark folders shown in Library > Bookmarks
/// (existing folder names are offered to the model). Bookmarks are never removed here.
fn organize_bookmarks(asked: String, request: String) {
    let Some(b) = home() else { return };
    if organize::asks_to_close(&request) {
        return say(&asked, model::BOOKMARKS_NOT_REMOVED);
    }
    let listing = crate::features::library::bookmarks::listing(&b.cx);
    if listing.len() < 2 {
        return say(&asked, "There aren\u{2019}t enough bookmarks to organize. Press Command-D on a page to bookmark it.");
    }
    let lines = listing.iter().map(|(_, title, host, _)| line(title, host)).collect();
    let ids = listing.iter().map(|(id, ..)| *id).collect();
    let mut l = Labelling::new(
        Kind::Bookmarks,
        lines,
        ids,
        request,
        super::about_user(&b.cx),
        crate::features::library::bookmarks::folders(&b.cx),
    );
    l.current = listing.into_iter().map(|(.., folder)| folder).collect();
    start_labelling(&asked, l);
}

/// A tab or bookmark as the model sees it: a short title and the site.
fn line(title: &str, host: &str) -> TabLine {
    TabLine {
        title: title.chars().take(model::TITLE_CHARS).collect(),
        host: host.trim_start_matches("www.").to_string(),
    }
}

/// Tabs or bookmarks on their way to a plan, in three steps the small on-device model does
/// well: each batch of `model::ORGANIZE_TABS` labelled by topic (`label_next`); the items no
/// topic took, labelled again together (`label_leftovers`); then names meaning the same thing
/// (from different batches, or an existing bookmark folder) merged, each merge checked with a
/// yes or no (`tidy_names`).
struct Labelling {
    kind: Kind,
    lines: Vec<TabLine>,
    ids: Vec<Uuid>,
    request: String,
    about: String,
    /// Folder names already in use (bookmark folders).
    existing: Vec<String>,
    /// For bookmarks, each one's folder now: moving it where it already is isn't proposed.
    current: Vec<Option<String>>,
    topics: Vec<PlanFolder>,
    /// The first item of the next batch.
    next: usize,
    /// The items the first pass left without a topic, and how many of them were tried again.
    left: Vec<usize>,
    left_next: usize,
}

impl Labelling {
    fn new(
        kind: Kind,
        lines: Vec<TabLine>,
        ids: Vec<Uuid>,
        request: String,
        about: String,
        existing: Vec<String>,
    ) -> Self {
        Labelling {
            kind,
            lines,
            ids,
            request,
            about,
            existing,
            current: vec![],
            topics: vec![],
            next: 0,
            left: vec![],
            left_next: 0,
        }
    }

    fn closing(&self) -> bool {
        self.kind == Kind::Tabs && organize::asks_to_close(&self.request)
    }
}

fn start_labelling(asked: &str, l: Labelling) {
    let Some(generation) = begin(asked) else { return };
    let status = apple::status();
    on_main(generation, move |p| {
        if status == Status::Available {
            label_next(p, generation, l);
        } else {
            without_model(p, status, l);
        }
    });
}

/// Without Apple Intelligence: closing needs it; organizing groups by site.
fn without_model(p: &mut Panel, status: Status, l: Labelling) {
    if l.closing() {
        finish(p, model::CLOSE_WITHOUT_MODEL, vec![]);
    } else {
        by_site(p, status, &l.lines, l.ids, l.kind);
    }
}

fn label_next(p: &mut Panel, generation: u64, mut l: Labelling) {
    if l.next >= l.lines.len() {
        l.left = organize::unlabelled(&l.topics, l.lines.len());
        return label_leftovers(p, generation, l);
    }
    let (start, end) = (l.next, (l.next + model::ORGANIZE_TABS).min(l.lines.len()));
    let items: Vec<usize> = (start..end).collect();
    label_batch(p, generation, l, items, |l, end| l.next = end);
}

fn label_leftovers(p: &mut Panel, generation: u64, l: Labelling) {
    if l.left_next >= l.left.len() {
        return tidy_names(p, generation, l);
    }
    let end = (l.left_next + model::ORGANIZE_TABS).min(l.left.len());
    let items = l.left[l.left_next..end].to_vec();
    label_batch(p, generation, l, items, move |l, _| l.left_next = end);
}

/// Labels `items` (indexes into the list) by topic, adds what came back, marks the batch done
/// with `done` and goes on with the pass it belongs to.
fn label_batch(
    p: &mut Panel,
    generation: u64,
    mut l: Labelling,
    items: Vec<usize>,
    done: impl FnOnce(&mut Labelling, usize) + Send + 'static,
) {
    let batch: Vec<TabLine> = items.iter().map(|&i| l.lines[i].clone()).collect();
    let first_pass = l.next < l.lines.len();
    let end = items.last().map_or(l.next, |&i| i + 1);
    let m = organize::label_messages(&batch, &l.request, &l.about);
    p.job = apple::organize(
        &m[0].content,
        &m[1].content,
        batch.len(),
        Box::new(move |result| {
            on_main(generation, move |p| match result {
                Ok(json) => match organize::topics(&json, &batch) {
                    Ok(more) => {
                        for mut g in more {
                            g.tabs = g.tabs.iter().map(|&k| items[k]).collect();
                            organize::merge_topics(&mut l.topics, vec![g], 0);
                        }
                        done(&mut l, end);
                        if first_pass {
                            label_next(p, generation, l);
                        } else {
                            label_leftovers(p, generation, l);
                        }
                    }
                    Err(e) => {
                        p.job = None;
                        p.chat.fail(&e);
                        render(p);
                    }
                },
                Err(Failure::Unavailable | Failure::NotReady) => {
                    without_model(p, Status::NotReady, l);
                }
                Err(e) => close_failed(p, &e),
            });
        }),
    );
}

/// Names that mean the same thing become one: the model proposes merges, and each is checked.
fn tidy_names(p: &mut Panel, generation: u64, l: Labelling) {
    if l.topics.len() < 2 {
        return labelled(p, generation, l);
    }
    let m = organize::merge_messages(&l.topics, &l.lines, &l.existing);
    p.job = apple::organize(
        &m[0].content,
        &m[1].content,
        l.topics.len(),
        Box::new(move |result| {
            on_main(generation, move |p| {
                // A failed tidy-up keeps the names as they are.
                let proposed = match result {
                    Ok(json) => organize::renames(&json, &l.topics, &l.lines).unwrap_or_default(),
                    Err(Failure::Cancelled) => return,
                    Err(_) => vec![],
                };
                check_renames(p, generation, l, proposed, 0, vec![]);
            });
        }),
    );
}

fn check_renames(
    p: &mut Panel,
    generation: u64,
    mut l: Labelling,
    proposed: Vec<(usize, String)>,
    at: usize,
    mut accepted: Vec<(usize, String)>,
) {
    let Some((k, name)) = proposed.get(at).cloned() else {
        l.topics = organize::apply_renames(std::mem::take(&mut l.topics), &accepted);
        return labelled(p, generation, l);
    };
    let m = organize::rename_check_messages(&l.topics, k, &name, &proposed, &l.lines);
    p.job = apple::respond(
        &m[0].content,
        &m[1].content,
        Box::new(|_| {}),
        Box::new(move |result| {
            on_main(generation, move |p| {
                match result {
                    Ok(reply) if organize::is_yes(&reply) => accepted.push((k, name)),
                    Err(Failure::Cancelled) => return,
                    _ => {}
                }
                check_renames(p, generation, l, proposed, at + 1, accepted);
            });
        }),
    );
}

/// Every item labelled: closing goes on to choose groups; otherwise the plan is shown.
fn labelled(p: &mut Panel, generation: u64, l: Labelling) {
    if l.closing() {
        let groups = organize::add_singles(l.topics, &l.lines);
        return choose_close(p, generation, Closing {
            todo: vec![],
            kept: vec![],
            groups,
            lines: l.lines,
            ids: l.ids,
            request: l.request,
        });
    }
    let mut plan = organize::plan_from_topics(l.topics, &l.request);
    if !l.current.is_empty() {
        // A bookmark already in that folder stays out of the plan.
        for f in &mut plan.folders {
            let name = f.name.to_lowercase();
            f.tabs.retain(|&i| {
                l.current.get(i).cloned().flatten().map(|c| c.to_lowercase()) != Some(name.clone())
            });
        }
        plan.folders.retain(|f| !f.tabs.is_empty());
    }
    propose(p, plan, &l.lines, l.ids, None, l.kind);
}

/// Organize without the model: a folder for each site with two or more items.
fn by_site(p: &mut Panel, status: Status, lines: &[TabLine], ids: Vec<Uuid>, kind: Kind) {
    let plan = organize::by_site(lines);
    if plan.is_empty() {
        let text = format!(
            "No site has more than one {} here, so there\u{2019}s nothing to group by site. {}",
            kind.noun(),
            if status == Status::NotEnabled {
                "With Apple Intelligence on, I can group them by topic."
            } else {
                ""
            }
        );
        return finish(p, text.trim(), vec![]);
    }
    propose(p, plan, lines, ids, Some(model::by_site_note(status)), kind);
}

/// "Close …" after the tabs are grouped by topic: which groups the request means
/// (`choose_close`), then a yes or no for each (`confirm_close`), since the small on-device model
/// judges one group far better than a whole list. The plan waits for Apply like any other.
struct Closing {
    groups: Vec<PlanFolder>,
    lines: Vec<TabLine>,
    ids: Vec<Uuid>,
    request: String,
    /// Groups named but not yet checked, and groups confirmed.
    todo: Vec<usize>,
    kept: Vec<usize>,
}

fn close_failed(p: &mut Panel, e: &Failure) {
    p.job = None;
    p.chat.fail(&model::failure_text(e));
    render(p);
}

fn choose_close(p: &mut Panel, generation: u64, c: Closing) {
    let m = organize::close_messages(&c.groups, &c.lines, &c.request);
    p.job = apple::respond(
        &m[0].content,
        &m[1].content,
        Box::new(|_| {}),
        Box::new(move |result| {
            on_main(generation, move |p| match result {
                Ok(reply) => {
                    let todo = organize::chosen_groups(&reply, &c.groups);
                    confirm_close(p, generation, Closing { todo, ..c });
                }
                Err(e) => close_failed(p, &e),
            });
        }),
    );
}

fn confirm_close(p: &mut Panel, generation: u64, mut c: Closing) {
    if c.todo.is_empty() {
        let plan = organize::close_plan(&c.kept, &c.groups);
        if plan.is_empty() {
            return finish(p, model::NOTHING_TO_CLOSE, vec![]);
        }
        return propose(p, plan, &c.lines, c.ids, None, Kind::Tabs);
    }
    let k = c.todo.remove(0);
    let m = organize::confirm_messages(&c.groups[k], &c.lines, &c.request);
    p.job = apple::respond(
        &m[0].content,
        &m[1].content,
        Box::new(|_| {}),
        Box::new(move |result| {
            on_main(generation, move |p| match result {
                Ok(reply) => {
                    if organize::is_yes(&reply) {
                        c.kept.push(k);
                    }
                    confirm_close(p, generation, c);
                }
                Err(e) => close_failed(p, &e),
            });
        }),
    );
}

/// Shows the plan and waits for Apply.
fn propose(
    p: &mut Panel,
    plan: Plan,
    lines: &[TabLine],
    ids: Vec<Uuid>,
    note: Option<&str>,
    kind: Kind,
) {
    let summary = plan.summary_of(lines, kind.noun());
    let text = match note {
        Some(n) => format!("{n}\n\n{summary}"),
        None => summary,
    };
    finish(p, &text, vec![]);
    let pending = (!plan.is_empty()).then_some(Pending { plan, ids, kind });
    set_plan(p, pending);
}

/// Apply: makes the plan's folders (one undo step) and closes its tabs.
fn apply_plan() {
    let Some(b) = home() else { return };
    // Taken out first, so no panel borrow is held while the controller tells other features.
    let Some(Some(pending)) = with(|p| {
        let pending = p.plan.take();
        p.plan_row.setHidden(true);
        pending
    }) else {
        return;
    };
    let id = |i: &usize| pending.ids.get(*i).copied();
    let groups: Vec<(String, Vec<Uuid>)> = pending
        .plan
        .folders
        .iter()
        .map(|f| (f.name.clone(), f.tabs.iter().filter_map(id).collect()))
        .collect();
    if pending.kind == Kind::Bookmarks {
        let moved = crate::features::library::bookmarks::organize(&b.cx, &groups);
        let folders = groups.len();
        return b.toast(&if moved == 0 {
            "Nothing changed: those bookmarks are gone or already there".to_string()
        } else {
            format!(
                "Moved {moved} bookmark{} into {folders} folder{}. Undo organize in Library > Bookmarks puts them back",
                if moved == 1 { "" } else { "s" },
                if folders == 1 { "" } else { "s" },
            )
        });
    }
    // A tab that went to another page since is no longer what the plan described.
    let offered = with(|p| std::mem::take(&mut p.offered)).unwrap_or_default();
    let page = |u: Option<url::Url>| u.map(|mut u| { u.set_fragment(None); u });
    let same = |id: &Uuid| offered.get(id).is_some_and(|was| page(was.clone()) == page(shown_url(&b, *id)));
    let close: Vec<Uuid> = pending.plan.close.iter().filter_map(id).filter(same).collect();
    let groups: Vec<(String, Vec<Uuid>)> =
        groups.into_iter().map(|(n, ids)| (n, ids.into_iter().filter(same).collect())).collect();
    let result = b.controller.borrow_mut().organize(&groups, &close);
    match result {
        Ok((0, 0)) => b.toast("Nothing changed: those tabs are gone or show another page now"),
        Ok((folders, closed)) => {
            let mut parts = vec![];
            if folders > 0 {
                parts.push(format!("made {folders} folder{}", if folders == 1 { "" } else { "s" }));
            }
            if closed > 0 {
                parts.push(format!("closed {closed} tab{}", if closed == 1 { "" } else { "s" }));
            }
            let text = parts.join(" and ");
            let mut chars = text.chars();
            let first = chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
            b.toast(&format!("{first}{}. Edit > Undo puts them back", chars.as_str()));
        }
        Err(e) => b.toast(&format!("Couldn't organize the tabs: {e}")),
    }
}

/// A source link: opens in a new tab, scrolled to the passage.
fn open_source(link: &str) {
    let Some(b) = home() else { return };
    let Ok(url) = url::Url::parse(link) else { return };
    if !matches!(url.scheme(), "http" | "https") {
        return;
    }
    let title = url.host_str().unwrap_or("").to_string();
    let opened = b.controller.borrow_mut().new_tab(url, &title, SidebarSection::Tabs);
    if let Err(e) = opened {
        b.toast(&format!("Couldn't open the source: {e}"));
    }
}

fn stop() {
    with(|p| {
        if let Some(job) = p.job.take() {
            apple::cancel(job);
        }
        if p.chat.busy() {
            p.generation += 1;
            p.chat.fail("Stopped.");
            render(p);
        }
    });
}

// MARK: - Ollama on this Mac (for Translate and Look it up)

/// Asks the Ollama server (this provider's address when Ollama is chosen, else the default)
/// for its models. With the untouched defaults and no key, or Ollama chosen with a model it
/// lacks, switches to its first model; with Ollama chosen, fills the model list.
fn detect_ollama() {
    let Some(b) = home() else { return };
    let prefs = super::prefs(&b.cx);
    let has_key = keychain::get(&provider::key_account(prefs.kind)).is_some();
    let mut cfg = ProviderConfig::new(ProviderKind::Ollama, "list");
    if prefs.kind == ProviderKind::Ollama {
        cfg.base_url = Some(prefs.base_url.trim().to_string()).filter(|u| !u.is_empty());
    }
    std::thread::spawn(move || {
        let client = Client::new(Arc::new(UreqTransport::new()), Arc::new(keychain::Keys));
        let Ok(list) = client.list_models(&cfg) else { return };
        let ids: Vec<String> = provider::visible_models(list).into_iter().map(|m| m.id).collect();
        DispatchQueue::main().exec_async(move || {
            let Some(b) = home() else { return };
            let now = super::prefs(&b.cx);
            // The person changed something meanwhile: theirs wins.
            if now != prefs {
                return;
            }
            let switched = provider::auto_ollama(&now, has_key, &ids);
            if let Some(next) = &switched {
                super::save_prefs(&b.cx, next);
            }
            with(|p| {
                let shown = switched.clone().unwrap_or(now.clone());
                fill_settings(p, &shown);
                if shown.kind == ProviderKind::Ollama {
                    set_models(p, ids.iter().cloned());
                }
                if switched.is_some() {
                    p.status
                        .setStringValue(ns_string!("Using Ollama on this Mac. Nothing leaves it."));
                }
            });
        });
    });
}

// MARK: - Views

/// How a [`Pill`] paints.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PillStyle {
    /// A small glass button that lights up under the pointer.
    Chip,
    /// A chip filled with the accent.
    Accent,
    /// A text field's glass well.
    Well,
    /// The ask box.
    Composer,
    /// A section's glass card.
    Card,
    /// The person's message in the conversation.
    Bubble,
}

impl PillStyle {
    fn radius(self) -> f64 {
        match self {
            PillStyle::Chip | PillStyle::Accent => 8.0,
            PillStyle::Well => 7.0,
            PillStyle::Composer => 12.0,
            PillStyle::Card => 10.0,
            PillStyle::Bubble => 14.0,
        }
    }

    /// Inner margins, horizontal then vertical.
    fn margins(self) -> (f64, f64) {
        match self {
            PillStyle::Chip | PillStyle::Accent => (10.0, 5.0),
            PillStyle::Well => (8.0, 4.0),
            PillStyle::Composer => (12.0, 8.0),
            PillStyle::Card => (12.0, 12.0),
            PillStyle::Bubble => (12.0, 8.0),
        }
    }
}

struct PillIvars {
    style: Cell<PillStyle>,
    hovered: Cell<bool>,
}

define_class!(
    /// A rounded glass shape in the sidebar's tones holding one view: chips, wells, the ask
    /// box and the settings card.
    // SAFETY: NSView may be subclassed; the ivars are plain cells.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAiPill"]
    #[ivars = PillIvars]
    struct Pill;

    impl Pill {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let style = self.ivars().style.get();
            let b = self.bounds();
            let r = NSRect::new(
                NSPoint::new(b.origin.x + 0.5, b.origin.y + 0.5),
                NSSize::new(b.size.width - 1.0, b.size.height - 1.0),
            );
            let radius = style.radius();
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius);
            match style {
                PillStyle::Accent => accent().setFill(),
                PillStyle::Bubble => color(Tone::Selected).setFill(),
                PillStyle::Card | PillStyle::Composer | PillStyle::Well | PillStyle::Chip => {
                    color(Tone::Glass).setFill();
                }
            }
            path.fill();
            if self.ivars().hovered.get() && matches!(style, PillStyle::Chip | PillStyle::Accent) {
                color(Tone::Hover).setFill();
                path.fill();
            }
            if !matches!(style, PillStyle::Accent | PillStyle::Bubble) {
                color(Tone::Glass2).setStroke();
                path.setLineWidth(if crate::features::settings_ui::style::high_contrast() { 1.0 } else { 0.5 });
                path.stroke();
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.setNeedsDisplay(true);
        }

        /// A click anywhere on a well or the ask box puts the caret in its field.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let field = self
                .subviews()
                .iter()
                .find_map(|v| first_field(&v));
            match (field, self.window()) {
                (Some(f), Some(w)) => {
                    w.makeFirstResponder(Some(&f));
                }
                // SAFETY: forwards the event to the superclass.
                _ => unsafe { let () = msg_send![super(self), mouseDown: event]; },
            }
        }
    }
);

/// The first text field in `v` or below it.
fn first_field(v: &NSView) -> Option<Retained<NSTextField>> {
    if let Some(f) = v.downcast_ref::<NSTextField>()
        && f.isEditable()
    {
        return Some(f.retain());
    }
    v.subviews().iter().find_map(|s| first_field(&s))
}

impl Pill {
    fn wrap(mtm: MainThreadMarker, inner: &NSView, style: PillStyle) -> Retained<Pill> {
        let this = Self::alloc(mtm).set_ivars(PillIvars {
            style: Cell::new(style),
            hovered: Cell::new(false),
        });
        // SAFETY: NSView's `init` on a freshly allocated instance of this subclass.
        let this: Retained<Pill> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        inner.setTranslatesAutoresizingMaskIntoConstraints(false);
        this.addSubview(inner);
        let (mx, my) = style.margins();
        for c in [
            inner.leadingAnchor().constraintEqualToAnchor_constant(&this.leadingAnchor(), mx),
            inner.trailingAnchor().constraintEqualToAnchor_constant(&this.trailingAnchor(), -mx),
            inner.topAnchor().constraintEqualToAnchor_constant(&this.topAnchor(), my),
            inner.bottomAnchor().constraintEqualToAnchor_constant(&this.bottomAnchor(), -my),
        ] {
            c.setActive(true);
        }
        if matches!(style, PillStyle::Chip | PillStyle::Accent) {
            // SAFETY: tracking areas hold their owner weakly; the view owns the area.
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    NSRect::ZERO,
                    NSTrackingAreaOptions::MouseEnteredAndExited
                        | NSTrackingAreaOptions::ActiveInKeyWindow
                        | NSTrackingAreaOptions::InVisibleRect,
                    Some(&*this as &AnyObject),
                    None,
                )
            };
            this.addTrackingArea(&area);
        }
        this
    }
}

define_class!(
    /// The panel's column: paints what the sidebar paints under its text (the theme's tint and
    /// the scrim), over the same backdrop, so the two read as a pair.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAiColumn"]
    struct Column;

    impl Column {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let (fills, _) = crate::features::themes::sidebar_backing();
            for f in fills {
                f.setFill();
                NSBezierPath::fillRect(self.bounds());
            }
        }

        /// The window changed size: the layout re-reads how wide the column may be.
        #[unsafe(method(resizeWithOldSuperviewSize:))]
        fn resize_with_old_superview_size(&self, old: NSSize) {
            // SAFETY: forwards to the superclass's autoresizing.
            unsafe { let () = msg_send![super(self), resizeWithOldSuperviewSize: old]; }
            DispatchQueue::main().exec_async(|| {
                if let Some(b) = home() {
                    b.update_insets();
                }
            });
        }
    }
);

impl Column {
    fn new(mtm: MainThreadMarker) -> Retained<Column> {
        // SAFETY: NSView's `init`.
        unsafe { msg_send![Column::alloc(mtm), init] }
    }
}

// MARK: - Target

define_class!(
    /// The panel's buttons, fields and source links.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAiPanelTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(send:))]
        fn send(&self, _sender: Option<&AnyObject>) {
            if with(|p| p.chat.busy()).unwrap_or(false) {
                return stop();
            }
            let q = with(|p| p.input.stringValue().to_string().trim().to_string()).unwrap_or_default();
            if !q.is_empty() {
                send_message(q);
            }
        }

        /// The button: organizes with what is typed in the box as the request ("by project").
        #[unsafe(method(organizeTabs:))]
        fn organize_tabs(&self, _sender: Option<&AnyObject>) {
            let typed = with(|p| p.input.stringValue().to_string().trim().to_string()).unwrap_or_default();
            if typed.is_empty() {
                organize_tabs(None);
            } else {
                organize_tabs(Some((format!("Organize my tabs: {typed}"), typed)));
            }
        }

        #[unsafe(method(applyPlan:))]
        fn apply_plan(&self, _sender: Option<&AnyObject>) {
            apply_plan();
        }

        #[unsafe(method(cancelPlan:))]
        fn cancel_plan(&self, _sender: Option<&AnyObject>) {
            with(|p| set_plan(p, None));
        }

        #[unsafe(method(openSource:))]
        fn open_source(&self, sender: Option<&AnyObject>) {
            let tag = sender.and_then(|s| s.downcast_ref::<NSButton>()).map(|b| b.tag());
            let link = tag.and_then(|t| with(|p| p.links.get(t as usize).cloned()).flatten());
            if let Some(link) = link {
                open_source(&link);
            }
        }

        #[unsafe(method(turnOn:))]
        fn turn_on(&self, _sender: Option<&AnyObject>) {
            if let Some(url) = NSURL::URLWithString(ns_string!(APPLE_INTELLIGENCE_SETTINGS)) {
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }

        #[unsafe(method(clear:))]
        fn clear(&self, _sender: Option<&AnyObject>) {
            stop();
            with(|p| {
                p.generation += 1;
                p.chat.clear();
                set_plan(p, None);
                refresh_availability(p);
                render(p);
            });
        }

        #[unsafe(method(closePanel:))]
        fn close_panel(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = home() {
                show(&b, false);
            }
        }

        #[unsafe(method(toggleSettings:))]
        fn toggle_settings(&self, _sender: Option<&AnyObject>) {
            with(|p| p.settings.setHidden(!p.settings.isHidden()));
        }

        /// A new provider starts on its own default model and server; Ollama's models are
        /// fetched from this Mac.
        #[unsafe(method(providerChanged:))]
        fn provider_changed(&self, _sender: Option<&AnyObject>) {
            let Some(b) = home() else { return };
            let kind = with(|p| {
                let kind = read_settings(p).kind;
                let prefs = Prefs {
                    kind,
                    model: provider::suggested_models(kind).first().unwrap_or(&"").to_string(),
                    base_url: String::new(),
                };
                super::save_prefs(&b.cx, &prefs);
                fill_settings(p, &prefs);
                kind
            });
            if kind == Some(ProviderKind::Ollama) {
                detect_ollama();
            }
        }

        #[unsafe(method(settingsChanged:))]
        fn settings_changed(&self, _sender: Option<&AnyObject>) {
            let Some(b) = home() else { return };
            with(|p| {
                let prefs = read_settings(p);
                if !provider::allowed_model(&prefs.model) {
                    p.status.setStringValue(ns_string!("That model isn't available here."));
                    return;
                }
                super::save_prefs(&b.cx, &prefs);
            });
        }

        #[unsafe(method(saveKey:))]
        fn save_key(&self, _sender: Option<&AnyObject>) {
            with(|p| {
                let secret = p.key.stringValue().to_string().trim().to_string();
                if secret.is_empty() {
                    return;
                }
                let account = provider::key_account(read_settings(p).kind);
                let note = match keychain::set(&account, &secret) {
                    Ok(()) => "Key saved in the Keychain.".to_string(),
                    Err(e) => format!("Couldn't save the key: {e}"),
                };
                p.key.setStringValue(ns_string!(""));
                p.status.setStringValue(&NSString::from_str(&note));
            });
        }

        #[unsafe(method(removeKey:))]
        fn remove_key(&self, _sender: Option<&AnyObject>) {
            with(|p| {
                let account = provider::key_account(read_settings(p).kind);
                let note = match keychain::delete(&account) {
                    Ok(()) => "Key removed.".to_string(),
                    Err(e) => format!("Couldn't remove the key: {e}"),
                };
                p.status.setStringValue(&NSString::from_str(&note));
            });
        }

        /// Fetches the provider's model list on a worker thread (Fable models are dropped).
        #[unsafe(method(loadModels:))]
        fn load_models(&self, _sender: Option<&AnyObject>) {
            let Some(cfg) = with(|p| {
                let mut prefs = read_settings(p);
                // Listing needs only the provider and URL; any model name will do.
                if prefs.model.is_empty() || !provider::allowed_model(&prefs.model) {
                    prefs.model = "list".into();
                }
                p.status.setStringValue(ns_string!("Loading models\u{2026}"));
                prefs.config()
            }).flatten() else { return };
            std::thread::spawn(move || {
                let client = Client::new(Arc::new(UreqTransport::new()), Arc::new(keychain::Keys));
                let result = client.list_models(&cfg).map(provider::visible_models);
                DispatchQueue::main().exec_async(move || {
                    with(|p| {
                        if read_settings(p).kind != cfg.kind {
                            return;
                        }
                        let note = match result {
                            Ok(list) => {
                                let n = list.len();
                                set_models(p, list.into_iter().map(|m| m.id));
                                format!("{n} model{} available.", if n == 1 { "" } else { "s" })
                            }
                            Err(e) => provider::error_text(cfg.kind, &e),
                        };
                        p.status.setStringValue(&NSString::from_str(&note));
                    });
                });
            });
        }
    }
);

// MARK: - Self-test

/// The column's frame and the page's, in the holder, when the panel is shown (self-test).
pub(crate) fn test_frames() -> Option<(NSRect, NSRect)> {
    let b = home()?;
    let page = b.cx.content.frame();
    with(|p| (!p.root.isHidden()).then(|| (p.root.frame(), page))).flatten()
}

/// Fills the conversation with a question, an answer with a source, and a stopped one, as the
/// jobs would (self-test). True when the thread laid them out.
pub(crate) fn test_seed() -> bool {
    with(|p| {
        p.generation += 1;
        p.chat.clear();
        set_plan(p, None);
        let src = Source {
            title: "Enzymes that break PFAS".into(),
            url: "https://example.test/pfas".into(),
            open_url: "https://example.test/pfas#:~:text=enzyme".into(),
            text: "An enzyme breaks the bond.".into(),
        };
        p.chat.ask("Where was that PFAS enzyme from?");
        let reply = "## Short answer\nAn **enzyme** from soil bacteria [1].\n- It works at room temperature";
        p.chat.answer(reply, model::cited_sources(reply, &[src]));
        p.chat.ask("And in water?");
        p.chat.fail("Stopped.");
        render(p);
        p.thread.arrangedSubviews().count() == 5 && p.links.len() == 1
    })
    .unwrap_or(false)
}

/// Sends `message` as if typed (self-test); the conversation's text after it.
pub(crate) fn test_send(message: &str) -> String {
    with(|p| p.input.setStringValue(&NSString::from_str(message)));
    send_message(message.to_string());
    with(|p| p.chat.transcript()).unwrap_or_default()
}

/// The plan waiting for Apply (self-test): whether it sorts bookmarks and its folders, each
/// with how many items. `None` while a reply is on its way or when there is no plan.
pub(crate) fn test_pending() -> Option<(bool, Vec<(String, usize)>)> {
    with(|p| {
        if p.chat.busy() {
            return None;
        }
        p.plan.as_ref().map(|pending| {
            let folders = pending.plan.folders.iter().map(|f| (f.name.clone(), f.tabs.len())).collect();
            (pending.kind == Kind::Bookmarks, folders)
        })
    })
    .flatten()
}

/// Presses Apply (self-test).
pub(crate) fn test_apply() {
    apply_plan();
}

/// Where the first question's bubble and the first answer sit in the thread: the bubble's gap
/// to the right edge, the answer's gap to the left edge, the bubble's width and the thread's
/// width (self-test).
pub(crate) fn test_layout() -> Option<(f64, f64, f64, f64)> {
    with(|p| {
        p.root.layoutSubtreeIfNeeded();
        let rows = p.thread.arrangedSubviews();
        let question = rows.objectAtIndex(0);
        let bubble = question.subviews().iter().find(|v| v.downcast_ref::<Pill>().is_some())?;
        let answer = rows.objectAtIndex(1);
        let width = p.thread.frame().size.width;
        let b = question.convertRect_toView(bubble.frame(), Some(&p.thread));
        let a = answer.frame();
        Some((width - (b.origin.x + b.size.width), a.origin.x, b.size.width, width))
    })
    .flatten()
}

/// The conversation's rows from the top, as (top, bottom) from the thread's top edge, and the
/// first bubble's height (self-test).
pub(crate) fn test_rows() -> Option<(Vec<(f64, f64)>, f64)> {
    with(|p| {
        p.root.layoutSubtreeIfNeeded();
        let height = p.thread.frame().size.height;
        let rows = p.thread.arrangedSubviews();
        let bubble = rows.objectAtIndex(0).subviews().iter().find(|v| v.downcast_ref::<Pill>().is_some())?;
        let rows = rows
            .iter()
            .map(|v| v.frame())
            .map(|f| (height - f.origin.y - f.size.height, height - f.origin.y))
            .collect();
        Some((rows, bubble.frame().size.height))
    })
    .flatten()
}

/// The heights of the buttons and boxes on show (self-test).
pub(crate) fn test_pill_heights() -> Vec<f64> {
    fn visit(v: &NSView, out: &mut Vec<f64>) {
        if v.isHidden() {
            return;
        }
        if v.downcast_ref::<Pill>().is_some() {
            out.push(v.frame().size.height);
        }
        for s in v.subviews().iter() {
            visit(&s, out);
        }
    }
    let mut out = vec![];
    with(|p| {
        p.root.layoutSubtreeIfNeeded();
        visit(&p.root, &mut out);
    });
    out
}

/// How far the message box's bottom edge sits above the column's bottom edge (self-test).
pub(crate) fn test_composer_gap() -> Option<f64> {
    with(|p| {
        p.root.layoutSubtreeIfNeeded();
        let f = p.input.convertRect_toView(p.input.bounds(), Some(&p.root));
        // The column is not flipped: y grows upwards from its bottom edge.
        f.origin.y
    })
}

/// The vertical distance between the title's centre and the close button's (self-test).
pub(crate) fn test_header_offset() -> Option<f64> {
    with(|p| {
        p.root.layoutSubtreeIfNeeded();
        let mid = |v: &NSView| {
            let f = v.convertRect_toView(v.bounds(), Some(&p.root));
            f.origin.y + f.size.height / 2.0
        };
        // SAFETY: a plain property getter on the main thread.
        let column = unsafe { p.availability.superview() }?;
        let row = column.subviews().iter().find_map(|v| {
            let r = v.downcast::<NSStackView>().ok()?;
            (r.arrangedSubviews().count() == 5).then_some(r)
        })?;
        let views = row.arrangedSubviews();
        Some(mid(&views.objectAtIndex(0)) - mid(&views.objectAtIndex(4)))
    })
    .flatten()
}
