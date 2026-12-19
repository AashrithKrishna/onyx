//! The "External download managers" card on General (right under Downloads):
//! - One-click activation & testing for detected download managers (Prism, FDM, Motrix, Folx,
//!   Downie, aria2c, etc.)
//! - Inline custom manager rows (any `.app`, custom URL scheme, or CLI command)
//! - One-click Allow / Revoke for discovered extension native messaging hosts (e.g. `dev.prism.host`)

use std::cell::RefCell;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSLayoutAttribute, NSPopUpButton, NSStackView,
    NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSEdgeInsets, NSString};
use onyx_core::fonts::{Text, Weight};
use onyx_downloads::external::{CustomManager, ManagerKind};
use onyx_extensions_mac::native;
use serde_json::{Value, json};

use crate::context::{AppContext, Typography, context};
use crate::features::boosts::fn_target::FnTarget;
use crate::features::downloads::external;

const CUSTOM_KEY: &str = "downloads.external.custom_managers";
const PAD: f64 = 16.0;

thread_local! {
    static TARGET: RefCell<Option<Retained<FnTarget>>> = const { RefCell::new(None) };
}

fn target(mtm: MainThreadMarker) -> Retained<FnTarget> {
    TARGET.with(|t| t.borrow_mut().get_or_insert_with(|| FnTarget::new(mtm)).clone())
}

fn push_button(mtm: MainThreadMarker, title: &str) -> Retained<NSButton> {
    // SAFETY: a nil target and action are allowed; the caller binds them next.
    unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) }
}

fn field(mtm: MainThreadMarker, text: &str, hint: &str, width: Option<f64>) -> Retained<NSTextField> {
    let f = NSTextField::textFieldWithString(&NSString::from_str(text), mtm);
    f.setPlaceholderString(Some(&NSString::from_str(hint)));
    f.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    f.setAccessibilityLabel(Some(&NSString::from_str(hint)));
    super::style::style_field(&f);
    if let Some(w) = width {
        f.widthAnchor().constraintEqualToConstant(w).setActive(true);
    }
    if let Some(cell) = f.cell() {
        cell.setSendsActionOnEndEditing(true);
    }
    f
}

