//! The panel: a column beside the page, the sidebar's twin (the same backdrop, tint, scrim and
//! inks), built the first time it opens. The page makes room for it (`layout::SIDE_PANEL`).
//! Replies stream on a worker thread and hop back to the main thread.
//!
//! A question goes with the passages the person read that match it (Settings > Assistant >
//! Answer from what you've read); the reply's cited sources are links that open in a new tab at
//! the passage. This page sends the shown tab's text. Organize tabs sends the space's tab titles
//! and hosts, shows the plan, and changes nothing until Apply (one undo step for the folders).
//!
//! When the assistant still has its untouched defaults and Ollama runs on this Mac, it uses
//! Ollama's first model: free, private and working without a key.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    sel,
};
use objc2_app_kit::{
    NSAccessibility, NSAppearanceCustomization, NSBezierPath, NSButton,
    NSComboBox, NSControl, NSControlSize, NSEvent, NSFont, NSFontManager, NSFontTraitMask,
    NSImage, NSImageSymbolConfiguration, NSLayoutAttribute, NSLayoutConstraintOrientation,
    NSLineBreakMode, NSMutableParagraphStyle, NSPopUpButton, NSScrollView, NSSecureTextField,
    NSStackView, NSTextAlignment, NSTextDelegate, NSTextField, NSTextView, NSTextViewDelegate,
    NSTrackingArea, NSTrackingAreaOptions, NSUserInterfaceItemIdentification,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSEdgeInsets, NSMutableAttributedString, NSPoint,
    NSRange, NSRect, NSSize, NSString, NSURL, ns_string,
};
use onyx_ai::library::Source;
use onyx_ai::organize::{self, Plan, TabLine};
use onyx_ai::{CancelToken, Client, Delta, ProviderConfig, ProviderKind, UreqTransport};
use onyx_core::fonts::{Text, Weight};
use onyx_core::model::SidebarSection;
use onyx_engine::PageView;
use uuid::Uuid;

use super::keychain;
use super::model::{self, Block, Chat, PROVIDERS, Page, Prefs, Style};
use crate::context::Typography;
use crate::features::sidebar::hover_box::HoverBox;
use crate::features::window::layout::{SIDE_PANEL, SIDE_PANEL_WIDTH};
use crate::features::window::look::{accent, color};
use crate::features::window::theme_look::Tone;
use crate::features::window::{Browser, WindowKind, normal};

/// Padding inside the column.
const PAD: f64 = 14.0;
/// Width of the settings' row labels.
const LABEL_WIDTH: f64 = 62.0;

struct Panel {
    root: Retained<Column>,
    destination: Retained<NSTextField>,
    settings: Retained<Pill>,
    provider: Retained<NSPopUpButton>,
    model: Retained<NSComboBox>,
    server_row: Retained<NSStackView>,
    base_url: Retained<NSTextField>,
    key_row: Retained<NSStackView>,
    key_buttons: Retained<NSStackView>,
    key: Retained<NSSecureTextField>,
    status: Retained<NSTextField>,
    transcript: Retained<NSTextView>,
    input: Retained<NSTextField>,
    send: Retained<NSButton>,
    /// Apply and Cancel for a proposed plan; hidden when there is none.
    plan_row: Retained<NSStackView>,
    plan: Option<Pending>,
    _target: Retained<Target>,
    chat: Chat,
    /// Bumped by Stop and Clear, so a cancelled reply's late callbacks are dropped.
    generation: u64,
    cancel: Option<CancelToken>,
    client: Option<Arc<Client>>,
}

/// An "Organize tabs" plan waiting for Apply, with the tabs it numbered.
struct Pending {
    plan: Plan,
    ids: Vec<Uuid>,
}

/// Pages that answer a question, at most.
const RECALL: usize = 6;

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Panel) -> R) -> Option<R> {
    PANEL.with(|p| p.borrow_mut().as_mut().map(f))
}

