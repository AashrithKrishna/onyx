//! Dates and "N days ago" in the Mac's language and region (the current locale), through
//! Foundation's formatters, so "Yesterday" reads "Gestern" on a German Mac and the day and month
//! come in the region's order. Each function takes an optional locale identifier (`None` is the
//! Mac's own) so a test can pin one.

use objc2::rc::Retained;
use objc2_foundation::{
    NSDate, NSDateComponents, NSDateFormatter, NSFormattingContext, NSLocale,
    NSRelativeDateTimeFormatter, NSRelativeDateTimeFormatterStyle, NSString, NSTimeZone,
};

fn locale(id: Option<&str>) -> Retained<NSLocale> {
    match id {
        Some(id) => NSLocale::localeWithLocaleIdentifier(&NSString::from_str(id)),
        None => NSLocale::currentLocale(),
    }
}

/// "Today", "Yesterday", else "3 days ago", in the locale and capitalised for the start of a
/// line. `days_ago` is 0 for today.
pub fn days_ago(days_ago: u32, locale_id: Option<&str>) -> String {
    let formatter = NSRelativeDateTimeFormatter::new();
    formatter.setDateTimeStyle(NSRelativeDateTimeFormatterStyle::Named);
    formatter.setFormattingContext(NSFormattingContext::BeginningOfSentence);
    formatter.setLocale(Some(&locale(locale_id)));
    let parts = NSDateComponents::new();
    parts.setDay(-(days_ago as isize));
    formatter
        .localizedStringFromDateComponents(&parts)
        .to_string()
}

/// A calendar day as the locale writes day and month ("15 January", "January 15"), with the
/// year when `with_year`. `day_start` is the day's local midnight in unix seconds and `utc_offset`
/// that zone's offset, so the day is the one the user lived.
pub fn day_and_month(
    day_start: i64,
    utc_offset: i32,
    with_year: bool,
    locale_id: Option<&str>,
) -> String {
    let formatter = NSDateFormatter::new();
    formatter.setLocale(Some(&locale(locale_id)));
    formatter.setTimeZone(Some(&NSTimeZone::timeZoneForSecondsFromGMT(
        utc_offset as isize,
    )));
    formatter.setLocalizedDateFormatFromTemplate(&NSString::from_str(if with_year {
        "dMMMMy"
    } else {
        "dMMMM"
    }));
    // An hour past midnight: clear of any daylight-saving edge in the zone.
    let date = NSDate::dateWithTimeIntervalSince1970((day_start + 3600) as f64);
    formatter.stringFromDate(&date).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_ago_follows_the_language() {
        assert_eq!(days_ago(0, Some("en_GB")), "Today");
        assert_eq!(days_ago(1, Some("en_GB")), "Yesterday");
        assert_eq!(days_ago(3, Some("en_GB")), "3 days ago");
        assert_eq!(days_ago(0, Some("de_DE")), "Heute");
        assert_eq!(days_ago(1, Some("de_DE")), "Gestern");
        assert_eq!(days_ago(3, Some("de_DE")), "Vor 3 Tagen");
    }

    #[test]
    fn day_and_month_follow_the_region() {
        // 2027-01-12 00:00 UTC.
        let day = 1_799_712_000;
        assert_eq!(day_and_month(day, 0, false, Some("en_GB")), "12 January");
        assert_eq!(day_and_month(day, 0, false, Some("en_US")), "January 12");
        assert_eq!(
            day_and_month(day, 0, true, Some("en_GB")),
            "12 January 2027"
        );
        assert_eq!(day_and_month(day, 0, false, Some("de_DE")), "12. Januar");
        // The zone decides which day it is: 02:00 at +02:00 is still the 12th.
        assert_eq!(
            day_and_month(day - 7200, 7200, false, Some("en_GB")),
            "12 January"
        );
    }
}