fn custom_rows(cx: &AppContext) -> Vec<Value> {
    cx.settings
        .borrow()
        .value_json(CUSTOM_KEY)
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

fn save_custom(cx: &AppContext, rows: Vec<Value>) -> bool {
    super::set(cx, CUSTOM_KEY, Value::Array(rows))
}

pub fn new_custom_row() -> Value {
    json!({
        "id": format!("custom-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
        "name": "",
        "kind": "cli",
        "executable": "",
        "args": ["{url}"],
        "scheme": ""
    })
}

fn field_str(row: &Value, key: &str) -> String {
    row.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn args_text(row: &Value) -> String {
    row.get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

fn kind_of(row: &Value) -> ManagerKind {
    match field_str(row, "kind").as_str() {
        "app" => ManagerKind::App,
        "scheme" => ManagerKind::Scheme,
        "native_host" => ManagerKind::NativeHost,
        _ => ManagerKind::Cli,
    }
}

fn kind_str(kind: ManagerKind) -> &'static str {
    match kind {
        ManagerKind::App => "app",
        ManagerKind::Scheme => "scheme",
        ManagerKind::Cli => "cli",
        ManagerKind::NativeHost => "native_host",
    }
}

fn problem_for(row: &Value) -> &'static str {
    match serde_json::from_value::<CustomManager>(row.clone()) {
        Ok(m) => m.validate().err().unwrap_or(""),
        Err(_) => "Check the manager fields.",
    }
}

fn detected_row(cx: &AppContext, d: &external::DetectedManager, active_id: &str) -> Retained<NSView> {
    let mtm = cx.mtm;
    let is_active = active_id == d.preset.id;

    let left = NSStackView::new(mtm);
    left.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    left.setAlignment(NSLayoutAttribute::Leading);
    left.setSpacing(2.0);
    let title = NSTextField::labelWithString(&NSString::from_str(d.preset.name), mtm);
    title.setFont(Some(&Typography.font(Text::Body, Weight::Semibold)));
    let subtitle = super::window::secondary(
        mtm,
        &format!("{} \u{00B7} {}", d.preset.kind.label(), d.path.display()),
        super::window::HELP,
    );
    left.addArrangedSubview(&title);
    left.addArrangedSubview(&subtitle);

    let spacer = NSView::new(mtm);
    spacer.setContentHuggingPriority_forOrientation(
        1.0,
        objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
    );

    let test_btn = push_button(mtm, "Test");
    test_btn.setAccessibilityLabel(Some(&NSString::from_str(&format!(
        "Test {}",
        d.preset.name
    ))));
    let id_for_test = d.preset.id.to_string();
    target(mtm).bind(&test_btn, move |_| {
        external::test_manager(id_for_test.clone());
    });

    let toggle_title = if is_active {
        "Active (Use Onyx)".to_string()
    } else {
        format!("Use {}", d.preset.name)
    };
    let toggle_btn = push_button(mtm, &toggle_title);
    toggle_btn.setAccessibilityLabel(Some(&NSString::from_str(&toggle_title)));
    let id_for_toggle = d.preset.id.to_string();
    target(mtm).bind(&toggle_btn, move |_| {
        let Some(cx) = context() else { return };
        if is_active {
            super::set(&cx, "downloads.external.manager", Value::String("onyx".into()));
        } else {
            external::activate_manager(&cx, &id_for_toggle);
        }
        super::window::refresh_now();
    });

    let row = NSStackView::new(mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setAlignment(NSLayoutAttribute::CenterY);
    row.setSpacing(8.0);
    row.setEdgeInsets(NSEdgeInsets {
        top: 10.0,
        left: PAD,
        bottom: 10.0,
        right: PAD,
    });
    for v in [&*left as &NSView, &*spacer, &*test_btn, &*toggle_btn] {
        row.addArrangedSubview(v);
    }
    Retained::into_super(row)
}

fn custom_row_view(cx: &AppContext, i: usize, row: &Value) -> Retained<NSView> {
    let mtm = cx.mtm;
    let kind = kind_of(row);
    let id = field_str(row, "id");

    let name_field = field(mtm, &field_str(row, "name"), "Name (e.g. aria2)", Some(130.0));
    target(mtm).bind(&name_field, move |sender| {
        let Some(cx) = context() else { return };
        let Some(f) = sender.downcast_ref::<NSTextField>() else { return };
        let mut list = custom_rows(&cx);
        if let Some(obj) = list.get_mut(i).and_then(Value::as_object_mut) {
            obj.insert("name".into(), Value::String(f.stringValue().to_string().trim().into()));
        }
        if save_custom(&cx, list) {
            super::window::refresh_now();
        }
    });

    let kind_popup = NSPopUpButton::new(mtm);
    kind_popup.setFont(Some(&Typography.font(Text::Body, Weight::Regular)));
    kind_popup.setAccessibilityLabel(Some(&NSString::from_str("Download manager type")));
    let kinds = [
        (ManagerKind::Cli, "Command-line"),
        (ManagerKind::App, "Application"),
        (ManagerKind::Scheme, "URL scheme"),
    ];
    for (_, label) in &kinds {
        kind_popup.addItemWithTitle(&NSString::from_str(label));
    }
    let selected = kinds.iter().position(|(k, _)| *k == kind).unwrap_or(0);
    kind_popup.selectItemAtIndex(selected as isize);
    target(mtm).bind(&kind_popup, move |sender| {
        let Some(cx) = context() else { return };
        let Some(p) = sender.downcast_ref::<NSPopUpButton>() else { return };
        let idx = p.indexOfSelectedItem().max(0) as usize;
        let next_kind = kinds.get(idx).map(|(k, _)| *k).unwrap_or(ManagerKind::Cli);
        let mut list = custom_rows(&cx);
        if let Some(obj) = list.get_mut(i).and_then(Value::as_object_mut) {
            obj.insert("kind".into(), Value::String(kind_str(next_kind).into()));
        }
        if save_custom(&cx, list) {
            super::window::refresh_now();
        }
    });

    let (target_val, target_hint, target_key) = match kind {
        ManagerKind::Scheme => (
            field_str(row, "scheme"),
            "myapp://download?url={url_encoded}",
            "scheme",
        ),
        ManagerKind::App => (
            field_str(row, "executable"),
            "/Applications/MyDownloader.app",
            "executable",
        ),
        ManagerKind::Cli | ManagerKind::NativeHost => (
            field_str(row, "executable"),
            "/opt/homebrew/bin/aria2c",
            "executable",
        ),
    };
    let target_field = field(mtm, &target_val, target_hint, None);
    target(mtm).bind(&target_field, move |sender| {
        let Some(cx) = context() else { return };
        let Some(f) = sender.downcast_ref::<NSTextField>() else { return };
        let mut list = custom_rows(&cx);
        if let Some(obj) = list.get_mut(i).and_then(Value::as_object_mut) {
            obj.insert(
                target_key.into(),
                Value::String(f.stringValue().to_string().trim().into()),
            );
        }
        if save_custom(&cx, list) {
            super::window::refresh_now();
        }
    });

    let test_btn = push_button(mtm, "Test");
    test_btn.setAccessibilityLabel(Some(&NSString::from_str("Test custom download manager")));
    let id_for_test = id.clone();
    target(mtm).bind(&test_btn, move |_| {
        external::test_manager(id_for_test.clone());
    });

    let remove_btn = push_button(mtm, "Remove");
    remove_btn.setAccessibilityLabel(Some(&NSString::from_str("Remove custom download manager")));
    let id_for_remove = id;
    target(mtm).bind(&remove_btn, move |_| {
        let Some(cx) = context() else { return };
        let mut list = custom_rows(&cx);
        if i < list.len() {
            list.remove(i);
            let current = external::config(&cx).manager;
            if current == id_for_remove {
                super::set(&cx, "downloads.external.manager", Value::String("onyx".into()));
            }
            if save_custom(&cx, list) {
                super::window::refresh_now();
            }
        }
    });

    let top = NSStackView::new(mtm);
    top.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    top.setAlignment(NSLayoutAttribute::CenterY);
    top.setSpacing(8.0);
    for v in [
        &*name_field as &NSView,
        &*kind_popup,
        &*target_field,
        &*test_btn,
        &*remove_btn,
    ] {
        top.addArrangedSubview(v);
    }

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(6.0);
    stack.setEdgeInsets(NSEdgeInsets {
        top: 10.0,
        left: PAD,
        bottom: 10.0,
        right: PAD,
    });
    stack.addArrangedSubview(&top);
    top.widthAnchor()
        .constraintEqualToAnchor(&stack.widthAnchor())
        .setActive(true);

    if kind == ManagerKind::Cli {
        let args_field = field(
            mtm,
            &args_text(row),
            "Arguments (e.g. -d {save_dir} -o {filename} {url})",
            None,
        );
        target(mtm).bind(&args_field, move |sender| {
            let Some(cx) = context() else { return };
            let Some(f) = sender.downcast_ref::<NSTextField>() else { return };
            let tokens: Vec<Value> = f
                .stringValue()
                .to_string()
                .split_whitespace()
                .map(|s| Value::String(s.to_string()))
                .collect();
            let mut list = custom_rows(&cx);
            if let Some(obj) = list.get_mut(i).and_then(Value::as_object_mut) {
                obj.insert("args".into(), Value::Array(tokens));
            }
            if save_custom(&cx, list) {
                super::window::refresh_now();
            }
        });
        stack.addArrangedSubview(&args_field);
        args_field
            .widthAnchor()
            .constraintEqualToAnchor(&stack.widthAnchor())
            .setActive(true);
    }

    let prob = problem_for(row);
    if !prob.is_empty() {
        let note = super::window::secondary(mtm, prob, super::window::HELP);
        stack.addArrangedSubview(&note);
    }

    Retained::into_super(stack)
}

fn native_host_row(
    cx: &AppContext,
    host: &native::DiscoveredHost,
    approved: bool,
) -> Retained<NSView> {
    let mtm = cx.mtm;
    let left = NSStackView::new(mtm);
    left.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    left.setAlignment(NSLayoutAttribute::Leading);
    left.setSpacing(2.0);
    let title = NSTextField::labelWithString(&NSString::from_str(&host.name), mtm);
    title.setFont(Some(&Typography.font(Text::Body, Weight::Semibold)));
    let desc = if host.description.is_empty() {
        host.binary.display().to_string()
    } else {
        format!("{} \u{00B7} {}", host.description, host.binary.display())
    };
    let subtitle = super::window::secondary(mtm, &desc, super::window::HELP);
    left.addArrangedSubview(&title);
    left.addArrangedSubview(&subtitle);

    let spacer = NSView::new(mtm);
    spacer.setContentHuggingPriority_forOrientation(
        1.0,
        objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
    );

    let label = if approved { "Allowed (Revoke)" } else { "Allow" };
    let btn = push_button(mtm, label);
    btn.setAccessibilityLabel(Some(&NSString::from_str(&format!(
        "{label} native messaging host {}",
        host.name
    ))));
    let host_name = host.name.clone();
    target(mtm).bind(&btn, move |_| {
        let Some(cx) = context() else { return };
        if approved {
            external::revoke_native_host(&cx, &host_name);
        } else {
            external::approve_native_host(&cx, &host_name);
        }
        super::window::refresh_now();
    });

    let row = NSStackView::new(mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setAlignment(NSLayoutAttribute::CenterY);
    row.setSpacing(8.0);
    row.setEdgeInsets(NSEdgeInsets {
        top: 10.0,
        left: PAD,
        bottom: 10.0,
        right: PAD,
    });
    for v in [&*left as &NSView, &*spacer, &*btn] {
        row.addArrangedSubview(v);
    }
    Retained::into_super(row)
}

pub(super) fn card(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    target(mtm).reset();

    let cfg = external::config(cx);
    let detected = external::detect_installed();
    let custom = custom_rows(cx);

    let mut views: Vec<Retained<NSView>> = Vec::new();

    if detected.is_empty() {
        let note = super::window::secondary(
            mtm,
            "No supported download managers were found in Applications or PATH. Add a custom manager below.",
            super::window::HELP,
        );
        views.push(super::window::wide_row(mtm, &note, 10.0, 10.0));
    } else {
        for d in &detected {
            views.push(detected_row(cx, d, &cfg.manager));
        }
    }

    for (i, r) in custom.iter().enumerate() {
        views.push(custom_row_view(cx, i, r));
    }

    let add = push_button(mtm, "Add custom manager");
    add.setAccessibilityLabel(Some(&NSString::from_str("Add custom download manager")));
    target(mtm).bind(&add, |_| {
        let Some(cx) = context() else { return };
        let mut list = custom_rows(&cx);
        list.push(new_custom_row());
        if save_custom(&cx, list) {
            super::window::refresh_now();
        }
    });
    let end = NSStackView::new(mtm);
    end.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    end.addArrangedSubview(&add);
    views.push(super::window::wide_row(mtm, &end, 10.0, 10.0));

    // Discovered non-built-in native messaging hosts (e.g. dev.prism.host) for extension support.
    let home = std::env::home_dir().unwrap_or_default();
    let approved = native::approved_hosts();
    let discovered_hosts: Vec<_> = native::discover_hosts(&native::manifest_dirs(&home))
        .into_iter()
        .filter(|h| !h.built_in)
        .collect();
    if !discovered_hosts.is_empty() {
        let hosts_hdr = super::window::secondary(
            mtm,
            "Extension native messaging hosts detected on this Mac:",
            super::window::HELP,
        );
        views.push(super::window::wide_row(mtm, &hosts_hdr, 10.0, 4.0));
        for h in &discovered_hosts {
            let is_ok = approved.iter().any(|a| a.name == h.name);
            views.push(native_host_row(cx, h, is_ok));
        }
    }

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(6.0);
    stack.addArrangedSubview(&super::window::section_header(
        mtm,
        "External download managers",
    ));
    let help = super::window::secondary(
        mtm,
        "Switch with one click, add any app, URL scheme or CLI tool, or allow native hosts for browser extensions. Hold Option while clicking a link to flip once.",
        super::window::HELP,
    );
    stack.addArrangedSubview(&help);
    help.widthAnchor()
        .constraintEqualToAnchor(&stack.widthAnchor())
        .setActive(true);
    let c = super::window::card(mtm, &views);
    stack.addArrangedSubview(&c);
    stack.setCustomSpacing_afterView(8.0, &help);
    c.widthAnchor()
        .constraintEqualToAnchor(&stack.widthAnchor())
        .setActive(true);
    Retained::into_super(stack)
}
