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

/// A private copy of a SQLite database (with its WAL) opened for reading. The copy is deleted on drop.
pub struct SqliteCopy {
    _dir: tempfile::TempDir,
    pub conn: Connection,
}

pub fn open_sqlite_copy(path: &Path) -> Result<Option<SqliteCopy>> {
    check(path)?;
    if !path.is_file() {
        return Ok(None);
    }
    let dir = tempfile::tempdir().map_err(|e| io(path, e))?;
    let name = path.file_name().expect("a file has a name");
    let target = dir.path().join(name);
    std::fs::copy(path, &target).map_err(|e| io(path, e))?;
    let mut wal_name = name.to_os_string();
    wal_name.push("-wal");
    let wal = path.with_file_name(&wal_name);
    if wal.is_file() {
        check(&wal)?;
        match std::fs::copy(&wal, dir.path().join(&wal_name)) {
            Ok(_) => {}
            // The browser checkpointed and removed it after the main file was copied.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(&wal, e)),
        }
    }
    let conn = Connection::open(&target)?;
    Ok(Some(SqliteCopy { _dir: dir, conn }))
}
