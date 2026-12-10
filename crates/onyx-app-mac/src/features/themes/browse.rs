//! The themes store: a window with a grid of theme cards (preview, name, author, tags), search
//! and a tag filter, and a detail page with Install, Apply to this space and Remove.
//!
//! The catalogue (`index.json`, `<id>.onyxtheme`, `<id>.png`) comes from the Onyx site. It is
//! fetched off the main thread with a timeout, kept in memory and in `<data>/themes-store/` so
//! the store still opens offline, and every theme file is checked against the SHA-256 in the
//! index and parsed by the same reader as imported files before it is installed. A theme is
//! data (colours, numbers, an optional image): nothing in it is ever run.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2::{AllocAnyThread, MainThreadOnly};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSBackingStoreType, NSBezelStyle, NSButton, NSColor, NSImage,
    NSImageScaling, NSImageView, NSPopUpButton, NSScrollView, NSSearchField, NSTextField, NSView,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Text, Weight};
use onyx_core::theme::SpaceTheme;
use onyx_core::theme::catalogue::{Entry, Index, MAX_INDEX, MAX_PREVIEW};
use onyx_core::theme::package::{self, MAX_TOTAL, Package};
use serde::{Deserialize, Serialize};

use super::{dev, editor, store};
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::look::rounded_box;

/// Where the catalogue is served from (the same host as the appcast).
const BASE: &str = "https://aashrithkrishna.github.io/onyx/themes/";
const DIR: &str = "themes-store";
const INSTALLED: &str = "installed.json";
const TIMEOUT: Duration = Duration::from_secs(10);

const WIDTH: f64 = 880.0;
const HEIGHT: f64 = 640.0;
const HEADER: f64 = 56.0;
const MARGIN: f64 = 28.0;
const GAP: f64 = 16.0;
const CARD: (f64, f64) = (264.0, 250.0);
const COLUMNS: usize = 3;
const PREVIEW_ASPECT: f64 = 340.0 / 520.0;

static BASE_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);

/// Points the store at another catalogue (the self-test's fake one); `None` is the real one.
pub(crate) fn set_base(url: Option<String>) {
    *BASE_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = url;
}

fn base() -> String {
    BASE_OVERRIDE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| BASE.to_owned())
}

// MARK: - Installed themes

/// Which catalogue themes are installed: id to the saved preset's name and the version.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Installed {
    themes: HashMap<String, (String, String)>,
}

impl Installed {
    fn load(data_dir: &Path) -> Installed {
        std::fs::read(data_dir.join(DIR).join(INSTALLED))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::create_dir_all(data_dir.join(DIR))?;
        onyx_store::atomic::write(&data_dir.join(DIR).join(INSTALLED), &bytes)
    }
}

/// The saved preset an installed catalogue theme became, when it is still there.
fn installed_theme(data_dir: &Path, id: &str) -> Option<SpaceTheme> {
    let (name, _) = Installed::load(data_dir).themes.get(id)?.clone();
    store::Saved::load(data_dir)
        .presets
        .into_iter()
        .find(|p| p.name == name)
        .map(|p| p.theme)
}

/// Adds `theme` to the saved themes as `name` (replacing one with that name) and records it.
/// Refuses, with a sentence, when the saved themes are full.
fn install(data_dir: &Path, entry: &Entry, theme: SpaceTheme) -> Result<(), String> {
    let mut saved = store::Saved::load(data_dir);
    let at = saved.presets.iter().position(|p| p.name == entry.name);
    if at.is_none() && saved.presets.len() >= store::MAX_PRESETS {
        return Err("Your saved themes are full. Remove one in the theme editor first.".into());
    }
    let named = store::Named { name: entry.name.clone(), theme };
    match at {
        Some(i) => saved.presets[i] = named,
        None => saved.presets.push(named),
    }
    saved.save(data_dir).map_err(|_| "Onyx couldn't save the theme.".to_string())?;
    let mut rec = Installed::load(data_dir);
    rec.themes.insert(entry.id.clone(), (entry.name.clone(), entry.version.clone()));
    rec.save(data_dir).map_err(|_| "Onyx couldn't save the theme.".to_string())
}

