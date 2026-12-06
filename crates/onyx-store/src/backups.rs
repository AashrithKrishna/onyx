//! Daily backups: `Backups/<yyyy-mm-dd>/{structure,device}.json`, newest 7 days kept.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use onyx_core::swift_codable::{Date, to_unix};

pub const BACKUP_DAYS: usize = 7;
/// `pre-import-<unix seconds>` folders kept beyond the week-old ones.
pub const PRE_IMPORT_KEEP: usize = 3;
pub const PRE_IMPORT_PREFIX: &str = "pre-import-";
const WEEK: i64 = 7 * 86_400;

/// The folder an import backs up into before it writes.
pub fn pre_import_name(unix_seconds: i64) -> String {
    format!("{PRE_IMPORT_PREFIX}{unix_seconds}")
}

/// Removes `<prefix><unix seconds>` folders beyond the newest `keep`, except any made in the
/// last seven days before `now_unix`. Folders whose suffix is not a number are left alone.
pub fn prune_named(dir: &Path, prefix: &str, keep: usize, now_unix: i64) {
    let Ok(read) = fs::read_dir(backups_dir(dir)) else {
        return;
    };
    let mut stamped: Vec<(i64, PathBuf)> = read
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let t = name.strip_prefix(prefix)?.parse::<i64>().ok()?;
            Some((t, e.path()))
        })
        .collect();
    stamped.sort_by_key(|s| std::cmp::Reverse(s.0));
    for (t, path) in stamped.into_iter().skip(keep) {
        if now_unix - t >= WEEK {
            let _ = fs::remove_dir_all(path);
        }
    }
}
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

