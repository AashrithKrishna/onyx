//! The Shortcuts page: every action with its binding, a recorder to change it, conflict and
//! reserved-key checks, and `shortcuts.json` for the user's overrides. A new binding is applied
//! to the menu item that carries the old one, so it works at once.

use std::cell::{Cell, RefCell};
use onyx_core::fonts::Text;
use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSApplication, NSButton, NSEvent,
    NSEventModifierFlags, NSEventType, NSLayoutAttribute, NSMenu, NSMenuItem, NSStackView,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::NSString;
use onyx_core::shortcuts::{Action, Binding, DELETE_KEY, LEFT_ARROW, RIGHT_ARROW, Registry};
use serde_json::{Map, Value};

use crate::context::AppContext;

/// No key: the action has no shortcut.
pub const NONE: Binding = Binding {
    key: '\0',
    cmd: false,
    opt: false,
    ctrl: false,
    shift: false,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// macOS keeps these: Cmd-Q, Cmd-H, Cmd-Space, Cmd-Tab.
    Reserved,
    /// Already used by this action.
    Taken(Action),
    /// A shortcut needs Command or Control (Option alone types characters).
    NeedsModifier,
}

pub fn label(a: Action) -> &'static str {
    use Action::*;
    match a {
        FocusAddress => "Focus the address bar",
        Back => "Back",
        Forward => "Forward",
        Reload => "Reload",
        NewTab => "New tab",
        CloseTab => "Close tab",
        ReopenClosed => "Reopen closed tab",
        Undo => "Undo",
        Redo => "Redo",
        ToggleSidebar => "Show or hide the sidebar",
        CloseWindow => "Close window",
        SwitcherNext => "Next tab (switcher)",
        SwitcherPrevious => "Previous tab (switcher)",
        NextSpace => "Next space",
        PreviousSpace => "Previous space",
        MoveSpaceLeft => "Move space left",
        MoveSpaceRight => "Move space right",
        GoToSpace1 => "Go to space 1",
        GoToSpace2 => "Go to space 2",
        GoToSpace3 => "Go to space 3",
        GoToSpace4 => "Go to space 4",
        GoToSpace5 => "Go to space 5",
        GoToSpace6 => "Go to space 6",
        GoToSpace7 => "Go to space 7",
        GoToSpace8 => "Go to space 8",
        GoToSpace9 => "Go to space 9",
        SwitchProfile => "Switch profile",
        ShowMemoryHungry => "Show memory-hungry tabs",
        NewSpace => "New space",
        NewPrivateWindow => "New private window",
        ToggleLibrary => "Show or hide the Library",
        ShowDownloads => "Show or hide downloads",
        ShowHistory => "Show all history",
        SplitGrid => "Split view: grid",
        SplitVertical => "Split view: side by side",
        SplitHorizontal => "Split view: stacked",
        Unsplit => "Close split view",
        NewEmptySplit => "New empty split",
        ToggleCompact => "Compact mode",
        ExpandPeek => "Open Peek in a tab",
        NewWindow => "New window",
        NewUnsyncedWindow => "New unsynced window",
        NewLittleWindow => "New Little window",
        PromoteLittleWindow => "Promote to tab",
        GoToTab1 => "Go to tab 1",
        GoToTab2 => "Go to tab 2",
        GoToTab3 => "Go to tab 3",
        GoToTab4 => "Go to tab 4",
        GoToTab5 => "Go to tab 5",
        GoToTab6 => "Go to tab 6",
        GoToTab7 => "Go to tab 7",
        GoToTab8 => "Go to tab 8",
        GoToLastTab => "Go to the last tab",
        NextTab => "Next tab",
        PreviousTab => "Previous tab",
        DuplicateTab => "Duplicate tab",
        TogglePin => "Pin or unpin tab",
        CopyUrl => "Copy page address",
        CopyUrlMarkdown => "Copy page address as Markdown",
        HardReload => "Reload without cache",
        StopLoading => "Stop loading",
        ResetPinned => "Reset pinned tab",
        SleepTab => "Put this tab to sleep",
        SleepOtherTabs => "Put other tabs to sleep",
        CloseAllUnpinned => "Close all unpinned tabs",
        PasteAndGo => "Paste and go",
        AddBookmark => "Bookmark this page",
        ShowBookmarks => "Show bookmarks",
        Find => "Find in page",
        FindNext => "Find next",
        FindPrevious => "Find previous",
        ZoomIn => "Zoom in",
        ZoomOut => "Zoom out",
        ZoomReset => "Actual size",
        Print => "Print",
        DeveloperTools => "Show developer tools",
        PictureInPicture => "Picture in picture",
        ToggleAssistant => "Show or hide the assistant",
        Home => "Go to the home page",
        NewBoost => "New Boost for this site",
        OpenSettings => "Settings",
        ClearBrowsingData => "Clear browsing data",
        OpenFile => "Open file",
        ToggleMuteTab => "Mute or unmute tab",
        ClearCookiesAndRefresh => "Clear cookies and refresh",
        ExpandAllFolders => "Expand all folders",
        InstallExtension => "Install extension",
        SpaceSettings => "Space settings",
        GlobalShowOnyx => "Bring Onyx to the front, from any app",
        GlobalNewTab => "New tab from any app",
        FillPassword => "Fill password",
        ShowPasswords => "Show passwords",
        NewDoc => "New doc",
    }
}

