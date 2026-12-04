//! Tidy downloads, without AI: plans moving files Onyx downloaded into by-type subfolders of the
//! Downloads folder and cleaning junk names ("(1)" copies, long hash suffixes). Planning is pure;
//! `apply` and `undo` do the moves, never overwrite and never delete.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use uuid::Uuid;

/// A finished download Onyx saved, as the planner sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: Uuid,
    pub path: PathBuf,
}

/// One proposed move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub id: Uuid,
    pub from: PathBuf,
    pub to: PathBuf,
}

const EXTS: &[(&str, &[&str])] = &[
    (
        "Images",
        &[
            "jpg", "jpeg", "png", "gif", "webp", "avif", "svg", "bmp", "ico", "tif", "tiff", "heic",
        ],
    ),
    (
        "Documents",
        &[
            "pdf", "doc", "docx", "txt", "rtf", "md", "pages", "numbers", "key", "xls", "xlsx",
            "ppt", "pptx", "csv", "epub", "odt",
        ],
    ),
    (
        "Archives",
        &["zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "zst"],
    ),
    ("Installers", &["dmg", "pkg", "iso", "mpkg"]),
    (
        "Audio",
        &[
            "mp3", "m4a", "aac", "wav", "flac", "ogg", "oga", "opus", "aiff",
        ],
    ),
    ("Video", &["mp4", "m4v", "mov", "webm", "mkv", "avi", "ogv"]),
];

/// The subfolder for a file name, by extension; "Other" when unknown.
pub fn folder_for(name: &str) -> &'static str {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return "Other";
    };
    let ext = ext.to_ascii_lowercase();
    EXTS.iter()
        .find(|(_, list)| list.contains(&ext.as_str()))
        .map_or("Other", |(folder, _)| folder)
}

/// Splits "a.tar.gz" into ("a", ".tar.gz") and "a.pdf" into ("a", ".pdf"). A leading dot is not
/// an extension.
fn split_ext(name: &str) -> (&str, &str) {
    let Some(dot) = name.rfind('.').filter(|&d| d > 0) else {
        return (name, "");
    };
    let stem = &name[..dot];
    if let Some(d2) = stem.rfind('.').filter(|&d| d > 0)
        && stem[d2..].eq_ignore_ascii_case(".tar")
    {
        return (&name[..d2], &name[d2..]);
    }
    (stem, &name[dot..])
}

/// Removes a trailing hash suffix (`-`, `_` or space and then 8 or more hex digits with at
/// least one digit), then a trailing " (n)" copy marker. Never returns an empty stem.
fn clean_stem(stem: &str) -> String {
    let mut s = stem.trim_end();
    if let Some(sep) = s.rfind(['-', '_', ' ']) {
        let tail = &s[sep + 1..];
        if sep > 0
            && tail.len() >= 8
            && tail.chars().all(|c| c.is_ascii_hexdigit())
            && tail.chars().any(|c| c.is_ascii_digit())
        {
            s = s[..sep].trim_end();
        }
    }
    if let Some(open) = s.rfind(" (")
        && s.ends_with(')')
        && s.len() - 1 > open + 2
        && s[open + 2..s.len() - 1].chars().all(|c| c.is_ascii_digit())
    {
        s = s[..open].trim_end();
    }
    s.to_string()
}

/// The cleaned file name ("report (1)-3f9a8b2c1d4e.pdf" becomes "report.pdf").
pub fn clean_name(name: &str) -> String {
    let (stem, ext) = split_ext(name);
    let cleaned = clean_stem(stem);
    if cleaned.is_empty() {
        name.to_string()
    } else {
        format!("{cleaned}{ext}")
    }
}

/// `dir/name`, or `dir/name 2.ext`, `name 3.ext`... when `taken` says the path is in use.
fn free_path(dir: &Path, name: &str, taken: &dyn Fn(&Path) -> bool) -> PathBuf {
    let first = dir.join(name);
    if !taken(&first) {
        return first;
    }
    let (stem, ext) = split_ext(name);
    (2..)
        .map(|n| dir.join(format!("{stem} {n}{ext}")))
        .find(|p| !taken(p))
        .expect("an unbounded counter")
}

