//! Google Docs' menu bar and dropdowns, in Google's order and wording. A menu is a list of
//! [`Node`]s (pure data, so the self-test can compare titles with a fixture); [`open`] turns one
//! into an NSMenu and [`act`] runs the item's tag. Shortcuts shown here are also handled by [`key`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSBezierPath, NSButton, NSEvent, NSEventModifierFlags, NSMenu, NSMenuItem, NSPopUpButton, NSStackView, NSTextAlignment,
    NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize, NSString};


use crate::features::docs::editor::{Editor, Target};
use crate::features::docs::export::{self, Format};
use crate::features::docs::format::{self, Case, ListKind, Style, TableOp};
use crate::features::docs::header::hex;
use crate::features::docs::toolbar::zoom;
use crate::features::docs::{comments, store, toolbar, versions};
use objc2_app_kit::NSAccessibility as _;

// MARK: - Pure data

/// Table of contents lines: (indent level, title) for each (heading level, title); the title is level 0.
pub fn toc_entries(heads: &[(u8, String)]) -> Vec<(usize, String)> {
    heads.iter().map(|(l, t)| (usize::from(l.saturating_sub(1)), t.trim().to_owned())).collect()
}

/// Google's 10 x 8 colour grid: greys, vivid colours, then light 3 to 1 and dark 1 to 3 shades.
pub fn palette() -> [[u32; 10]; 8] {
    [
        [0x000000, 0x434343, 0x666666, 0x999999, 0xb7b7b7, 0xcccccc, 0xd9d9d9, 0xefefef, 0xf3f3f3, 0xffffff],
        [0x980000, 0xff0000, 0xff9900, 0xffff00, 0x00ff00, 0x00ffff, 0x4a86e8, 0x0000ff, 0x9900ff, 0xff00ff],
        [0xe6b8af, 0xf4cccc, 0xfce5cd, 0xfff2cc, 0xd9ead3, 0xd0e0e3, 0xc9daf8, 0xcfe2f3, 0xd9d2e9, 0xead1dc],
        [0xdd7e6b, 0xea9999, 0xf9cb9c, 0xffe599, 0xb6d7a8, 0xa2c4c9, 0xa4c2f4, 0x9fc5e8, 0xb4a7d6, 0xd5a6bd],
        [0xcc4125, 0xe06666, 0xf6b26b, 0xffd966, 0x93c47d, 0x76a5af, 0x6d9eeb, 0x6fa8dc, 0x8e7cc3, 0xc27ba0],
        [0xa61c00, 0xcc0000, 0xe69138, 0xf1c232, 0x6aa84f, 0x45818e, 0x3c78d8, 0x3d85c6, 0x674ea7, 0xa64d79],
        [0x85200c, 0x990000, 0xb45f06, 0xbf9000, 0x38761d, 0x134f5c, 0x1155cc, 0x0b5394, 0x351c75, 0x741b47],
        [0x5b0f00, 0x660000, 0x783f04, 0x7f6000, 0x274e13, 0x0c343d, 0x1c4587, 0x073763, 0x20124d, 0x4c1130],
    ]
}

/// Google's usual fonts, first in the font menu (the ones installed show).
pub const COMMON_FONTS: [&str; 9] = ["Arial", "Calibri", "Cambria", "Comic Sans MS", "Courier New", "Georgia", "Times New Roman", "Trebuchet MS", "Verdana"];
/// The size dropdown's presets (points).
pub const SIZES: [u32; 14] = [8, 9, 10, 11, 12, 14, 18, 24, 30, 36, 48, 60, 72, 96];
const SPACINGS: [(&str, f64); 4] = [("Single", 1.0), ("1.15", 1.15), ("1.5", 1.5), ("Double", 2.0)];
const DOWNLOADS: [(&str, Format); 6] = [
    ("Microsoft Word (.docx)", Format::Docx),
    ("PDF Document (.pdf)", Format::Pdf),
    ("Rich Text Format (.rtf)", Format::Rtf),
    ("Plain Text (.txt)", Format::Text),
    ("Web Page (.html)", Format::Html),
    ("Markdown (.md)", Format::Markdown),
];
const PAPERS: [(&str, &str); 4] = [("Letter", "letter"), ("A4", "a4"), ("Legal", "legal"), ("Tabloid", "tabloid")];
const PAGE_COLOURS: [(&str, u32); 6] = [("White", 0xffffff), ("Light yellow", 0xfff8e1), ("Light grey", 0xf1f3f4), ("Light blue", 0xe8f0fe), ("Light green", 0xe6f4ea), ("Dark", 0x202124)];

// MARK: - Menu spec

const fn t(code: isize, arg: isize) -> isize {
    10_000 + code * 1000 + arg
}
// Codes (the thousands of a tag); the arg is the item's index or value.
const NEW: isize = 1;
const TEMPLATES: isize = 2;
const OPEN: isize = 3;
const COPY_DOC: isize = 4;
const SHARE: isize = 5;
const DOWNLOAD: isize = 6;
const RENAME: isize = 7;
const MOVE_TO: isize = 8;
const TRASH: isize = 9;
const NAME_VERSION: isize = 10;
const SEE_VERSIONS: isize = 11;
const DETAILS: isize = 12;
const PAGE_SETUP: isize = 13;
const PRINT: isize = 14;
const EMAIL: isize = 15;
const LANGUAGE: isize = 16;
const PREVIEW: isize = 17;
const COMMENTS_VIEW: isize = 36;
const IMAGE_URL: isize = 41;
const PAGE_BREAK: isize = 46;
const BLOCK: isize = 50;
const EMOJI: isize = 51;
const PAGE_NUMS: isize = 52;
const HEADERS: isize = 53;
const ORIENT: isize = 55;
const PAGELESS: isize = 56;
const INDENT_OPTS: isize = 57;
const IMG_REPLACE: isize = 58;
const IMG_RESET: isize = 59;
const SEARCH: isize = 97;
const HELP_DOCS: isize = 98;
const UNDO: isize = 20;
const REDO: isize = 21;
const CUT: isize = 22;
const COPY: isize = 23;
const PASTE: isize = 24;
const PASTE_PLAIN: isize = 25;
const SELECT_ALL: isize = 26;
const DELETE: isize = 27;
const FIND_REPLACE: isize = 28;
const MODE: isize = 30;
const PRINT_LAYOUT: isize = 31;
const RULER: isize = 32;
const OUTLINE: isize = 33;
const NONPRINTING: isize = 34;
const FULLSCREEN: isize = 35;
const IMAGE: isize = 40;
const HRULE: isize = 42;
const DATE: isize = 43;
const CHECKBOX: isize = 44;
const SPECIAL: isize = 45;
const LINK: isize = 47;
const COMMENT: isize = 48;
const TOC: isize = 49;
const BOLD: isize = 60;
const ITALIC: isize = 61;
const UNDERLINE: isize = 62;
const STRIKE: isize = 63;
const SUPER: isize = 64;
const SUB: isize = 65;
const SIZE_UP: isize = 66;
const SIZE_DOWN: isize = 67;
const CASE: isize = 68;
const STYLE: isize = 69;
const ALIGN: isize = 70;
const INDENT_MORE: isize = 71;
const INDENT_LESS: isize = 72;
const SPACING: isize = 73;
const SPACE_BEFORE: isize = 74;
const SPACE_AFTER: isize = 75;
const LIST: isize = 76;
const TABLE_OP: isize = 77;
const CLEAR: isize = 78;
const CUSTOM_SPACING: isize = 79;
const LIST_STYLE: isize = 80;
const SPELL_NOW: isize = 90;
const SPELL_TYPING: isize = 91;
const GRAMMAR: isize = 92;
const WORD_COUNT: isize = 93;
const DICTIONARY: isize = 94;
const PREFS: isize = 95;
const SHORTCUTS: isize = 96;
const ZOOM: isize = 100;
pub const FONT_MORE: isize = 102;
const SIZE: isize = 103;
const TEXT_COLOUR: isize = 104;
const HIGHLIGHT: isize = 105;

pub fn tag_of(code: &str, arg: isize) -> isize {
    t(
        match code {
            "zoom" => ZOOM,
            "style" => STYLE,
            "spacing" => SPACING,
            "size" => SIZE,
            "list_style" => LIST_STYLE,
            "font_more" => FONT_MORE,
            "text_colour" => TEXT_COLOUR,
            "highlight" => HIGHLIGHT,
            _ => 0,
        },
        arg,
    )
}

/// One entry of a menu.
pub enum Node {
    Item(Item),
    Sub(String, Vec<Node>),
    Sep,
    /// The table size picker (10 x 10), as a view in the menu.
    Table,
}

pub struct Item {
    pub title: String,
    pub tag: isize,
    pub key: &'static str,
    pub shift: bool,
    pub opt: bool,
    pub checked: bool,
    pub enabled: bool,
}

fn it(title: &str, tag: isize) -> Node {
    Node::Item(Item { title: title.to_owned(), tag, key: "", shift: false, opt: false, checked: false, enabled: true })
}

impl Node {
    fn key(mut self, key: &'static str, shift: bool, opt: bool) -> Node {
        if let Node::Item(i) = &mut self {
            (i.key, i.shift, i.opt) = (key, shift, opt);
        }
        self
    }

    fn on(mut self, checked: bool) -> Node {
        if let Node::Item(i) = &mut self {
            i.checked = checked;
        }
        self
    }

    fn when(mut self, enabled: bool) -> Node {
        if let Node::Item(i) = &mut self {
            i.enabled = enabled;
        }
        self
    }
}

fn sub(title: &str, nodes: Vec<Node>) -> Node {
    Node::Sub(title.to_owned(), nodes)
}