fn reserved(b: &Binding) -> bool {
    let only_cmd = b.cmd && !b.opt && !b.ctrl && !b.shift;
    only_cmd && matches!(b.key.to_ascii_lowercase(), 'q' | 'h' | ' ' | '\t')
}

/// Checks `b` for `action`: refused when reserved, modifier-less or taken by another action.
pub fn check(reg: &Registry, action: Action, b: Binding) -> Result<(), Refusal> {
    if b == NONE {
        return Ok(());
    }
    if reserved(&b) {
        return Err(Refusal::Reserved);
    }
    if !b.cmd && !b.ctrl {
        return Err(Refusal::NeedsModifier);
    }
    match reg.bindings().iter().find(|(a, x)| *a != action && *x == b) {
        Some((other, _)) => Err(Refusal::Taken(*other)),
        None => Ok(()),
    }
}

/// Binds `b` to `action`; the action that had it is left with no shortcut.
pub fn replace(reg: &mut Registry, action: Action, b: Binding) {
    let others: Vec<Action> = reg
        .bindings()
        .iter()
        .filter(|(a, x)| *a != action && *x == b)
        .map(|(a, _)| *a)
        .collect();
    for o in others {
        reg.bind(o, NONE);
    }
    reg.bind(action, b);
}

/// "⌃⌥⇧⌘T", or "None".
pub fn text(b: &Binding) -> String {
    if *b == NONE {
        return "None".into();
    }
    let mut s = String::new();
    for (on, sym) in [(b.ctrl, '⌃'), (b.opt, '⌥'), (b.shift, '⇧'), (b.cmd, '⌘')] {
        if on {
            s.push(sym);
        }
    }
    match b.key {
        '\t' => s.push_str("Tab"),
        ' ' => s.push_str("Space"),
        LEFT_ARROW => s.push('←'),
        RIGHT_ARROW => s.push('→'),
        DELETE_KEY => s.push('⌫'),
        k => s.extend(k.to_uppercase()),
    }
    s
}

/// The saved form: "cmd+shift+t", "" for none.
pub fn encode(b: &Binding) -> String {
    if *b == NONE {
        return String::new();
    }
    let mut parts: Vec<String> = [(b.ctrl, "ctrl"), (b.opt, "opt"), (b.shift, "shift"), (b.cmd, "cmd")]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| (*n).to_string())
        .collect();
    parts.push(match b.key {
        '\t' => "tab".into(),
        ' ' => "space".into(),
        LEFT_ARROW => "left".into(),
        RIGHT_ARROW => "right".into(),
        DELETE_KEY => "delete".into(),
        k => k.to_string(),
    });
    parts.join("+")
}