fn uninstall(data_dir: &Path, id: &str) -> Result<(), String> {
    let mut rec = Installed::load(data_dir);
    let Some((name, _)) = rec.themes.remove(id) else {
        return Ok(());
    };
    let mut saved = store::Saved::load(data_dir);
    saved.presets.retain(|p| p.name != name);
    saved.save(data_dir).map_err(|_| "Onyx couldn't remove the theme.".to_string())?;
    rec.save(data_dir).map_err(|_| "Onyx couldn't remove the theme.".to_string())
}

// MARK: - Fetching (off the main thread)

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).build().into()
}

/// `name` from the catalogue, at most `cap` bytes. Errors are sentences for the person.
fn fetch(base: &str, name: &str, cap: usize) -> Result<Vec<u8>, String> {
    let mut resp = agent().get(&format!("{base}{name}")).call().map_err(|e| match e {
        ureq::Error::StatusCode(_) => "The theme store isn't available right now.".to_owned(),
        _ => "Can't reach the theme store. Check your connection.".to_owned(),
    })?;
    resp.body_mut()
        .with_config()
        .limit(cap as u64)
        .read_to_vec()
        .map_err(|_| "Can't reach the theme store. Check your connection.".to_owned())
}

fn cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR)
}

/// The cache file for a preview: named by the theme's hash too, so a changed theme refetches.
fn preview_key(e: &Entry) -> String {
    format!("{}-{}", &e.sha256[..8], e.preview)
}

fn is_png(b: &[u8]) -> bool {
    b.starts_with(b"\x89PNG\r\n\x1a\n") && b.len() <= MAX_PREVIEW
}

// MARK: - State

/// What outlives the window: the catalogue and the pictures, so reopening is instant.
#[derive(Default)]
struct Memory {
    index: Option<Index>,
    previews: HashMap<String, Retained<NSImage>>,
}

struct Ui {
    window: Retained<NSWindow>,
    target: Retained<FnTarget>,
    search: Retained<NSSearchField>,
    tags: Retained<NSPopUpButton>,
    back: Retained<NSButton>,
    status: Retained<NSTextField>,
    body: Retained<NSView>,
    /// The picture views of the cards on screen, to fill in as pictures arrive.
    pictures: HashMap<String, Retained<NSImageView>>,
    query: String,
    tag: Option<String>,
    detail: Option<String>,
    busy: bool,
    /// A line under the buttons on the detail page: (text, is an error).
    message: Option<(String, bool)>,
    /// The index on screen came from the saved copy, not the network.
    offline: bool,
    /// The index request in flight (a newer one makes older answers stale).
    generation: u64,
}

thread_local! {
    static MEMORY: RefCell<Memory> = RefCell::default();
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.borrow_mut().as_mut().map(f))
}

fn index() -> Option<Index> {
    MEMORY.with(|m| m.borrow().index.clone())
}

// MARK: - Views

fn label(cx: &AppContext, text: &str, t: Text, w: Weight, secondary: bool) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), cx.mtm);
    l.setFont(Some(&cx.typography.font(t, w)));
    if secondary {
        l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    l
}

fn place(v: &NSView, x: f64, y: f64, w: f64, h: f64) {
    v.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
}

fn title_case(tag: &str) -> String {
    let mut c = tag.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn tag_line(e: &Entry) -> String {
    e.tags.iter().map(|t| title_case(t)).collect::<Vec<_>>().join(" · ")
}

fn new_button(mtm: objc2::MainThreadMarker, title: &str) -> Retained<NSButton> {
    // SAFETY: no target or action is set; `FnTarget::bind` sets both afterwards.
    unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) }
}