pub const MENUS: [&str; 7] = ["File", "Edit", "View", "Insert", "Format", "Tools", "Help"];

/// The items of the align menu (also the toolbar's).
pub fn align_nodes() -> Vec<Node> {
    vec![
        it("Left", t(ALIGN, 0)).key("l", true, false),
        it("Centre", t(ALIGN, 1)).key("e", true, false),
        it("Right", t(ALIGN, 2)).key("r", true, false),
        it("Justified", t(ALIGN, 3)).key("j", true, false),
    ]
}

/// Line spacing choices (also the toolbar's).
pub fn spacing_nodes(ed: Option<&Editor>) -> Vec<Node> {
    let mut v: Vec<Node> = SPACINGS.iter().enumerate().map(|(i, (n, _))| it(n, t(SPACING, i as isize))).collect();
    v.push(Node::Sep);
    v.push(it(if ed.is_some_and(format::space_before) { "Remove space before paragraph" } else { "Add space before paragraph" }, t(SPACE_BEFORE, 0)));
    v.push(it(if ed.is_some_and(format::space_after) { "Remove space after paragraph" } else { "Add space after paragraph" }, t(SPACE_AFTER, 0)));
    v.push(Node::Sep);
    v.push(it("Custom spacing", t(CUSTOM_SPACING, 0)));
    v
}

/// The style menu's items.
pub fn style_nodes(ed: &Editor) -> Vec<Node> {
    let now = format::style_of_selection(ed);
    let keys = ["0", "", "", "1", "2", "3", "4"];
    Style::ALL
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let n = it(s.name(), t(STYLE, i as isize)).on(now == s);
            if keys[i].is_empty() { n } else { n.key(keys[i], false, true) }
        })
        .collect()
}

/// One size preset of the size dropdown.
pub fn size_node(pt: u32) -> Node {
    it(&pt.to_string(), t(SIZE, pt as isize))
}

/// Bulleted and numbered list styles.
pub fn list_style_nodes() -> Vec<Node> {
    format::LIST_STYLES.iter().enumerate().map(|(i, (n, _))| it(n, t(LIST_STYLE, i as isize))).collect()
}

/// The spelling languages the system offers (code, name).
pub fn languages() -> Vec<(String, String)> {
    // SAFETY: NSSpellChecker's language list, and NSLocale's names for the codes.
    unsafe {
        let sc: Retained<AnyObject> = msg_send![objc2::class!(NSSpellChecker), sharedSpellChecker];
        let list: Retained<objc2_foundation::NSArray<NSString>> = msg_send![&*sc, availableLanguages];
        let loc: Retained<AnyObject> = msg_send![objc2::class!(NSLocale), currentLocale];
        list.iter()
            .take(60)
            .map(|c| {
                let name: Option<Retained<NSString>> = msg_send![&*loc, localizedStringForLocaleIdentifier: &*c];
                (c.to_string(), name.map_or_else(|| c.to_string(), |n| n.to_string()))
            })
            .collect()
    }
}

/// The menu named `name` as data.
pub fn spec(ed: &Editor, name: &str) -> Vec<Node> {
    let has_sel = ed.text.selectedRange().length > 0;
    match name {
        "File" => {
            // SAFETY: NSSpellChecker's current language.
            let here: String = unsafe {
                let sc: Retained<AnyObject> = msg_send![objc2::class!(NSSpellChecker), sharedSpellChecker];
                let l: Retained<NSString> = msg_send![&*sc, language];
                l.to_string()
            };
            vec![
                sub("New", vec![it("Document", t(NEW, 0)), it("From template gallery", t(TEMPLATES, 0))]),
                it("Open", t(OPEN, 0)).key("o", false, false),
                it("Make a copy", t(COPY_DOC, 0)),
                Node::Sep,
                sub("Share", vec![it("Share with others", t(SHARE, 0))]),
                sub("Email", vec![it("Email this file", t(EMAIL, 0))]),
                sub("Download", DOWNLOADS.iter().enumerate().map(|(i, (n, _))| it(n, t(DOWNLOAD, i as isize))).collect()),
                Node::Sep,
                it("Rename", t(RENAME, 0)),
                it("Move to trash", t(TRASH, 0)),
                Node::Sep,
                sub("Version history", vec![it("Name current version", t(NAME_VERSION, 0)), it("See version history", t(SEE_VERSIONS, 0)).key("h", true, true)]),
                Node::Sep,
                it("Details", t(DETAILS, 0)),
                sub("Language", languages().iter().enumerate().map(|(i, (c, n))| it(n, t(LANGUAGE, i as isize)).on(*c == here)).collect()),
                Node::Sep,
                it("Page setup", t(PAGE_SETUP, 0)),
                it("Print preview", t(PREVIEW, 0)),
                it("Print", t(PRINT, 0)).key("p", false, false),
            ]
        }
        "Edit" => vec![
            it("Undo", t(UNDO, 0)).key("z", false, false),
            it("Redo", t(REDO, 0)).key("y", false, false),
            Node::Sep,
            it("Cut", t(CUT, 0)).key("x", false, false).when(has_sel),
            it("Copy", t(COPY, 0)).key("c", false, false).when(has_sel),
            it("Paste", t(PASTE, 0)).key("v", false, false),
            it("Paste without formatting", t(PASTE_PLAIN, 0)).key("v", true, false),
            Node::Sep,
            it("Select all", t(SELECT_ALL, 0)).key("a", false, false),
            it("Delete", t(DELETE, 0)).when(has_sel),
            Node::Sep,
            it("Find and replace", t(FIND_REPLACE, 0)).key("h", true, false),
        ],
        "View" => vec![
            sub("Mode", vec![it("Editing", t(MODE, 0)).on(!ed.viewing()), it("Viewing", t(MODE, 1)).on(ed.viewing())]),
            sub("Comments", vec![it(if ed.comments_shown() { "Hide comments" } else { "Show comments" }, t(COMMENTS_VIEW, 0))]),
            Node::Sep,
            it("Show print layout", t(PRINT_LAYOUT, 0)).on(ed.print_layout()),
            it("Show ruler", t(RULER, 0)).on(ed.ruler_shown()),
            it("Show outline", t(OUTLINE, 0)).on(ed.outline_shown()),
            it("Show non-printing characters", t(NONPRINTING, 0)).key("p", true, false).on(ed.nonprinting()),
            Node::Sep,
            it("Full screen", t(FULLSCREEN, 0)),
        ],
        "Insert" => vec![
            sub("Image", vec![it("Upload from computer", t(IMAGE, 0)), it("By URL", t(IMAGE_URL, 0))]),
            sub("Table", vec![Node::Table]),
            sub(
                "Building blocks",
                vec![it("Meeting notes", t(BLOCK, 0)), it("Email draft", t(BLOCK, 1)), it("Date", t(DATE, 0)), it("Checkbox list", t(CHECKBOX, 0))],
            ),
            it("Link", t(LINK, 0)).key("k", false, false),
            sub("Symbols", vec![it("Special characters", t(SPECIAL, 0)), it("Emoji", t(EMOJI, 0))]),
            Node::Sep,
            it("Horizontal line", t(HRULE, 0)),
            sub("Break", vec![it("Page break", t(PAGE_BREAK, 0)).key("\r", false, false)]),
            sub(
                "Page elements",
                vec![it("Page numbers", t(PAGE_NUMS, 0)).on(ed.extra.borrow().page_numbers), it("Headers", t(HEADERS, 0)), it("Footers", t(HEADERS, 1)), it("Table of contents", t(TOC, 0))],
            ),
            Node::Sep,
            it("Comment", t(COMMENT, 0)).key("m", false, true),
        ],
        "Format" => {
            let in_table = format::in_table(ed);
            vec![
                sub(
                    "Text",
                    vec![
                        it("Bold", t(BOLD, 0)).key("b", false, false).on(format::is_bold(ed)),
                        it("Italic", t(ITALIC, 0)).key("i", false, false).on(format::is_italic(ed)),
                        it("Underline", t(UNDERLINE, 0)).key("u", false, false).on(format::is_underline(ed)),
                        it("Strikethrough", t(STRIKE, 0)).key("x", true, false).on(format::is_strike(ed)),
                        it("Superscript", t(SUPER, 0)).key(".", false, false).on(format::is_script(ed, true)),
                        it("Subscript", t(SUB, 0)).key(",", false, false).on(format::is_script(ed, false)),
                        Node::Sep,
                        sub("Size", vec![it("Increase font size", t(SIZE_UP, 0)).key(".", true, false), it("Decrease font size", t(SIZE_DOWN, 0)).key(",", true, false)]),
                        sub("Capitalisation", vec![it("lowercase", t(CASE, 0)), it("UPPERCASE", t(CASE, 1)), it("Title Case", t(CASE, 2))]),
                    ],
                ),
                sub("Paragraph styles", style_nodes(ed)),
                sub(
                    "Align & indent",
                    {
                        let mut v = align_nodes();
                        v.push(Node::Sep);
                        v.push(it("Increase indent", t(INDENT_MORE, 0)).key("]", false, false));
                        v.push(it("Decrease indent", t(INDENT_LESS, 0)).key("[", false, false));
                        v.push(Node::Sep);
                        v.push(it("Indentation options", t(INDENT_OPTS, 0)));
                        v
                    },
                ),
                sub("Line & paragraph spacing", spacing_nodes(Some(ed))),
                sub(
                    "Bullets & numbering",
                    vec![
                        it("Bulleted list", t(LIST, 1)).key("8", true, false).on(format::list_kind_of_caret(ed) == Some(ListKind::Bullet)),
                        it("Numbered list", t(LIST, 0)).key("7", true, false).on(format::list_kind_of_caret(ed) == Some(ListKind::Number)),
                        it("Checklist", t(LIST, 2)).key("9", true, false).on(format::is_checklist(ed)),
                        sub("List options", list_style_nodes()),
                    ],
                ),
                Node::Sep,
                it("Headers & footers", t(HEADERS, 0)),
                it("Page numbers", t(PAGE_NUMS, 0)).on(ed.extra.borrow().page_numbers),
                it("Page orientation", t(ORIENT, 0)),
                it(if ed.print_layout() { "Switch to Pageless format" } else { "Switch to Print layout" }, t(PAGELESS, 0)),
                Node::Sep,
                sub(
                    "Table",
                    vec![
                        it("Insert row above", t(TABLE_OP, 0)).when(in_table),
                        it("Insert row below", t(TABLE_OP, 1)).when(in_table),
                        it("Insert column left", t(TABLE_OP, 2)).when(in_table),
                        it("Insert column right", t(TABLE_OP, 3)).when(in_table),
                        Node::Sep,
                        it("Delete row", t(TABLE_OP, 4)).when(in_table),
                        it("Delete column", t(TABLE_OP, 5)).when(in_table),
                        it("Delete table", t(TABLE_OP, 6)).when(in_table),
                    ],
                ),
                sub("Image", vec![it("Replace image", t(IMG_REPLACE, 0)), it("Reset image size", t(IMG_RESET, 0))]),
                Node::Sep,
                it("Clear formatting", t(CLEAR, 0)).key("\\", false, false),
            ]
        }
        "Tools" => vec![
            sub(
                "Spelling and grammar",
                vec![
                    it("Spelling and grammar check", t(SPELL_NOW, 0)).key("x", false, true),
                    it("Show spelling suggestions", t(SPELL_TYPING, 0)).on(ed.text.isContinuousSpellCheckingEnabled()),
                    it("Show grammar suggestions", t(GRAMMAR, 0)).on(ed.text.isGrammarCheckingEnabled()),
                ],
            ),
            it("Word count", t(WORD_COUNT, 0)).key("c", true, false),
            it("Dictionary", t(DICTIONARY, 0)).key("y", true, false),
            Node::Sep,
            it("Preferences", t(PREFS, 0)),
        ],
        _ => vec![
            it("Search the menus", t(SEARCH, 0)).key("/", false, true),
            Node::Sep,
            it("Docs Help", t(HELP_DOCS, 0)),
            it("Keyboard shortcuts", t(SHORTCUTS, 0)).key("/", false, false),
        ],
    }
}

