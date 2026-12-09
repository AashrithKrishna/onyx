//! The tab sleeper: decides which awake tabs to put to sleep. Pure policy, driven with an
//! explicit `now` (seconds), ported from Nook's `TabCompositorView` with the spec's values.

use std::collections::HashMap;

use onyx_settings::{Key, Registry};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Nook's `TabManagementMode`, plus Custom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SleepMode {
    PowerSaving,
    Standard,
    Performance,
    Custom,
}

/// What a memory-pressure warning unloads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pressure {
    /// Keep the shown tab plus this many of the most recent.
    KeepRecent(usize),
    /// Unload this percent of the sleepable awake tabs, rounded up.
    UnloadPercent(u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    /// Seconds hidden before a tab sleeps.
    pub sleep_after: f64,
    /// At most this many hidden tabs stay awake.
    pub max_awake: Option<usize>,
    /// Sleep every hidden tab when the app goes to the background.
    pub in_background: bool,
    pub warning: Pressure,
}

impl SleepMode {
    pub fn rules(self, custom: &Rules) -> Rules {
        let preset = |sleep_after, max_awake, in_background, warning| Rules {
            sleep_after,
            max_awake,
            in_background,
            warning,
        };
        match self {
            SleepMode::PowerSaving => preset(300.0, Some(3), true, Pressure::KeepRecent(2)),
            SleepMode::Standard => preset(600.0, Some(5), false, Pressure::UnloadPercent(50)),
            SleepMode::Performance => preset(14400.0, None, false, Pressure::UnloadPercent(25)),
            SleepMode::Custom => *custom,
        }
    }
}

/// Reasons a tab must stay awake whatever the policy says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub audio: bool,
    pub capture: bool,
    pub dirty_form: bool,
    pub visible_split: bool,
    pub extension_page: bool,
    /// The site is on the user's "never sleep these sites" list.
    pub user_kept: bool,
}

/// True when `host` is on `list` or under a listed site (`www.` ignored, case ignored).
pub fn host_listed(list: &[String], host: &str) -> bool {
    let norm = |s: &str| s.trim().trim_start_matches("www.").to_lowercase();
    let host = norm(host);
    list.iter()
        .map(|e| norm(e))
        .any(|e| !e.is_empty() && (host == e || host.ends_with(&format!(".{e}"))))
}

impl Flags {
    pub fn pinned(&self) -> bool {
        self.audio
            || self.capture
            || self.dirty_form
            || self.visible_split
            || self.extension_page
            || self.user_kept
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Warning,
    Critical,
}

#[derive(Clone, Copy, Debug)]
struct Tab {
    awake: bool,
    shown: bool,
    /// When the tab was last shown or hidden.
    last: f64,
    flags: Flags,
}

pub struct Sleeper {
    rules: Rules,
    tabs: HashMap<Uuid, Tab>,
}

impl Sleeper {
    /// Tabs shown this recently don't count as awake-cap victims (Nook's grace period).
    pub const GRACE: f64 = 30.0;

    pub fn new(rules: Rules) -> Sleeper {
        Sleeper {
            rules,
            tabs: HashMap::new(),
        }
    }

    pub fn rules(&self) -> Rules {
        self.rules
    }

    pub fn set_rules(&mut self, rules: Rules) {
        self.rules = rules;
    }

    fn tab(&mut self, id: Uuid, now: f64) -> &mut Tab {
        self.tabs.entry(id).or_insert(Tab {
            awake: false,
            shown: false,
            last: now,
            flags: Flags::default(),
        })
    }

    /// The tab got a live view.
    pub fn woke(&mut self, id: Uuid, now: f64) {
        let t = self.tab(id, now);
        t.awake = true;
        t.last = now;
    }

    pub fn shown(&mut self, id: Uuid, now: f64) {
        let t = self.tab(id, now);
        t.awake = true;
        t.shown = true;
        t.last = now;
    }

    pub fn hidden(&mut self, id: Uuid, now: f64) {
        let t = self.tab(id, now);
        t.shown = false;
        t.last = now;
    }

