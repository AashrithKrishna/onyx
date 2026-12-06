//! The panel: built the first time it opens, laid over the right of the normal window's
//! page area. Replies stream on a worker thread and hop back to the main thread.

use std::cell::RefCell;
use std::sync::Arc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSButton, NSComboBox, NSControl, NSLayoutAttribute,
    NSLayoutConstraintOrientation, NSLineBreakMode, NSPopUpButton, NSScrollView,
    NSSecureTextField, NSStackView, NSTextField, NSTextView, NSUserInterfaceLayoutOrientation,
    NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRange, NSRect, NSSize, NSString};
use onyx_ai::{CancelToken, Client, Delta, Error, UreqTransport};
use onyx_engine::PageView;

use super::keychain;
use super::model::{self, Chat, PROVIDERS, Page, Prefs};
use crate::features::window::{Browser, WindowKind, normal};

const WIDTH: f64 = 340.0;
const INSET: f64 = 12.0;

struct Panel {
    root: Retained<NSVisualEffectView>,
    destination: Retained<NSTextField>,
    settings: Retained<NSStackView>,
    provider: Retained<NSPopUpButton>,
    model: Retained<NSComboBox>,
    base_url: Retained<NSTextField>,
    key: Retained<NSSecureTextField>,
    status: Retained<NSTextField>,
    transcript: Retained<NSTextView>,
    input: Retained<NSTextField>,
    send: Retained<NSButton>,
    _target: Retained<Target>,
    chat: Chat,
    /// Bumped by Stop and Clear, so a cancelled reply's late callbacks are dropped.
    generation: u64,
    cancel: Option<CancelToken>,
    client: Option<Arc<Client>>,
}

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
        let panel = build(&b);
        PANEL.with(|p| *p.borrow_mut() = Some(panel));
        show(&b, true);
        return;
    }
    let hidden = with(|p| p.root.isHidden()).unwrap_or(true);
    show(&b, hidden);
}

fn show(b: &Browser, visible: bool) {
    with(|p| {
        p.root.setHidden(!visible);
        if visible {
            b.window.makeFirstResponder(Some(&p.input));
        }
    });
}

// MARK: - Building

fn label(mtm: MainThreadMarker, text: &str, size: onyx_core::fonts::Text) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&crate::context::Typography.font(size, onyx_core::fonts::Weight::Regular)));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l.setContentCompressionResistancePriority_forOrientation(
        250.0,
        NSLayoutConstraintOrientation::Horizontal,
    );
    l
}

fn button(mtm: MainThreadMarker, title: &str, t: &Target, action: objc2::runtime::Sel) -> Retained<NSButton> {
    let target: &AnyObject = t;
    // SAFETY: `Target` implements every action passed here and lives as long as the panel.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), Some(action), mtm)
    };
    b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    b
}

fn set_action(c: &NSControl, t: &Target, action: objc2::runtime::Sel) {
    // SAFETY: as in `button`.
    unsafe {
        c.setTarget(Some(t as &AnyObject));
        c.setAction(Some(action));
    }
}

fn row(mtm: MainThreadMarker, views: &[&NSView]) -> Retained<NSStackView> {
    let r = NSStackView::new(mtm);
    r.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    r.setSpacing(6.0);
    for v in views {
        r.addArrangedSubview(v);
    }
    r
}

/// Arranges `view` in `stack` at the stack's full inner width.
fn add_full(stack: &NSStackView, view: &NSView) {
    stack.addArrangedSubview(view);
    view.widthAnchor()
        .constraintEqualToAnchor_constant(&stack.widthAnchor(), -2.0 * INSET)
        .setActive(true);
}