/// The titles of a menu in order, submenu items indented with ">" and separators as "-".
pub fn titles(nodes: &[Node], depth: usize) -> Vec<String> {
    let pad = ">".repeat(depth);
    let mut out = Vec::new();
    for n in nodes {
        match n {
            Node::Item(i) => out.push(format!("{pad}{}", i.title)),
            Node::Sub(s, inner) => {
                out.push(format!("{pad}{s}"));
                out.extend(titles(inner, depth + 1));
            }
            Node::Sep => out.push(format!("{pad}-")),
            Node::Table => out.push(format!("{pad}[table size]")),
        }
    }
    out
}

// MARK: - The colour and table grid view

type Pick = Box<dyn Fn(usize, usize)>;

pub struct GridIvars {
    cols: usize,
    rows: usize,
    cell: f64,
    colours: Vec<u32>,
    hover: Cell<Option<(usize, usize)>>,
    pick: RefCell<Option<Pick>>,
}

define_class!(
    /// A grid in a menu: the table size picker or the colour palette.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocGrid"]
    #[ivars = GridIvars]
    pub struct GridView;

    impl GridView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _d: NSRect) {
            let iv = self.ivars();
            let hov = iv.hover.get();
            for r in 0..iv.rows {
                for c in 0..iv.cols {
                    let rect = self.cell_rect(r, c);
                    let on = hov.is_some_and(|(hr, hc)| if iv.colours.is_empty() { r <= hr && c <= hc } else { (r, c) == (hr, hc) });
                    if iv.colours.is_empty() {
                        hex(if on { 0xd2e3fc } else { 0xffffff }).setFill();
                        NSBezierPath::fillRect(rect);
                        hex(if on { 0x1a73e8 } else { 0xc7c7c7 }).setStroke();
                        NSBezierPath::strokeRect(rect);
                    } else {
                        hex(iv.colours[r * iv.cols + c]).setFill();
                        NSBezierPath::fillRect(rect);
                        hex(if on { 0x1a73e8 } else { 0xdadce0 }).setStroke();
                        let p = NSBezierPath::bezierPathWithRect(rect);
                        p.setLineWidth(if on { 2.0 } else { 1.0 });
                        p.stroke();
                    }
                }
            }
            if iv.colours.is_empty()
                && let Some((r, c)) = hov
            {
                let label = NSString::from_str(&format!("{} \u{00d7} {}", c + 1, r + 1));
                // SAFETY: plain string drawing in the current context.
                unsafe {
                    let _: () = msg_send![&*label, drawAtPoint: NSPoint::new(8.0, self.bounds().size.height - 18.0), withAttributes: std::ptr::null::<AnyObject>()];
                }
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, e: &NSEvent) {
            self.ivars().hover.set(self.cell_at(e));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, e: &NSEvent) {
            self.ivars().hover.set(self.cell_at(e));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &NSEvent) {
            self.ivars().hover.set(None);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            self.ivars().hover.set(self.cell_at(e));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, e: &NSEvent) {
            if let Some((r, c)) = self.cell_at(e) {
                if let Some(item) = self.enclosingMenuItem() {
                    // SAFETY: plain menu navigation.
                    let mut m = unsafe { item.menu() };
                    while let Some(p) = m.as_ref().and_then(|m| unsafe { m.supermenu() }) {
                        m = Some(p);
                    }
                    if let Some(m) = m {
                        m.cancelTracking();
                    }
                }
                if let Some(f) = &*self.ivars().pick.borrow() {
                    f(r, c);
                }
            }
        }
    }
);

impl GridView {
    fn cell_rect(&self, r: usize, c: usize) -> NSRect {
        let s = self.ivars().cell;
        NSRect::new(NSPoint::new(8.0 + c as f64 * (s + 3.0), 8.0 + r as f64 * (s + 3.0)), NSSize::new(s, s))
    }

    fn cell_at(&self, e: &NSEvent) -> Option<(usize, usize)> {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        let iv = self.ivars();
        let step = iv.cell + 3.0;
        let (x, y) = ((p.x - 8.0) / step, (p.y - 8.0) / step);
        (x >= 0.0 && y >= 0.0 && (x as usize) < iv.cols && (y as usize) < iv.rows).then_some((y as usize, x as usize))
    }

    /// The table picker (`colours` empty) or a colour grid; `pick(row, column)` runs on a click.
    pub fn new(mtm: objc2::MainThreadMarker, colours: Vec<u32>, pick: impl Fn(usize, usize) + 'static) -> Retained<GridView> {
        let (cols, rows, cell) = if colours.is_empty() { (10, 10, 16.0) } else { (10, 8, 18.0) };
        let extra = if colours.is_empty() { 24.0 } else { 0.0 };
        let this = Self::alloc(mtm).set_ivars(GridIvars { cols, rows, cell, colours, hover: Cell::new(None), pick: RefCell::new(Some(Box::new(pick))) });
        let size = NSSize::new(16.0 + cols as f64 * (cell + 3.0), 16.0 + rows as f64 * (cell + 3.0) + extra);
        // SAFETY: NSView's designated initialiser.
        let v: Retained<GridView> = unsafe { msg_send![super(this), initWithFrame: NSRect::new(NSPoint::ZERO, size)] };
        // SAFETY: the area is owned by the view; its owner is held weakly.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::InVisibleRect,
                Some(&*v as &AnyObject),
                None,
            )
        };
        v.addTrackingArea(&area);
        v
    }

    /// Simulates a click on a cell (for the self-test).
    pub fn click(&self, r: usize, c: usize) {
        if let Some(f) = &*self.ivars().pick.borrow() {
            f(r, c);
        }
    }
}

// MARK: - Building menus

pub(crate) fn menu_item(ed_target: &Target, mtm: objc2::MainThreadMarker, title: &str, tag: isize, key: &str, shift: bool, opt: bool) -> Retained<NSMenuItem> {
    // SAFETY: a plain menu item whose action is on `Target`, which the editor keeps alive.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(sel!(docMenuItem:)), &NSString::from_str(key))
    };
    let mut m = NSEventModifierFlags::Command;
    if shift {
        m |= NSEventModifierFlags::Shift;
    }
    if opt {
        m |= NSEventModifierFlags::Option;
    }
    item.setKeyEquivalentModifierMask(m);
    item.setTag(tag);
    // SAFETY: as above.
    unsafe { item.setTarget(Some(ed_target as &AnyObject)) };
    item
}

/// Fills `menu` from `nodes`; actions go to the editor's `docMenuItem:`.
pub fn fill(ed: &Editor, menu: &NSMenu, nodes: Vec<Node>) {
    fill_into(ed.cx.mtm, &ed.target, menu, nodes);
}

/// The colour grid of a text colour or highlight menu.
pub fn colour_grid(mtm: objc2::MainThreadMarker, tab: uuid::Uuid, highlight: bool) -> Retained<GridView> {
    let flat: Vec<u32> = palette().iter().flatten().copied().collect();
    GridView::new(mtm, flat, move |r, c| {
        crate::later(0, move || {
            if let Some(e) = crate::features::docs::editor_of(tab) {
                let colour = Some(hex(palette()[r][c]));
                if highlight { format::set_highlight(&e, colour) } else { format::set_text_color(&e, colour) }
                e.focus();
                toolbar::sync(&e);
            }
        });
    })
}