/// The View menu item and shortcut.
pub fn toggle() {
    let Some(b) = normal() else { return };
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
        detect_ollama();
        return;
    }
    let hidden = with(|p| p.root.isHidden()).unwrap_or(true);
    show(&b, hidden);
}

fn show(b: &Browser, visible: bool) {
    with(|p| {
        p.root.setHidden(!visible);
        follow(p);
    });
    // The page makes room for the column, or takes it back.
    b.update_insets();
    with(|p| {
        if visible {
            b.window.makeFirstResponder(Some(&p.input));
        }
    });
}

/// The theme changed: take the sidebar's light or dark and repaint.
pub fn follow_theme() {
    with(follow);
}

fn follow(p: &mut Panel) {
    let (_, appearance) = crate::features::themes::sidebar_backing();
    p.root.setAppearance(appearance.as_deref());
    redraw(&p.root);
    render(p);
}

fn redraw(view: &NSView) {
    view.setNeedsDisplay(true);
    for v in view.subviews().iter() {
        redraw(&v);
    }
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

    // Header: the title, where text goes, and the panel's three buttons.
    let title = label(mtm, "Assistant", Text::Title, Tone::Ink);
    title.setFont(Some(&font(Text::Title, Weight::Semibold)));
    let (new_chat, _) = icon(mtm, &target, "square.and.pencil", "New chat", sel!(clear:));
    let (gear, _) = icon(mtm, &target, "slider.horizontal.3", "Assistant settings", sel!(toggleSettings:));
    let (close, _) = icon(mtm, &target, "xmark", "Close assistant", sel!(closePanel:));
    add_full(&stack, &hstack(mtm, &[&title, &spacer(mtm), &new_chat, &gear, &close], 0.0));
    let destination = label(mtm, "", Text::Caption, Tone::Ink3);
    let header = stack.arrangedSubviews().lastObject()?;
    stack.setCustomSpacing_afterView(4.0, &header);
    add_full(&stack, &destination);

    // Settings: provider, model, server, API key. A glass card, closed until asked for.
    let form = vstack(mtm, 8.0);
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

    // The conversation.
    let scroll: Retained<NSScrollView> = NSTextView::scrollableTextView(mtm);
    let transcript = scroll
        .documentView()
        .and_then(|v| v.downcast::<NSTextView>().ok())?;
    transcript.setEditable(false);
    transcript.setSelectable(true);
    transcript.setRichText(true);
    transcript.setDrawsBackground(false);
    transcript.setTextContainerInset(NSSize::new(0.0, 6.0));
    // SAFETY: a text view's container is an NSTextContainer, which has this setter.
    unsafe {
        let c: Option<Retained<AnyObject>> = msg_send![&*transcript, textContainer];
        if let Some(c) = c {
            let () = msg_send![&*c, setLineFragmentPadding: 0.0f64];
        }
    }
    // SAFETY: the dictionary holds attribute values of the types AppKit expects.
    unsafe {
        transcript.setLinkTextAttributes(Some(&attributes(
            &font(Text::Caption, Weight::Medium),
            &accent(),
            None,
        )));
    }
    transcript.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    transcript.setAccessibilityLabel(Some(ns_string!("Conversation")));
    scroll.setDrawsBackground(false);
    scroll.setBorderType(objc2_app_kit::NSBorderType::NoBorder);
    scroll.setAutohidesScrollers(true);
    scroll.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
    scroll.setContentCompressionResistancePriority_forOrientation(
        1.0,
        NSLayoutConstraintOrientation::Vertical,
    );
    add_full(&stack, &scroll);

    // A plan waiting for Apply.
    let apply = primary(mtm, &target, "Apply", sel!(applyPlan:));
    let cancel_plan = chip(mtm, &target, "xmark", "Cancel", sel!(cancelPlan:));
    let plan_row = hstack(mtm, &[&apply, &cancel_plan, &spacer(mtm)], 6.0);
    plan_row.setHidden(true);
    add_full(&stack, &plan_row);

    // The ask box: a glass well with the field and a round send button.
    let input = NSTextField::new(mtm);
    field(&input, "Ask anything", "Question");
    with_target(&target, &input, sel!(send:));
    let send = NSButton::new(mtm);
    send.setBordered(false);
    with_target(&target, &send, sel!(send:));
    let ask = hstack(mtm, &[&input, &send], 6.0);
    input.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    let composer = Pill::wrap(mtm, &ask, PillStyle::Composer);
    add_full(&stack, &composer);
    let page = chip(mtm, &target, "doc.text", "This page", sel!(askPage:));
    let organize = chip(mtm, &target, "folder", "Organize tabs", sel!(organizeTabs:));
    add_full(&stack, &hstack(mtm, &[&page, &organize, &spacer(mtm)], 6.0));

    holder.addSubview(&root);
    let mut panel = Panel {
        root,
        destination,
        settings,
        provider,
        model,
        server_row,
        base_url,
        key_row,
        key_buttons,
        key,
        status,
        transcript,
        input,
        send,
        plan_row,
        plan: None,
        _target: target,
        chat: Chat::default(),
        generation: 0,
        cancel: None,
        client: None,
    };
    fill_settings(&mut panel, &super::prefs(&b.cx));
    render(&panel);
    Some(panel)
}