fn build(b: &Browser) -> Panel {
    let mtm = b.window.mtm();
    // SAFETY: NSObject's `init`.
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
    let content = &b.cx.content;
    let bounds = content.bounds();

    let root = NSVisualEffectView::new(mtm);
    root.setMaterial(NSVisualEffectMaterial::Sidebar);
    root.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
    root.setState(NSVisualEffectState::Active);
    root.setFrame(NSRect::new(
        NSPoint::new(bounds.size.width - WIDTH, 0.0),
        NSSize::new(WIDTH, bounds.size.height),
    ));
    root.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    root.setAccessibilityLabel(Some(&NSString::from_str("Assistant")));

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(8.0);
    stack.setEdgeInsets(NSEdgeInsets {
        top: INSET,
        left: INSET,
        bottom: INSET,
        right: INSET,
    });
    stack.setFrame(root.bounds());
    stack.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    root.addSubview(&stack);

    // Header.
    let title = label(mtm, "Assistant", onyx_core::fonts::Text::Body);
    title.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Regular)));
    let spacer = NSView::new(mtm);
    spacer.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    let gear = button(mtm, "Settings", &target, sel!(toggleSettings:));
    let close = button(mtm, "Close", &target, sel!(closePanel:));
    add_full(&stack, &row(mtm, &[&title, &spacer, &gear, &close]));
    let destination = label(mtm, "", onyx_core::fonts::Text::Caption);
    destination.setTextColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
    add_full(&stack, &destination);

    // Settings: provider, model, base URL, API key.
    let settings = NSStackView::new(mtm);
    settings.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    settings.setAlignment(NSLayoutAttribute::Leading);
    settings.setSpacing(6.0);
    let provider = NSPopUpButton::new(mtm);
    for (_, name) in PROVIDERS {
        provider.addItemWithTitle(&NSString::from_str(name));
    }
    provider.setAccessibilityLabel(Some(&NSString::from_str("Provider")));
    set_action(&provider, &target, sel!(providerChanged:));
    settings.addArrangedSubview(&row(mtm, &[&label(mtm, "Provider", onyx_core::fonts::Text::Label), &provider]));
    let model = NSComboBox::new(mtm);
    model.setCompletes(true);
    model.setAccessibilityLabel(Some(&NSString::from_str("Model")));
    model.widthAnchor().constraintEqualToConstant(150.0).setActive(true);
    set_action(&model, &target, sel!(settingsChanged:));
    let load = button(mtm, "Load models", &target, sel!(loadModels:));
    settings.addArrangedSubview(&row(mtm, &[&label(mtm, "Model", onyx_core::fonts::Text::Label), &model, &load]));
    let base_url = NSTextField::new(mtm);
    base_url.setPlaceholderString(Some(&NSString::from_str("Default")));
    base_url.setAccessibilityLabel(Some(&NSString::from_str("Base URL")));
    base_url.widthAnchor().constraintEqualToConstant(220.0).setActive(true);
    set_action(&base_url, &target, sel!(settingsChanged:));
    settings.addArrangedSubview(&row(mtm, &[&label(mtm, "Base URL", onyx_core::fonts::Text::Label), &base_url]));
    let key = NSSecureTextField::new(mtm);
    key.setPlaceholderString(Some(&NSString::from_str("Paste an API key")));
    key.setAccessibilityLabel(Some(&NSString::from_str("API key")));
    key.widthAnchor().constraintEqualToConstant(220.0).setActive(true);
    let save_key = button(mtm, "Save key", &target, sel!(saveKey:));
    let remove_key = button(mtm, "Remove key", &target, sel!(removeKey:));
    settings.addArrangedSubview(&row(mtm, &[&label(mtm, "API key", onyx_core::fonts::Text::Label), &key]));
    settings.addArrangedSubview(&row(mtm, &[&save_key, &remove_key]));
    let status = label(mtm, "", onyx_core::fonts::Text::Caption);
    status.setTextColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
    settings.addArrangedSubview(&status);
    settings.setHidden(true);
    add_full(&stack, &settings);

    // Transcript.
    let scroll: Retained<NSScrollView> = NSTextView::scrollableTextView(mtm);
    let transcript = scroll
        .documentView()
        .and_then(|v| v.downcast::<NSTextView>().ok())
        .expect("scrollableTextView holds a text view");
    transcript.setEditable(false);
    transcript.setRichText(false);
    transcript.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Regular)));
    transcript.setDrawsBackground(false);
    scroll.setDrawsBackground(false);
    transcript.setAccessibilityLabel(Some(&NSString::from_str("Conversation")));
    scroll.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
    add_full(&stack, &scroll);

    // Input and actions.
    let input = NSTextField::new(mtm);
    input.setPlaceholderString(Some(&NSString::from_str("Ask anything")));
    input.setAccessibilityLabel(Some(&NSString::from_str("Question")));
    set_action(&input, &target, sel!(send:));
    add_full(&stack, &input);
    let page = button(mtm, "Ask about this page", &target, sel!(askPage:));
    let send = button(mtm, "Send", &target, sel!(send:));
    let clear = button(mtm, "Clear", &target, sel!(clear:));
    add_full(&stack, &row(mtm, &[&page, &send, &clear]));

    content.addSubview(&root);
    let mut panel = Panel {
        root,
        destination,
        settings,
        provider,
        model,
        base_url,
        key,
        status,
        transcript,
        input,
        send,
        _target: target,
        chat: Chat::default(),
        generation: 0,
        cancel: None,
        client: None,
    };
    fill_settings(&mut panel, &super::prefs(&b.cx));
    panel
}