/// [`fill`] for a menu built before its editor exists (the toolbar's): items act through `target`.
pub fn fill_into(mtm: objc2::MainThreadMarker, target: &Target, menu: &NSMenu, nodes: Vec<Node>) {
    let tab = target.tab_id();
    for n in nodes {
        match n {
            Node::Item(i) => {
                let item = menu_item(target, mtm, &i.title, i.tag, i.key, i.shift, i.opt);
                item.setState(isize::from(i.checked));
                item.setEnabled(i.enabled);
                menu.addItem(&item);
            }
            Node::Sub(title, inner) => {
                let item = menu_item(target, mtm, &title, 0, "", false, false);
                // SAFETY: a submenu entry has no action of its own.
                unsafe { item.setAction(None) };
                let m = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&title));
                m.setAutoenablesItems(false);
                fill_into(mtm, target, &m, inner);
                item.setSubmenu(Some(&m));
                menu.addItem(&item);
            }
            Node::Sep => menu.addItem(&NSMenuItem::separatorItem(mtm)),
            Node::Table => {
                let grid = GridView::new(mtm, Vec::new(), move |r, c| {
                    crate::later(0, move || {
                        if let Some(e) = crate::features::docs::editor_of(tab) {
                            format::insert_table(&e, r + 1, c + 1);
                            e.focus();
                        }
                    });
                });
                let item = NSMenuItem::new(mtm);
                item.setView(Some(&grid));
                menu.addItem(&item);
            }
        }
    }
}

/// A menu of `nodes` for the editor.
pub fn build(ed: &Editor, title: &str, nodes: Vec<Node>) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(ed.cx.mtm), &NSString::from_str(title));
    menu.setAutoenablesItems(false);
    fill(ed, &menu, nodes);
    menu
}

/// Pops up the header menu `index` under `button`.
pub fn open(ed: &Rc<Editor>, index: usize, button: &NSView) {
    let name = MENUS.get(index).copied().unwrap_or("File");
    let menu = build(ed, name, spec(ed, name));
    let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, 0.0), Some(button));
}

// MARK: - Keys

/// A shortcut shown in a menu that the doc handles itself (the text view is first responder).
pub fn key(ed: &Rc<Editor>, event: &NSEvent) -> bool {
    let mods = event.modifierFlags() & (NSEventModifierFlags::Command | NSEventModifierFlags::Option | NSEventModifierFlags::Control | NSEventModifierFlags::Shift);
    if !mods.contains(NSEventModifierFlags::Command) || mods.contains(NSEventModifierFlags::Control) {
        return false;
    }
    let shift = mods.contains(NSEventModifierFlags::Shift);
    let opt = mods.contains(NSEventModifierFlags::Option);
    let raw = event.charactersIgnoringModifiers().map(|c| c.to_string().to_lowercase()).unwrap_or_default();
    let ch = match raw.as_str() {
        ">" => ".",
        "<" => ",",
        "&" => "7",
        "*" => "8",
        "(" => "9",
        "?" => "/",
        "|" => "\\",
        "}" => "]",
        "{" => "[",
        ":" => ";",
        o => o,
    }
    .to_owned();
    // Cut, copy, paste, select all, open and print belong to the responder chain and the app menu.
    if !shift && !opt && ["x", "c", "v", "a", "o", "p", "z"].contains(&ch.as_str()) {
        return false;
    }
    for name in MENUS {
        if let Some(tag) = find_key(&spec(ed, name), &ch, shift, opt) {
            act(ed, tag);
            return true;
        }
    }
    false
}

fn find_key(nodes: &[Node], ch: &str, shift: bool, opt: bool) -> Option<isize> {
    nodes.iter().find_map(|n| match n {
        Node::Item(i) if !i.key.is_empty() && i.key == ch && i.shift == shift && i.opt == opt && i.enabled => Some(i.tag),
        Node::Sub(_, inner) => find_key(inner, ch, shift, opt),
        _ => None,
    })
}

// MARK: - Actions

fn confirm_title(ed: &Editor) -> String {
    let t = ed.meta.borrow().title.clone();
    if t.trim().is_empty() { "Untitled doc".into() } else { t }
}

/// Runs the menu item with `tag`.
pub fn act(ed: &Rc<Editor>, tag: isize) {
    let cx = ed.cx.clone();
    let (code, arg) = ((tag - 10_000) / 1000, (tag - 10_000) % 1000);
    let tv = &ed.text;
    let nil = std::ptr::null::<AnyObject>();
    match code {
        NEW => {
            crate::features::dispatch_action(&cx, crate::features::docs::NEW);
        }
        TEMPLATES => {
            crate::features::dispatch_action(&cx, crate::features::docs::HOME);
        }
        OPEN => crate::features::docs::header::import_panel(ed),
        COPY_DOC => {
            let title = format!("Copy of {}", confirm_title(ed));
            store::new_doc_from(&cx, &ed.text_copy(), &title);
        }
        SHARE => toolbar::share(ed),
        DOWNLOAD => {
            if let Some((_, f)) = DOWNLOADS.get(arg as usize) {
                export::export_doc(&cx, &ed.export_copy(), &confirm_title(ed), *f);
            }
        }
        RENAME => {
            if let Some(w) = tv.window() {
                w.makeFirstResponder(Some(&ed.header.title));
                // SAFETY: selects the title's text.
                unsafe { ed.header.title.selectText(None) };
            }
            return;
        }
        MOVE_TO => {
            let id = cx.controller.borrow().tree().ordered_spaces().get(arg as usize).map(|s| s.id.to_string());
            if let Some(id) = id {
                ed.meta.borrow_mut().space = id;
                store::save_meta(&cx, ed.doc, &ed.meta.borrow());
                crate::features::docs::sidebar::refresh_all();
            }
        }
        TRASH => crate::features::docs::home_view::delete_sheet(ed.window, ed.doc, &confirm_title(ed)),
        NAME_VERSION => name_version_sheet(ed),
        SEE_VERSIONS => versions::show(ed),
        DETAILS => details_sheet(ed),
        PAGE_SETUP => page_setup_sheet(ed),
        PRINT => ed.print(),
        UNDO => tv.undoManager().iter().for_each(|u| u.undo()),
        REDO => tv.undoManager().iter().for_each(|u| u.redo()),
        CUT => unsafe { msg_send![&*ed.text, cut: nil] },
        COPY => unsafe { msg_send![&*ed.text, copy: nil] },
        PASTE => unsafe { msg_send![&*ed.text, paste: nil] },
        PASTE_PLAIN => {
            format::paste_plain_from(ed, &objc2_app_kit::NSPasteboard::generalPasteboard());
        }
        SELECT_ALL => unsafe { msg_send![&*ed.text, selectAll: nil] },
        DELETE => unsafe { msg_send![&*ed.text, delete: nil] },
        FIND_REPLACE => find_replace_sheet(ed),
        MODE => ed.set_viewing(arg == 1),
        PRINT_LAYOUT => ed.set_print_layout(!ed.print_layout()),
        RULER => ed.show_ruler(!ed.ruler_shown()),
        OUTLINE => ed.show_outline(!ed.outline_shown()),
        NONPRINTING => ed.set_nonprinting(!ed.nonprinting()),
        FULLSCREEN => {
            if let Some(b) = crate::features::window::for_context(&cx) {
                b.window.toggleFullScreen(None);
            }
        }
        IMAGE => toolbar::image_panel(ed),
        HRULE => format::insert_hrule(ed, ed.geom().col()),
        DATE => {
            let f = objc2_foundation::NSDateFormatter::new();
            f.setDateStyle(objc2_foundation::NSDateFormatterStyle::MediumStyle);
            format::insert_plain(ed, &f.stringFromDate(&objc2_foundation::NSDate::now()).to_string());
        }
        CHECKBOX => format::toggle_checklist(ed),
        SPECIAL => {
            let app = objc2_app_kit::NSApplication::sharedApplication(cx.mtm);
            // SAFETY: opens the system character viewer.
            unsafe {
                let _: () = msg_send![&*app, orderFrontCharacterPalette: nil];
            }
            return;
        }
        LINK => toolbar::link_sheet(ed),
        COMMENT => comments::add_sheet(ed),
        TOC => format::insert_toc(ed),
        BOLD => format::toggle_trait(ed, objc2_app_kit::NSFontTraitMask::BoldFontMask),
        ITALIC => format::toggle_trait(ed, objc2_app_kit::NSFontTraitMask::ItalicFontMask),
        UNDERLINE => format::toggle_underline(ed),
        STRIKE => format::toggle_strike(ed),
        SUPER => format::toggle_script(ed, true),
        SUB => format::toggle_script(ed, false),
        SIZE_UP => toolbar::act(ed, toolbar::SIZE_UP),
        SIZE_DOWN => toolbar::act(ed, toolbar::SIZE_DOWN),
        CASE => format::set_capitalisation(ed, [Case::Lower, Case::Upper, Case::Title][(arg as usize).min(2)]),
        STYLE => format::set_style(ed, Style::ALL.get(arg as usize).copied().unwrap_or(Style::Normal)),
        ALIGN => format::set_alignment(ed, [NSTextAlignment::Left, NSTextAlignment::Center, NSTextAlignment::Right, NSTextAlignment::Justified][(arg as usize).min(3)]),
        INDENT_MORE => format::indent(ed, 1),
        INDENT_LESS => format::indent(ed, -1),
        SPACING => format::set_line_spacing(ed, SPACINGS.get(arg as usize).map_or(1.15, |s| s.1)),
        SPACE_BEFORE => format::toggle_space(ed, false),
        SPACE_AFTER => format::toggle_space(ed, true),
        CUSTOM_SPACING => spacing_sheet(ed),
        LIST => match arg {
            0 => format::toggle_list(ed, ListKind::Number),
            1 => format::toggle_list(ed, ListKind::Bullet),
            _ => format::toggle_checklist(ed),
        },
        LIST_STYLE => {
            if let Some((_, s)) = format::LIST_STYLES.get(arg as usize) {
                format::set_list_style(ed, *s);
            }
        }
        TABLE_OP => {
            let op = [TableOp::RowAbove, TableOp::RowBelow, TableOp::ColLeft, TableOp::ColRight, TableOp::DeleteRow, TableOp::DeleteCol, TableOp::DeleteTable];
            if let Some(o) = op.get(arg as usize) {
                format::table_op(ed, *o);
            }
        }
        CLEAR => format::clear_formatting(ed),
        SPELL_NOW => {
            // SAFETY: the text view's own spelling panel action.
            unsafe {
                let _: () = msg_send![&*ed.text, showGuessPanel: nil];
            }
            return;
        }
        SPELL_TYPING => tv.setContinuousSpellCheckingEnabled(!tv.isContinuousSpellCheckingEnabled()),
        GRAMMAR => tv.setGrammarCheckingEnabled(!tv.isGrammarCheckingEnabled()),
        WORD_COUNT => word_count_sheet(ed),
        DICTIONARY => look_up(ed),
        PREFS => prefs_sheet(ed),
        SHORTCUTS => shortcuts_sheet(ed),
        EMAIL => {
            if let Ok((_dir, docx, _pdf)) = crate::features::docs::share::export_pair(&ed.export_copy(), &confirm_title(ed)) {
                crate::features::docs::share::compose_email(&docx, &confirm_title(ed));
            }
        }
        LANGUAGE => {
            if let Some((code, _)) = languages().get(arg as usize) {
                // SAFETY: NSSpellChecker's language setter.
                unsafe {
                    let sc: Retained<AnyObject> = msg_send![objc2::class!(NSSpellChecker), sharedSpellChecker];
                    let _: bool = msg_send![&*sc, setLanguage: &*NSString::from_str(code)];
                }
            }
        }
        PREVIEW => ed.print(),
        COMMENTS_VIEW => ed.show_comments(!ed.comments_shown()),
        IMAGE_URL => image_url_sheet(ed),
        PAGE_BREAK => page_break(ed),
        BLOCK => format::insert_plain(
            ed,
            if arg == 0 {
                "Meeting notes\nDate:\nAttendees:\nAgenda:\n- \nNotes:\n- \nAction items:\n- [ ] \n"
            } else {
                "To:\nSubject:\n\nHello,\n\n\n\nBest regards,\n"
            },
        ),
        EMOJI => {
            let app = objc2_app_kit::NSApplication::sharedApplication(cx.mtm);
            // SAFETY: opens the system character viewer (emoji tab).
            unsafe {
                let _: () = msg_send![&*app, orderFrontCharacterPalette: nil];
            }
            return;
        }
        PAGE_NUMS => {
            let x = ed.extra.borrow().clone();
            ed.set_header_footer(&x.header, &x.footer, !x.page_numbers);
        }
        HEADERS => header_footer_sheet(ed),
        ORIENT => orientation_sheet(ed),
        PAGELESS => ed.set_print_layout(!ed.print_layout()),
        INDENT_OPTS => indent_sheet(ed),
        IMG_REPLACE => toolbar::image_panel(ed),
        IMG_RESET => format::reset_image_size(ed),
        SEARCH => search_sheet(ed),
        HELP_DOCS => help_sheet(ed),
        ZOOM => {
            zoom::apply(ed, arg as usize);
        }
        FONT_MORE => {
            let fm = objc2_app_kit::NSFontManager::sharedFontManager(cx.mtm);
            // SAFETY: opens the system font panel.
            unsafe { fm.orderFrontFontPanel(None) };
            return;
        }
        SIZE => format::set_font_size(ed, arg as f64),
        TEXT_COLOUR | HIGHLIGHT => colour_item(ed, code == HIGHLIGHT, arg),
        _ => {}
    }
    if !matches!(code, NEW | OPEN | PRINT | PREVIEW | EMAIL | IMAGE_URL | HEADERS | ORIENT | INDENT_OPTS | SEARCH | HELP_DOCS | IMG_REPLACE | FIND_REPLACE | WORD_COUNT | SHORTCUTS | PAGE_SETUP | DETAILS | PREFS) {
        ed.focus();
    }
    toolbar::sync(ed);
}