/// What to move. Only files that sit directly in `downloads` are considered, and only those in
/// `candidates` (what Onyx downloaded). `exists` says whether a path is already on disk. A file
/// that needs no change is left out. A destination never overwrites: it gets " 2".
pub fn plan(
    downloads: &Path,
    candidates: &[Candidate],
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<Move> {
    let mut claimed: HashSet<PathBuf> = HashSet::new();
    let mut moves = Vec::new();
    for c in candidates {
        if c.path.parent() != Some(downloads) || !exists(&c.path) {
            continue;
        }
        let Some(name) = c.path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let clean = clean_name(name);
        let dir = downloads.join(folder_for(&clean));
        let taken = |p: &Path| p != c.path && (exists(p) || claimed.contains(p));
        let to = free_path(&dir, &clean, &taken);
        claimed.insert(to.clone());
        moves.push(Move {
            id: c.id,
            from: c.path.clone(),
            to,
        });
    }
    moves
}

/// Does the moves. Skips one whose source is gone or whose destination now exists (never
/// overwrites). Returns the moves that happened, for the list and for `undo`.
pub fn apply(moves: &[Move]) -> Vec<Move> {
    run(moves.iter().cloned())
}

/// Puts the moved files back, skipping any whose old place is taken.
pub fn undo(done: &[Move]) -> Vec<Move> {
    run(done.iter().rev().map(|m| Move {
        id: m.id,
        from: m.to.clone(),
        to: m.from.clone(),
    }))
}

/// Whether anything, even a dangling symlink, sits at `p`.
fn taken(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

/// Moves `from` to `to`, failing instead of replacing whatever appears at `to` meanwhile.
fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes());
        if let (Ok(f), Ok(t)) = (c(from), c(to)) {
            // SAFETY: both are valid NUL-terminated paths that outlive the call.
            let rc = unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) };
            if rc == 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            // Some volumes can't do an exclusive rename; every other failure is final.
            if err.raw_os_error() != Some(libc::ENOTSUP) {
                return Err(err);
            }
        }
    }
    // A hard link fails if `to` exists, so it can't overwrite either.
    std::fs::hard_link(from, to)?;
    std::fs::remove_file(from)
}