fn button(cx: &AppContext, target: &FnTarget, title: &str, help: &str, f: impl Fn() + 'static) -> Retained<NSButton> {
    let b = new_button(cx.mtm, title);
    b.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
    b.setAccessibilityLabel(Some(&NSString::from_str(help)));
    target.bind(&b, move |_| f());
    b
}

/// The preview picture, rounded, from memory when it is there.
fn picture(cx: &AppContext, e: &Entry, frame: NSRect, radius: f64) -> Retained<NSImageView> {
    let v = NSImageView::new(cx.mtm);
    v.setFrame(frame);
    v.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    v.setWantsLayer(true);
    if let Some(layer) = v.layer() {
        layer.setCornerRadius(radius);
        layer.setMasksToBounds(true);
        layer.setBackgroundColor(Some(&NSColor::quaternaryLabelColor().CGColor()));
    }
    v.setAccessibilityLabel(Some(&NSString::from_str(&format!("Preview of {}", e.name))));
    let img = MEMORY.with(|m| m.borrow().previews.get(&preview_key(e)).cloned());
    v.setImage(img.as_deref());
    v
}

fn badge(cx: &AppContext, text: &str, x: f64, y: f64) -> Retained<NSView> {
    let l = label(cx, text, Text::Micro, Weight::Semibold, false);
    l.setTextColor(Some(&NSColor::whiteColor()));
    l.sizeToFit();
    let w = l.frame().size.width + 14.0;
    let pill = rounded_box(cx.mtm, &NSColor::controlAccentColor(), 9.0, NSSize::ZERO);
    place(&pill, x - w, y, w, 18.0);
    place(&l, 7.0, 3.0, w - 14.0, 12.0);
    if let Some(inner) = pill.contentView() {
        inner.addSubview(&l);
    }
    pill.setAccessibilityElement(false);
    Retained::into_super(pill)
}

fn card(cx: &AppContext, target: &FnTarget, e: &Entry, installed: bool, x: f64, y: f64) -> (Retained<NSView>, Retained<NSImageView>) {
    let box_ = rounded_box(cx.mtm, &NSColor::controlBackgroundColor(), 12.0, NSSize::ZERO);
    box_.setBorderWidth(1.0);
    box_.setBorderColor(&NSColor::separatorColor());
    place(&box_, x, y, CARD.0, CARD.1);
    let root: Retained<NSView> = box_.contentView().unwrap_or_else(|| Retained::into_super(box_.clone()));
    let pw = CARD.0 - 16.0;
    let ph = (pw * PREVIEW_ASPECT).round();
    let pic = picture(cx, e, NSRect::new(NSPoint::new(8.0, CARD.1 - 8.0 - ph), NSSize::new(pw, ph)), 8.0);
    root.addSubview(&pic);
    if installed {
        root.addSubview(&badge(cx, "Installed", CARD.0 - 16.0, CARD.1 - 8.0 - 26.0));
    }
    let name = label(cx, &e.name, Text::Body, Weight::Semibold, false);
    let author = label(cx, &format!("by {}", e.author), Text::Caption, Weight::Regular, true);
    let tags = label(cx, &tag_line(e), Text::Caption, Weight::Regular, true);
    for l in [&name, &author, &tags] {
        l.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
        root.addSubview(l);
    }
    place(&name, 12.0, 56.0, CARD.0 - 24.0, 18.0);
    place(&author, 12.0, 38.0, CARD.0 - 24.0, 15.0);
    place(&tags, 12.0, 14.0, CARD.0 - 24.0, 15.0);
    // One transparent button over the card: the click and the VoiceOver element.
    let id = e.id.clone();
    let click = new_button(cx.mtm, "");
    click.setBordered(false);
    click.setTransparent(true);
    place(&click, 0.0, 0.0, CARD.0, CARD.1);
    target.bind(&click, move |_| open_detail(&id));
    click.setAccessibilityLabel(Some(&NSString::from_str(&format!(
        "{}, by {}. {}{}. Show details",
        e.name,
        e.author,
        if installed { "Installed. " } else { "" },
        tag_line(e)
    ))));
    root.addSubview(&click);
    (Retained::into_super(box_), pic)
}