thread_local! {
    /// Whether the colour panel's next colour is a highlight.
    static PANEL_HIGHLIGHT: Cell<bool> = const { Cell::new(false) };
}

/// Text colour or highlight item: 0 automatic or none, 1 custom (the colour panel).
fn colour_item(ed: &Rc<Editor>, highlight: bool, arg: isize) {
    match arg {
        0 => {
            if highlight { format::set_highlight(ed, None) } else { format::set_text_color(ed, None) }
        }
        _ => {
            PANEL_HIGHLIGHT.with(|p| p.set(highlight));
            // SAFETY: the shared colour panel calls `docColor:` on the target with itself as sender.
            unsafe {
                let panel: Retained<AnyObject> = msg_send![objc2::class!(NSColorPanel), sharedColorPanel];
                let _: () = msg_send![&*panel, setTarget: &*ed.target];
                let _: () = msg_send![&*panel, setAction: sel!(docColor:)];
                let _: () = msg_send![&*panel, makeKeyAndOrderFront: std::ptr::null::<AnyObject>()];
            }
        }
    }
}

/// The colour panel chose a colour.
pub fn colour_chosen(ed: &Rc<Editor>, sender: Option<&AnyObject>) {
    let Some(s) = sender else { return };
    // SAFETY: the sender is the NSColorPanel.
    let c: Retained<objc2_app_kit::NSColor> = unsafe { msg_send![s, color] };
    if PANEL_HIGHLIGHT.with(Cell::get) { format::set_highlight(ed, Some(c)) } else { format::set_text_color(ed, Some(c)) }
    toolbar::sync(ed);
}

// MARK: - Edit helpers

/// Replaces every match of `find` with `with`; the count. Matches case only when `match_case`.
pub fn replace_all(ed: &Editor, find: &str, with: &str, match_case: bool) -> usize {
    let Some(st) = format::storage_of_view(&ed.text) else { return 0 };
    if find.is_empty() {
        return 0;
    }
    let hay = st.string();
    let needle = NSString::from_str(find);
    let opts = if match_case { objc2_foundation::NSStringCompareOptions::empty() } else { objc2_foundation::NSStringCompareOptions::CaseInsensitiveSearch };
    let mut found = Vec::new();
    let mut from = 0;
    while from < hay.length() {
        let r = hay.rangeOfString_options_range(&needle, opts, NSRange::new(from, hay.length() - from));
        if r.length == 0 {
            break;
        }
        found.push(r);
        from = r.location + r.length;
    }
    if found.is_empty() || !format::begin(ed, NSRange::new(0, st.length())) {
        return 0;
    }
    st.beginEditing();
    for r in found.iter().rev() {
        st.replaceCharactersInRange_withString(*r, &NSString::from_str(with));
    }
    st.endEditing();
    format::done(ed);
    found.len()
}

/// Replaces the next match after the selection (wrapping round); true when there was one.
pub fn replace_next(ed: &Editor, find: &str, with: &str, match_case: bool) -> bool {
    let Some(st) = format::storage_of_view(&ed.text) else { return false };
    let hay = st.string();
    let sel = ed.text.selectedRange();
    let start = sel.location + sel.length;
    let opts = if match_case { objc2_foundation::NSStringCompareOptions::empty() } else { objc2_foundation::NSStringCompareOptions::CaseInsensitiveSearch };
    let needle = NSString::from_str(find);
    let mut r = hay.rangeOfString_options_range(&needle, opts, NSRange::new(start.min(hay.length()), hay.length() - start.min(hay.length())));
    if r.length == 0 {
        r = hay.rangeOfString_options_range(&needle, opts, NSRange::new(0, hay.length()));
    }
    if r.length == 0 || !format::begin(ed, r) {
        return false;
    }
    st.replaceCharactersInRange_withString(r, &NSString::from_str(with));
    format::done(ed);
    ed.text.setSelectedRange(NSRange::new(r.location, with.encode_utf16().count()));
    true
}

// MARK: - Sheets

fn field(w: f64, label: &str, text: &str) -> Retained<NSTextField> {
    let mtm = objc2::MainThreadMarker::new().expect("main thread");
    let f = NSTextField::textFieldWithString(&NSString::from_str(text), mtm);
    f.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(w, 24.0)));
    f.setAccessibilityLabel(Some(&NSString::from_str(label)));
    f
}

fn column(mtm: objc2::MainThreadMarker, views: &[&NSView]) -> Retained<NSStackView> {
    let s = NSStackView::new(mtm);
    s.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    s.setSpacing(8.0);
    s.setAlignment(objc2_app_kit::NSLayoutAttribute::Leading);
    for v in views {
        s.addArrangedSubview(v);
    }
    s.layoutSubtreeIfNeeded();
    let size = s.fittingSize();
    s.setFrameSize(size);
    s
}

fn caption(mtm: objc2::MainThreadMarker, text: &str) -> Retained<NSTextField> {
    NSTextField::labelWithString(&NSString::from_str(text), mtm)
}