fn run(moves: impl Iterator<Item = Move>) -> Vec<Move> {
    moves
        .filter(|m| {
            taken(&m.from)
                && !taken(&m.to)
                && m.to
                    .parent()
                    .is_some_and(|d| std::fs::create_dir_all(d).is_ok())
                && rename_no_replace(&m.from, &m.to).is_ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_never_replaces_even_a_dangling_symlink() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("a"), d.path().join("b"));
        std::fs::write(&from, "new").unwrap();
        std::fs::write(&to, "old").unwrap();
        assert!(rename_no_replace(&from, &to).is_err());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(&from).unwrap(), "new");
        std::fs::remove_file(&to).unwrap();
        std::os::unix::fs::symlink(d.path().join("nowhere"), &to).unwrap();
        assert!(taken(&to) && !to.exists());
        let moved = run([Move {
            id: Uuid::new_v4(),
            from: from.clone(),
            to: to.clone(),
        }]
        .into_iter());
        assert!(moved.is_empty() && from.exists());
        std::fs::remove_file(&to).unwrap();
        rename_no_replace(&from, &to).unwrap();
        assert!(!from.exists() && to.exists());
    }

    fn cand(p: &str) -> Candidate {
        Candidate {
            id: Uuid::new_v4(),
            path: PathBuf::from(p),
        }
    }

    #[test]
    fn folders_by_extension() {
        assert_eq!(folder_for("a.PNG"), "Images");
        assert_eq!(folder_for("a.pdf"), "Documents");
        assert_eq!(folder_for("a.tar.gz"), "Archives");
        assert_eq!(folder_for("a.dmg"), "Installers");
        assert_eq!(folder_for("a.mp3"), "Audio");
        assert_eq!(folder_for("a.mkv"), "Video");
        assert_eq!(folder_for("a.weird"), "Other");
        assert_eq!(folder_for("noext"), "Other");
    }

    #[test]
    fn cleans_junk_names() {
        assert_eq!(clean_name("report (1).pdf"), "report.pdf");
        assert_eq!(clean_name("report (12).pdf"), "report.pdf");
        assert_eq!(clean_name("report-3f9a8b2c1d4e.pdf"), "report.pdf");
        assert_eq!(clean_name("report_3F9A8B2C.pdf"), "report.pdf");
        assert_eq!(clean_name("report (1)-3f9a8b2c1d4e.pdf"), "report.pdf");
        assert_eq!(clean_name("data-3f9a8b2c.tar.gz"), "data.tar.gz");
        // Left alone: real words, short hex, all-letter hex words, empty stems.
        assert_eq!(clean_name("my-notes.txt"), "my-notes.txt");
        assert_eq!(clean_name("v-1a2b3c.zip"), "v-1a2b3c.zip");
        assert_eq!(clean_name("a-deadbeef.zip"), "a-deadbeef.zip");
        assert_eq!(clean_name("(1).pdf"), "(1).pdf");
        assert_eq!(clean_name("fig (a).png"), "fig (a).png");
        assert_eq!(clean_name("-3f9a8b2c1d.pdf"), "-3f9a8b2c1d.pdf");
        assert_eq!(clean_name(".hidden"), ".hidden");
    }

    #[test]
    fn plans_into_folders_and_skips_the_unmoved() {
        let d = Path::new("/d");
        let cs = [
            cand("/d/a.pdf"),
            cand("/d/Documents/b.pdf"),
            cand("/elsewhere/c.pdf"),
            cand("/d/gone.pdf"),
        ];
        let exists = |p: &Path| p == Path::new("/d/a.pdf");
        let m = plan(d, &cs, &exists);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].to, PathBuf::from("/d/Documents/a.pdf"));
    }

    #[test]
    fn never_overwrites_on_disk_or_between_planned_moves() {
        let d = Path::new("/d");
        let cs = [
            cand("/d/a (1).pdf"),
            cand("/d/a-0123456789.pdf"),
            cand("/d/b.pdf"),
        ];
        let on_disk: HashSet<PathBuf> = [
            "/d/a (1).pdf",
            "/d/a-0123456789.pdf",
            "/d/b.pdf",
            "/d/Documents/a.pdf",
            "/d/Documents/b.pdf",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let m = plan(d, &cs, &|p| on_disk.contains(p));
        assert_eq!(m[0].to, PathBuf::from("/d/Documents/a 2.pdf"));
        assert_eq!(m[1].to, PathBuf::from("/d/Documents/a 3.pdf"));
        assert_eq!(m[2].to, PathBuf::from("/d/Documents/b 2.pdf"));
    }

    #[test]
    fn counter_goes_before_a_double_extension() {
        let taken = |p: &Path| p == Path::new("/d/x.tar.gz");
        assert_eq!(
            free_path(Path::new("/d"), "x.tar.gz", &taken),
            PathBuf::from("/d/x 2.tar.gz")
        );
    }

    #[test]
    fn apply_moves_and_undo_restores_without_overwriting() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        std::fs::write(d.join("a (1).png"), "a").unwrap();
        std::fs::write(d.join("b.txt"), "b").unwrap();
        let cs = [
            Candidate {
                id: Uuid::new_v4(),
                path: d.join("a (1).png"),
            },
            Candidate {
                id: Uuid::new_v4(),
                path: d.join("b.txt"),
            },
        ];
        let moves = plan(d, &cs, &|p| p.exists());
        assert_eq!(moves.len(), 2);
        // A file that appears after planning is not overwritten.
        std::fs::create_dir(d.join("Documents")).unwrap();
        std::fs::write(d.join("Documents/b.txt"), "other").unwrap();
        let done = apply(&moves);
        assert_eq!(done.len(), 1);
        assert_eq!(
            std::fs::read_to_string(d.join("Images/a.png")).unwrap(),
            "a"
        );
        assert_eq!(
            std::fs::read_to_string(d.join("Documents/b.txt")).unwrap(),
            "other"
        );
        assert!(d.join("b.txt").exists());
        // Undo puts it back, and refuses when the old place is taken.
        std::fs::write(d.join("a (1).png"), "new").unwrap();
        assert!(undo(&done).is_empty());
        std::fs::remove_file(d.join("a (1).png")).unwrap();
        assert_eq!(undo(&done).len(), 1);
        assert_eq!(std::fs::read_to_string(d.join("a (1).png")).unwrap(), "a");
    }
}