/// `yyyy-mm-dd` (an older backup) or `yyyy-mm-dd-hhmm` (UTC).
fn is_day_name(name: &str) -> bool {
    let b = name.as_bytes();
    (b.len() == 10 || (b.len() == 15 && b[10] == b'-'))
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 || i == 10 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// `yyyy-mm-dd-hhmm` (UTC) for an Apple-epoch date.
pub fn time_stamp(date: Date) -> String {
    let secs = to_unix(date).floor() as i64;
    let m = secs.rem_euclid(86_400) / 60;
    format!("{}-{:02}{:02}", day_stamp(date), m / 60, m % 60)
}

/// When the backup folder `name` was made (Unix seconds); an older day-named one counts as
/// the start of its day.
fn stamp_unix(name: &str) -> Option<i64> {
    if !is_day_name(name) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| name.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    // Howard Hinnant's days_from_civil.
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let tod = if name.len() == 15 {
        n(11..13)? * 3600 + n(13..15)? * 60
    } else {
        0
    };
    Some(days * 86_400 + tod)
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
    prune(dir, BACKUP_DAYS, i64::MAX);
    Ok(())
}

/// Backs up the current files unless the newest backup is younger than `hours`, then keeps the
/// newest `keep` backups (at least one).
pub fn make_every(dir: &Path, now: Date, keep: usize, hours: u32) -> io::Result<()> {
    let now_unix = to_unix(now) as i64;
    // A backup dated after `now` (the clock was set back) says nothing about when the last
    // real one was made, so it is ignored here and pruned first below.
    let newest = folders(dir)
        .iter()
        .filter_map(|p| p.file_name()?.to_str().and_then(stamp_unix))
        .filter(|t| *t <= now_unix)
        .max();
    let due = newest.is_none_or(|t| now_unix - t >= i64::from(hours.max(1)) * 3600);
    if due && dir.join(FILES[0]).exists() {
        copy_into(dir, &time_stamp(now))?;
    }
    // At least two, so one bad write can never replace the only good backup.
    prune(dir, keep.max(2), now_unix);
    Ok(())
}

/// Keeps the newest `keep` dated backups. Ones dated after `now_unix` count as the oldest.
fn prune(dir: &Path, keep: usize, now_unix: i64) {
    let mut dated: Vec<PathBuf> = folders(dir)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_day_name)
        })
        .collect();
    // `folders` is newest name first; a stable sort moves the future-dated ones to the end.
    dated.sort_by_key(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .and_then(stamp_unix)
            .is_some_and(|t| t > now_unix)
    });
    for old in dated.into_iter().skip(keep) {
        let _ = fs::remove_dir_all(old);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    prune_named(dir, PRE_IMPORT_PREFIX, PRE_IMPORT_KEEP, now);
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

    #[test]
    fn backups_follow_the_count_and_the_interval() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("structure.json"), b"{}").unwrap();
        // Apple-epoch seconds; one hour apart.
        let t0 = 817_204_415.0;
        for h in [0.0, 1.0, 1.5, 2.0, 3.0, 4.0] {
            make_every(dir.path(), t0 + h * 3600.0, 3, 1).unwrap();
        }
        let n = names(dir.path());
        // 1.5 h is inside the interval after the 1 h backup; the oldest are pruned to 3.
        assert_eq!(n.len(), 3, "{n:?}");
        assert_eq!(n.last().unwrap(), &time_stamp(t0 + 4.0 * 3600.0));
        // A long interval makes no new backup.
        make_every(dir.path(), t0 + 5.0 * 3600.0, 3, 24).unwrap();
        assert_eq!(names(dir.path()), n);
        // An older day-named backup counts as the start of its day.
        assert_eq!(stamp_unix("2026-11-24"), Some(1_795_478_400));
        assert_eq!(
            stamp_unix("2026-11-24-0913"),
            Some(1_795_478_400 + 9 * 3600 + 13 * 60)
        );
    }

    #[test]
    fn keep_has_a_floor_of_two() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("structure.json"), b"{}").unwrap();
        let t0 = 817_204_415.0;
        for h in 0..4 {
            make_every(dir.path(), t0 + f64::from(h) * 7200.0, 1, 1).unwrap();
        }
        assert_eq!(names(dir.path()).len(), 2);
    }

    #[test]
    fn a_future_dated_newest_backup_does_not_stop_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("structure.json"), b"{}").unwrap();
        let now = 817_204_415.0;
        // The clock was set back: the only backup is ten days ahead of "now".
        let future = time_stamp(now + 10.0 * 86_400.0);
        copy_into(dir.path(), &future).unwrap();
        make_every(dir.path(), now, 7, 24).unwrap();
        assert!(
            names(dir.path()).contains(&time_stamp(now)),
            "{:?}",
            names(dir.path())
        );
        // Within the interval a second write makes no third backup.
        make_every(dir.path(), now + 60.0, 7, 24).unwrap();
        assert_eq!(names(dir.path()).len(), 2);
        // Pruning drops the future-dated one first.
        make_every(dir.path(), now + 25.0 * 3600.0, 2, 24).unwrap();
        let n = names(dir.path());
        assert!(!n.contains(&future) && n.len() == 2, "{n:?}");
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = folders(dir)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn pre_import_backup_survives_daily_prune() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("structure.json"), b"{}").unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        copy_into(dir.path(), &pre_import_name(now)).unwrap();
        for d in 1..=9 {
            fs::create_dir_all(backups_dir(dir.path()).join(format!("2026-11-{d:02}"))).unwrap();
        }
        make(dir.path(), "2026-11-10").unwrap();
        let n = names(dir.path());
        assert!(n.contains(&pre_import_name(now)), "{n:?}");
        assert!(
            backups_dir(dir.path())
                .join(pre_import_name(now))
                .join("structure.json")
                .exists()
        );
    }

    #[test]
    fn pre_import_backups_keep_newest_three() {
        let dir = tempfile::tempdir().unwrap();
        let now = 2_000_000_000;
        let day = 86_400;
        // Five old ones, plus one from yesterday.
        for t in [
            now - 50 * day,
            now - 40 * day,
            now - 30 * day,
            now - 20 * day,
            now - 10 * day,
            now - day,
        ] {
            fs::create_dir_all(backups_dir(dir.path()).join(pre_import_name(t))).unwrap();
        }
        fs::create_dir_all(backups_dir(dir.path()).join("pre-import-notes")).unwrap();
        prune_named(dir.path(), PRE_IMPORT_PREFIX, PRE_IMPORT_KEEP, now);
        let mut want: Vec<String> = [now - day, now - 10 * day, now - 20 * day]
            .iter()
            .map(|t| pre_import_name(*t))
            .collect();
        want.push("pre-import-notes".into());
        want.sort();
        assert_eq!(names(dir.path()), want);
        // A fourth one younger than a week is never deleted.
        fs::create_dir_all(backups_dir(dir.path()).join(pre_import_name(now - 2 * day))).unwrap();
        prune_named(dir.path(), PRE_IMPORT_PREFIX, PRE_IMPORT_KEEP, now);
        assert!(names(dir.path()).contains(&pre_import_name(now - 2 * day)));
        assert!(!names(dir.path()).contains(&pre_import_name(now - 20 * day)));
    }
}