/// A sheet with one "Done" button; `done` runs when it closes.
fn info_sheet(ed: &Editor, title: &str, accessory: &NSView, done: impl FnOnce() + 'static) {
    let alert = NSAlert::new(ed.cx.mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setAccessoryView(Some(accessory));
    let b = alert.addButtonWithTitle(&NSString::from_str("Done"));
    b.setAccessibilityLabel(Some(&NSString::from_str("Done")));
    let f = move |_r: isize| done();
    match crate::features::window::for_context(&ed.cx) {
        Some(b) => crate::features::window::sheet::alert_on(&alert, &b.window, f),
        None => crate::features::window::sheet::alert(&alert, ed.cx.mtm, f),
    }
}

fn popup(mtm: objc2::MainThreadMarker, label: &str, items: &[&str], selected: usize) -> Retained<NSPopUpButton> {
    let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(200.0, 26.0)), false);
    for i in items {
        p.addItemWithTitle(&NSString::from_str(i));
    }
    p.selectItemAtIndex(selected as isize);
    p.setAccessibilityLabel(Some(&NSString::from_str(label)));
    p
}

fn find_replace_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let find = field(260.0, "Find", &ed.text.string().substringWithRange(ed.text.selectedRange()).to_string());
    let with = field(260.0, "Replace with", "");
    let case = // SAFETY: a checkbox with no target.
    unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str("Match case"), None, None, mtm) };
    let body = column(mtm, &[&caption(mtm, "Find"), &find, &caption(mtm, "Replace with"), &with, &case]);
    let (f, w, c, tab) = (find.clone(), with.clone(), case.clone(), ed.tab);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Find and replace"));
    alert.setAccessoryView(Some(&body));
    for t in ["Replace all", "Replace", "Cancel"] {
        let b = alert.addButtonWithTitle(&NSString::from_str(t));
        b.setAccessibilityLabel(Some(&NSString::from_str(t)));
    }
    let done = move |r: isize| {
        let Some(e) = crate::features::docs::editor_of(tab) else { return };
        let (find, with, mc) = (f.stringValue().to_string(), w.stringValue().to_string(), c.state() == 1);
        let n = match r {
            1000 => replace_all(&e, &find, &with, mc),
            1001 => usize::from(replace_next(&e, &find, &with, mc)),
            _ => return,
        };
        if let Some(b) = crate::features::window::find(e.window) {
            b.toast(&if n == 0 { "No matches".to_owned() } else { format!("Replaced {n} match{}", if n == 1 { "" } else { "es" }) });
        }
        e.focus();
    };
    match crate::features::window::for_context(&ed.cx) {
        Some(b) => crate::features::window::sheet::alert_on(&alert, &b.window, done),
        None => crate::features::window::sheet::alert(&alert, mtm, done),
    }
}

fn word_count_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let (w, c, bare) = crate::features::docs::header::counts(&ed.text.string().to_string());
    let rows: Vec<Retained<NSTextField>> = [("Pages", ed.pages().to_string()), ("Words", w.to_string()), ("Characters", c.to_string()), ("Characters excluding spaces", bare.to_string())]
        .iter()
        .map(|(k, v)| caption(mtm, &format!("{k}:  {v}")))
        .collect();
    // SAFETY: a checkbox with no target.
    let check = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str("Display word count while typing"), None, None, mtm) };
    check.setState(isize::from(ed.words_shown()));
    let mut views: Vec<&NSView> = rows.iter().map(|r| &***r as &NSView).collect();
    views.push(&check);
    let body = column(mtm, &views);
    let (tab, ck) = (ed.tab, check.clone());
    info_sheet(ed, "Word count", &body, move || {
        if let Some(e) = crate::features::docs::editor_of(tab) {
            e.show_words(ck.state() == 1);
            e.focus();
        }
    });
}

fn details_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let when = |ms: i64| {
        let f = objc2_foundation::NSDateFormatter::new();
        f.setDateStyle(objc2_foundation::NSDateFormatterStyle::MediumStyle);
        f.setTimeStyle(objc2_foundation::NSDateFormatterStyle::ShortStyle);
        f.stringFromDate(&objc2_foundation::NSDate::dateWithTimeIntervalSince1970(ms as f64 / 1000.0)).to_string()
    };
    let m = ed.meta.borrow().clone();
    let (w, c, _) = crate::features::docs::header::counts(&ed.text.string().to_string());
    let lines = [
        format!("Title:  {}", confirm_title(ed)),
        format!("Created:  {}", if m.created > 0 { when(m.created) } else { "Not saved yet".into() }),
        format!("Modified:  {}", if m.edited > 0 { when(m.edited) } else { "Not saved yet".into() }),
        format!("Pages:  {}", ed.pages()),
        format!("Words:  {w}"),
        format!("Characters:  {c}"),
    ];
    let labels: Vec<Retained<NSTextField>> = lines.iter().map(|l| caption(mtm, l)).collect();
    let views: Vec<&NSView> = labels.iter().map(|l| &***l as &NSView).collect();
    let body = column(mtm, &views);
    info_sheet(ed, "Details", &body, || {});
}

fn page_setup_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let m = ed.extra.borrow().clone();
    let layout = popup(mtm, "Layout", &["Pages", "Pageless"], usize::from(!ed.print_layout()));
    let orient = popup(mtm, "Orientation", &["Portrait", "Landscape"], usize::from(m.landscape));
    let paper = popup(mtm, "Paper size", &PAPERS.iter().map(|p| p.0).collect::<Vec<_>>(), PAPERS.iter().position(|p| p.1 == m.paper).unwrap_or(0));
    let inches = field(80.0, "Margins in inches", &format!("{:.2}", if m.margin == 0 { 1.0 } else { f64::from(m.margin) / 96.0 }));
    let colour = popup(mtm, "Page colour", &PAGE_COLOURS.iter().map(|p| p.0).collect::<Vec<_>>(), PAGE_COLOURS.iter().position(|p| Some(p.1) == m.page_rgb).unwrap_or(0));
    let body = column(
        mtm,
        &[&caption(mtm, "Layout"), &layout, &caption(mtm, "Orientation"), &orient, &caption(mtm, "Paper size"), &paper, &caption(mtm, "Margins (inches)"), &inches, &caption(mtm, "Page colour"), &colour],
    );
    let (l, p, o, mg, c, tab) = (layout.clone(), paper.clone(), orient.clone(), inches.clone(), colour.clone(), ed.tab);
    toolbar::sheet_alert(&ed.cx, "Page setup", "", "OK", &body, move |r| {
        if r == NSAlertFirstButtonReturn
            && let Some(e) = super_editor(tab)
        {
            let rgb = PAGE_COLOURS[c.indexOfSelectedItem().max(0) as usize].1;
            let margin = (mg.stringValue().to_string().trim().parse::<f64>().unwrap_or(1.0).clamp(0.25, 3.0) * 96.0).round() as u32;
            e.set_print_layout(l.indexOfSelectedItem() == 0);
            e.set_page(PAPERS[p.indexOfSelectedItem().max(0) as usize].1, o.indexOfSelectedItem() == 1, margin, (rgb != 0xffffff).then_some(rgb));
            e.focus();
        }
    });
}

fn super_editor(tab: uuid::Uuid) -> Option<Rc<Editor>> {
    crate::features::docs::editor_of(tab)
}

fn orientation_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let orient = popup(mtm, "Orientation", &["Portrait", "Landscape"], usize::from(ed.extra.borrow().landscape));
    let (o, tab) = (orient.clone(), ed.tab);
    toolbar::sheet_alert(&ed.cx, "Page orientation", "", "OK", &orient, move |r| {
        if r == NSAlertFirstButtonReturn
            && let Some(e) = super_editor(tab)
        {
            let x = e.extra.borrow().clone();
            e.set_page(&x.paper, o.indexOfSelectedItem() == 1, x.margin, x.page_rgb);
        }
    });
}

fn header_footer_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let x = ed.extra.borrow().clone();
    let (h, f) = (field(260.0, "Header text", &x.header), field(260.0, "Footer text", &x.footer));
    let n = {
        // SAFETY: a checkbox with no target.
        unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str("Page numbers"), None, None, mtm) }
    };
    n.setState(isize::from(x.page_numbers));
    let body = column(mtm, &[&caption(mtm, "Header"), &h, &caption(mtm, "Footer"), &f, &n]);
    let tab = ed.tab;
    toolbar::sheet_alert(&ed.cx, "Headers & footers", "", "Apply", &body, move |r| {
        if r == NSAlertFirstButtonReturn
            && let Some(e) = super_editor(tab)
        {
            e.set_header_footer(&h.stringValue().to_string(), &f.stringValue().to_string(), n.state() == 1);
        }
    });
}

fn indent_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let fields: Vec<Retained<NSTextField>> = ["Left (in)", "Right (in)", "First line (in)", "Hanging (in)"].iter().map(|l| field(80.0, l, "0")).collect();
    let mut views: Vec<Retained<NSTextField>> = Vec::new();
    for (f, l) in fields.iter().zip(["Left", "Right", "First line", "Hanging"]) {
        views.push(caption(mtm, l));
        views.push(f.clone());
    }
    let refs: Vec<&NSView> = views.iter().map(|v| &***v as &NSView).collect();
    let body = column(mtm, &refs);
    let tab = ed.tab;
    toolbar::sheet_alert(&ed.cx, "Indentation options", "Inches.", "Apply", &body, move |r| {
        if r == NSAlertFirstButtonReturn
            && let Some(e) = super_editor(tab)
        {
            let v: Vec<f64> = fields.iter().map(|f| f.stringValue().to_string().trim().parse::<f64>().unwrap_or(0.0).clamp(-3.0, 6.0) * 96.0).collect();
            format::edit_paragraphs(&e, &|s| {
                s.setHeadIndent(v[0].max(0.0));
                s.setTailIndent(-v[1].abs());
                s.setFirstLineHeadIndent((v[0] + v[2] - v[3]).max(0.0));
            });
            e.focus();
        }
    });
}

