//! The only code that opens another browser's files. Credential files are refused by name,
//! SQLite files are copied first, and every attempt is logged so tests can prove what was touched.

use crate::model::{ImportError, Result};
use rusqlite::Connection;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &[
    "cookies",
    "login data",
    "login data for account",
    "web data",
    "key4.db",
    "key3.db",
    "logins.json",
    "cookies.sqlite",
    "signons.sqlite",
];

thread_local! {
    static LOG: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// Every path a reader on this thread tried to open since the last call.
pub fn take_log() -> Vec<PathBuf> {
    LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

pub fn is_forbidden(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let mut name = name.to_ascii_lowercase();
    for suffix in ["-journal", "-wal", "-shm"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.to_owned();
        }
    }
    FORBIDDEN.contains(&name.as_str())
}

fn check(path: &Path) -> Result<()> {
    LOG.with(|l| l.borrow_mut().push(path.to_path_buf()));
    if is_forbidden(path) {
        return Err(ImportError::Forbidden(
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ));
    }
    Ok(())
}

fn io(path: &Path, source: std::io::Error) -> ImportError {
    ImportError::Io {
        path: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        source,
    }
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    check(path)?;
    std::fs::read(path).map_err(|e| io(path, e))
}

/// `Ok(None)` when the file does not exist; other failures (permissions) are errors.
pub fn read_opt(path: &Path) -> Result<Option<Vec<u8>>> {
    check(path)?;
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(path, e)),
    }
}

/// Sorted entries of a directory; empty when it does not exist, an error for any other failure.
pub fn list_dir(path: &Path) -> Result<Vec<PathBuf>> {
    let rd = match std::fs::read_dir(path) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io(path, e)),
    };
    let mut v = Vec::new();
    for e in rd {
        v.push(e.map_err(|e| io(path, e))?.path());
    }
    v.sort();
    Ok(v)
}

static SCRATCH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Where database copies are made (inside Onyx's data folder). Unset: the system temp folder.
pub fn set_scratch_dir(dir: PathBuf) {
    let _ = SCRATCH.set(dir);
}

/// The folder database copies are made in (None until the app sets it).
pub fn scratch_dir() -> Option<PathBuf> {
    SCRATCH.get().cloned()
}

/// Name of the only folder [`clear_scratch`] will ever remove.
pub const SCRATCH_NAME: &str = "Import scratch";

/// Deletes `base` (the folder of database copies), and only if it is named [`SCRATCH_NAME`].
pub fn clear_dir(base: &Path) {
    if base.file_name().is_some_and(|n| n == SCRATCH_NAME) && base.is_dir() {
        let _ = std::fs::remove_dir_all(base);
    }
}

/// Removes any copies left in the scratch folder (after an import, and at startup for a crash's leftovers).
pub fn clear_scratch() {
    if let Some(base) = SCRATCH.get() {
        clear_dir(base);
    }
}

/// A fresh folder for one copy, inside `base`. There is no fallback: copies of another browser's
/// data never go to the system temp folder, so an unset scratch folder is an error.
pub fn scratch_in(base: Option<&Path>) -> Result<tempfile::TempDir> {
    let base = base
        .ok_or_else(|| ImportError::Scratch(std::io::Error::other("no scratch folder was set")))?;
    std::fs::create_dir_all(base).map_err(ImportError::Scratch)?;
    tempfile::Builder::new()
        .prefix("copy-")
        .tempdir_in(base)
        .map_err(ImportError::Scratch)
}

/// True when `name` is one ordinary folder or file name: no separators, no `.`/`..`, not absolute.
/// Profile ids come from other browsers' files and are joined onto paths, so they must pass this.
pub fn safe_component(name: &str) -> bool {
    use std::path::Component;
    let mut it = Path::new(name).components();
    !name.contains(['/', '\\', '\0'])
        && matches!(
            (it.next(), it.next()),
            (Some(Component::Normal(n)), None) if n == name
        )
}

/// A private copy of a SQLite database (with its WAL) opened for reading. The copy is deleted on drop.
/// The source is only read: never opened by SQLite, so it keeps its mtime and gets no `-shm`.
pub struct SqliteCopy {
    _dir: tempfile::TempDir,
    pub conn: Connection,
}

/// `Ok(None)` when the file does not exist. A refusal (macOS privacy, file modes) is an error,
/// never "nothing found". A browser that is running may checkpoint between the copies, so a copy
/// that does not open cleanly is made again.
pub fn open_sqlite_copy(path: &Path) -> Result<Option<SqliteCopy>> {
    check(path)?;
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(path, e)),
    }
    let mut last = None;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        match copy_once(path) {
            Ok(Some(c)) => return Ok(Some(c)),
            Ok(None) => return Ok(None),
            Err(e @ ImportError::Sqlite(_)) => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("three attempts were made"))
}

fn copy_once(path: &Path) -> Result<Option<SqliteCopy>> {
    // Unit tests of the readers run without an app, so they use the system temp folder.
    #[cfg(test)]
    let tmp = std::env::temp_dir();
    #[cfg(test)]
    let base = Some(SCRATCH.get().map_or(tmp.as_path(), PathBuf::as_path));
    #[cfg(not(test))]
    let base = SCRATCH.get().map(PathBuf::as_path);
    let dir = scratch_in(base)?;
    let name = path.file_name().expect("a file has a name");
    let target = dir.path().join(name);
    match std::fs::copy(path, &target) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(path, e)),
    }
    let mut wal_name = name.to_os_string();
    wal_name.push("-wal");
    let wal = path.with_file_name(&wal_name);
    check(&wal)?;
    match std::fs::copy(&wal, dir.path().join(&wal_name)) {
        Ok(_) => {}
        // No WAL, or the browser checkpointed and removed it after the main file was copied.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(&wal, e)),
    }
    let conn = Connection::open(&target)?;
    // Forces the header and WAL to be read now, so a torn copy fails here and is retried.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })?;
    Ok(Some(SqliteCopy { _dir: dir, conn }))
}
