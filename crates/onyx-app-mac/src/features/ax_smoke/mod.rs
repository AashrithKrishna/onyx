//! `onyx --ax-smoke`: CI's accessibility check. Opens the main window in a throwaway data
//! folder, walks its accessibility tree in this process (no TCC permission needed) and fails when
//! a button, checkbox, text field, popup or row has neither a label nor a title.
//!
//! Exit codes: 0 clean, 1 unlabelled controls (role names and counts printed, never content),
//! 2 refused (no `ONYX_DATA_DIR`), 77 no window server.

use std::collections::BTreeMap;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, sel};
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSArray, NSString};

use crate::context::AppContext;
use crate::features::Feature;

pub struct AxSmoke;

pub static FEATURE: AxSmoke = AxSmoke;

/// Roles that must be named for VoiceOver.
const NEEDS_NAME: [&str; 5] = ["AXButton", "AXCheckBox", "AXTextField", "AXPopUpButton", "AXRow"];
/// The window's own buttons are named by AppKit.
const SYSTEM_SUBROLES: [&str; 4] =
    ["AXCloseButton", "AXMinimizeButton", "AXZoomButton", "AXFullScreenButton"];
const MAX_NODES: usize = 20_000;
const MAX_DEPTH: usize = 64;

/// One accessibility element; a trait so tests can use a fake tree.
pub trait AxNode: Sized {
    fn role(&self) -> String;
    fn subrole(&self) -> String;
    /// The element's class name, to find it (never its content).
    fn kind(&self) -> String;
    fn label(&self) -> Option<String>;
    fn title(&self) -> Option<String>;
    fn children(&self) -> Vec<Self>;
}

/// Unlabelled controls found, by role, and how many nodes were walked.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub walked: usize,
    pub unlabelled: BTreeMap<String, usize>,
}

pub fn audit<N: AxNode>(root: &N) -> Report {
    fn walk<N: AxNode>(n: &N, depth: usize, r: &mut Report) {
        if r.walked >= MAX_NODES || depth > MAX_DEPTH {
            return;
        }
        r.walked += 1;
        let role = n.role();
        let named = |s: Option<String>| s.is_some_and(|s| !s.trim().is_empty());
        let sub = n.subrole();
        if NEEDS_NAME.contains(&role.as_str())
            && !SYSTEM_SUBROLES.contains(&sub.as_str())
            && !named(n.label())
            && !named(n.title())
        {
            let key = format!("{role}/{sub} [{}]", n.kind());
            *r.unlabelled.entry(key).or_default() += 1;
        }
        for c in n.children() {
            walk(&c, depth + 1, r);
        }
    }
    let mut r = Report::default();
    walk(root, 0, &mut r);
    r
}

/// The process exit code.
pub fn exit_code(screens: usize, report: &Report) -> i32 {
    if screens == 0 {
        77
    } else if report.unlabelled.is_empty() {
        0
    } else {
        1
    }
}

/// A live AppKit object, asked only for what it answers.
struct Live(Retained<AnyObject>);

impl Live {
    fn ask(obj: &AnyObject, selector: objc2::runtime::Sel) -> Option<String> {
        if !obj.class().responds_to(selector) {
            return None;
        }
        // SAFETY: the object answers this selector, an NSString-returning accessibility getter.
        let s: Option<Retained<NSString>> = unsafe { msg_send![obj, performSelector: selector] };
        s.map(|s| s.to_string())
    }

    /// A cell is AppKit's proxy for its control: when the cell has no text of its own, the
    /// control it draws for (`controlView`) answers instead.
    fn string(&self, selector: objc2::runtime::Sel) -> Option<String> {
        let own = Self::ask(&self.0, selector).filter(|s| !s.trim().is_empty());
        if own.is_some() || !self.0.class().responds_to(sel!(controlView)) {
            return own;
        }
        // SAFETY: `controlView` returns the owning view or nil.
        let view: Option<Retained<AnyObject>> = unsafe { msg_send![&*self.0, controlView] };
        view.and_then(|v| Self::ask(&v, selector))
    }
}