fn matching(idx: &Index, query: &str, tag: Option<&str>) -> Vec<Entry> {
    idx.themes.iter().filter(|e| e.matches(query, tag)).cloned().collect()
}

/// Rebuilds the body: the grid, or the detail page.
fn render() {
    let Some(cx) = crate::context::context() else { return };
    let idx = index();
    let installed = Installed::load(&cx.data_dir);
    let Some((detail, query, tag, offline, busy, message)) = ui(|u| {
        (u.detail.clone(), u.query.clone(), u.tag.clone(), u.offline, u.busy, u.message.clone())
    }) else {
        return;
    };
    let entry = detail.as_deref().and_then(|d| idx.as_ref().and_then(|i| i.get(d)).cloned());
    ui(|u| {
        for v in u.body.subviews().iter() {
            v.removeFromSuperview();
        }
        u.pictures.clear();
        u.target.reset();
        // The header's controls are served by the same target; bind them again below.
    });
    // The header's own bindings were just cleared with the rest: put them back.
    bind_header();
    let in_detail = entry.is_some();
    ui(|u| {
        u.back.setHidden(!in_detail);
        u.search.setHidden(in_detail);
        u.tags.setHidden(in_detail || idx.as_ref().is_none_or(|i| i.tags().is_empty()));
    });
    if let Some(e) = entry {
        let theme_here = installed_theme(&cx.data_dir, &e.id).is_some();
        render_detail(&cx, &e, theme_here, busy, message.as_ref());
        return;
    }
    let Some(idx) = idx else {
        ui(|u| {
            let msg = label(&cx, "No themes to show yet.", Text::Body, Weight::Regular, true);
            msg.sizeToFit();
            let s = msg.frame().size;
            place(&msg, (WIDTH - s.width) / 2.0, (HEIGHT - HEADER) / 2.0, s.width, s.height);
            u.body.addSubview(&msg);
        });
        return;
    };
    let shown = matching(&idx, &query, tag.as_deref());
    let _ = offline;
    if shown.is_empty() {
        ui(|u| {
            let text = if idx.themes.is_empty() { "The store has no themes yet." } else { "No themes match." };
            let msg = label(&cx, text, Text::Body, Weight::Regular, true);
            msg.sizeToFit();
            let s = msg.frame().size;
            place(&msg, (WIDTH - s.width) / 2.0, (HEIGHT - HEADER) / 2.0, s.width, s.height);
            u.body.addSubview(&msg);
        });
        return;
    }
    let rows = shown.len().div_ceil(COLUMNS);
    let doc_h = (MARGIN + rows as f64 * (CARD.1 + GAP)).max(HEIGHT - HEADER);
    let doc = NSView::new(cx.mtm);
    place(&doc, 0.0, 0.0, WIDTH, doc_h);
    let mut pics = HashMap::new();
    ui(|u| {
        for (i, e) in shown.iter().enumerate() {
            let (col, row) = (i % COLUMNS, i / COLUMNS);
            let x = MARGIN + col as f64 * (CARD.0 + GAP);
            let y = doc_h - MARGIN + GAP - (row + 1) as f64 * (CARD.1 + GAP);
            let (v, pic) = card(&cx, &u.target, e, installed.themes.contains_key(&e.id), x, y);
            doc.addSubview(&v);
            pics.insert(preview_key(e), pic);
        }
        let scroll = NSScrollView::new(cx.mtm);
        place(&scroll, 0.0, 0.0, WIDTH, HEIGHT - HEADER);
        scroll.setHasVerticalScroller(true);
        scroll.setDrawsBackground(false);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&doc));
        scroll.setAccessibilityLabel(Some(&NSString::from_str("Themes")));
        u.body.addSubview(&scroll);
        u.pictures = pics;
        doc.scrollPoint(NSPoint::new(0.0, doc_h));
    });
}