pub fn decode(s: &str) -> Option<Binding> {
    if s.is_empty() {
        return Some(NONE);
    }
    let mut b = NONE;
    // "cmd++" is Cmd and the plus key.
    let (mods, key) = match s.strip_suffix('+') {
        Some(rest) => (rest.strip_suffix('+').unwrap_or(rest), "+"),
        None => match s.rsplit_once('+') {
            Some((m, k)) => (m, k),
            None => ("", s),
        },
    };
    let parts: Vec<&str> = mods.split('+').filter(|p| !p.is_empty()).collect();
    for p in parts {
        match p {
            "ctrl" => b.ctrl = true,
            "opt" => b.opt = true,
            "shift" => b.shift = true,
            "cmd" => b.cmd = true,
            _ => return None,
        }
    }
    b.key = match key {
        "tab" => '\t',
        "space" => ' ',
        "left" => LEFT_ARROW,
        "right" => RIGHT_ARROW,
        "delete" => DELETE_KEY,
        k if k.chars().count() == 1 => k.chars().next()?,
        _ => return None,
    };
    Some(b)
}

/// The name of every action that has a shortcut row, for Settings search.
pub fn labels() -> Vec<&'static str> {
    all_actions().into_iter().map(label).collect()
}

fn all_actions() -> Vec<Action> {
    Registry::defaults()
        .bindings()
        .iter()
        .map(|(a, _)| *a)
        // Hidden with Onyx Docs until its redesign (1.3.2).
        .filter(|a| crate::features::docs::ENABLED || *a != Action::NewDoc)
        .collect()
}

fn name(a: Action) -> String {
    format!("{a:?}")
}

pub fn path(data: &Path) -> PathBuf {
    data.join("shortcuts.json")
}

/// The overrides as JSON: only actions whose binding differs from the default.
pub fn overrides(reg: &Registry) -> Value {
    let defaults = Registry::defaults();
    let mut out = Map::new();
    for (a, b) in reg.bindings() {
        if defaults.bindings().iter().any(|(d, db)| d == a && db != b) {
            out.insert(name(*a), Value::from(encode(b)));
        }
    }
    Value::Object(out)
}

/// The defaults with the saved overrides; unknown actions and bad bindings are skipped. A file
/// that isn't JSON is moved to `shortcuts.json.bad` and the defaults load.
pub fn load(data: &Path) -> Registry {
    let mut reg = Registry::defaults();
    let p = path(data);
    let Ok(bytes) = std::fs::read(&p) else {
        return reg;
    };
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) else {
        let _ = std::fs::rename(&p, data.join("shortcuts.json.bad"));
        return reg;
    };
    for a in all_actions() {
        if let Some(b) = map.get(&name(a)).and_then(Value::as_str).and_then(decode) {
            reg.bind(a, b);
        }
    }
    reg
}

pub fn save(data: &Path, reg: &Registry) {
    let bytes = serde_json::to_vec_pretty(&overrides(reg)).unwrap_or_default();
    if let Err(e) = onyx_store::atomic::write(&path(data), &bytes) {
        eprintln!("onyx: couldn't save shortcuts: {e}");
    }
}

fn mask(b: &Binding) -> NSEventModifierFlags {
    let mut m = NSEventModifierFlags::empty();
    for (on, f) in [
        (b.cmd, NSEventModifierFlags::Command),
        (b.opt, NSEventModifierFlags::Option),
        (b.ctrl, NSEventModifierFlags::Control),
        (b.shift, NSEventModifierFlags::Shift),
    ] {
        if on {
            m |= f;
        }
    }
    m
}

thread_local! {
    static REG: RefCell<Option<Registry>> = const { RefCell::new(None) };
    static RECORDING: Cell<Option<Action>> = const { Cell::new(None) };
    static BUTTONS: RefCell<Vec<(Action, Retained<NSButton>)>> = const { RefCell::new(Vec::new()) };
    static TARGET: std::cell::OnceCell<Retained<Target>> = const { std::cell::OnceCell::new() };
    /// Each action's menu item, found by its default key when the menu was built.
    static ITEMS: RefCell<Vec<(Action, Retained<NSMenuItem>)>> = const { RefCell::new(Vec::new()) };
}

/// Every action's binding as it is now (the defaults and the user's changes).
pub fn current(cx: &AppContext) -> Vec<(Action, Binding)> {
    with_reg(cx, |reg| reg.bindings().to_vec())
}

