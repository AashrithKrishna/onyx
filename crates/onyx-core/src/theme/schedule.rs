//! Per-space theme schedules (after Vivaldi): follow the system's light or dark, or switch at
//! set times of day. Pure: the caller supplies the clock and the system appearance.

use serde::{Deserialize, Serialize};

use super::SpaceTheme;

pub const MINUTES_PER_DAY: u32 = 24 * 60;

/// Which of a schedule's two themes is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// Light (follow system) or day (set times).
    First,
    /// Dark (follow system) or night (set times).
    Second,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Off,
    /// `first` is the light theme, `second` the dark one.
    System,
    /// `first` is the day theme from `day_start`, `second` the night theme from `night_start`
    /// (minutes after midnight).
    Times,
}

fn default_day() -> u32 {
    7 * 60
}
fn default_night() -> u32 {
    19 * 60
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    #[serde(default)]
    pub mode: Mode,
    #[serde(default = "default_day")]
    pub day_start: u32,
    #[serde(default = "default_night")]
    pub night_start: u32,
    #[serde(default)]
    pub first: Option<SpaceTheme>,
    #[serde(default)]
    pub second: Option<SpaceTheme>,
}

impl Default for Schedule {
    fn default() -> Self {
        Schedule {
            mode: Mode::Off,
            day_start: default_day(),
            night_start: default_night(),
            first: None,
            second: None,
        }
    }
}

/// `HH:MM` for a minute of the day.
pub fn format_time(minutes: u32) -> String {
    let m = minutes % MINUTES_PER_DAY;
    format!("{:02}:{:02}", m / 60, m % 60)
}

pub fn parse_time(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

impl Schedule {
    pub fn is_on(&self) -> bool {
        self.mode != Mode::Off
    }

    /// The slot wanted at `now` (minutes after midnight) when the system is `system_dark`.
    pub fn slot_at(&self, now: u32, system_dark: bool) -> Option<Slot> {
        match self.mode {
            Mode::Off => None,
            Mode::System => Some(if system_dark {
                Slot::Second
            } else {
                Slot::First
            }),
            Mode::Times => {
                let (d, n, now) = (
                    self.day_start % MINUTES_PER_DAY,
                    self.night_start % MINUTES_PER_DAY,
                    now % MINUTES_PER_DAY,
                );
                let day = if d == n {
                    true
                } else if d < n {
                    (d..n).contains(&now)
                } else {
                    now >= d || now < n
                };
                Some(if day { Slot::First } else { Slot::Second })
            }
        }
    }

    pub fn theme(&self, slot: Slot) -> Option<&SpaceTheme> {
        match slot {
            Slot::First => self.first.as_ref(),
            Slot::Second => self.second.as_ref(),
        }
    }

    pub fn set_theme(&mut self, slot: Slot, theme: SpaceTheme) {
        match slot {
            Slot::First => self.first = Some(theme),
            Slot::Second => self.second = Some(theme),
        }
    }

    /// Minutes from `now` to the next switch (set times only).
    pub fn minutes_to_next(&self, now: u32) -> Option<u32> {
        if self.mode != Mode::Times {
            return None;
        }
        let (d, n) = (
            self.day_start % MINUTES_PER_DAY,
            self.night_start % MINUTES_PER_DAY,
        );
        if d == n {
            return None;
        }
        let until = |t: u32| (t + MINUTES_PER_DAY - now % MINUTES_PER_DAY) % MINUTES_PER_DAY;
        Some(
            [d, n]
                .into_iter()
                .map(until)
                .map(|m| if m == 0 { MINUTES_PER_DAY } else { m })
                .min()?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(d: &str, n: &str) -> Schedule {
        Schedule {
            mode: Mode::Times,
            day_start: parse_time(d).unwrap(),
            night_start: parse_time(n).unwrap(),
            ..Schedule::default()
        }
    }

    #[test]
    fn off_has_no_slot() {
        assert_eq!(Schedule::default().slot_at(600, true), None);
    }

    #[test]
    fn system_follows_appearance() {
        let s = Schedule {
            mode: Mode::System,
            ..Schedule::default()
        };
        assert_eq!(s.slot_at(0, false), Some(Slot::First));
        assert_eq!(s.slot_at(0, true), Some(Slot::Second));
    }

    #[test]
    fn times_switch_at_the_start_minutes() {
        let s = times("07:00", "19:30");
        let at = |t: &str| s.slot_at(parse_time(t).unwrap(), false);
        assert_eq!(at("06:59"), Some(Slot::Second));
        assert_eq!(at("07:00"), Some(Slot::First));
        assert_eq!(at("19:29"), Some(Slot::First));
        assert_eq!(at("19:30"), Some(Slot::Second));
        assert_eq!(at("00:00"), Some(Slot::Second));
    }

    #[test]
    fn a_day_that_wraps_midnight_works() {
        let s = times("20:00", "06:00");
        let at = |t: &str| s.slot_at(parse_time(t).unwrap(), false);
        assert_eq!(at("23:00"), Some(Slot::First));
        assert_eq!(at("03:00"), Some(Slot::First));
        assert_eq!(at("12:00"), Some(Slot::Second));
    }

    #[test]
    fn equal_times_stay_on_the_day_theme() {
        let s = times("08:00", "08:00");
        assert_eq!(s.slot_at(0, false), Some(Slot::First));
        assert_eq!(s.minutes_to_next(0), None);
    }

    #[test]
    fn next_switch_counts_forward_across_midnight() {
        let s = times("07:00", "19:00");
        assert_eq!(s.minutes_to_next(parse_time("18:00").unwrap()), Some(60));
        assert_eq!(
            s.minutes_to_next(parse_time("19:00").unwrap()),
            Some(12 * 60)
        );
        assert_eq!(
            s.minutes_to_next(parse_time("23:00").unwrap()),
            Some(8 * 60)
        );
    }

    #[test]
    fn times_parse_and_format() {
        assert_eq!(parse_time("7:05"), Some(425));
        assert_eq!(format_time(425), "07:05");
        for bad in ["24:00", "7", "a:b", "12:60", ""] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn serde_round_trips() {
        let mut s = times("07:00", "19:00");
        s.set_theme(Slot::First, SpaceTheme::default());
        let back: Schedule = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let off: Schedule = serde_json::from_str("{}").unwrap();
        assert!(!off.is_on());
    }
}