fn render_detail(cx: &AppContext, e: &Entry, installed: bool, busy: bool, message: Option<&(String, bool)>) {
    let target = ui(|u| u.target.clone()).expect("store window");
    let body_h = HEIGHT - HEADER;
    let pw = 520.0;
    let ph = 340.0;
    let top = body_h - MARGIN;
    let pic = picture(cx, e, NSRect::new(NSPoint::new(MARGIN, top - ph), NSSize::new(pw, ph)), 12.0);
    let col = MARGIN + pw + 28.0;
    let cw = WIDTH - col - MARGIN;
    let name = label(cx, &e.name, Text::Heading, Weight::Semibold, false);
    let author = label(cx, &format!("by {}", e.author), Text::Body, Weight::Regular, true);
    let desc = NSTextField::wrappingLabelWithString(&NSString::from_str(&e.description), cx.mtm);
    desc.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
    let tags = label(cx, &tag_line(e), Text::Label, Weight::Regular, true);
    let version = label(cx, &format!("Version {}", e.version), Text::Caption, Weight::Regular, true);
    let mut y = top;
    for (v, h) in [(&name as &NSView, 26.0), (&author, 18.0)] {
        y -= h;
        place(v, col, y, cw, h);
    }
    y -= 12.0;
    let dh = 56.0;
    y -= dh;
    place(&desc, col, y, cw, dh);
    y -= 22.0;
    place(&tags, col, y, cw, 18.0);
    y -= 18.0;
    place(&version, col, y, cw, 16.0);
    y -= 14.0;

    let ok_label = e.name.clone();
    let mut buttons: Vec<Retained<NSButton>> = Vec::new();
    let id = e.id.clone();
    if installed {
        let apply = button(cx, &target, "Apply to this space", &format!("Apply {ok_label} to this space"), {
            let id = id.clone();
            move || apply_to_space(&id)
        });
        apply.setKeyEquivalent(&NSString::from_str("\r"));
        let remove = button(cx, &target, "Remove", &format!("Remove {ok_label}"), {
            let id = id.clone();
            move || remove_theme(&id)
        });
        buttons.extend([apply, remove]);
    } else {
        let install_b = button(cx, &target, if busy { "Installing…" } else { "Install" }, &format!("Install {ok_label}"), {
            let id = id.clone();
            move || install_theme(&id)
        });
        install_b.setKeyEquivalent(&NSString::from_str("\r"));
        install_b.setEnabled(!busy);
        buttons.push(install_b);
    }
    let mut x = col;
    y -= 32.0;
    for b in &buttons {
        b.setBezelStyle(NSBezelStyle::Push);
        b.sizeToFit();
        let w = b.frame().size.width.max(84.0);
        place(b, x, y, w, 28.0);
        x += w + 8.0;
    }
    if let Some((text, bad)) = message {
        let m = NSTextField::wrappingLabelWithString(&NSString::from_str(text), cx.mtm);
        m.setFont(Some(&cx.typography.font(Text::Label, Weight::Regular)));
        let c = if *bad { NSColor::systemRedColor() } else { NSColor::secondaryLabelColor() };
        m.setTextColor(Some(&c));
        // SAFETY: an immutable extern static.
        m.setAccessibilityRole(Some(unsafe { objc2_app_kit::NSAccessibilityStaticTextRole }));
        place(&m, col, y - 62.0, cw, 54.0);
        ui(|u| u.body.addSubview(&m));
    }
    ui(|u| {
        u.body.addSubview(&pic);
        for v in [&name as &NSView, &author, &desc, &tags, &version] {
            u.body.addSubview(v);
        }
        for b in &buttons {
            u.body.addSubview(b);
        }
        u.pictures.insert(preview_key(e), pic);
    });
}

// MARK: - Actions