fn with_reg<R>(cx: &AppContext, f: impl FnOnce(&mut Registry) -> R) -> R {
    REG.with(|r| {
        let mut r = r.borrow_mut();
        f(r.get_or_insert_with(|| load(&cx.data_dir)))
    })
}

fn find_item(menu: &NSMenu, b: &Binding) -> Option<Retained<NSMenuItem>> {
    for item in menu.itemArray().iter() {
        if let Some(sub) = item.submenu()
            && let Some(i) = find_item(&sub, b)
        {
            return Some(i);
        }
        if item.keyEquivalent().to_string() == b.key.to_string()
            && item.keyEquivalentModifierMask() == mask(b)
        {
            return Some(item);
        }
    }
    None
}

/// The feature action a menu-only shortcut runs (its menu item is found by this, not by a key).
fn menu_action(a: Action) -> Option<&'static str> {
    use Action::*;
    Some(match a {
        ClearBrowsingData => "privacy.clear:cleanup",
        OpenFile => crate::features::system::OPEN_FILE,
        ToggleMuteTab => crate::features::system::MUTE_TAB,
        ClearCookiesAndRefresh => "privacy.clear:cookies.refresh",
        ExpandAllFolders => "spaces.expand_all",
        InstallExtension => crate::features::system::INSTALL_EXTENSION,
        SpaceSettings => crate::features::system::SPACE_SETTINGS,
        _ => return None,
    })
}

fn find_by_action(menu: &NSMenu, id: &str) -> Option<Retained<NSMenuItem>> {
    for item in menu.itemArray().iter() {
        if let Some(sub) = item.submenu()
            && let Some(i) = find_by_action(&sub, id)
        {
            return Some(i);
        }
        // SAFETY: feature menu items store an NSString as their represented object.
        let rep = item
            .representedObject()
            .and_then(|o| o.downcast::<NSString>().ok())
            .map(|s| s.to_string());
        if rep.as_deref() == Some(id) {
            return Some(item);
        }
    }
    None
}

/// Gives every action's menu item its current binding. An action with no menu item (a key
/// the app reads itself, like Ctrl-Tab) keeps its built-in key.
fn apply(cx: &AppContext) {
    let bindings = with_reg(cx, |reg| reg.bindings().to_vec());
    ITEMS.with(|items| {
        for (a, item) in items.borrow().iter() {
            if let Some((_, b)) = bindings.iter().find(|(x, _)| x == a) {
                let key = if *b == NONE { String::new() } else { b.key.to_string() };
                item.setKeyEquivalent(&NSString::from_str(&key));
                item.setKeyEquivalentModifierMask(mask(b));
            }
        }
    });
}

/// Runs once the main menu exists: notes each action's menu item, then applies the saved
/// overrides.
pub fn after_menu(cx: &AppContext) {
    let Some(menu) = NSApplication::sharedApplication(cx.mtm).mainMenu() else {
        return;
    };
    let found: Vec<_> = Registry::defaults()
        .bindings()
        .iter()
        .filter_map(|(a, b)| {
            let item = match menu_action(*a) {
                Some(id) => find_by_action(&menu, id),
                None => find_item(&menu, b),
            };
            Some((*a, item?))
        })
        .collect();
    ITEMS.with(|i| *i.borrow_mut() = found);
    apply(cx);
}

fn set_binding(cx: &AppContext, action: Action, new: Binding) {
    let mtm = cx.mtm;
    match with_reg(cx, |reg| check(reg, action, new)) {
        Err(Refusal::Reserved) => {
            alert(mtm, "macOS uses this one.", None, Box::new(refresh_buttons));
        }
        Err(Refusal::NeedsModifier) => {
            alert(mtm, "Use Command or Control in a shortcut.", None, Box::new(refresh_buttons));
        }
        Err(Refusal::Taken(other)) => {
            let msg = format!("Already used by {}. Replace it?", label(other));
            alert(
                mtm,
                &msg,
                Some("Replace"),
                Box::new(move |cx| {
                    with_reg(cx, |reg| replace(reg, action, new));
                    saved(cx);
                }),
            );
        }
        Ok(()) => {
            with_reg(cx, |reg| replace(reg, action, new));
            saved(cx);
        }
    }
}

