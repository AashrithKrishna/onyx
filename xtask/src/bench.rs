//! `cargo xtask bench`: launch time and memory footprint of a bundled app.

use crate::procs::{self, Proc};
use anyhow::{Context, Result, bail};
use objc2_core_foundation::{CFDictionary, CFNumber, CFString};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowOwnerPID,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[derive(Debug, Serialize, PartialEq)]
pub struct Summary {
    pub median_total: u64,
    pub spread_pct: f64,
    pub by_kind: BTreeMap<String, u64>,
}

fn total(s: &[Proc]) -> u64 {
    s.iter().map(|p| p.footprint).sum()
}

/// Median total across runs, spread as (max-min)/median in percent, and the per-process-name
/// breakdown of the median run. Panics-free: empty input gives zeros.
pub fn summarize(samples: &[Vec<Proc>]) -> Summary {
    let mut sorted: Vec<&Vec<Proc>> = samples.iter().collect();
    sorted.sort_by_key(|s| total(s));
    let Some(median) = sorted.get(sorted.len() / 2) else {
        return Summary {
            median_total: 0,
            spread_pct: 0.0,
            by_kind: BTreeMap::new(),
        };
    };
    let median_total = total(median);
    let (lo, hi) = (total(sorted[0]), total(sorted[sorted.len() - 1]));
    let spread_pct = if median_total == 0 {
        0.0
    } else {
        (hi - lo) as f64 / median_total as f64 * 100.0
    };
    let mut by_kind = BTreeMap::new();
    for p in median.iter() {
        *by_kind.entry(p.name.clone()).or_insert(0) += p.footprint;
    }
    Summary {
        median_total,
        spread_pct,
        by_kind,
    }
}

// `visible` is recorded as scenario metadata only: `open` cannot control how many tabs are on screen.
struct Opts {
    app: PathBuf,
    urls: Option<PathBuf>,
    visible: u32,
    idle_secs: u64,
    runs: u32,
    cold: bool,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut o = Opts {
        app: PathBuf::new(),
        urls: None,
        visible: 3,
        idle_secs: 900,
        runs: 3,
        cold: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| it.next().with_context(|| format!("{name} needs a value"));
        match a.as_str() {
            "--app" => o.app = val(a)?.into(),
            "--urls" => o.urls = Some(val(a)?.into()),
            "--visible" => o.visible = val(a)?.parse()?,
            "--idle-secs" => o.idle_secs = val(a)?.parse()?,
            "--runs" => o.runs = val(a)?.parse()?,
            "--cold" => o.cold = true,
            other => bail!("unknown bench option: {other}"),
        }
    }
    Ok(o)
}