fn open_detail(id: &str) {
    ui(|u| {
        u.detail = Some(id.to_owned());
        u.message = None;
        u.busy = false;
    });
    render();
}

fn back() {
    ui(|u| {
        u.detail = None;
        u.message = None;
    });
    render();
}

fn set_message(text: &str, bad: bool) {
    ui(|u| {
        u.message = Some((text.to_owned(), bad));
        u.busy = false;
    });
    render();
}

fn entry_of(id: &str) -> Option<Entry> {
    index().and_then(|i| i.get(id).cloned())
}

/// Downloads, checks and reads the theme off the main thread, then keeps it.
fn install_theme(id: &str) {
    let (Some(cx), Some(entry)) = (crate::context::context(), entry_of(id)) else { return };
    if !entry.runs_on(env!("CARGO_PKG_VERSION")) {
        return set_message(&format!("This theme needs Onyx {} or newer.", entry.min_onyx_version), true);
    }
    ui(|u| {
        u.busy = true;
        u.message = None;
    });
    render();
    let base = base();
    let e = entry.clone();
    std::thread::spawn(move || {
        let got: Result<Package, String> = fetch(&base, &e.file(), MAX_TOTAL as usize).and_then(|bytes| {
            e.verify(&bytes)?;
            package::read_zip(&bytes).map_err(|p| {
                eprintln!("onyx: store theme {} refused: {p:?}", e.id);
                "This theme file isn't valid, so it wasn't installed.".to_owned()
            })
        });
        DispatchQueue::main().exec_async(move || finish_install(entry, got));
    });
    let _ = cx;
}

fn finish_install(entry: Entry, got: Result<Package, String>) {
    let Some(cx) = crate::context::context() else { return };
    let done = got.and_then(|pkg| dev::adopt(&cx.data_dir, pkg)).and_then(|t| install(&cx.data_dir, &entry, t));
    match done {
        Ok(()) => set_message("Installed. It's in your saved themes in the theme editor.", false),
        Err(m) => set_message(&m, true),
    }
}

fn apply_to_space(id: &str) {
    let Some(cx) = crate::context::context() else { return };
    let Some(theme) = installed_theme(&cx.data_dir, id) else {
        return set_message("This theme isn't installed any more. Install it again.", true);
    };
    let space = cx.controller.borrow().current_space();
    let name = cx.controller.borrow().tree().space(space).map(|s| s.name.clone()).unwrap_or_default();
    editor::write(space, Some(theme));
    set_message(&format!("Applied to {name}."), false);
}

fn remove_theme(id: &str) {
    let Some(cx) = crate::context::context() else { return };
    match uninstall(&cx.data_dir, id) {
        Ok(()) => set_message("Removed from your saved themes.", false),
        Err(m) => set_message(&m, true),
    }
}

// MARK: - Loading the catalogue

fn status(text: &str) {
    ui(|u| u.status.setStringValue(&NSString::from_str(text)));
}

fn reload() {
    let Some(cx) = crate::context::context() else { return };
    let generation = ui(|u| {
        u.generation += 1;
        u.generation
    })
    .unwrap_or(0);
    status("Loading themes…");
    let (base, dir) = (base(), cache_dir(&cx.data_dir));
    std::thread::spawn(move || {
        let got = fetch(&base, "index.json", MAX_INDEX);
        let cached = if got.is_err() { std::fs::read(dir.join("index.json")).ok() } else { None };
        DispatchQueue::main().exec_async(move || on_index(generation, got, cached));
    });
}