/// Shows `p` in the settings controls and the destination line.
fn fill_settings(panel: &mut Panel, p: &Prefs) {
    let index = PROVIDERS.iter().position(|(k, _)| *k == p.kind).unwrap_or(0);
    panel.provider.selectItemAtIndex(index as isize);
    set_models(panel, model::suggested_models(p.kind).iter().map(|s| s.to_string()));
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
    } else if keychain::get(&model::key_account(p.kind)).is_some() {
        "A key is saved in the Keychain."
    } else {
        "No key saved."
    };
    panel.status.setStringValue(&NSString::from_str(note));
    panel.destination.setStringValue(&NSString::from_str(&p.destination()));
}

fn set_models(panel: &Panel, ids: impl Iterator<Item = String>) {
    panel.model.removeAllItems();
    for id in ids.filter(|id| model::allowed_model(id)) {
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

fn paragraph(before: f64, after: f64, align: NSTextAlignment) -> Retained<NSMutableParagraphStyle> {
    let p = NSMutableParagraphStyle::new();
    p.setParagraphSpacingBefore(before);
    p.setParagraphSpacing(after);
    p.setLineSpacing(2.0);
    p.setAlignment(align);
    p
}

/// Appends `text` with `attrs`, and the link when given.
fn append(
    out: &NSMutableAttributedString,
    text: &str,
    attrs: &NSDictionary<NSString, AnyObject>,
    link: Option<&str>,
) {
    if text.is_empty() {
        return;
    }
    // SAFETY: the dictionary holds attribute values of the types AppKit expects.
    let piece = unsafe {
        NSMutableAttributedString::initWithString_attributes(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(text),
            Some(attrs),
        )
    };
    if let Some(url) = link.and_then(|l| NSURL::URLWithString(&NSString::from_str(l))) {
        // SAFETY: an immutable extern static; a link's value is an NSURL.
        unsafe {
            piece.addAttribute_value_range(
                objc2_app_kit::NSLinkAttributeName,
                &url,
                NSRange::new(0, piece.length()),
            );
        }
    }
    out.appendAttributedString(&piece);
}

fn italic(f: &NSFont) -> Retained<NSFont> {
    let mtm = MainThreadMarker::new().expect("main thread");
    NSFontManager::sharedFontManager(mtm).convertFont_toHaveTrait(f, NSFontTraitMask::ItalicFontMask)
}

/// An answer's Markdown as styled text.
fn append_answer(out: &NSMutableAttributedString, text: &str, ink: &objc2_app_kit::NSColor) {
    let para = paragraph(0.0, 3.0, NSTextAlignment::Natural);
    let body = font(Text::Body, Weight::Regular);
    for (run, style) in model::markdown_runs(text) {
        let f = match style {
            Style::Plain => body.clone(),
            Style::Bold => font(Text::Body, Weight::Semibold),
            Style::Italic => italic(&body),
            Style::Code => Typography.code(Text::Label),
            Style::Heading => font(Text::Title, Weight::Semibold),
        };
        let attrs = attributes(&f, ink, Some(&para));
        append(out, &run, &attrs, None);
    }
}

fn render(panel: &Panel) {
    let out = NSMutableAttributedString::new();
    let ink = color(Tone::Ink);
    let ink2 = color(Tone::Ink2);
    let ink3 = color(Tone::Ink3);
    let blocks = panel.chat.blocks();
    if panel.chat.is_empty() {
        let center = paragraph(36.0, 6.0, NSTextAlignment::Center);
        append(
            &out,
            "Ask about what you\u{2019}ve read\n",
            &attributes(&font(Text::Title, Weight::Semibold), &ink, Some(&center)),
            None,
        );
        let quiet = paragraph(0.0, 0.0, NSTextAlignment::Center);
        append(
            &out,
            "Answers come with links to the pages you read. This page asks about the open tab; \
             Organize tabs sorts this space into folders when you choose Apply.",
            &attributes(&font(Text::Caption, Weight::Regular), &ink3, Some(&quiet)),
            None,
        );
    }
    for (i, b) in blocks.iter().enumerate() {
        let first = i == 0;
        match b {
            Block::Question(q) => {
                let p = paragraph(if first { 0.0 } else { 16.0 }, 2.0, NSTextAlignment::Natural);
                append(&out, &format!("{q}\n"), &attributes(&font(Text::Body, Weight::Semibold), &ink, Some(&p)), None);
            }
            Block::Note(n) => {
                let p = paragraph(0.0, 2.0, NSTextAlignment::Natural);
                append(&out, &format!("{n}\n"), &attributes(&font(Text::Caption, Weight::Regular), &ink3, Some(&p)), None);
            }
            Block::Answer(a) => {
                append_answer(&out, a, &ink2);
                append(&out, "\n", &attributes(&font(Text::Body, Weight::Regular), &ink2, None), None);
            }
            Block::Thinking(partial) if partial.is_empty() => {
                let p = paragraph(4.0, 4.0, NSTextAlignment::Natural);
                append(&out, "Thinking\u{2026}\n", &attributes(&italic(&font(Text::Body, Weight::Regular)), &ink3, Some(&p)), None);
            }
            Block::Thinking(partial) => {
                append_answer(&out, partial, &ink2);
                append(&out, "\n", &attributes(&font(Text::Body, Weight::Regular), &ink2, None), None);
            }
            Block::Sources(list) => {
                let p = paragraph(6.0, 2.0, NSTextAlignment::Natural);
                append(&out, "Sources\n", &attributes(&font(Text::Caption, Weight::Semibold), &ink3, Some(&p)), None);
                let p = paragraph(0.0, 2.0, NSTextAlignment::Natural);
                let attrs = attributes(&font(Text::Caption, Weight::Medium), &ink2, Some(&p));
                for s in list {
                    append(&out, &s.label, &attrs, Some(&s.open_url));
                    append(&out, "\n", &attrs, None);
                }
            }
            Block::Error(e) => {
                let p = paragraph(4.0, 2.0, NSTextAlignment::Natural);
                append(
                    &out,
                    "Couldn\u{2019}t answer\n",
                    &attributes(&font(Text::Caption, Weight::Semibold), &objc2_app_kit::NSColor::systemOrangeColor(), Some(&p)),
                    None,
                );
                append(&out, &format!("{e}\n"), &attributes(&font(Text::Body, Weight::Regular), &ink2, Some(&p)), None);
            }
        }
    }
    // SAFETY: a text view's storage is an NSTextStorage (an NSMutableAttributedString).
    unsafe {
        let storage: Option<Retained<AnyObject>> = msg_send![&*panel.transcript, textStorage];
        if let Some(storage) = storage {
            let () = msg_send![&*storage, setAttributedString: &*out];
        }
    }
    let len = panel.transcript.string().length();
    panel.transcript.scrollRangeToVisible(NSRange::new(len, 0));
    panel
        .transcript
        .setAccessibilityValueDescription(Some(&NSString::from_str(&panel.chat.transcript())));
    let busy = panel.chat.busy();
    let (name, title) = if busy { ("stop.circle.fill", "Stop") } else { ("arrow.up.circle.fill", "Send") };
    if let Some(img) = symbol(name, title, 20.0) {
        panel.send.setImage(Some(&img));
    }
    panel.send.setContentTintColor(Some(&accent()));
    panel.send.setAccessibilityLabel(Some(&NSString::from_str(title)));
    panel.send.setToolTip(Some(&NSString::from_str(title)));
}

// MARK: - Asking

fn error_text(kind: ProviderKind, e: &onyx_ai::Error) -> String {
    model::error_text(kind, e)
}

fn client(p: &mut Panel) -> Arc<Client> {
    // Made on first use: nothing AI-related runs until someone asks.
    p.client
        .get_or_insert_with(|| {
            Arc::new(Client::new(Arc::new(UreqTransport::new()), Arc::new(keychain::Keys)))
        })
        .clone()
}

/// The request config, or opens the settings with a note when no model is chosen.
fn config_or_settings(cx: &crate::context::AppContext) -> Option<ProviderConfig> {
    let cfg = super::prefs(cx).config();
    if cfg.is_none() {
        with(|p| {
            p.settings.setHidden(false);
            p.status.setStringValue(ns_string!("Choose a model first."));
        });
    }
    cfg
}

/// A typed question: with the passages the person read that match it when Answer from what
/// you've read is on, else alone.
fn ask_question(question: String) {
    let Some(cx) = normal().map(|b| b.cx.clone()) else { return };
    let service = super::use_reading(&cx)
        .then(crate::features::command_bar::history_service)
        .flatten();
    let Some(service) = service else {
        return ask(question, None, vec![]);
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
            DispatchQueue::main().exec_async(move || ask(q, None, sources));
        }),
    );
}

