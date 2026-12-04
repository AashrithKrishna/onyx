//! Daily backups: `Backups/<yyyy-mm-dd>/{structure,device}.json`, newest 7 days kept.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use onyx_core::swift_codable::{Date, to_unix};

pub const BACKUP_DAYS: usize = 7;
pub const FILES: [&str; 2] = ["structure.json", "device.json"];

pub fn backups_dir(dir: &Path) -> PathBuf {
    dir.join("Backups")
}

/// `yyyy-mm-dd` (UTC) for an Apple-epoch date.
pub fn day_stamp(date: Date) -> String {
    let days = (to_unix(date) / 86_400.0).floor() as i64;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn is_day_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// Backup folders to try on recovery: dated ones newest first, then any other (such as
/// `pre-migrate-v0`).
pub fn folders(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(backups_dir(dir)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = read
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort_by(|a, b| (!is_day_name(a), b).cmp(&(!is_day_name(b), a)));
    names
        .into_iter()
        .map(|n| backups_dir(dir).join(n))
        .collect()
}

/// Copies whichever of the two files exist into `Backups/<name>/`. The folder is staged under a
/// dot-name and renamed last, so a failed or interrupted copy never leaves a half-filled backup.
pub fn copy_into(dir: &Path, name: &str) -> io::Result<()> {
    let root = backups_dir(dir);
    let staging = root.join(format!(".{name}.tmp"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let copied = (|| {
        for file in FILES {
            let source = dir.join(file);
            if source.exists() {
                crate::atomic::write(&staging.join(file), &fs::read(&source)?)?;
            }
        }
        let target = root.join(name);
        let _ = fs::remove_dir_all(&target);
        fs::rename(&staging, &target)
    })();
    if copied.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    copied
}

/// Backs up the current files under `day` unless that folder exists, then keeps the newest
/// `BACKUP_DAYS` dated folders.
pub fn make(dir: &Path, day: &str) -> io::Result<()> {
    if !backups_dir(dir).join(day).exists() && dir.join(FILES[0]).exists() {
        copy_into(dir, day)?;
    }
    prune(dir);
    Ok(())
}

fn prune(dir: &Path) {
    let dated: Vec<PathBuf> = folders(dir)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_day_name)
        })
        .collect();
    for old in dated.into_iter().skip(BACKUP_DAYS) {
        let _ = fs::remove_dir_all(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_stamp_matches_known_date() {
        // 817204415 Apple seconds is 1795511615 Unix seconds, 2026-11-24T09:13:35Z.
        assert_eq!(day_stamp(817_204_415.994_72), "2026-11-24");
        assert_eq!(day_stamp(0.0), "2001-01-01");
    }

    #[test]
    fn backups_keep_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        for d in 1..=10 {
            fs::create_dir_all(backups_dir(dir.path()).join(format!("2026-11-{d:02}"))).unwrap();
        }
        fs::create_dir_all(backups_dir(dir.path()).join("pre-migrate-v0")).unwrap();
        make(dir.path(), "2026-11-11").unwrap();
        let names: Vec<String> = folders(dir.path())
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        // Seven dated folders (the empty 11th is not created without a structure file),
        // newest first, then the migration backup.
        assert_eq!(
            names,
            [
                "2026-11-10",
                "2026-11-09",
                "2026-11-08",
                "2026-11-07",
                "2026-11-06",
                "2026-11-05",
                "2026-11-04",
                "pre-migrate-v0"
            ]
        );
    }
}