fn on_index(generation: u64, got: Result<Vec<u8>, String>, cached: Option<Vec<u8>>) {
    let Some(cx) = crate::context::context() else { return };
    if ui(|u| u.generation != generation).unwrap_or(true) {
        return;
    }
    let parsed = got.and_then(|b| Index::parse(&b).map(|i| (b, i)));
    let (idx, offline_note) = match parsed {
        Ok((bytes, idx)) => {
            let _ = std::fs::create_dir_all(cache_dir(&cx.data_dir));
            let _ = onyx_store::atomic::write(&cache_dir(&cx.data_dir).join("index.json"), &bytes);
            (Some(idx), None)
        }
        Err(why) => {
            let saved = cached.and_then(|b| Index::parse(&b).ok()).or_else(index);
            let note = if saved.is_some() { format!("{why} Showing saved themes.") } else { why };
            (saved, Some(note))
        }
    };
    MEMORY.with(|m| m.borrow_mut().index = idx.clone());
    let offline = offline_note.is_some();
    status(offline_note.as_deref().unwrap_or(""));
    ui(|u| u.offline = offline);
    refresh_tags();
    render();
    if let Some(idx) = idx {
        load_previews(&cx, &idx);
    }
}

/// Fills the tag popup from the catalogue, keeping the chosen tag when it is still there.
fn refresh_tags() {
    let tags = index().map(|i| i.tags()).unwrap_or_default();
    ui(|u| {
        u.tags.removeAllItems();
        u.tags.addItemWithTitle(&NSString::from_str("All themes"));
        for t in &tags {
            u.tags.addItemWithTitle(&NSString::from_str(&title_case(t)));
        }
        let at = u.tag.as_ref().and_then(|c| tags.iter().position(|t| t == c));
        if at.is_none() {
            u.tag = None;
        }
        u.tags.selectItemAtIndex(at.map_or(0, |i| i as isize + 1));
    });
}

/// Reads each missing picture from the cache, or fetches it, off the main thread.
fn load_previews(cx: &AppContext, idx: &Index) {
    let todo: Vec<Entry> = MEMORY.with(|m| {
        let m = m.borrow();
        idx.themes.iter().filter(|e| !m.previews.contains_key(&preview_key(e))).cloned().collect()
    });
    if todo.is_empty() {
        return;
    }
    let (base, dir) = (base(), cache_dir(&cx.data_dir));
    std::thread::spawn(move || {
        for e in todo {
            let key = preview_key(&e);
            let file = dir.join(&key);
            let bytes = std::fs::read(&file).ok().filter(|b| is_png(b)).or_else(|| {
                let b = fetch(&base, &e.preview, MAX_PREVIEW).ok().filter(|b| is_png(b))?;
                let _ = std::fs::create_dir_all(&dir);
                let _ = onyx_store::atomic::write(&file, &b);
                Some(b)
            });
            if let Some(b) = bytes {
                DispatchQueue::main().exec_async(move || got_preview(&key, &b));
            }
        }
    });
}

fn got_preview(key: &str, bytes: &[u8]) {
    let Some(cx) = crate::context::context() else { return };
    let Some(img) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes)) else { return };
    let _ = &cx;
    MEMORY.with(|m| m.borrow_mut().previews.insert(key.to_owned(), img.clone()));
    ui(|u| {
        if let Some(v) = u.pictures.get(key) {
            v.setImage(Some(&img));
        }
    });
}

// MARK: - The window

fn bind_header() {
    ui(|u| {
        let t = u.target.clone();
        t.bind(&u.search, |c| {
            let q = c
                .downcast_ref::<NSSearchField>()
                .map(|s| s.stringValue().to_string())
                .unwrap_or_default();
            ui(|u| u.query = q);
            render();
        });
        t.bind(&u.tags, |c| {
            let tag = c.downcast_ref::<NSPopUpButton>().and_then(|p| {
                let i = p.indexOfSelectedItem();
                (i > 0).then(|| index().and_then(|x| x.tags().get(i as usize - 1).cloned())).flatten()
            });
            ui(|u| u.tag = tag);
            render();
        });
        t.bind(&u.back, |_| back());
    });
}

