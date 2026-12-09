//! Where a doc lives: `<data dir>/docs/<uuid>.rtfd` (a package, written atomically: a temp
//! package first, then swapped in) and `<uuid>.json` (title, space, created, edited, comments,
//! through onyx-store's atomic writer). Also the public API other features use to read or replace
//! a doc's text: [`text_of`], [`replace_with`], [`new_doc_from`], [`current_doc`].

use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, msg_send};
use objc2_app_kit::NSTextView;
use objc2_foundation::{NSAttributedString, NSDictionary, NSError, NSFileManager, NSRange, NSString, NSURL};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::AppContext;

/// One margin note, anchored to a character range of the doc.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub start: usize,
    pub len: usize,
    pub text: String,
    /// The commented words when the note was made (shown in the panel).
    pub quote: String,
    pub resolved: bool,
    pub created: i64,
}

/// A doc's small metadata file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub title: String,
    /// The space (profile) the doc was made in.
    pub space: String,
    pub created: i64,
    pub edited: i64,
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub starred: bool,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

pub fn docs_dir(cx: &AppContext) -> PathBuf {
    cx.data_dir.join("docs")
}

pub fn rtfd_path(cx: &AppContext, id: Uuid) -> PathBuf {
    docs_dir(cx).join(format!("{id}.rtfd"))
}

pub fn meta_path(cx: &AppContext, id: Uuid) -> PathBuf {
    docs_dir(cx).join(format!("{id}.json"))
}

pub fn versions_dir(cx: &AppContext, id: Uuid) -> PathBuf {
    docs_dir(cx).join(format!("{id}.versions"))
}

/// Page setup and named versions of a doc, kept beside its metadata (`<id>.page`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extra {
    /// "letter" (or empty), "a4" or "legal".
    #[serde(default)]
    pub paper: String,
    #[serde(default)]
    pub landscape: bool,
    /// Margin in px (0 is one inch).
    #[serde(default)]
    pub margin: u32,
    #[serde(default)]
    pub page_rgb: Option<u32>,
    /// Named versions: (snapshot time in ms, name).
    #[serde(default)]
    pub named: Vec<(i64, String)>,
    /// Header and footer text, and whether pages are numbered.
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub footer: String,
    #[serde(default)]
    pub page_numbers: bool,
}