fn plist_key(app: &Path, key: &str) -> Result<String> {
    let out = Command::new("defaults")
        .arg("read")
        .arg(app.join("Contents/Info"))
        .arg(key)
        .output()?;
    if !out.status.success() {
        bail!("{} has no {key}", app.display());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn pid_of(exe: &str) -> Option<i32> {
    let out = Command::new("pgrep").args(["-x", exe]).output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

/// True if an on-screen window owned by `pid` exists.
fn has_window(pid: i32) -> bool {
    let Some(list) =
        CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID)
    else {
        return false;
    };
    (0..list.count()).any(|i| {
        // SAFETY: CGWindowListCopyWindowInfo returns an array of CFDictionary; i is in range.
        let dict = unsafe { list.value_at_index(i) } as *const CFDictionary;
        if dict.is_null() {
            return false;
        }
        // SAFETY: `dict` is non-null and kept alive by `list`; the key is a CFString constant.
        let owner = unsafe {
            (*dict).value(kCGWindowOwnerPID as *const CFString as *const std::ffi::c_void)
        } as *const CFNumber;
        // SAFETY: kCGWindowOwnerPID values are CFNumbers; null is checked first.
        !owner.is_null() && unsafe { &*owner }.as_i32() == Some(pid)
    })
}

fn quit(bundle_id: &str, exe: &str) -> Result<()> {
    let _ = Command::new("osascript")
        .args(["-e", &format!("quit app id \"{bundle_id}\"")])
        .status();
    for _ in 0..100 {
        if pid_of(exe).is_none() {
            // LaunchServices lags behind process exit; reopening too soon fails with -600.
            std::thread::sleep(Duration::from_secs(3));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("{exe} did not quit within 10 s")
}

fn purge() -> bool {
    Command::new("sudo")
        .args(["-n", "purge"])
        .status()
        .is_ok_and(|s| s.success())
}

#[derive(Serialize)]
struct RunResult {
    launch_ms: u128,
    samples: Vec<Vec<ProcOut>>,
    summary: Summary,
}

#[derive(Serialize)]
struct ProcOut {
    pid: i32,
    name: String,
    footprint: u64,
}

fn today() -> String {
    let out = Command::new("date").arg("+%Y-%m-%d").output().ok();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

/// Entry point. Exit code 2 if the app isn't found.
pub fn run(args: &[String]) -> Result<()> {
    let o = parse(args)?;
    if o.app.as_os_str().is_empty() || !o.app.exists() {
        eprintln!("app not found: {}", o.app.display());
        std::process::exit(2);
    }
    let bundle_id = plist_key(&o.app, "CFBundleIdentifier")?;
    let exe = plist_key(&o.app, "CFBundleExecutable")?;
    let urls: Vec<String> = match &o.urls {
        Some(p) => std::fs::read_to_string(p)
            .with_context(|| format!("reading {}", p.display()))?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(String::from)
            .collect(),
        None => vec![],
    };

    let mut cold = o.cold;
    let mut runs = vec![];
    for n in 0..o.runs {
        eprintln!("run {}/{}", n + 1, o.runs);
        quit(&bundle_id, &exe)?;
        if o.cold && !purge() {
            eprintln!("warning: sudo purge unavailable; recording cold=false");
            cold = false;
        }
        let start = Instant::now();
        let mut opened = false;
        for _ in 0..5 {
            if Command::new("open")
                .arg("-a")
                .arg(&o.app)
                .status()?
                .success()
            {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        if !opened {
            bail!("open -a {} failed 5 times", o.app.display());
        }
        let launch_ms = loop {
            if let Some(pid) = pid_of(&exe)
                && has_window(pid)
            {
                break start.elapsed().as_millis();
            }
            if start.elapsed() > Duration::from_secs(60) {
                bail!("no window appeared within 60 s");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let pid = pid_of(&exe).context("app exited after launch")?;
        for url in &urls {
            Command::new("open")
                .arg("-a")
                .arg(&o.app)
                .arg(url)
                .status()?;
        }
        std::thread::sleep(Duration::from_secs(o.idle_secs));
        let mut samples = vec![];
        for i in 0..5 {
            if i > 0 {
                std::thread::sleep(Duration::from_secs(2));
            }
            let fam = procs::family(pid);
            if fam.is_empty() {
                bail!("app (pid {pid}) exited during sampling");
            }
            samples.push(fam);
        }
        let summary = summarize(&samples);
        let samples = samples
            .into_iter()
            .map(|s| {
                s.into_iter()
                    .map(|p| ProcOut {
                        pid: p.pid,
                        name: p.name,
                        footprint: p.footprint,
                    })
                    .collect()
            })
            .collect();
        runs.push(RunResult {
            launch_ms,
            samples,
            summary,
        });
    }
    quit(&bundle_id, &exe)?;

    let per_run: Vec<Vec<Proc>> = runs
        .iter()
        .map(|r| {
            // The run's median-total sample stands in for the run.
            let mut s: Vec<&Vec<ProcOut>> = r.samples.iter().collect();
            s.sort_by_key(|v| v.iter().map(|p| p.footprint).sum::<u64>());
            s[s.len() / 2]
                .iter()
                .map(|p| Proc {
                    pid: p.pid,
                    name: p.name.clone(),
                    footprint: p.footprint,
                })
                .collect()
        })
        .collect();
    let overall = summarize(&per_run);
    let name = o
        .app
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let scenario = format!(
        "visible{}-idle{}s{}",
        o.visible,
        o.idle_secs,
        if cold { "-cold" } else { "" }
    );
    let dir = crate::bundle::root().join("bench/results");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}-{name}-{scenario}.json", today()));
    let doc = serde_json::json!({
        "app": o.app, "bundle_id": bundle_id, "scenario": scenario, "cold": cold,
        "visible": o.visible, "idle_secs": o.idle_secs, "urls": urls.len(),
        "summary": overall, "runs": runs,
    });
    std::fs::write(&path, serde_json::to_string_pretty(&doc)?)?;
    println!("{}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_of(total: u64) -> Vec<Proc> {
        vec![Proc {
            pid: 1,
            name: "app".into(),
            footprint: total,
        }]
    }

    #[test]
    fn summarize_reports_median_and_spread() {
        const MB: u64 = 1_000_000;
        let s = summarize(&[run_of(100 * MB), run_of(104 * MB), run_of(98 * MB)]);
        assert_eq!(s.median_total, 100 * MB);
        assert!((s.spread_pct - 6.0).abs() < 0.1, "{}", s.spread_pct);
    }
}