/// Opens the store (or brings it forward) and refreshes the catalogue.
pub(crate) fn open(cx: &AppContext) {
    if let Some(w) = ui(|u| u.window.clone()) {
        ui(|u| {
            u.detail = None;
            u.message = None;
        });
        render();
        w.makeKeyAndOrderFront(None);
        reload();
        return;
    }
    let mtm = cx.mtm;
    // SAFETY: the standard window initialiser on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, HEIGHT)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the window is owned by the thread-local until it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    crate::features::window::skip_snapshot(&window);
    window.setTitle(&NSString::from_str("Themes"));
    window.setAccessibilityLabel(Some(&NSString::from_str("Browse themes")));
    let root = NSView::new(mtm);
    place(&root, 0.0, 0.0, WIDTH, HEIGHT);
    window.setContentView(Some(&root));
    // Paint the window's own colour, so the pictures of the window (and its text) agree.
    let ground = rounded_box(mtm, &NSColor::windowBackgroundColor(), 0.0, NSSize::ZERO);
    place(&ground, 0.0, 0.0, WIDTH, HEIGHT);
    root.addSubview(&ground);

    let target = FnTarget::new(mtm);
    let search = NSSearchField::new(mtm);
    search.setPlaceholderString(Some(&NSString::from_str("Search themes")));
    search.setSendsSearchStringImmediately(true);
    search.setAccessibilityLabel(Some(&NSString::from_str("Search themes")));
    search.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
    place(&search, MARGIN, HEIGHT - HEADER + 14.0, 260.0, 28.0);
    let tags = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    tags.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
    tags.setAccessibilityLabel(Some(&NSString::from_str("Filter by tag")));
    place(&tags, MARGIN + 272.0, HEIGHT - HEADER + 13.0, 150.0, 30.0);
    let back = new_button(mtm, "All themes");
    back.setBezelStyle(NSBezelStyle::Push);
    back.setImage(objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("chevron.left"),
        None,
    ).as_deref());
    back.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeading);
    back.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
    back.setAccessibilityLabel(Some(&NSString::from_str("Back to all themes")));
    back.setHidden(true);
    place(&back, MARGIN - 4.0, HEIGHT - HEADER + 13.0, 120.0, 30.0);
    let status_l = label(cx, "", Text::Caption, Weight::Regular, true);
    status_l.setAlignment(objc2_app_kit::NSTextAlignment::Right);
    status_l.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    place(&status_l, MARGIN + 440.0, HEIGHT - HEADER + 20.0, WIDTH - 2.0 * MARGIN - 440.0, 16.0);
    let body = NSView::new(mtm);
    place(&body, 0.0, 0.0, WIDTH, HEIGHT - HEADER);
    for v in [&*search as &NSView, &tags, &back, &status_l, &body] {
        root.addSubview(v);
    }
    window.center();
    let have = index().is_some();
    UI.with(|u| {
        *u.borrow_mut() = Some(Ui {
            window: window.clone(),
            target,
            search,
            tags,
            back,
            status: status_l,
            body,
            pictures: HashMap::new(),
            query: String::new(),
            tag: None,
            detail: None,
            busy: false,
            message: None,
            offline: false,
            generation: 0,
        });
    });
    bind_header();
    refresh_tags();
    if have {
        render();
    }
    window.makeKeyAndOrderFront(None);
    reload();
}

// MARK: - For the self-test

pub(crate) fn window() -> Option<Retained<NSWindow>> {
    ui(|u| u.window.clone())
}

pub(crate) fn status_text() -> String {
    ui(|u| u.status.stringValue().to_string()).unwrap_or_default()
}

pub(crate) fn detail_id() -> Option<String> {
    ui(|u| u.detail.clone()).flatten()
}

/// Searches as typing would.
pub(crate) fn search_for(text: &str) {
    ui(|u| {
        u.search.setStringValue(&NSString::from_str(text));
        u.query = text.to_owned();
    });
    render();
}

pub(crate) fn message_text() -> String {
    ui(|u| u.message.clone()).flatten().map(|m| m.0).unwrap_or_default()
}
