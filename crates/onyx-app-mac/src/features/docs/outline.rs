//! The outline: a left sidebar listing the doc's title and headings; a click scrolls there.

use std::cell::RefCell;

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::sel;
use objc2_app_kit::NSAccessibility as _;
use objc2_app_kit::{NSButton, NSColor, NSLayoutAttribute, NSScrollView, NSStackView, NSTextField, NSUserInterfaceLayoutOrientation, NSView};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRange, NSRect, NSSize, NSString};
use onyx_core::fonts::{Text, Weight};

use super::format::storage_of_view;
use super::editor::{Canvas, Editor, Target};
use super::format;
use crate::context::AppContext;

/// One line of the outline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    /// 0 for a title, 1 to 3 for headings.
    pub level: u8,
    pub title: String,
    /// Where it starts, in UTF-16 units.
    pub at: usize,
}

pub struct Outline {
    pub view: Retained<NSScrollView>,
    canvas: Retained<Canvas>,
    stack: Retained<NSStackView>,
    shown: RefCell<Vec<(u8, String)>>,
    pub headings: RefCell<Vec<Heading>>,
}

/// A scroll view whose content starts at the top (a flipped canvas holding a stack).
pub fn panel_scroll(cx: &AppContext, width: f64) -> (Retained<NSScrollView>, Retained<Canvas>, Retained<NSStackView>) {
    let mtm = cx.mtm;
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(width, 400.0)));
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDrawsBackground(false);
    let canvas = Canvas::alloc(mtm).set_ivars(());
    // SAFETY: NSView's designated initialiser.
    let canvas: Retained<Canvas> = unsafe { objc2::msg_send![super(canvas), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(width, 400.0))] };
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(4.0);
    stack.setEdgeInsets(NSEdgeInsets { top: 12.0, left: 10.0, bottom: 12.0, right: 10.0 });
    stack.setTranslatesAutoresizingMaskIntoConstraints(false);
    canvas.addSubview(&stack);
    stack.topAnchor().constraintEqualToAnchor(&canvas.topAnchor()).setActive(true);
    stack.leadingAnchor().constraintEqualToAnchor(&canvas.leadingAnchor()).setActive(true);
    stack.widthAnchor().constraintEqualToConstant(width).setActive(true);
    scroll.setDocumentView(Some(&canvas));
    (scroll, canvas, stack)
}

/// Sizes the canvas to its stack.
pub fn fit_panel(canvas: &NSView, stack: &NSStackView, width: f64) {
    stack.layoutSubtreeIfNeeded();
    let h = stack.fittingSize().height;
    canvas.setFrameSize(NSSize::new(width, h.max(60.0)));
}

pub fn label(cx: &AppContext, text: &str, secondary: bool, wrap_width: f64) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), cx.mtm);
    l.setFont(Some(&cx.typography.font(if secondary { Text::Caption } else { Text::Label }, Weight::Regular)));
    if secondary {
        l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    l.setPreferredMaxLayoutWidth(wrap_width);
    l
}

impl Outline {
    pub fn build(cx: &AppContext, _target: &Target) -> Outline {
        let (view, canvas, stack) = panel_scroll(cx, super::editor::OUTLINE_WIDTH);
        view.setHidden(true);
        view.setAccessibilityLabel(Some(&NSString::from_str("Document outline")));
        Outline { view, canvas, stack, shown: RefCell::new(Vec::new()), headings: RefCell::new(Vec::new()) }
    }