/// Binds `b` to `action` without asking (the Settings recorder asks first). False when `b` is
/// refused (reserved, no modifier, or another action has it).
pub fn rebind(cx: &AppContext, action: Action, b: Binding) -> bool {
    if with_reg(cx, |reg| check(reg, action, b)).is_err() {
        return false;
    }
    with_reg(cx, |reg| replace(reg, action, b));
    saved(cx);
    true
}

/// Every shortcut back to its default.
pub fn reset_all(cx: &AppContext) {
    REG.with(|r| *r.borrow_mut() = Some(Registry::defaults()));
    saved(cx);
}

/// After a change: menus, file and buttons.
fn saved(cx: &AppContext) {
    apply(cx);
    crate::features::little_window::global::apply(cx);
    with_reg(cx, |reg| save(&cx.data_dir, reg));
    refresh_buttons(cx);
}

/// A sheet; with `confirm`, `on_yes` runs when it is chosen, else (a notice, or Cancel) the
/// buttons are refreshed. `on_yes` gets the context.
fn alert(mtm: MainThreadMarker, msg: &str, confirm: Option<&str>, on_yes: Box<dyn FnOnce(&AppContext)>) {
    let a = NSAlert::new(mtm);
    let notice_only = confirm.is_none();
    a.setMessageText(&NSString::from_str(msg));
    if let Some(c) = confirm {
        a.addButtonWithTitle(&NSString::from_str(c));
        a.addButtonWithTitle(&NSString::from_str("Cancel"));
    }
    crate::features::window::sheet::alert(&a, mtm, move |response| {
        let Some(cx) = crate::context::context() else { return };
        // A notice (no confirm button) always runs `on_yes` (it refreshes); a question only on yes.
        if notice_only || response == NSAlertFirstButtonReturn {
            on_yes(&cx);
        } else {
            refresh_buttons(&cx);
        }
    });
}

fn refresh_buttons(cx: &AppContext) {
    let bindings = with_reg(cx, |reg| reg.bindings().to_vec());
    BUTTONS.with(|b| {
        for (a, button) in b.borrow().iter() {
            if let Some((_, binding)) = bindings.iter().find(|(x, _)| x == a) {
                let t = text(binding);
                button.setTitle(&NSString::from_str(&t));
                button.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                    "{}, shortcut {t}",
                    label(*a)
                ))));
            }
        }
    });
}

define_class!(
    /// The recorder buttons and the reset buttons.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxShortcutsTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(record:))]
        fn record(&self, sender: &NSButton) {
            let actions = all_actions();
            let Some(a) = usize::try_from(sender.tag()).ok().and_then(|i| actions.get(i).copied())
            else {
                return;
            };
            RECORDING.set(Some(a));
            sender.setTitle(&NSString::from_str("Press the new shortcut"));
            sender.setAccessibilityLabel(Some(&NSString::from_str(
                "Press the new shortcut. Escape cancels, Delete removes it.",
            )));
        }

        #[unsafe(method(resetAll:))]
        fn reset_all(&self, _sender: Option<&AnyObject>) {
            let Some(cx) = crate::context::context() else { return };
            reset_all(&cx);
        }
    }
);

fn target(mtm: MainThreadMarker) -> Retained<Target> {
    TARGET.with(|t| {
        t.get_or_init(|| {
            // SAFETY: NSObject's `init`.
            unsafe { msg_send![Target::alloc(mtm), init] }
        })
        .clone()
    })
}

/// What the key types with no modifier at all (`]` for Shift-]), lower case.
pub fn base_chars(e: &NSEvent) -> Option<String> {
    let plain = e.charactersByApplyingModifiers(NSEventModifierFlags::empty());
    let chars = plain.or_else(|| e.charactersIgnoringModifiers())?;
    Some(chars.to_string().to_lowercase())
}