    pub fn slept(&mut self, id: Uuid) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.awake = false;
            t.shown = false;
        }
    }

    pub fn forget(&mut self, id: Uuid) {
        self.tabs.remove(&id);
    }

    pub fn set_flags(&mut self, id: Uuid, flags: Flags) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.flags = flags;
        }
    }

    pub fn is_awake(&self, id: Uuid) -> bool {
        self.tabs.get(&id).is_some_and(|t| t.awake)
    }

    pub fn awake(&self) -> Vec<Uuid> {
        self.tabs
            .iter()
            .filter(|(_, t)| t.awake)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Awake, hidden and not pinned awake by a flag; least recently used first.
    fn sleepable(&self) -> Vec<(Uuid, f64)> {
        let mut v: Vec<(Uuid, f64)> = self
            .tabs
            .iter()
            .filter(|(_, t)| t.awake && !t.shown && !t.flags.pinned())
            .map(|(id, t)| (*id, t.last))
            .collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        v
    }

    /// Tabs to sleep now: those hidden longer than `sleep_after`, then the least recent above
    /// the awake cap (sparing tabs shown in the last `GRACE` seconds).
    pub fn due(&self, now: f64) -> Vec<Uuid> {
        let sleepable = self.sleepable();
        let mut out: Vec<Uuid> = sleepable
            .iter()
            .filter(|(_, last)| now - last >= self.rules.sleep_after)
            .map(|(id, _)| *id)
            .collect();
        if let Some(cap) = self.rules.max_awake {
            let left = sleepable.len() - out.len();
            let over = left.saturating_sub(cap);
            let extra: Vec<Uuid> = sleepable
                .iter()
                .filter(|(id, last)| !out.contains(id) && now - last >= Self::GRACE)
                .take(over)
                .map(|(id, _)| *id)
                .collect();
            out.extend(extra);
        }
        out
    }

    pub fn on_pressure(&self, level: Level, _now: f64) -> Vec<Uuid> {
        let sleepable = self.sleepable();
        let count = match (level, self.rules.warning) {
            (Level::Critical, _) => sleepable.len(),
            (Level::Warning, Pressure::KeepRecent(keep)) => {
                let awake = self.tabs.values().filter(|t| t.awake).count();
                awake.saturating_sub(1 + keep)
            }
            (Level::Warning, Pressure::UnloadPercent(p)) => {
                (sleepable.len() * usize::from(p.min(100))).div_ceil(100)
            }
        };
        sleepable
            .into_iter()
            .take(count)
            .map(|(id, _)| id)
            .collect()
    }

    pub fn on_background(&self, _now: f64) -> Vec<Uuid> {
        if !self.rules.in_background {
            return Vec::new();
        }
        self.sleepable().into_iter().map(|(id, _)| id).collect()
    }

    /// When `due` next has something to say, if ever.
    pub fn next_deadline(&self, now: f64) -> Option<f64> {
        let sleepable = self.sleepable();
        let timeout = sleepable
            .iter()
            .map(|(_, last)| last + self.rules.sleep_after)
            .min_by(f64::total_cmp);
        let grace = self
            .rules
            .max_awake
            .filter(|cap| sleepable.len() > *cap)
            .and_then(|_| {
                sleepable
                    .iter()
                    .map(|(_, last)| last + Self::GRACE)
                    .filter(|t| *t > now)
                    .min_by(f64::total_cmp)
            });
        [timeout, grace]
            .into_iter()
            .flatten()
            .min_by(f64::total_cmp)
    }
}

/// The sleeper's settings keys. The UI for them comes in step 10.
pub struct SleeperKeys {
    pub mode: Key<SleepMode>,
    pub after_secs: Key<u64>,
    pub max_awake: Key<Option<usize>>,
    pub in_background: Key<bool>,
    pub pressure_percent: Key<u8>,
    pub preview_delay_ms: Key<u64>,
}