/// Sends the question, with the page or the passages when given. Runs on the main thread.
fn ask(question: String, page: Option<Page>, sources: Vec<Source>) {
    let Some(cx) = normal().map(|b| b.cx.clone()) else { return };
    let Some(cfg) = config_or_settings(&cx) else { return };
    let started = with(|p| {
        if p.chat.busy() {
            return None;
        }
        p.chat.about_user = super::about_user(&cx);
        let messages = match page {
            Some(page) => p.chat.ask(&question, Some(page)),
            None => p.chat.ask_with_sources(&question, sources),
        };
        p.input.setStringValue(ns_string!(""));
        set_plan(p, None);
        let cancel = CancelToken::new();
        p.cancel = Some(cancel.clone());
        let client = client(p);
        render(p);
        Some((messages, cancel, client, p.generation))
    });
    let Some(Some((messages, cancel, client, generation))) = started else { return };
    std::thread::spawn(move || {
        let result = client.chat(&cfg, &messages, &[], &cancel, |d| {
            if let Delta::Text(t) = d {
                DispatchQueue::main().exec_async(move || {
                    with(|p| {
                        if p.generation == generation {
                            p.chat.delta(&t);
                            render(p);
                        }
                    });
                });
            }
        });
        let result = result.map(|m| m.content).map_err(|e| error_text(cfg.kind, &e));
        DispatchQueue::main().exec_async(move || {
            with(|p| {
                if p.generation == generation {
                    p.chat.finish(result);
                    p.cancel = None;
                    render(p);
                }
            });
        });
    });
}