    /// Reads the headings and rebuilds the rows when they changed.
    pub fn refresh(&self, ed: &Editor) {
        let list = headings_of(ed);
        let key: Vec<(u8, String)> = list.iter().map(|h| (h.level, h.title.clone())).collect();
        *self.headings.borrow_mut() = list;
        if *self.shown.borrow() == key && self.stack.arrangedSubviews().count() > 0 {
            return;
        }
        for v in self.stack.arrangedSubviews().iter() {
            self.stack.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        let cx = &ed.cx;
        let head = label(cx, "Outline", false, 150.0);
        head.setFont(Some(&cx.typography.font(Text::Label, Weight::Semibold)));
        self.stack.addArrangedSubview(&head);
        if key.is_empty() {
            let l = label(cx, "Headings you add to the doc appear here.", true, 150.0);
            self.stack.addArrangedSubview(&l);
        }
        for (i, (level, title)) in key.iter().enumerate() {
            let indent = "    ".repeat(usize::from(level.saturating_sub(1)));
            // SAFETY: a button with no target yet; the target is set below.
            let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(&format!("{indent}{title}")), None, None, cx.mtm) };
            // SAFETY: `docPanel:` is on `Target`, which the editor keeps alive.
            unsafe {
                b.setTarget(Some(&ed.target as &AnyObject));
                b.setAction(Some(sel!(docPanel:)));
            }
            b.setBordered(false);
            b.setAlignment(objc2_app_kit::NSTextAlignment::Left);
            b.setTag(i as isize);
            b.setFont(Some(&cx.typography.font(Text::Label, if *level <= 1 { Weight::Semibold } else { Weight::Regular })));
            b.setAccessibilityLabel(Some(&NSString::from_str(&format!("Go to {title}"))));
            b.setToolTip(Some(&NSString::from_str(title)));
            b.setTranslatesAutoresizingMaskIntoConstraints(false);
            b.widthAnchor().constraintEqualToConstant(150.0).setActive(true);
            self.stack.addArrangedSubview(&b);
        }
        *self.shown.borrow_mut() = key;
        fit_panel(&self.canvas, &self.stack, super::editor::OUTLINE_WIDTH);
    }
}

/// The doc's title and headings in order.
pub fn headings_of(ed: &Editor) -> Vec<Heading> {
    let Some(st) = storage_of_view(&ed.text) else { return Vec::new() };
    let text = st.string().to_string();
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < utf16.len() {
        let end = utf16[i..].iter().position(|c| *c == 10).map_or(utf16.len(), |p| i + p + 1);
        let line = String::from_utf16_lossy(&utf16[i..end]).trim().to_owned();
        if !line.is_empty()
            && let Some((size, bold)) = font_at(&st, i)
        {
            let _ = bold;
            let level = match format::Style::of_font(size) {
                format::Style::Title => Some(0),
                format::Style::Heading(n) => Some(n),
                format::Style::Subtitle | format::Style::Normal => None,
            };
            if let Some(level) = level {
                out.push(Heading { level, title: line.chars().take(60).collect(), at: i });
            }
        }
        i = end;
    }
    out
}

fn font_at(st: &objc2_app_kit::NSTextStorage, at: usize) -> Option<(f64, bool)> {
    // SAFETY: attribute lookup inside the string.
    let f: Option<Retained<AnyObject>> = unsafe {
        objc2::msg_send![st, attribute: &*NSString::from_str("NSFont"), atIndex: at, effectiveRange: std::ptr::null_mut::<NSRange>()]
    };
    let f = f?.downcast::<objc2_app_kit::NSFont>().ok()?;
    let bold = objc2_app_kit::NSFontManager::sharedFontManager(objc2::MainThreadMarker::new()?)
        .traitsOfFont(&f)
        .contains(objc2_app_kit::NSFontTraitMask::BoldFontMask);
    Some((f.pointSize(), bold))
}

/// A click on outline row `index`: the page scrolls to the heading and the caret goes there.
pub fn click(ed: &Editor, index: isize) {
    let at = usize::try_from(index).ok().and_then(|i| ed.outline.headings.borrow().get(i).map(|h| h.at));
    if let Some(at) = at {
        go_to(ed, at);
    }
}

/// Scrolls to character `at` and puts the caret there.
pub fn go_to(ed: &Editor, at: usize) {
    ed.text.setSelectedRange(NSRange::new(at, 0));
    ed.text.scrollRangeToVisible(NSRange::new(at, 0));
    ed.focus();
}