pub fn register(r: &mut Registry) -> SleeperKeys {
    SleeperKeys {
        mode: r.register(
            "tabs.sleep.mode",
            SleepMode::Standard,
            "Tab sleeping",
            &["sleep", "unload", "memory", "power saving", "performance"],
        ),
        after_secs: r.register(
            "tabs.sleep.after_secs",
            1800,
            "Sleep tabs after (custom)",
            &["sleep", "timeout"],
        ),
        max_awake: r.register(
            "tabs.sleep.max_awake",
            None,
            "Most awake tabs (custom)",
            &["sleep", "limit"],
        ),
        in_background: r.register(
            "tabs.sleep.in_background",
            false,
            "Sleep tabs when Onyx is in the background (custom)",
            &["sleep", "background"],
        ),
        pressure_percent: r.register(
            "tabs.sleep.pressure_percent",
            50,
            "Tabs to sleep when memory is low (custom)",
            &["sleep", "memory pressure"],
        ),
        preview_delay_ms: r.register(
            "tabs.preview.delay_ms",
            350,
            "Tab preview delay",
            &["hover", "preview", "card"],
        ),
    }
}

/// The rules the sleep settings in `r` give now (`None` before `register`), for a change made
/// while the app runs.
pub fn current_rules(r: &Registry) -> Option<Rules> {
    let keys = SleeperKeys {
        mode: r.existing_key("tabs.sleep.mode")?,
        after_secs: r.existing_key("tabs.sleep.after_secs")?,
        max_awake: r.existing_key("tabs.sleep.max_awake")?,
        in_background: r.existing_key("tabs.sleep.in_background")?,
        pressure_percent: r.existing_key("tabs.sleep.pressure_percent")?,
        preview_delay_ms: r.existing_key("tabs.preview.delay_ms")?,
    };
    Some(keys.rules(r))
}