fn set_plan(p: &mut Panel, plan: Option<Pending>) {
    p.plan_row.setHidden(plan.is_none());
    p.plan = plan;
}

/// Organize tabs: the space's tab titles and hosts go to the model with what the person typed
/// ("by project", "close duplicates"); its plan is shown and waits for Apply.
fn organize_tabs() {
    let Some(b) = normal() else { return };
    let cx = b.cx.clone();
    let Some(cfg) = config_or_settings(&cx) else { return };
    let tabs = b.controller.borrow().space_tabs();
    if tabs.len() < 2 {
        b.toast("There aren't enough tabs in this space to organize");
        return;
    }
    let lines: Vec<TabLine> = tabs
        .iter()
        .map(|(_, title, url)| TabLine {
            title: title.clone(),
            host: url
                .as_ref()
                .and_then(|u| u.host_str())
                .unwrap_or("")
                .trim_start_matches("www.")
                .to_string(),
        })
        .collect();
    let ids: Vec<Uuid> = tabs.iter().map(|(id, _, _)| *id).collect();
    let started = with(|p| {
        if p.chat.busy() {
            return None;
        }
        let request = p.input.stringValue().to_string().trim().to_string();
        let messages = organize::messages(&lines, &request, &super::about_user(&cx));
        p.chat.begin_plan(&request);
        p.input.setStringValue(ns_string!(""));
        set_plan(p, None);
        let cancel = CancelToken::new();
        p.cancel = Some(cancel.clone());
        let client = client(p);
        render(p);
        Some((messages, cancel, client, p.generation))
    });
    let Some(Some((messages, cancel, client, generation))) = started else { return };
    std::thread::spawn(move || {
        // The reply is JSON: nothing streams into the transcript; the summary shows at the end.
        let result = client.chat(&cfg, &messages, &[], &cancel, |_| {});
        let result = result
            .map_err(|e| error_text(cfg.kind, &e))
            .and_then(|m| organize::parse_plan(&m.content, ids.len()));
        DispatchQueue::main().exec_async(move || {
            with(|p| {
                if p.generation != generation {
                    return;
                }
                p.cancel = None;
                match result {
                    Ok(plan) => {
                        p.chat.finish(Ok(plan.summary(&lines)));
                        let pending = (!plan.is_empty()).then_some(Pending { plan, ids });
                        set_plan(p, pending);
                    }
                    Err(e) => p.chat.finish(Err(e)),
                }
                render(p);
            });
        });
    });
}

