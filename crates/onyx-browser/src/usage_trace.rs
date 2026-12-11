//! A private record of how the user switches tabs, kept on this Mac for tuning the sleeper.
//! One JSON line per event in `usage-trace.jsonl`. Tabs and spaces appear only as salted hashes
//! (the salt is per install, in `usage-trace.salt`); never a URL or a title.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The file rotates (to `usage-trace.1.jsonl`, replacing the older one) at this size.
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const FILE: &str = "usage-trace.jsonl";
const OLD_FILE: &str = "usage-trace.1.jsonl";
const SALT_FILE: &str = "usage-trace.salt";

/// What a tab was doing when the user selected it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabState {
    /// Live and running (playing sound, say).
    Awake,
    /// Live but hidden and frozen: coming back needs no reload.
    Frozen,
    /// No page: selecting it is a tab fault and reloads it.
    Asleep,
}

/// One line of the trace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Record {
    /// The user selected a tab.
    Select {
        /// Seconds since the Unix epoch.
        t: f64,
        tab: String,
        space: String,
        st: TabState,
    },
    /// An awake tab's memory footprint, sampled every 30 seconds.
    Mem { t: f64, tab: String, mb: f64 },
    /// A hint woke (or thawed) a hidden tab ahead of a selection.
    Warm { t: f64, tab: String, kind: String },
    /// How a warm ended: used (with the head start in ms) or not.
    Outcome {
        t: f64,
        tab: String,
        kind: String,
        used: bool,
        head_ms: f64,
    },
}

pub struct UsageTrace {
    dir: PathBuf,
    salt: [u8; 16],
    size: u64,
}