pub fn load_extra(cx: &AppContext, id: Uuid) -> Extra {
    std::fs::read(docs_dir(cx).join(format!("{id}.page"))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_extra(cx: &AppContext, id: Uuid, extra: &Extra) {
    let _ = std::fs::create_dir_all(docs_dir(cx));
    if let Ok(bytes) = serde_json::to_vec_pretty(extra) {
        let _ = onyx_store::atomic::write(&docs_dir(cx).join(format!("{id}.page")), &bytes);
    }
}

pub fn load_meta(cx: &AppContext, id: Uuid) -> Meta {
    std::fs::read(meta_path(cx, id)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_meta(cx: &AppContext, id: Uuid, meta: &Meta) {
    let _ = std::fs::create_dir_all(docs_dir(cx));
    if let Ok(bytes) = serde_json::to_vec_pretty(meta) {
        let _ = onyx_store::atomic::write(&meta_path(cx, id), &bytes);
    }
}

/// The title a doc gets from its text: the first non-empty line, trimmed and cut at 80 characters.
pub fn derive_title(plain: &str) -> String {
    let line = plain.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let t: String = line.chars().filter(|c| *c != '\u{fffc}').take(80).collect();
    let t = t.trim().to_owned();
    if t.is_empty() { "Untitled doc".to_owned() } else { t }
}

/// Where a comment's range lands after an edit of `delta` characters whose replaced range
/// started at `at` and was `old_len` long: `None` when the commented text is wholly deleted.
pub fn shift_range(start: usize, len: usize, at: usize, old_len: usize, new_len: usize) -> Option<(usize, usize)> {
    let end = start + len;
    let edit_end = at + old_len;
    if edit_end <= start {
        // Wholly before: slides along.
        return Some(((start + new_len).saturating_sub(old_len), len));
    }
    if at >= end {
        return Some((start, len));
    }
    // Overlaps.
    let new_start = start.min(at);
    let cut_end = end.max(edit_end);
    let new_end = (cut_end + new_len).saturating_sub(old_len);
    if new_end <= new_start || (at <= start && edit_end >= end && new_len == 0) {
        return None;
    }
    Some((new_start, new_end - new_start))
}

fn dict_rtfd() -> Retained<NSDictionary<NSString, NSString>> {
    let key = NSString::from_str("DocumentType");
    let val = NSString::from_str("NSRTFD");
    NSDictionary::from_slices(&[&*key], &[&*val])
}

fn url_of(path: &Path) -> Option<Retained<NSURL>> {
    NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path.to_string_lossy()), true).into()
}

/// Writes `text` as an RTFD package at `path`: a temp package next to it, then swapped in, so a
/// crash leaves the old one whole.
pub fn write_rtfd(text: &NSAttributedString, path: &Path) -> Result<(), String> {
    let dict = dict_rtfd();
    let range = NSRange::new(0, text.length());
    // SAFETY: AppKit's attributed-string file wrapper call on the main thread.
    let fw: Retained<AnyObject> = unsafe {
        let r: Result<Retained<AnyObject>, Retained<NSError>> =
            msg_send![text, fileWrapperFromRange: range, documentAttributes: &*dict, error: _];
        r.map_err(|e| e.localizedDescription().to_string())?
    };
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = std::fs::remove_dir_all(&tmp);
    let (Some(tmp_url), Some(dst_url)) = (url_of(&tmp), url_of(path)) else { return Err("bad path".into()) };
    // SAFETY: NSFileWrapper writing to a path this function owns.
    unsafe {
        let r: Result<(), Retained<NSError>> =
            msg_send![&*fw, writeToURL: &*tmp_url, options: 0usize, originalContentsURL: std::ptr::null::<NSURL>(), error: _];
        r.map_err(|e| e.localizedDescription().to_string())?;
    }
    if path.exists() {
        let fm = NSFileManager::defaultManager();
        // SAFETY: replaces `dst_url` with the finished temp package.
        let r: Result<(), Retained<NSError>> = unsafe {
            msg_send![&*fm, replaceItemAtURL: &*dst_url, withItemAtURL: &*tmp_url, backupItemName: std::ptr::null::<NSString>(), options: 0usize, resultingItemURL: std::ptr::null_mut::<*mut NSURL>(), error: _]
        };
        r.map_err(|e| e.localizedDescription().to_string())
    } else {
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }
}

/// Reads an RTFD package.
pub fn read_rtfd(path: &Path) -> Option<Retained<NSAttributedString>> {
    if !path.exists() {
        return None;
    }
    let url = url_of(path)?;
    // SAFETY: file wrapper and attributed string initialisers on the main thread.
    unsafe {
        let fw: Option<Retained<AnyObject>> = {
            let a: objc2::rc::Allocated<AnyObject> = msg_send![objc2::class!(NSFileWrapper), alloc];
            let r: Result<Retained<AnyObject>, Retained<NSError>> =
                msg_send![a, initWithURL: &*url, options: 0usize, error: _];
            r.ok()
        };
        let fw = fw?;
        let a = NSAttributedString::alloc();
        msg_send![a, initWithRTFDFileWrapper: &*fw, documentAttributes: std::ptr::null_mut::<*mut AnyObject>()]
    }
}

pub fn read_text(cx: &AppContext, id: Uuid) -> Option<Retained<NSAttributedString>> {
    read_rtfd(&rtfd_path(cx, id))
}

/// Removes a doc's files (its tab was closed for good, never used by Undo).
#[allow(dead_code, reason = "kept for a future trash")]
pub fn delete_files(cx: &AppContext, id: Uuid) {
    let _ = std::fs::remove_dir_all(rtfd_path(cx, id));
    let _ = std::fs::remove_file(meta_path(cx, id));
    let _ = std::fs::remove_file(docs_dir(cx).join(format!("{id}.page")));
    let _ = std::fs::remove_dir_all(versions_dir(cx, id));
}

// MARK: - Public API for other features (import, export, share)

#[allow(dead_code, reason = "public API for the doc tools and the self-test")]
/// The text of the doc open in tab `tab`: a copy of the live editor's text, or the saved file
/// when the tab is asleep. `None` for a tab that is not a doc.
pub fn text_of(tab: Uuid) -> Option<Retained<NSAttributedString>> {
    let t = super::doc_tab(tab)?;
    if let Some(ed) = t.editor.borrow().clone() {
        return Some(ed.text_copy());
    }
    let cx = crate::features::window::find(t.window)?.cx.clone();
    read_text(&cx, t.doc)
}

#[allow(dead_code, reason = "public API for the doc tools and the self-test")]
/// Replaces the whole text of the doc in tab `tab` (and saves it).
pub fn replace_with(tab: Uuid, text: &NSAttributedString) {
    let Some(t) = super::doc_tab(tab) else { return };
    if let Some(ed) = t.editor.borrow().clone() {
        ed.replace_all(text);
        ed.save_now();
    } else if let Some(b) = crate::features::window::find(t.window) {
        let _ = std::fs::create_dir_all(docs_dir(&b.cx));
        let _ = write_rtfd(text, &rtfd_path(&b.cx, t.doc));
    }
}

/// Makes a new doc with `text` and `title` and opens it in a new tab of the window `cx` belongs
/// to. Returns the doc's id (the tab's address is `onyx-doc:<id>`).
pub fn new_doc_from(cx: &AppContext, text: &NSAttributedString, title: &str) -> Uuid {
    let id = Uuid::new_v4();
    let _ = std::fs::create_dir_all(docs_dir(cx));
    let _ = write_rtfd(text, &rtfd_path(cx, id));
    let space = cx.controller.borrow().current_space().to_string();
    let now = now_ms();
    let title = if title.trim().is_empty() { derive_title(&text.string().to_string()) } else { title.to_owned() };
    save_meta(cx, id, &Meta { title: title.clone(), space, created: now, edited: now, comments: Vec::new(), starred: false });
    super::open_doc_tab(cx, id, &title);
    id
}

#[allow(dead_code, reason = "public API for the doc tools and the self-test")]
/// The doc shown in the front window: its id and its text view.
pub fn current_doc(cx: &AppContext) -> Option<(Uuid, Retained<NSTextView>)> {
    let b = crate::features::window::for_context(cx)?;
    let tab = b.shown()?;
    let t = super::doc_tab(tab)?;
    let ed = t.editor.borrow().clone()?;
    Some((t.doc, ed.text.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_come_from_the_first_line() {
        assert_eq!(derive_title("\n  Hello world \nmore"), "Hello world");
        assert_eq!(derive_title("   \n"), "Untitled doc");
        assert_eq!(derive_title(&"x".repeat(200)).chars().count(), 80);
    }

    #[test]
    fn comment_ranges_follow_edits() {
        // Typing before the comment slides it.
        assert_eq!(shift_range(10, 5, 2, 0, 3), Some((13, 5)));
        // Typing after leaves it.
        assert_eq!(shift_range(10, 5, 20, 0, 3), Some((10, 5)));
        // Typing inside grows it.
        assert_eq!(shift_range(10, 5, 12, 0, 4), Some((10, 9)));
        // Deleting before slides it back.
        assert_eq!(shift_range(10, 5, 0, 4, 0), Some((6, 5)));
        // Deleting all of it removes the anchor.
        assert_eq!(shift_range(10, 5, 8, 10, 0), None);
        // Deleting a tail shortens it.
        assert_eq!(shift_range(10, 5, 13, 5, 0), Some((10, 3)));
    }

    #[test]
    fn meta_round_trips_and_tolerates_missing_comments() {
        let m = Meta { title: "T".into(), space: "s".into(), created: 1, edited: 2, comments: vec![], starred: false };
        let s = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<Meta>(&s).unwrap(), m);
        let old: Meta = serde_json::from_str(r#"{"title":"a","space":"","created":0,"edited":0}"#).unwrap();
        assert!(old.comments.is_empty());
    }
}