/// The binding a key press makes.
fn binding_of(e: &NSEvent) -> Option<Binding> {
    // The key with Shift undone, so Cmd-Shift-] records "]", as a menu item's key equivalent has it.
    let chars = base_chars(e)?;
    let key = match chars.chars().next()? {
        '\u{7f}' => DELETE_KEY,
        k => k,
    };
    let f = e.modifierFlags();
    Some(Binding {
        key,
        cmd: f.contains(NSEventModifierFlags::Command),
        opt: f.contains(NSEventModifierFlags::Option),
        ctrl: f.contains(NSEventModifierFlags::Control),
        shift: f.contains(NSEventModifierFlags::Shift),
    })
}

/// Stops recording (the user left: window closed or not key, another tab or page) and puts
/// the buttons' titles back.
pub fn disarm() {
    if RECORDING.take().is_some()
        && let Some(cx) = crate::context::context()
    {
        refresh_buttons(&cx);
    }
}

/// Whether a shortcut is being recorded.
pub fn is_recording() -> bool {
    RECORDING.get().is_some()
}

/// While recording, the next key press in the Settings window becomes the shortcut. Escape
/// cancels, Delete removes. A key in any other window ends the recording and goes on to the app.
pub fn on_event(cx: &AppContext, e: &NSEvent) -> bool {
    let Some(action) = RECORDING.get() else {
        return false;
    };
    if e.r#type() != NSEventType::KeyDown {
        return false;
    }
    if !e.window(cx.mtm).is_some_and(|w| super::window::is_settings_window(&w)) {
        disarm();
        return false;
    }
    RECORDING.set(None);
    match e.keyCode() {
        53 => refresh_buttons(cx),
        // Delete alone removes the shortcut; with Command or Control it is a key to record.
        51 | 117 if !e.modifierFlags().intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control) => {
            set_binding(cx, action, NONE)
        }
        _ => match binding_of(e) {
            Some(b) => set_binding(cx, action, b),
            None => refresh_buttons(cx),
        },
    }
    true
}