impl SleeperKeys {
    pub fn rules(&self, r: &Registry) -> Rules {
        let custom = Rules {
            sleep_after: r.get(&self.after_secs) as f64,
            max_awake: r.get(&self.max_awake),
            in_background: r.get(&self.in_background),
            warning: Pressure::UnloadPercent(r.get(&self.pressure_percent)),
        };
        r.get(&self.mode).rules(&custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: usize) -> Vec<Uuid> {
        (0..n).map(|i| Uuid::from_u128(i as u128 + 1)).collect()
    }

    fn rules(mode: SleepMode) -> Rules {
        mode.rules(&CUSTOM)
    }

    const CUSTOM: Rules = Rules {
        sleep_after: 60.0,
        max_awake: Some(3),
        in_background: true,
        warning: Pressure::UnloadPercent(40),
    };

    /// `n` tabs, each woken and hidden at t = i, with tab `shown` (if any) on screen at t = n.
    fn sleeper(mode: SleepMode, n: usize, shown: Option<usize>) -> (Sleeper, Vec<Uuid>) {
        let mut s = Sleeper::new(rules(mode));
        let ids = ids(n);
        for (i, id) in ids.iter().enumerate() {
            s.woke(*id, i as f64);
            s.hidden(*id, i as f64);
        }
        if let Some(k) = shown {
            s.shown(ids[k], n as f64);
        }
        (s, ids)
    }

    #[test]
    fn modes_match_nook_table() {
        assert_eq!(
            rules(SleepMode::PowerSaving),
            Rules {
                sleep_after: 300.0,
                max_awake: Some(3),
                in_background: true,
                warning: Pressure::KeepRecent(2)
            }
        );
        assert_eq!(
            rules(SleepMode::Standard),
            Rules {
                sleep_after: 600.0,
                max_awake: Some(5),
                in_background: false,
                warning: Pressure::UnloadPercent(50)
            }
        );
        assert_eq!(
            rules(SleepMode::Performance),
            Rules {
                sleep_after: 14400.0,
                max_awake: None,
                in_background: false,
                warning: Pressure::UnloadPercent(25)
            }
        );
        assert_eq!(rules(SleepMode::Custom), CUSTOM);
    }

    #[test]
    fn standard_sleeps_hidden_tab_after_600s() {
        let (s, ids) = sleeper(SleepMode::Standard, 1, None);
        assert!(s.due(599.0).is_empty());
        assert_eq!(s.due(600.0), vec![ids[0]]);
    }

    #[test]
    fn standard_keeps_at_most_5_hidden_tabs_awake_least_recent_first() {
        // 8 hidden tabs and a shown one, all past the grace period but before the timeout.
        let (s, ids) = sleeper(SleepMode::Standard, 9, Some(8));
        assert_eq!(s.due(100.0), ids[..3].to_vec());
    }

    #[test]
    fn power_saving_after_300s() {
        let (s, ids) = sleeper(SleepMode::PowerSaving, 1, None);
        assert!(s.due(299.0).is_empty());
        assert_eq!(s.due(300.0), vec![ids[0]]);
    }

    #[test]
    fn performance_after_14400s() {
        let (s, ids) = sleeper(SleepMode::Performance, 1, None);
        assert!(s.due(14399.0).is_empty());
        assert_eq!(s.due(14400.0), vec![ids[0]]);
    }

    #[test]
    fn custom_uses_its_timeout() {
        let (s, ids) = sleeper(SleepMode::Custom, 1, None);
        assert!(s.due(59.0).is_empty());
        assert_eq!(s.due(60.0), vec![ids[0]]);
    }

    #[test]
    fn shown_tab_never_sleeps() {
        let (s, _) = sleeper(SleepMode::PowerSaving, 1, Some(0));
        assert!(s.due(1e9).is_empty());
        assert!(s.on_pressure(Level::Critical, 1e9).is_empty());
        assert!(s.on_background(1e9).is_empty());
    }

    fn pinned_by(flags: Flags) {
        let (mut s, ids) = sleeper(SleepMode::PowerSaving, 1, None);
        s.set_flags(ids[0], flags);
        assert!(s.due(1e9).is_empty(), "{flags:?}");
        assert!(s.on_pressure(Level::Critical, 1e9).is_empty());
        assert!(s.on_background(1e9).is_empty());
    }

    #[test]
    fn listed_sites_and_their_subdomains_match() {
        let list = vec![
            "Mail.example.com".to_string(),
            "www.docs.test".into(),
            " ".into(),
        ];
        assert!(host_listed(&list, "mail.example.com"));
        assert!(host_listed(&list, "x.mail.example.com"));
        assert!(host_listed(&list, "docs.test"));
        assert!(!host_listed(&list, "example.com"));
        assert!(!host_listed(&list, "notdocs.test"));
    }

    #[test]
    fn user_kept_site_stays_awake() {
        pinned_by(Flags {
            user_kept: true,
            ..Flags::default()
        });
    }

    #[test]
    fn audio_keeps_tab_awake() {
        pinned_by(Flags {
            audio: true,
            ..Flags::default()
        });
    }

    #[test]
    fn capture_keeps_tab_awake() {
        pinned_by(Flags {
            capture: true,
            ..Flags::default()
        });
    }

    #[test]
    fn dirty_form_keeps_tab_awake() {
        pinned_by(Flags {
            dirty_form: true,
            ..Flags::default()
        });
    }

    #[test]
    fn visible_split_keeps_tab_awake() {
        pinned_by(Flags {
            visible_split: true,
            ..Flags::default()
        });
    }

    #[test]
    fn extension_page_keeps_tab_awake() {
        pinned_by(Flags {
            extension_page: true,
            ..Flags::default()
        });
    }

    #[test]
    fn asleep_tab_is_not_reported_again() {
        let (mut s, ids) = sleeper(SleepMode::Standard, 1, None);
        s.slept(ids[0]);
        assert!(s.due(1e9).is_empty());
        assert!(!s.is_awake(ids[0]));
    }

    #[test]
    fn power_saving_caps_awake_at_3_least_recent_first() {
        // 11 hidden tabs plus a shown one, all past the grace period but before the timeout.
        let (s, ids) = sleeper(SleepMode::PowerSaving, 12, Some(11));
        assert_eq!(s.due(100.0), ids[..8].to_vec());
    }

    #[test]
    fn cap_spares_tabs_shown_in_last_30s() {
        let (s, ids) = sleeper(SleepMode::PowerSaving, 10, None);
        // At t = 35 tabs hidden at t <= 5 are past the grace period; the cap (7 over) takes those.
        assert_eq!(s.due(35.0), ids[..6].to_vec());
        assert_eq!(s.due(30.0), ids[..1].to_vec());
        assert!(s.due(29.9).is_empty());
    }

    #[test]
    fn warning_power_saving_keeps_current_plus_2() {
        let (s, ids) = sleeper(SleepMode::PowerSaving, 6, Some(5));
        // 6 awake: keep the shown one and the two most recent hidden.
        assert_eq!(s.on_pressure(Level::Warning, 10.0), ids[..3].to_vec());
    }

    #[test]
    fn warning_standard_unloads_half_rounded_up() {
        let (s, ids) = sleeper(SleepMode::Standard, 6, Some(5));
        // 5 sleepable: ceil(2.5) = 3.
        assert_eq!(s.on_pressure(Level::Warning, 10.0), ids[..3].to_vec());
    }

    #[test]
    fn warning_performance_unloads_quarter() {
        let (s, ids) = sleeper(SleepMode::Performance, 6, Some(5));
        // ceil(1.25) = 2.
        assert_eq!(s.on_pressure(Level::Warning, 10.0), ids[..2].to_vec());
    }

    #[test]
    fn warning_custom_uses_percent() {
        let (s, ids) = sleeper(SleepMode::Custom, 6, Some(5));
        // 40% of 5 = 2.
        assert_eq!(s.on_pressure(Level::Warning, 10.0), ids[..2].to_vec());
    }

    #[test]
    fn critical_unloads_all_sleepable_in_every_mode() {
        for mode in [
            SleepMode::PowerSaving,
            SleepMode::Standard,
            SleepMode::Performance,
            SleepMode::Custom,
        ] {
            let (mut s, ids) = sleeper(mode, 6, Some(5));
            s.set_flags(
                ids[2],
                Flags {
                    audio: true,
                    ..Flags::default()
                },
            );
            assert_eq!(
                s.on_pressure(Level::Critical, 10.0),
                vec![ids[0], ids[1], ids[3], ids[4]],
                "{mode:?}"
            );
        }
    }

    #[test]
    fn background_unloads_only_when_mode_says() {
        let (s, ids) = sleeper(SleepMode::PowerSaving, 3, Some(2));
        assert_eq!(s.on_background(5.0), ids[..2].to_vec());
        for mode in [SleepMode::Standard, SleepMode::Performance] {
            let (s, _) = sleeper(mode, 3, Some(2));
            assert!(s.on_background(5.0).is_empty(), "{mode:?}");
        }
    }

    #[test]
    fn next_deadline_is_earliest_hidden_timeout() {
        let (s, _) = sleeper(SleepMode::Standard, 3, Some(2));
        assert_eq!(s.next_deadline(5.0), Some(600.0));
        let (s, _) = sleeper(SleepMode::Standard, 1, Some(0));
        assert_eq!(s.next_deadline(5.0), None);
    }

    #[test]
    fn next_deadline_wakes_for_cap_after_grace() {
        let (s, ids) = sleeper(SleepMode::PowerSaving, 10, None);
        assert_eq!(s.next_deadline(10.0), Some(30.0));
        // The returned deadline is a moment when `due` has cap work.
        assert_eq!(s.due(30.0), ids[..1].to_vec());
    }

    #[test]
    fn rules_follow_a_setting_changed_while_running() {
        let mut r = Registry::default();
        register(&mut r);
        assert_eq!(current_rules(&r), Some(rules(SleepMode::Standard)));
        r.load_json(&serde_json::json!({"tabs.sleep.mode": "performance"}));
        assert_eq!(current_rules(&r), Some(rules(SleepMode::Performance)));
        assert_eq!(current_rules(&Registry::default()), None);
    }

    #[test]
    fn settings_default_to_standard() {
        let mut r = Registry::default();
        let keys = register(&mut r);
        assert_eq!(keys.rules(&r), rules(SleepMode::Standard));
        assert_eq!(r.get(&keys.preview_delay_ms), 350);
    }

    #[test]
    fn settings_custom_round_trip() {
        let mut r = Registry::default();
        let keys = register(&mut r);
        r.load_json(&serde_json::json!({
            "tabs.sleep.mode": "custom",
            "tabs.sleep.after_secs": 60,
            "tabs.sleep.max_awake": 3,
            "tabs.sleep.in_background": true,
            "tabs.sleep.pressure_percent": 40,
        }));
        assert_eq!(keys.rules(&r), CUSTOM);
        r.load_json(&serde_json::json!({"tabs.sleep.mode": "power_saving"}));
        assert_eq!(keys.rules(&r), rules(SleepMode::PowerSaving));
    }
}