fn fnv(salt: &[u8], bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in salt.iter().chain(bytes) {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

impl UsageTrace {
    /// Opens (creating the salt on first use) the trace in `dir`.
    pub fn open(dir: &Path) -> UsageTrace {
        let salt_path = dir.join(SALT_FILE);
        let salt = match fs::read(&salt_path)
            .ok()
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
        {
            Some(s) => s,
            None => {
                let s = *Uuid::new_v4().as_bytes();
                let _ = fs::create_dir_all(dir);
                let _ = fs::write(&salt_path, s);
                s
            }
        };
        let size = fs::metadata(dir.join(FILE)).map_or(0, |m| m.len());
        UsageTrace {
            dir: dir.to_owned(),
            salt,
            size,
        }
    }

    pub fn hash(&self, id: Uuid) -> String {
        fnv(&self.salt, id.as_bytes())
    }

    pub fn record_select(&mut self, t: f64, tab: Uuid, space: Uuid, st: TabState) {
        let r = Record::Select {
            t,
            tab: self.hash(tab),
            space: self.hash(space),
            st,
        };
        self.append(&r);
    }

    pub fn record_mem(&mut self, t: f64, tab: Uuid, mb: f64) {
        self.record_mems(t, &[(tab, mb)]);
    }

    /// One tick's samples, written with a single open of the file.
    pub fn record_mems(&mut self, t: f64, samples: &[(Uuid, f64)]) {
        let rs: Vec<Record> = samples
            .iter()
            .map(|(tab, mb)| Record::Mem {
                t,
                tab: self.hash(*tab),
                mb: *mb,
            })
            .collect();
        self.append_all(&rs);
    }

    pub fn record_warm(&mut self, t: f64, tab: Uuid, kind: &str) {
        let r = Record::Warm {
            t,
            tab: self.hash(tab),
            kind: kind.to_owned(),
        };
        self.append(&r);
    }

    pub fn record_outcome(&mut self, t: f64, tab: Uuid, kind: &str, used: bool, head_ms: f64) {
        let r = Record::Outcome {
            t,
            tab: self.hash(tab),
            kind: kind.to_owned(),
            used,
            head_ms,
        };
        self.append(&r);
    }

    fn append(&mut self, r: &Record) {
        self.append_all(std::slice::from_ref(r));
    }

    fn append_all(&mut self, rs: &[Record]) {
        let mut text = String::new();
        for r in rs {
            if let Ok(line) = serde_json::to_string(r) {
                text.push_str(&line);
                text.push('\n');
            }
        }
        if text.is_empty() {
            return;
        }
        if self.size + text.len() as u64 > MAX_BYTES {
            let _ = fs::rename(self.dir.join(FILE), self.dir.join(OLD_FILE));
            self.size = 0;
        }
        let file: std::io::Result<File> = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(FILE));
        // Losing a line is fine; the trace is only a tuning aid.
        if file.and_then(|mut f| f.write_all(text.as_bytes())).is_ok() {
            self.size += text.len() as u64;
        }
    }

    /// Deletes the trace and its salt (the next record starts a new, unlinkable trace).
    pub fn delete(&mut self) {
        for f in [FILE, OLD_FILE, SALT_FILE] {
            let _ = fs::remove_file(self.dir.join(f));
        }
        self.size = 0;
        self.salt = *Uuid::new_v4().as_bytes();
        let _ = fs::write(self.dir.join(SALT_FILE), self.salt);
    }
}

/// Reads records from a trace file's text, skipping lines that don't parse.
pub fn parse(text: &str) -> Vec<Record> {
    text.lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_hash_ids_and_never_hold_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = UsageTrace::open(dir.path());
        let (tab, space) = (Uuid::new_v4(), Uuid::new_v4());
        t.record_select(10.0, tab, space, TabState::Asleep);
        t.record_mem(40.0, tab, 123.5);
        let text = fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!text.contains(&tab.to_string()) && !text.contains(&space.to_string()));
        let rs = parse(&text);
        assert_eq!(rs.len(), 2);
        assert_eq!(
            rs[0],
            Record::Select {
                t: 10.0,
                tab: t.hash(tab),
                space: t.hash(space),
                st: TabState::Asleep
            }
        );
    }

    #[test]
    fn intent_records_are_hashed() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = UsageTrace::open(dir.path());
        let tab = Uuid::new_v4();
        t.record_warm(1.0, tab, "hover");
        t.record_outcome(2.0, tab, "hover", true, 180.0);
        let text = fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!text.contains(&tab.to_string()));
        assert_eq!(parse(&text).len(), 2);
    }

    #[test]
    fn a_tick_of_samples_is_one_write_of_many_lines() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = UsageTrace::open(dir.path());
        let ids: Vec<Uuid> = (0..4).map(|_| Uuid::new_v4()).collect();
        let rows: Vec<(Uuid, f64)> = ids.iter().map(|i| (*i, 80.0)).collect();
        t.record_mems(5.0, &rows);
        t.record_mems(6.0, &[]);
        let text = fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_eq!(parse(&text).len(), 4);
        assert_eq!(t.size, text.len() as u64);
    }

    #[test]
    fn the_hash_is_stable_per_install_and_differs_between_installs() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = Uuid::new_v4();
        let h = UsageTrace::open(a.path()).hash(id);
        assert_eq!(h, UsageTrace::open(a.path()).hash(id));
        assert_ne!(h, UsageTrace::open(b.path()).hash(id));
    }

    #[test]
    fn it_rotates_at_the_size_cap() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = UsageTrace::open(dir.path());
        t.record_mem(0.0, Uuid::new_v4(), 1.0);
        t.size = MAX_BYTES - 5;
        t.record_mem(1.0, Uuid::new_v4(), 1.0);
        assert!(dir.path().join(OLD_FILE).exists());
        assert!(fs::metadata(dir.path().join(FILE)).unwrap().len() < 200);
    }

    #[test]
    fn delete_removes_history_and_starts_a_new_salt() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = UsageTrace::open(dir.path());
        let id = Uuid::new_v4();
        let before = t.hash(id);
        t.record_mem(1.0, id, 1.0);
        t.delete();
        assert!(!dir.path().join(FILE).exists());
        assert_ne!(before, t.hash(id));
    }
}