fn image_url_sheet(ed: &Rc<Editor>) {
    let f = field(300.0, "Image address", "");
    let read = f.clone();
    let tab = ed.tab;
    toolbar::sheet_alert(&ed.cx, "Insert image by URL", "", "Insert", &f, move |r| {
        if r != NSAlertFirstButtonReturn {
            return;
        }
        let Some(e) = super_editor(tab) else { return };
        let text = read.stringValue().to_string();
        let ok = objc2_foundation::NSURL::URLWithString(&NSString::from_str(text.trim()))
            .and_then(|u| objc2_foundation::NSData::dataWithContentsOfURL(&u))
            .and_then(|d| {
                let path = std::env::temp_dir().join(format!("onyx-image-{}.img", uuid::Uuid::new_v4()));
                std::fs::write(&path, d.to_vec()).ok()?;
                let done = format::insert_image(&e, &path);
                let _ = std::fs::remove_file(&path);
                done.then_some(())
            })
            .is_some();
        if !ok && let Some(b) = crate::features::window::find(e.window) {
            b.toast("Couldn't load that picture.");
        }
        e.focus();
    });
}

/// A page break: a form feed line that the paginator sizes to end its page, so the text after it
/// starts the next page and stays there when the text above changes.
fn page_break(ed: &Rc<Editor>) {
    let lead = if ed.text.selectedRange().location == 0 || ed.text.string().substringWithRange(NSRange::new(ed.text.selectedRange().location - 1, 1)).to_string() == "\n" { "" } else { "\n" };
    format::insert_plain(ed, &format!("{lead}\u{c}\n"));
    format::reset_typing_paragraph(ed);
}

/// Every enabled item of the menus: ("Format > Text > Bold", tag).
pub fn flatten(ed: &Editor) -> Vec<(String, isize)> {
    fn walk(nodes: &[Node], path: &str, out: &mut Vec<(String, isize)>) {
        for n in nodes {
            match n {
                Node::Item(i) if i.enabled => out.push((format!("{path} > {}", i.title), i.tag)),
                Node::Sub(t, inner) => walk(inner, &format!("{path} > {t}"), out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for m in MENUS {
        walk(&spec(ed, m), m, &mut out);
    }
    out
}

/// The items whose last title holds `q` (case ignored): their indexes in `all`, at most 8.
pub fn search_matches(all: &[(String, isize)], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    all.iter().enumerate().filter(|(_, (p, _))| p.rsplit(" > ").next().is_some_and(|t| t.to_lowercase().contains(&q))).map(|(i, _)| i).take(8).collect()
}

pub struct SearchIvars {
    all: Vec<(String, isize)>,
    shown: RefCell<Vec<usize>>,
    sel: Cell<usize>,
    label: Retained<NSTextField>,
}

define_class!(
    /// The search field's delegate: the matches list follows the typing and the arrow keys.
    // SAFETY: NSObject may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(objc2::runtime::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocMenuSearch"]
    #[ivars = SearchIvars]
    pub struct MenuSearch;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for MenuSearch {}

    impl MenuSearch {
        #[unsafe(method(controlTextDidChange:))]
        fn changed(&self, n: &objc2_foundation::NSNotification) {
            // SAFETY: the notification's object is the text field.
            let text: Option<Retained<NSString>> = unsafe {
                let f: Option<Retained<AnyObject>> = msg_send![n, object];
                f.map(|f| msg_send![&*f, stringValue])
            };
            let q = text.map(|t| t.to_string()).unwrap_or_default();
            *self.ivars().shown.borrow_mut() = search_matches(&self.ivars().all, &q);
            self.ivars().sel.set(0);
            self.refresh();
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, _c: &AnyObject, _t: &AnyObject, command: objc2::runtime::Sel) -> objc2::runtime::Bool {
            let n = self.ivars().shown.borrow().len();
            if n == 0 {
                return objc2::runtime::Bool::NO;
            }
            let sel = self.ivars().sel.get();
            if command == sel!(moveDown:) {
                self.ivars().sel.set((sel + 1).min(n - 1));
            } else if command == sel!(moveUp:) {
                self.ivars().sel.set(sel.saturating_sub(1));
            } else {
                return objc2::runtime::Bool::NO;
            }
            self.refresh();
            objc2::runtime::Bool::YES
        }
    }
);

impl MenuSearch {
    /// The tag of the highlighted match.
    fn chosen(&self) -> Option<isize> {
        let i = *self.ivars().shown.borrow().get(self.ivars().sel.get())?;
        self.ivars().all.get(i).map(|a| a.1)
    }

    fn refresh(&self) {
        let iv = self.ivars();
        let shown = iv.shown.borrow();
        let text: Vec<String> = shown.iter().enumerate().filter_map(|(row, i)| iv.all.get(*i).map(|a| format!("{} {}", if row == iv.sel.get() { "\u{25B8}" } else { "\u{2003}" }, a.0))).collect();
        iv.label.setStringValue(&NSString::from_str(&if text.is_empty() { "No matches yet".to_owned() } else { text.join("\n") }));
    }
}

fn search_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let f = field(340.0, "Search the menus", "");
    let label = caption(mtm, "No matches yet");
    label.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(340.0, 150.0)));
    let delegate = MenuSearch::alloc(mtm).set_ivars(SearchIvars { all: flatten(ed), shown: RefCell::new(Vec::new()), sel: Cell::new(0), label: label.clone() });
    // SAFETY: NSObject's init.
    let delegate: Retained<MenuSearch> = unsafe { msg_send![super(delegate), init] };
    // SAFETY: the delegate is kept alive by the sheet's completion handler below.
    unsafe {
        let _: () = msg_send![&*f, setDelegate: &*delegate];
    }
    let body = column(mtm, &[&f, &label]);
    let tab = ed.tab;
    toolbar::sheet_alert(&ed.cx, "Search the menus", "Type to list matching items; arrows pick one, Return runs it.", "Run", &body, move |r| {
        let _keep = &delegate;
        if r != NSAlertFirstButtonReturn {
            return;
        }
        if let Some(tag) = delegate.chosen()
            && let Some(e) = super_editor(tab)
        {
            act(&e, tag);
        }
    });
}

fn help_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let scroll = objc2_app_kit::NSScrollView::initWithFrame(objc2_app_kit::NSScrollView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(420.0, 300.0)));
    scroll.setHasVerticalScroller(true);
    let tv = objc2_app_kit::NSTextView::initWithFrame(objc2_app_kit::NSTextView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(400.0, 300.0)));
    tv.setEditable(false);
    tv.setString(&NSString::from_str("Onyx Docs\n\nYour docs are saved on this Mac and open from the Docs home. Type to write; use the toolbar or the menus above the page to format.\n\n- Use # , - or [ ] and a space to start a heading, list or checklist.\n- File > Download saves a Word, PDF, RTF, text, web page or Markdown copy.\n- Insert > Table of contents lists your headings as links.\n- Help > Search the menus finds any command by name.\n- Help > Keyboard shortcuts lists every shortcut."));
    scroll.setDocumentView(Some(&tv));
    info_sheet(ed, "Docs Help", &scroll, || {});
}

fn spacing_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let (l, b, a) = format::spacing_values(ed);
    let (fl, fb, fa) = (field(80.0, "Line spacing", &format!("{l:.2}")), field(80.0, "Space before, points", &format!("{b:.0}")), field(80.0, "Space after, points", &format!("{a:.0}")));
    let body = column(mtm, &[&caption(mtm, "Line spacing"), &fl, &caption(mtm, "Space before paragraph (pt)"), &fb, &caption(mtm, "Space after paragraph (pt)"), &fa]);
    let tab = ed.tab;
    toolbar::sheet_alert(&ed.cx, "Custom spacing", "", "Apply", &body, move |r| {
        if r == NSAlertFirstButtonReturn
            && let Some(e) = crate::features::docs::editor_of(tab)
        {
            let num = |f: &NSTextField, d: f64| f.stringValue().to_string().trim().parse::<f64>().unwrap_or(d).clamp(0.0, 10.0 * 10.0);
            format::set_spacing(&e, num(&fl, 1.15).max(0.5), num(&fb, 0.0), num(&fa, 0.0));
            e.focus();
        }
    });
}

fn name_version_sheet(ed: &Rc<Editor>) {
    let f = field(260.0, "Version name", "");
    let tab = ed.tab;
    let read = f.clone();
    toolbar::sheet_alert(&ed.cx, "Name current version", "Give this version of the doc a name.", "Save", &f, move |r| {
        let name = read.stringValue().to_string();
        if r != NSAlertFirstButtonReturn || name.trim().is_empty() {
            return;
        }
        let Some(e) = crate::features::docs::editor_of(tab) else { return };
        e.save_now();
        versions::snapshot(&e.cx, e.doc);
        if let Some((ms, _)) = versions::list(&e.cx, e.doc).last() {
            e.extra.borrow_mut().named.push((*ms, name.trim().to_owned()));
            store::save_extra(&e.cx, e.doc, &e.extra.borrow());
        }
    });
}

/// Looks up the selected word (or the word at the caret) in the system dictionary.
fn look_up(ed: &Rc<Editor>) {
    let tv = &ed.text;
    let mut r = tv.selectedRange();
    if r.length == 0 {
        r = tv.selectionRangeForProposedRange_granularity(r, objc2_app_kit::NSSelectionGranularity::SelectByWord);
    }
    let Some(st) = format::storage_of_view(tv) else { return };
    if r.length == 0 || r.location + r.length > st.length() {
        return;
    }
    let word = st.attributedSubstringFromRange(r);
    let at = format::layout_of_view(tv).zip(format::container_of_view(tv)).map_or(NSPoint::new(100.0, 100.0), |(l, c)| {
        // SAFETY: no actual range wanted.
        let g = unsafe { l.glyphRangeForCharacterRange_actualCharacterRange(r, std::ptr::null_mut()) };
        let b = l.boundingRectForGlyphRange_inTextContainer(g, &c);
        let o = tv.textContainerOrigin();
        NSPoint::new(b.origin.x + o.x, b.origin.y + o.y + b.size.height)
    });
    // SAFETY: NSTextView's dictionary pop-up.
    unsafe {
        let _: () = msg_send![&**tv, showDefinitionForAttributedString: &*word, atPoint: at];
    }
}