impl AxNode for Live {
    fn role(&self) -> String {
        self.string(sel!(accessibilityRole)).unwrap_or_default()
    }
    fn kind(&self) -> String {
        self.0.class().name().to_string_lossy().into_owned()
    }
    fn subrole(&self) -> String {
        self.string(sel!(accessibilitySubrole)).unwrap_or_default()
    }
    fn label(&self) -> Option<String> {
        self.string(sel!(accessibilityLabel))
    }
    fn title(&self) -> Option<String> {
        self.string(sel!(accessibilityTitle))
    }
    fn children(&self) -> Vec<Live> {
        if !self.0.class().responds_to(sel!(accessibilityChildren)) {
            return Vec::new();
        }
        // SAFETY: `accessibilityChildren` returns an NSArray of objects, or nil.
        let kids: Option<Retained<NSArray<AnyObject>>> =
            unsafe { msg_send![&*self.0, accessibilityChildren] };
        kids.map(|k| k.iter().map(Live).collect()).unwrap_or_default()
    }
}

fn run(cx: &AppContext) -> ! {
    let screens = NSScreen::screens(cx.mtm).count();
    let window: Retained<AnyObject> = cx.window.clone().into();
    let report = if screens == 0 { Report::default() } else { audit(&Live(window)) };
    let code = exit_code(screens, &report);
    match code {
        77 => println!("ax-smoke: no window server"),
        _ => {
            println!("ax-smoke: walked {} elements", report.walked);
            for (role, n) in &report.unlabelled {
                println!("ax-smoke: {n} unlabelled {role}");
            }
        }
    }
    std::process::exit(code)
}

impl Feature for AxSmoke {
    fn install(&self, cx: &AppContext) {
        if !std::env::args().any(|a| a == "--ax-smoke") {
            return;
        }
        if !crate::data_dir_overridden() {
            eprintln!("--ax-smoke needs ONYX_DATA_DIR set");
            std::process::exit(2);
        }
        if NSScreen::screens(cx.mtm).count() == 0 {
            println!("ax-smoke: no window server");
            std::process::exit(77);
        }
        let when = DispatchTime::try_from(Duration::from_secs(3)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, || {
            if let Some(cx) = crate::context::context() {
                run(&cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        role: &'static str,
        label: Option<&'static str>,
        kids: Vec<Fake>,
    }

    impl AxNode for &Fake {
        fn role(&self) -> String {
            self.role.into()
        }
        fn subrole(&self) -> String {
            String::new()
        }
        fn kind(&self) -> String {
            "Fake".into()
        }
        fn label(&self) -> Option<String> {
            self.label.map(String::from)
        }
        fn title(&self) -> Option<String> {
            None
        }
        fn children(&self) -> Vec<Self> {
            self.kids.iter().collect()
        }
    }

    #[test]
    fn ax_smoke_flags_unlabelled_button_in_a_fake_tree() {
        let tree = Fake {
            role: "AXWindow",
            label: None,
            kids: vec![
                Fake { role: "AXButton", label: Some("Back"), kids: vec![] },
                Fake { role: "AXButton", label: None, kids: vec![] },
                Fake { role: "AXButton", label: Some("  "), kids: vec![] },
                Fake { role: "AXStaticText", label: None, kids: vec![] },
            ],
        };
        let r = audit(&&tree);
        assert_eq!(r.walked, 5);
        assert_eq!(r.unlabelled.get("AXButton/ [Fake]"), Some(&2));
        assert_eq!(r.unlabelled.len(), 1, "static text needs no name");
        assert_eq!(exit_code(1, &r), 1);
    }

    #[test]
    fn ax_smoke_exits_77_without_screens() {
        assert_eq!(exit_code(0, &Report::default()), 77);
        assert_eq!(exit_code(2, &Report::default()), 0);
    }
}