/// The page body: one card of every action with its recorder button, split in two cards side by
/// side on a wide window, then a card with the reset button.
pub fn body(cx: &AppContext) -> Retained<NSView> {
    use super::window as sw;
    let mtm = cx.mtm;
    let t = target(mtm);
    let mut buttons = Vec::new();
    let mut rows = Vec::new();
    for (i, a) in all_actions().into_iter().enumerate() {
        // SAFETY: `Target` implements `record:` and lives for the whole session.
        let b = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(""),
                Some(&*t as &AnyObject),
                Some(sel!(record:)),
                mtm,
            )
        };
        b.setTag(i as isize);
        b.widthAnchor().constraintEqualToConstant(176.0).setActive(true);
        rows.push(sw::simple_row(mtm, label(a), "", &[&b]));
        buttons.push((a, b));
    }
    BUTTONS.with(|b| *b.borrow_mut() = buttons);
    refresh_buttons(cx);
    let note = sw::secondary(mtm, "Click a shortcut, then press the new keys. Escape cancels and Delete removes it.", Text::Caption);
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(20.0);
    stack.addArrangedSubview(&note);
    stack.setCustomSpacing_afterView(10.0, &note);
    let groups: Vec<Retained<NSView>> = if sw::columns() == 2 {
        let tail = rows.split_off(rows.len().div_ceil(2));
        vec![
            sw::titled_card(mtm, "Keyboard shortcuts", &rows),
            sw::titled_card(mtm, "More shortcuts", &tail),
        ]
    } else {
        vec![sw::titled_card(mtm, "Keyboard shortcuts", &rows)]
    };
    if let [a, b] = &groups[..] {
        let pair = sw::pair_view(mtm, a, b);
        stack.addArrangedSubview(&pair);
        pair.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    } else {
        stack.addArrangedSubview(&groups[0]);
        groups[0].widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    }
    // SAFETY: `Target` implements `resetAll:` and lives for the whole session.
    let reset = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str("Reset all shortcuts"),
            Some(&*t as &AnyObject),
            Some(sel!(resetAll:)),
            mtm,
        )
    };
    reset.setAccessibilityLabel(Some(&NSString::from_str("Reset all shortcuts")));
    let card = sw::titled_card(
        mtm,
        "Reset",
        &[sw::simple_row(mtm, "Put every shortcut back to its default", "", &[&reset])],
    );
    stack.addArrangedSubview(&card);
    card.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    Retained::into_super(stack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_rejects_conflict_and_names_other_action() {
        let reg = Registry::defaults();
        assert_eq!(
            check(&reg, Action::Back, Binding::cmd('t')),
            Err(Refusal::Taken(Action::NewTab))
        );
        assert_eq!(check(&reg, Action::Back, Binding::cmd('j')), Ok(()));
        // Its own binding is not a conflict.
        assert_eq!(check(&reg, Action::NewTab, Binding::cmd('t')), Ok(()));
    }

    #[test]
    fn replace_moves_binding_and_clears_other() {
        let mut reg = Registry::defaults();
        replace(&mut reg, Action::Back, Binding::cmd('t'));
        let get = |a| reg.bindings().iter().find(|(x, _)| *x == a).unwrap().1;
        assert_eq!(get(Action::Back), Binding::cmd('t'));
        assert_eq!(get(Action::NewTab), NONE);
        assert!(reg.conflicts().is_empty());
    }

    #[test]
    fn reserved_bindings_are_refused() {
        let reg = Registry::defaults();
        for k in ['q', 'h', ' ', '\t'] {
            assert_eq!(check(&reg, Action::Back, Binding::cmd(k)), Err(Refusal::Reserved));
        }
    }

    #[test]
    fn delete_key_and_unbound_menu_actions_round_trip() {
        let b = Binding::cmd_shift(DELETE_KEY);
        assert_eq!(encode(&b), "shift+cmd+delete");
        assert_eq!(decode("shift+cmd+delete"), Some(b));
        assert_eq!(text(&b), "⇧⌘⌫");
        // A menu-only action starts with no key, and a key can be given to it.
        let mut reg = Registry::defaults();
        assert_eq!(check(&reg, Action::SpaceSettings, Binding::cmd_opt('k')), Ok(()));
        replace(&mut reg, Action::SpaceSettings, Binding::cmd_opt('k'));
        assert_eq!(overrides(&reg), serde_json::json!({"SpaceSettings": "opt+cmd+k"}));
    }

    #[test]
    fn option_only_binding_is_refused() {
        let reg = Registry::defaults();
        let opt = Binding {
            opt: true,
            ..NONE
        };
        let b = Binding { key: 'k', ..opt };
        assert_eq!(check(&reg, Action::Back, b), Err(Refusal::NeedsModifier));
    }

    #[test]
    fn reset_all_restores_defaults_and_has_no_conflicts() {
        let mut reg = Registry::defaults();
        replace(&mut reg, Action::Back, Binding::cmd('t'));
        for (a, d) in Registry::defaults().bindings().to_vec() {
            reg.bind(a, d);
        }
        assert!(reg.conflicts().is_empty());
        assert_eq!(overrides(&reg), serde_json::json!({}));
    }

    #[test]
    fn overrides_file_round_trips_and_ignores_unknown_actions() {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = Registry::defaults();
        replace(&mut reg, Action::Back, Binding::cmd_opt('b'));
        save(dir.path(), &reg);
        let back = load(dir.path());
        assert_eq!(back.bindings(), reg.bindings());
        std::fs::write(path(dir.path()), r#"{"Nope":"cmd+x","Back":"zzz+q"}"#).unwrap();
        assert_eq!(load(dir.path()).bindings(), Registry::defaults().bindings());
    }

    #[test]
    fn corrupt_overrides_file_loads_defaults_and_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(path(dir.path()), b"not json").unwrap();
        assert_eq!(load(dir.path()).bindings(), Registry::defaults().bindings());
        assert!(dir.path().join("shortcuts.json.bad").is_file());
        assert!(!path(dir.path()).exists());
    }

    #[test]
    fn bindings_encode_decode_and_read() {
        for (_, b) in Registry::defaults().bindings() {
            assert_eq!(decode(&encode(b)), Some(*b));
        }
        assert_eq!(decode(""), Some(NONE));
        assert_eq!(text(&Binding::cmd_shift('t')), "⇧⌘T");
        assert_eq!(text(&NONE), "None");
        for a in all_actions() {
            assert!(label(a).chars().next().unwrap().is_uppercase());
        }
    }
}
