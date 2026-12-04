//! Download naming, danger classification, the "many downloads" gate and quarantine. Ported from
//! Nook's `DownloadManager.sanitizedFilename` / `uniqueDestination` and `Quarantine.swift`.

use std::path::{Path, PathBuf};

/// Characters that hide what a name really is: "invoice\u{202E}fdp.app" displays as a PDF.
const BIDI: &[char] = &[
    '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}',
    '\u{2067}', '\u{2068}', '\u{2069}',
];

/// Splits off an extension the way `NSString.pathExtension` does: after the last dot, with a
/// non-empty stem.
fn split_ext(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, Some(ext)),
        _ => (name, None),
    }
}

/// The longest prefix of `s` that fits in `max` bytes, on a char boundary.
fn prefix_bytes(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// A name safe to create in a folder: one path component, no controls, bidi marks or leading
/// dots, at most 255 bytes. Idempotent.
pub fn sanitized_filename(suggested: &str) -> String {
    let mut name: String = suggested
        .chars()
        .filter(|c| !c.is_control() && !BIDI.contains(c))
        .map(|c| if c == '/' { '_' } else { c })
        .collect();
    name = name.trim_start_matches('.').to_owned();
    if name.is_empty() {
        return "download".to_owned();
    }
    if name.len() > 255 {
        let (stem, ext) = split_ext(&name);
        // Cap the extension: a server can send a name that is almost all extension.
        let ext: Option<String> = ext.map(|e| e.chars().take(32).collect());
        let ext = ext.filter(|e| !e.is_empty());
        let room = 255 - ext.as_ref().map_or(0, |e| e.len() + 1);
        let stem = prefix_bytes(stem, room);
        name = match ext {
            Some(e) => format!("{stem}.{e}"),
            None => stem.to_owned(),
        };
    }
    name
}

/// `name` in `dir`, or "name (1).ext", "name (2).ext" and so on past files already there.
pub fn unique_destination(name: &str, dir: &Path) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = split_ext(name);
    (1..)
        .map(|n| match ext {
            Some(e) => dir.join(format!("{stem} ({n}).{e}")),
            None => dir.join(format!("{stem} ({n})")),
        })
        .find(|p| !p.exists())
        .expect("an unused name exists")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DangerKind {
    Program,
    Script,
    Launcher,
    Plugin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Danger {
    Safe,
    Warn(DangerKind),
}

pub const PROGRAM_EXTS: &[&str] = &[
    "app", "pkg", "mpkg", "dmg", "exe", "msi", "jar", "command", "tool", "scr", "apk", "ipa",
];
pub const SCRIPT_EXTS: &[&str] = &[
    "sh", "zsh", "bash", "scpt", "scptd", "workflow", "action", "js", "jse", "vbs", "wsf", "bat",
    "cmd", "ps1", "hta", "reg", "lnk",
];
pub const LAUNCHER_EXTS: &[&str] = &["webloc", "inetloc", "fileloc", "url", "terminal"];
pub const PLUGIN_EXTS: &[&str] = &[
    "plugin",
    "saver",
    "prefpane",
    "qlgenerator",
    "mdimporter",
    "kext",
    "xpi",
    "crx",
];

/// Judged on the last extension (after trimming trailing spaces and dots) or on the MIME type.
pub fn classify(filename: &str, mime: Option<&str>) -> Danger {
    let mime = mime.map(|m| {
        m.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    });
    match mime.as_deref() {
        Some("application/x-sh") => return Danger::Warn(DangerKind::Script),
        Some(
            "application/x-apple-diskimage"
            | "application/x-msdownload"
            | "application/x-executable"
            | "application/java-archive"
            | "application/vnd.apple.installer+xml",
        ) => return Danger::Warn(DangerKind::Program),
        _ => {}
    }
    let trimmed = filename.trim_end_matches([' ', '.']);
    let Some(ext) = split_ext(trimmed).1 else {
        return Danger::Safe;
    };
    let ext = ext.to_lowercase();
    let lists = [
        (PROGRAM_EXTS, DangerKind::Program),
        (SCRIPT_EXTS, DangerKind::Script),
        (LAUNCHER_EXTS, DangerKind::Launcher),
        (PLUGIN_EXTS, DangerKind::Plugin),
    ];
    lists
        .iter()
        .find(|(exts, _)| exts.contains(&ext.as_str()))
        .map_or(Danger::Safe, |(_, kind)| Danger::Warn(*kind))
}

/// The confirmation's title and detail.
pub fn warning_text(kind: DangerKind, filename: &str) -> (String, String) {
    let what = match kind {
        DangerKind::Program => "This is an app or installer.",
        DangerKind::Script => "This is a script.",
        DangerKind::Launcher => "This file opens a link or a program when you open it.",
        DangerKind::Plugin => "This is a plug-in or extension.",
    };
    (
        format!("Download \u{201C}{filename}\u{201D}?"),
        format!("{what} It can run code on your Mac, so download it only if you trust this site."),
    )
}

/// Stops a page from firing many downloads unasked. A click always goes; the page's first
/// download goes; later unclicked ones ask once, and a yes lets the rest through.
#[derive(Default)]
pub struct DownloadGate {
    seen: u32,
    allowed_more: bool,
}

impl DownloadGate {
    pub fn new() -> DownloadGate {
        DownloadGate::default()
    }

    /// A new page was loaded.
    pub fn reset_for_page(&mut self) {
        *self = DownloadGate::default();
    }

    pub fn allow_without_asking(&mut self, clicked: bool) -> bool {
        self.seen += 1;
        clicked || self.allowed_more || self.seen == 1
    }

    /// The user said yes to "allow more downloads".
    pub fn allow_more(&mut self) {
        self.allowed_more = true;
    }
}

/// The `com.apple.quarantine` value: flags 0083 ("from the web, not yet opened"), time, agent, id.
pub fn quarantine_value(unix_secs: u64, agent: &str, id: &str) -> String {
    format!("0083;{unix_secs:08x};{agent};{id}")
}

/// Marks a downloaded file so Gatekeeper checks it before it opens.
#[cfg(target_os = "macos")]
pub fn set_quarantine(path: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let id = uuid::Uuid::new_v4().to_string().to_uppercase();
    let value = quarantine_value(secs, "Onyx", &id);
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: both strings are NUL-terminated and outlive the call; `value` is valid for its length.
    let rc = unsafe {
        libc::setxattr(
            c_path.as_ptr(),
            c"com.apple.quarantine".as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bidi_override_is_removed() {
        let s = sanitized_filename("invoice\u{202E}fdp.app");
        assert!(!s.chars().any(|c| BIDI.contains(&c)));
        assert_eq!(s, "invoicefdp.app");
        assert_eq!(sanitized_filename("a\u{0}b\nc.txt"), "abc.txt");
    }

    #[test]
    fn slash_becomes_underscore() {
        assert_eq!(sanitized_filename("a/b.txt"), "a_b.txt");
    }

    #[test]
    fn leading_dots_removed() {
        assert_eq!(sanitized_filename("...hidden"), "hidden");
    }

    #[test]
    fn dotdot_cannot_escape() {
        let s = sanitized_filename("../../etc/passwd");
        assert!(!s.contains('/'));
        let dir = tempfile::tempdir().unwrap();
        let joined = dir.path().join(&s);
        assert_eq!(joined.parent(), Some(dir.path()));
    }

    #[test]
    fn empty_becomes_download() {
        assert_eq!(sanitized_filename(""), "download");
        assert_eq!(sanitized_filename("..."), "download");
        assert_eq!(sanitized_filename("\u{202E}"), "download");
    }

    #[test]
    fn long_name_keeps_extension_up_to_32() {
        let name = format!("{}.{}", "a".repeat(300), "e".repeat(40));
        let s = sanitized_filename(&name);
        assert!(s.len() <= 255);
        assert!(s.ends_with(&format!(".{}", "e".repeat(32))));

        let name = format!("{}.pdf", "é".repeat(300));
        let s = sanitized_filename(&name);
        assert!(s.len() <= 255 && s.ends_with(".pdf"));

        let all_ext = format!("a.{}", "x".repeat(400));
        assert!(sanitized_filename(&all_ext).len() <= 255);
        assert_eq!(sanitized_filename(&s), s);
    }

    #[test]
    fn unique_adds_counter() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            unique_destination("a.txt", dir.path()),
            dir.path().join("a.txt")
        );
        std::fs::write(dir.path().join("a.txt"), b"").unwrap();
        assert_eq!(
            unique_destination("a.txt", dir.path()),
            dir.path().join("a (1).txt")
        );
        std::fs::write(dir.path().join("a (1).txt"), b"").unwrap();
        assert_eq!(
            unique_destination("a.txt", dir.path()),
            dir.path().join("a (2).txt")
        );
        std::fs::write(dir.path().join("noext"), b"").unwrap();
        assert_eq!(
            unique_destination("noext", dir.path()),
            dir.path().join("noext (1)")
        );
    }

    #[test]
    fn last_extension_decides() {
        assert_eq!(
            classify("report.pdf.app", None),
            Danger::Warn(DangerKind::Program)
        );
        assert_eq!(classify("app.pdf", None), Danger::Safe);
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(classify("X.PKG", None), Danger::Warn(DangerKind::Program));
    }

    #[test]
    fn trailing_space_does_not_hide_extension() {
        assert_eq!(classify("a.sh ", None), Danger::Warn(DangerKind::Script));
        assert_eq!(classify("a.sh. .", None), Danger::Warn(DangerKind::Script));
    }

    #[test]
    fn mime_overrides_name() {
        assert_eq!(
            classify("x.txt", Some("application/x-sh")),
            Danger::Warn(DangerKind::Script)
        );
        assert_eq!(
            classify("x.txt", Some("Application/X-Apple-Diskimage; a=b")),
            Danger::Warn(DangerKind::Program)
        );
    }

    #[test]
    fn common_files_are_safe() {
        for f in [
            "a.pdf", "a.png", "a.txt", "a.zip", "a.mp4", "a.docx", "noext",
        ] {
            assert_eq!(
                classify(f, Some("application/octet-stream")),
                Danger::Safe,
                "{f}"
            );
        }
    }

    #[test]
    fn each_listed_extension_warns() {
        for (exts, kind) in [
            (PROGRAM_EXTS, DangerKind::Program),
            (SCRIPT_EXTS, DangerKind::Script),
            (LAUNCHER_EXTS, DangerKind::Launcher),
            (PLUGIN_EXTS, DangerKind::Plugin),
        ] {
            for e in exts {
                assert_eq!(classify(&format!("f.{e}"), None), Danger::Warn(kind), "{e}");
            }
        }
    }

    #[test]
    fn warning_names_the_file() {
        let (t, d) = warning_text(DangerKind::Script, "run.sh");
        assert!(t.contains("run.sh"));
        assert!(d.contains("run code on your Mac"));
    }

    #[test]
    fn clicked_always_goes() {
        let mut g = DownloadGate::new();
        for _ in 0..5 {
            assert!(g.allow_without_asking(true));
        }
    }

    #[test]
    fn first_unclicked_goes_second_asks() {
        let mut g = DownloadGate::new();
        assert!(g.allow_without_asking(false));
        assert!(!g.allow_without_asking(false));
    }

    #[test]
    fn allow_more_lets_the_rest_through() {
        let mut g = DownloadGate::new();
        g.allow_without_asking(false);
        assert!(!g.allow_without_asking(false));
        g.allow_more();
        assert!(g.allow_without_asking(false));
        assert!(g.allow_without_asking(false));
    }

    #[test]
    fn reset_for_page_starts_over() {
        let mut g = DownloadGate::new();
        g.allow_without_asking(false);
        g.allow_more();
        g.reset_for_page();
        assert!(g.allow_without_asking(false));
        assert!(!g.allow_without_asking(false));
    }

    #[test]
    fn quarantine_value_has_four_fields() {
        let id = uuid::Uuid::new_v4().to_string();
        let v = quarantine_value(0x1234, "Onyx", &id);
        let f: Vec<&str> = v.split(';').collect();
        assert_eq!(f.len(), 4);
        assert_eq!(f[0], "0083");
        assert_eq!(f[1], "00001234");
        assert!(f[1].chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(f[2], "Onyx");
        assert!(uuid::Uuid::parse_str(f[3]).is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn set_quarantine_sets_the_xattr() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"x").unwrap();
        set_quarantine(&path).unwrap();
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let mut buf = [0u8; 256];
        // SAFETY: NUL-terminated strings and a buffer valid for its length.
        let n = unsafe {
            libc::getxattr(
                c_path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                0,
            )
        };
        assert!(n > 0);
        assert!(buf[..n as usize].starts_with(b"0083;"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn set_quarantine_on_missing_file_errors() {
        let dir = tempfile::tempdir().unwrap();
        assert!(set_quarantine(&dir.path().join("missing")).is_err());
    }
}