/// Apply: makes the plan's folders (one undo step) and closes its tabs.
fn apply_plan() {
    let Some(b) = normal() else { return };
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
    let close: Vec<Uuid> = pending.plan.close.iter().filter_map(id).collect();
    let result = b.controller.borrow_mut().organize(&groups, &close);
    match result {
        Ok((0, 0)) => b.toast("Nothing changed: those tabs are gone"),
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
    let Some(b) = normal() else { return };
    let Ok(url) = url::Url::parse(link) else { return };
    let title = url.host_str().unwrap_or("").to_string();
    let opened = b.controller.borrow_mut().new_tab(url, &title, SidebarSection::Tabs);
    if let Err(e) = opened {
        b.toast(&format!("Couldn't open the source: {e}"));
    }
}

fn stop() {
    with(|p| {
        if let Some(c) = p.cancel.take() {
            c.cancel();
        }
        if p.chat.busy() {
            p.generation += 1;
            p.chat.finish(Err("Stopped.".into()));
            render(p);
        }
    });
}

/// "This page": the shown tab's text, read by the page script (which shares nothing from a
/// page with a password field).
fn ask_page() {
    let Some(b) = normal() else { return };
    let question = with(|p| p.input.stringValue().to_string().trim().to_string()).unwrap_or_default();
    let question = if question.is_empty() { "Summarise this page.".to_string() } else { question };
    let Some(page) = b.shown_page() else {
        b.toast("Open a page to ask about it");
        return;
    };
    let url = b.current.borrow().as_ref().map(|u| u.to_string()).unwrap_or_default();
    let title = {
        let c = b.controller.borrow();
        c.selected()
            .and_then(|id| c.tree().item(id).map(|i| i.display_title().to_string()))
            .unwrap_or_default()
    };
    page.page_text(Box::new(move |text| match text {
        Some(text) => ask(question, Some(Page { title, url, text }), vec![]),
        None => {
            if let Some(b) = normal() {
                b.toast("This page's text can't be shared");
            }
        }
    }));
}

// MARK: - Ollama on this Mac

/// Asks the Ollama server (this provider's address when Ollama is chosen, else the default)
/// for its models. With the untouched defaults and no key, or Ollama chosen with a model it
/// lacks, switches to its first model; with Ollama chosen, fills the model list.
fn detect_ollama() {
    let Some(b) = normal() else { return };
    let prefs = super::prefs(&b.cx);
    let has_key = keychain::get(&model::key_account(prefs.kind)).is_some();
    let mut cfg = ProviderConfig::new(ProviderKind::Ollama, "list");
    if prefs.kind == ProviderKind::Ollama {
        cfg.base_url = Some(prefs.base_url.trim().to_string()).filter(|u| !u.is_empty());
    }
    std::thread::spawn(move || {
        let client = Client::new(Arc::new(UreqTransport::new()), Arc::new(keychain::Keys));
        let Ok(list) = client.list_models(&cfg) else { return };
        let ids: Vec<String> = model::visible_models(list).into_iter().map(|m| m.id).collect();
        DispatchQueue::main().exec_async(move || {
            let Some(b) = normal() else { return };
            let now = super::prefs(&b.cx);
            // The person changed something meanwhile: theirs wins.
            if now != prefs {
                return;
            }
            let switched = model::auto_ollama(&now, has_key, &ids);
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
}

impl PillStyle {
    fn radius(self) -> f64 {
        match self {
            PillStyle::Chip | PillStyle::Accent => 8.0,
            PillStyle::Well => 7.0,
            PillStyle::Composer => 12.0,
            PillStyle::Card => 10.0,
        }
    }

    /// Inner margins, horizontal then vertical.
    fn margins(self) -> (f64, f64) {
        match self {
            PillStyle::Chip | PillStyle::Accent => (10.0, 5.0),
            PillStyle::Well => (8.0, 4.0),
            PillStyle::Composer => (12.0, 8.0),
            PillStyle::Card => (12.0, 12.0),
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
                PillStyle::Card | PillStyle::Composer | PillStyle::Well | PillStyle::Chip => {
                    color(Tone::Glass).setFill();
                }
            }
            path.fill();
            if self.ivars().hovered.get() && matches!(style, PillStyle::Chip | PillStyle::Accent) {
                color(Tone::Hover).setFill();
                path.fill();
            }
            if style != PillStyle::Accent {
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
                if let Some(b) = normal() {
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
    /// The panel's buttons and fields, and the conversation's links.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAiPanelTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSTextDelegate for Target {}

    unsafe impl NSTextViewDelegate for Target {
        /// A source link opens in Onyx, at the passage.
        #[unsafe(method(textView:clickedOnLink:atIndex:))]
        fn clicked_on_link(&self, _view: &NSTextView, link: &AnyObject, _index: usize) -> bool {
            let text = if let Some(u) = link.downcast_ref::<NSURL>() {
                u.absoluteString().map(|s| s.to_string())
            } else {
                link.downcast_ref::<NSString>().map(|s| s.to_string())
            };
            if let Some(t) = text {
                open_source(&t);
            }
            true
        }
    }

    impl Target {
        #[unsafe(method(send:))]
        fn send(&self, _sender: Option<&AnyObject>) {
            if with(|p| p.chat.busy()).unwrap_or(false) {
                return stop();
            }
            let q = with(|p| p.input.stringValue().to_string().trim().to_string()).unwrap_or_default();
            match model::intent(&q) {
                _ if q.is_empty() => {}
                model::Intent::Organize(request) => {
                    with(|p| p.input.setStringValue(&NSString::from_str(&request)));
                    organize_tabs();
                }
                model::Intent::Page => ask_page(),
                model::Intent::Chat => ask(q, None, vec![]),
                model::Intent::Ask => ask_question(q),
            }
        }

        #[unsafe(method(organizeTabs:))]
        fn organize_tabs(&self, _sender: Option<&AnyObject>) {
            organize_tabs();
        }

        #[unsafe(method(applyPlan:))]
        fn apply_plan(&self, _sender: Option<&AnyObject>) {
            apply_plan();
        }

        #[unsafe(method(cancelPlan:))]
        fn cancel_plan(&self, _sender: Option<&AnyObject>) {
            with(|p| set_plan(p, None));
        }

        #[unsafe(method(askPage:))]
        fn ask_page(&self, _sender: Option<&AnyObject>) {
            ask_page();
        }

        #[unsafe(method(clear:))]
        fn clear(&self, _sender: Option<&AnyObject>) {
            stop();
            with(|p| {
                p.generation += 1;
                p.chat.clear();
                set_plan(p, None);
                render(p);
            });
        }

        #[unsafe(method(closePanel:))]
        fn close_panel(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = normal() {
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
            let Some(b) = normal() else { return };
            let kind = with(|p| {
                let kind = read_settings(p).kind;
                let prefs = Prefs {
                    kind,
                    model: model::suggested_models(kind).first().unwrap_or(&"").to_string(),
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
            let Some(b) = normal() else { return };
            with(|p| {
                let prefs = read_settings(p);
                if !model::allowed_model(&prefs.model) {
                    p.status.setStringValue(ns_string!("That model isn't available here."));
                    return;
                }
                super::save_prefs(&b.cx, &prefs);
                p.destination.setStringValue(&NSString::from_str(&prefs.destination()));
            });
        }

        #[unsafe(method(saveKey:))]
        fn save_key(&self, _sender: Option<&AnyObject>) {
            with(|p| {
                let secret = p.key.stringValue().to_string().trim().to_string();
                if secret.is_empty() {
                    return;
                }
                let account = model::key_account(read_settings(p).kind);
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
                let account = model::key_account(read_settings(p).kind);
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
                if prefs.model.is_empty() || !model::allowed_model(&prefs.model) {
                    prefs.model = "list".into();
                }
                p.status.setStringValue(ns_string!("Loading models\u{2026}"));
                prefs.config()
            }).flatten() else { return };
            std::thread::spawn(move || {
                let client = Client::new(Arc::new(UreqTransport::new()), Arc::new(keychain::Keys));
                let result = client.list_models(&cfg).map(model::visible_models);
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
                            Err(e) => error_text(cfg.kind, &e),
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
    let b = normal()?;
    let page = b.cx.content.frame();
    with(|p| (!p.root.isHidden()).then(|| (p.root.frame(), page))).flatten()
}

/// Fills the conversation with a finished question, a Markdown answer citing a source, and a
/// failed one, as a reply would (self-test).
pub(crate) fn test_seed() -> bool {
    with(|p| {
        p.chat.clear();
        let src = Source {
            title: "Enzymes that break PFAS".into(),
            url: "https://example.test/pfas".into(),
            open_url: "https://example.test/pfas#:~:text=enzyme".into(),
            text: "An enzyme breaks the bond.".into(),
        };
        p.chat.ask_with_sources("What breaks PFAS?", vec![src]);
        p.chat.finish(Ok("## Short answer\nAn **enzyme** found in soil bacteria [1].\n- It works at room temperature\n- `defluorinase` is its name".into()));
        p.chat.ask("And in water?", None);
        p.chat.finish(Err("Ollama isn't running. Open the Ollama app, then ask again.".into()));
        render(p);
        p.transcript.string().to_string().contains("Short answer")
    })
    .unwrap_or(false)
}
