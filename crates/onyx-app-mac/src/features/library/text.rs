//! The Library's pure helpers: drop placement, labels and dates. No AppKit, so they unit-test.

use onyx_history::{ClearRange, local_midnight};
use uuid::Uuid;

const DAY: i64 = 86_400;
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The row a drop at `index` lands after, skipping the dragged row itself.
pub fn drop_after(rows: &[Uuid], index: usize, dragged: Uuid) -> Option<Uuid> {
    rows[..index.min(rows.len())]
        .iter()
        .rev()
        .copied()
        .find(|&id| id != dragged)
}

/// What VoiceOver reads for a space column.
pub fn column_label(index: usize, count: usize, name: &str) -> String {
    format!("Space {} of {count}, {name}", index + 1)
}

/// (year, month 1–12, day) of a Unix day number (Howard Hinnant's civil-from-days).
fn civil(days: i64) -> (i64, usize, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m as usize, d)
}

/// "Today", "Yesterday", else "5 December" (with the year when it isn't this year).
pub fn day_title(day_start: i64, now: i64, utc_offset: i32) -> String {
    let today = local_midnight(now, utc_offset);
    if day_start >= today {
        return "Today".into();
    }
    if day_start >= today - DAY {
        return "Yesterday".into();
    }
    let off = i64::from(utc_offset);
    let (y, m, d) = civil((day_start + off).div_euclid(DAY));
    let (this_year, _, _) = civil((now + off).div_euclid(DAY));
    if y == this_year {
        format!("{d} {}", MONTHS[m - 1])
    } else {
        format!("{d} {} {y}", MONTHS[m - 1])
    }
}

/// Local 24-hour time, "09:05".
pub fn clock(at: i64, utc_offset: i32) -> String {
    let secs = (at + i64::from(utc_offset)).rem_euclid(DAY);
    format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60)
}

pub fn alert_title(range: ClearRange) -> String {
    match range {
        ClearRange::All => "Clear all history?".into(),
        ClearRange::Today => "Clear history from today?".into(),
        r => format!("Clear history from the {}?", r.label().to_lowercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_after_skips_the_dragged_row() {
        let [a, b, c] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let rows = [a, b, c];
        assert_eq!(drop_after(&rows, 0, c), None);
        assert_eq!(drop_after(&rows, 2, c), Some(b));
        assert_eq!(drop_after(&rows, 2, b), Some(a));
        assert_eq!(drop_after(&rows, 9, c), Some(b));
    }

    #[test]
    fn column_label_counts_from_one() {
        assert_eq!(column_label(1, 3, "School"), "Space 2 of 3, School");
    }

    #[test]
    fn day_titles() {
        let now = 1_800_000_000; // 2027-01-15 08:00 UTC
        let today = local_midnight(now, 0);
        assert_eq!(day_title(today, now, 0), "Today");
        assert_eq!(day_title(today - DAY, now, 0), "Yesterday");
        assert_eq!(day_title(today - 3 * DAY, now, 0), "12 January");
        assert_eq!(day_title(today - 20 * DAY, now, 0), "26 December 2026");
        assert_eq!(clock(now, 19_800), "13:30");
    }

    #[test]
    fn alert_titles() {
        assert_eq!(
            alert_title(ClearRange::LastHour),
            "Clear history from the last hour?"
        );
        assert_eq!(alert_title(ClearRange::Today), "Clear history from today?");
        assert_eq!(alert_title(ClearRange::All), "Clear all history?");
    }
}