/// (name, setting key, label) of each Preferences switch.
const PREF_LIST: [(&str, &str, &str); 6] = [
    ("quotes", "docs.prefs.smart_quotes", "Docs: smart quotes and dashes"),
    ("links", "docs.prefs.detect_links", "Docs: detect links"),
    ("lists", "docs.prefs.auto_lists", "Docs: detect lists while typing"),
    ("correct", "docs.prefs.correct_spelling", "Docs: correct spelling automatically"),
    ("replace", "docs.prefs.replacements", "Docs: use text replacements"),
    ("capitalise", "docs.prefs.capitalise", "Docs: capitalise the first letter of sentences"),
];

static PREF_KEYS: std::sync::OnceLock<Vec<(&'static str, onyx_settings::Key<bool>)>> = std::sync::OnceLock::new();

/// Registers the Preferences switches (all on).
pub fn register_settings(settings: &mut onyx_settings::Registry) {
    let keys = PREF_LIST
        .iter()
        .map(|(n, k, label)| {
            let key = settings.register(k, true, label, &["docs", "onyx docs", "typing", "preferences"]);
            settings.describe(
                k,
                onyx_settings::Info { tab: onyx_settings::Tab::General, widget: onyx_settings::Widget::Switch, help: "Applies to Onyx Docs while you type.", applied: true },
            );
            (*n, key)
        })
        .collect();
    let _ = PREF_KEYS.set(keys);
}

/// A Preferences switch (all on until turned off).
pub fn pref(cx: &crate::context::AppContext, name: &str) -> bool {
    PREF_KEYS.get().and_then(|k| k.iter().find(|k| k.0 == name)).is_none_or(|(_, key)| cx.settings.borrow().get(key))
}

pub fn set_pref(cx: &crate::context::AppContext, name: &str, on: bool) {
    if let Some((_, key, _)) = PREF_LIST.iter().find(|k| k.0 == name) {
        crate::features::settings_ui::set(cx, key, serde_json::Value::Bool(on));
    }
}

/// Applies the Preferences to a text view.
pub fn apply_prefs(cx: &crate::context::AppContext, tv: &objc2_app_kit::NSTextView) {
    tv.setAutomaticQuoteSubstitutionEnabled(pref(cx, "quotes"));
    tv.setAutomaticDashSubstitutionEnabled(pref(cx, "quotes"));
    tv.setAutomaticLinkDetectionEnabled(pref(cx, "links"));
    tv.setAutomaticSpellingCorrectionEnabled(pref(cx, "correct"));
    tv.setAutomaticTextReplacementEnabled(pref(cx, "replace"));
}

/// Where the word being finished starts when it opens a sentence in lower case: the index (in
/// chars) of its first letter in `before` (the paragraph up to the typed space).
pub fn sentence_start_word(before: &str) -> Option<usize> {
    let chars: Vec<char> = before.chars().collect();
    let end = chars.len();
    let start = chars.iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
    if start >= end || !chars[start].is_lowercase() || chars[start..].iter().any(|c| !c.is_alphanumeric() && *c != '\'' && *c != '\u{2019}') {
        return None;
    }
    // The paragraph's first word, or one after . ! ? and spaces.
    let sentence_start = chars[..start].iter().rev().find(|c| !c.is_whitespace()).is_none_or(|c| ".!?".contains(*c));
    sentence_start.then_some(start)
}

fn prefs_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let cx = ed.cx.clone();
    let boxes: Vec<(&str, Retained<NSButton>)> = [("capitalise", "Automatically capitalise"), ("quotes", "Use smart quotes and dashes"), ("links", "Automatically detect links"), ("lists", "Automatically detect lists (type - or 1. and a space)"), ("correct", "Automatically correct spelling"), ("replace", "Use text replacements")]
        .iter()
        .map(|(k, t)| {
            // SAFETY: a checkbox with no target.
            let b = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(t), None, None, mtm) };
            b.setState(isize::from(pref(&cx, k)));
            (*k, b)
        })
        .collect();
    let views: Vec<&NSView> = boxes.iter().map(|b| &**b.1 as &NSView).collect();
    let body = column(mtm, &views);
    let (tab, cx2) = (ed.tab, ed.cx.clone());
    toolbar::sheet_alert(&ed.cx, "Preferences", "", "OK", &body, move |r| {
        if r != NSAlertFirstButtonReturn {
            return;
        }
        for (k, b) in &boxes {
            set_pref(&cx2, k, b.state() == 1);
        }
        if let Some(e) = crate::features::docs::editor_of(tab) {
            apply_prefs(&e.cx, &e.text);
            e.focus();
        }
    });
}

pub const SHORTCUT_LIST: &str = "Text\nBold  \u{2318}B\nItalic  \u{2318}I\nUnderline  \u{2318}U\nStrikethrough  \u{21E7}\u{2318}X\nSuperscript  \u{2318}.\nSubscript  \u{2318},\nIncrease font size  \u{21E7}\u{2318}.\nDecrease font size  \u{21E7}\u{2318},\nClear formatting  \u{2318}\\\n\nParagraph\nNormal text  \u{2325}\u{2318}0\nHeading 1 to 4  \u{2325}\u{2318}1 to 4\nAlign left  \u{21E7}\u{2318}L\nCenter  \u{21E7}\u{2318}E\nAlign right  \u{21E7}\u{2318}R\nJustified  \u{21E7}\u{2318}J\nIncrease indent  \u{2318}]\nDecrease indent  \u{2318}[\nNumbered list  \u{21E7}\u{2318}7\nBulleted list  \u{21E7}\u{2318}8\nChecklist  \u{21E7}\u{2318}9\n\nEdit\nUndo  \u{2318}Z\nRedo  \u{21E7}\u{2318}Z\nPaste without formatting  \u{21E7}\u{2318}V\nFind  \u{2318}F\nFind and replace  \u{21E7}\u{2318}H\n\nInsert\nLink  \u{2318}K\nComment  \u{2325}\u{2318}M\n\nTools\nCheck spelling and grammar  \u{2318};\nWord count  \u{21E7}\u{2318}C\nDictionary  \u{21E7}\u{2318}Y\n\nHelp\nKeyboard shortcuts  \u{2318}/\n\nWhile typing\n# , - or [ ] then a space makes a heading, bullet or checklist";

fn shortcuts_sheet(ed: &Rc<Editor>) {
    let mtm = ed.cx.mtm;
    let scroll = objc2_app_kit::NSScrollView::initWithFrame(objc2_app_kit::NSScrollView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(420.0, 340.0)));
    scroll.setHasVerticalScroller(true);
    let tv = objc2_app_kit::NSTextView::initWithFrame(objc2_app_kit::NSTextView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(400.0, 340.0)));
    tv.setEditable(false);
    tv.setString(&NSString::from_str(SHORTCUT_LIST));
    tv.setAccessibilityLabel(Some(&NSString::from_str("Keyboard shortcuts")));
    scroll.setDocumentView(Some(&tv));
    info_sheet(ed, "Keyboard shortcuts", &scroll, || {});
}

#[cfg(test)]
mod tests {
    use crate::features::docs::editor::paper_size;
    use crate::features::docs::header::gmenus::*;

    #[test]
    fn sentences_start_with_a_capital() {
        assert_eq!(sentence_start_word("hello"), Some(0));
        assert_eq!(sentence_start_word("One. two"), Some(5));
        assert_eq!(sentence_start_word("Really? yes"), Some(8));
        assert_eq!(sentence_start_word("and then"), None);
        assert_eq!(sentence_start_word("Hello"), None);
        assert_eq!(sentence_start_word("end of it"), None);
    }

    #[test]
    fn menu_search_lists_matches_by_item_name() {
        let all = vec![("Format > Text > Bold".to_owned(), 1), ("Tools > Word count".to_owned(), 2), ("Insert > Break > Page break".to_owned(), 3)];
        assert_eq!(search_matches(&all, "BREAK"), vec![2]);
        assert_eq!(search_matches(&all, "o"), vec![0, 1]);
        assert!(search_matches(&all, "  ").is_empty());
        assert!(search_matches(&all, "zzz").is_empty());
    }

    #[test]
    fn toc_indents_by_level() {
        let e = toc_entries(&[(0, "Title".into()), (1, " Intro ".into()), (3, "Deep".into())]);
        assert_eq!(e, vec![(0, "Title".into()), (0, "Intro".into()), (2, "Deep".into())]);
    }

    #[test]
    fn palette_is_google_ten_by_eight() {
        let p = palette();
        assert_eq!((p.len(), p[0].len()), (8, 10));
        assert_eq!(p[0][0], 0x000000);
        assert_eq!(p[0][9], 0xffffff);
        assert_eq!(p[1][1], 0xff0000);
        let mut all: Vec<u32> = p.iter().flatten().copied().collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 80);
    }

    #[test]
    fn tags_decode() {
        assert_eq!((t(SPACING, 3) - 10_000) / 1000, SPACING);
        assert_eq!((t(SPACING, 3) - 10_000) % 1000, 3);
        assert_eq!(paper_size("a4", false).0, 794.0);
        assert_eq!(paper_size("a4", true).0, 1123.0);
    }
}
