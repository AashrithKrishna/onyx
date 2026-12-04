//! One Onyx process per data directory: `flock` on `<dir>/lock` picks the
//! primary, and later launches forward their URLs over `<dir>/ipc.sock`.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// Longest message a secondary may send; anything longer is dropped.
const MAX_MESSAGE: u64 = 64 * 1024;

pub enum Acquire {
    Primary(Listener),
    Secondary(Forwarder),
}

pub struct Listener {
    socket: UnixListener,
    // Held open for the life of the process; the kernel drops the lock if we crash.
    _lock: File,
}

pub struct Forwarder {
    socket: PathBuf,
}

/// Becomes the primary instance for `dir`, or returns a forwarder to the one that already is.
pub fn acquire(dir: &Path) -> io::Result<Acquire> {
    std::fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("lock"))?;
    let socket = dir.join("ipc.sock");
    // SAFETY: flock on a file descriptor we own; it stays open while `lock` lives.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = io::Error::last_os_error();
        return if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
            Ok(Acquire::Secondary(Forwarder { socket }))
        } else {
            Err(err)
        };
    }
    // We hold the lock, so any existing socket was left by a process that died.
    match std::fs::remove_file(&socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    Ok(Acquire::Primary(Listener {
        socket: UnixListener::bind(&socket)?,
        _lock: lock,
    }))
}

impl Forwarder {
    /// Sends `urls` to the primary as one newline-terminated JSON array.
    pub fn send(&self, urls: &[String]) -> io::Result<()> {
        let mut line = serde_json::to_vec(urls)?;
        line.push(b'\n');
        // The primary may hold the lock but not have bound the socket yet.
        let mut tries = 0;
        let mut stream = loop {
            match UnixStream::connect(&self.socket) {
                Ok(s) => break s,
                Err(e) if tries >= 20 => return Err(e),
                Err(_) => {
                    tries += 1;
                    thread::sleep(Duration::from_millis(50));
                }
            }
        };
        stream.write_all(&line)
    }
}

impl Listener {
    /// Blocks for each message a secondary sends. Malformed messages are skipped.
    pub fn incoming(&self) -> impl Iterator<Item = Vec<String>> {
        self.socket.incoming().filter_map(|stream| {
            let stream = stream.ok()?;
            // A client that never finishes its line must not stall the listener. macOS
            // rejects this with EINVAL once the peer has closed, when reading can't block anyway.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            BufReader::new(stream.take(MAX_MESSAGE))
                .read_line(&mut line)
                .ok()?;
            serde_json::from_str(&line).ok()
        })
    }

    /// Serves forwarded URLs on a background thread, calling `on_urls` on the main thread.
    pub fn spawn(self, on_urls: fn(Vec<String>)) {
        thread::spawn(move || {
            for urls in self.incoming() {
                dispatch2::DispatchQueue::main().exec_async(move || on_urls(urls));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn primary(dir: &Path) -> Listener {
        match acquire(dir).unwrap() {
            Acquire::Primary(l) => l,
            Acquire::Secondary(_) => panic!("expected primary"),
        }
    }

    fn secondary(dir: &Path) -> Forwarder {
        match acquire(dir).unwrap() {
            Acquire::Secondary(f) => f,
            Acquire::Primary(_) => panic!("expected secondary"),
        }
    }

    #[test]
    fn first_is_primary_second_is_secondary() {
        let dir = tempfile::tempdir().unwrap();
        let _first = primary(dir.path());
        secondary(dir.path());
    }

    #[test]
    fn secondary_forwards_urls() {
        let dir = tempfile::tempdir().unwrap();
        let listener = primary(dir.path());
        secondary(dir.path())
            .send(&["https://x.com".to_string()])
            .unwrap();
        assert_eq!(
            listener.incoming().next(),
            Some(vec!["https://x.com".to_string()])
        );
    }

    #[test]
    fn stale_socket_after_crash_is_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lock"), "").unwrap();
        // A socket file left bound by a dead process.
        drop(std::os::unix::net::UnixListener::bind(dir.path().join("ipc.sock")).unwrap());
        let listener = primary(dir.path());
        secondary(dir.path())
            .send(&["https://y.com".to_string()])
            .unwrap();
        assert_eq!(
            listener.incoming().next(),
            Some(vec!["https://y.com".to_string()])
        );
    }
}