/// Shows `p` in the settings controls and the destination line.
fn fill_settings(panel: &mut Panel, p: &Prefs) {
    let index = PROVIDERS.iter().position(|(k, _)| *k == p.kind).unwrap_or(0);
    panel.provider.selectItemAtIndex(index as isize);
    set_models(panel, model::suggested_models(p.kind).iter().map(|s| s.to_string()));
    panel.model.setStringValue(&NSString::from_str(&p.model));
    panel.base_url.setStringValue(&NSString::from_str(&p.base_url));
    let has_key = keychain::get(&model::key_account(p.kind)).is_some();
    let note = if has_key { "A key is saved in the Keychain" } else { "No key saved" };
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

fn render(panel: &Panel) {
    let text = panel.chat.transcript();
    panel.transcript.setString(&NSString::from_str(&text));
    let len = panel.transcript.string().length();
    panel.transcript.scrollRangeToVisible(NSRange::new(len, 0));
    let busy = panel.chat.busy();
    panel.send.setTitle(&NSString::from_str(if busy { "Stop" } else { "Send" }));
    panel.send.setAccessibilityLabel(Some(&NSString::from_str(if busy { "Stop" } else { "Send" })));
}

// MARK: - Asking

fn error_text(e: &Error) -> String {
    match e {
        Error::MissingApiKey => "Add an API key in the assistant's settings.".into(),
        Error::Cancelled => "Stopped.".into(),
        e => e.to_string(),
    }
}

/// Sends the question, with the page when given. Runs on the main thread.
fn ask(question: String, page: Option<Page>) {
    let Some(cx) = normal().map(|b| b.cx.clone()) else { return };
    let prefs = super::prefs(&cx);
    let Some(cfg) = prefs.config() else {
        with(|p| {
            p.settings.setHidden(false);
            p.status.setStringValue(&NSString::from_str("Choose a model first"));
        });
        return;
    };
    let started = with(|p| {
        if p.chat.busy() {
            return None;
        }
        let messages = p.chat.ask(&question, page);
        p.input.setStringValue(&NSString::from_str(""));
        let cancel = CancelToken::new();
        p.cancel = Some(cancel.clone());
        // Made on first use: nothing AI-related runs until someone asks.
        let client = p
            .client
            .get_or_insert_with(|| {
                Arc::new(Client::new(Arc::new(UreqTransport::new()), Arc::new(keychain::Keys)))
            })
            .clone();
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
        let result = result.map(|m| m.content).map_err(|e| error_text(&e));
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

/// "Ask about this page": the shown tab's text, read by the page script (which shares
/// nothing from a page with a password field).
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
        Some(text) => ask(question, Some(Page { title, url, text })),
        None => {
            if let Some(b) = normal() {
                b.toast("This page's text can't be shared");
            }
        }
    }));
}

// MARK: - Target

define_class!(
    /// The panel's buttons and fields.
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
                ask(q, None);
            }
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
                render(p);
            });
        }

        #[unsafe(method(closePanel:))]
        fn close_panel(&self, _sender: Option<&AnyObject>) {
            with(|p| p.root.setHidden(true));
        }

        #[unsafe(method(toggleSettings:))]
        fn toggle_settings(&self, _sender: Option<&AnyObject>) {
            with(|p| p.settings.setHidden(!p.settings.isHidden()));
        }

        /// A new provider starts on its own default model and base URL.
        #[unsafe(method(providerChanged:))]
        fn provider_changed(&self, _sender: Option<&AnyObject>) {
            let Some(b) = normal() else { return };
            with(|p| {
                let kind = read_settings(p).kind;
                let prefs = Prefs {
                    kind,
                    model: model::suggested_models(kind).first().unwrap_or(&"").to_string(),
                    base_url: String::new(),
                };
                super::save_prefs(&b.cx, &prefs);
                fill_settings(p, &prefs);
            });
        }

        #[unsafe(method(settingsChanged:))]
        fn settings_changed(&self, _sender: Option<&AnyObject>) {
            let Some(b) = normal() else { return };
            with(|p| {
                let prefs = read_settings(p);
                if !model::allowed_model(&prefs.model) {
                    p.status.setStringValue(&NSString::from_str("That model isn't available here"));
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
                    Ok(()) => "Key saved in the Keychain".to_string(),
                    Err(e) => format!("Couldn't save the key: {e}"),
                };
                p.key.setStringValue(&NSString::from_str(""));
                p.status.setStringValue(&NSString::from_str(&note));
            });
        }

        #[unsafe(method(removeKey:))]
        fn remove_key(&self, _sender: Option<&AnyObject>) {
            with(|p| {
                let account = model::key_account(read_settings(p).kind);
                let note = match keychain::delete(&account) {
                    Ok(()) => "Key removed".to_string(),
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
                p.status.setStringValue(&NSString::from_str("Loading models\u{2026}"));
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
                                format!("{n} models")
                            }
                            Err(e) => error_text(&e),
                        };
                        p.status.setStringValue(&NSString::from_str(&note));
                    });
                });
            });
        }
    }
);
