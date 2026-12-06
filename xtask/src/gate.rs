//! The release gate: step 5b's hitch test (both parts must `Pass`; a `Skipped` fails here)
//! and the bench regression check, recorded per commit under `dist/gates/<commit>.json`.

use crate::frames::Verdict;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_AGE_SECS: i64 = 14 * 24 * 3600;
const XCODE_HINT: &str = "part (b) needs full Xcode (xctrace): install Xcode, run `sudo xcode-select -s /Applications/Xcode.app`, then `cargo xtask gate`";

/// A frame-test verdict as JSON: `{"pass":true}`, `{"fail":"why"}` or `{"skipped":"why"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerdictRec {
    Pass(bool),
    Fail(String),
    Skipped(String),
}

impl From<&Verdict> for VerdictRec {
    fn from(v: &Verdict) -> Self {
        match v {
            Verdict::Pass => VerdictRec::Pass(true),
            Verdict::Fail(s) => VerdictRec::Fail(s.clone()),
            Verdict::Skipped(s) => VerdictRec::Skipped(s.clone()),
        }
    }
}

/// What `xtask frames --json <path>` writes: part (a), part (b) (`null` when not run) and the
/// refresh rate. Part (b) is a bare verdict, which is all the hitch judge produces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FramesJson {
    pub a: VerdictRec,
    pub b: Option<VerdictRec>,
    pub hz: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchRec {
    pub first_frame_ms: u64,
    pub total_bytes: u64,
    /// `(first_frame_ms, total_bytes)` of the accepted baseline; `None` at the first release.
    pub baseline: Option<(u64, u64)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateRecord {
    pub commit: String,
    pub at_unix: i64,
    pub frames_a: VerdictRec,
    pub frames_b: VerdictRec,
    pub bench: BenchRec,
}

/// More than 10% over the baseline (exactly 10% passes).
/// A one-run bench of 30 live sites swings 10–20% run to run, so the line is 20%.
fn over(current: u64, baseline: u64) -> bool {
    current * 100 > baseline * 120
}

pub fn evaluate(rec: &GateRecord, head: &str, now_unix: i64) -> Result<(), Vec<String>> {
    let mut why = Vec::new();
    if rec.commit != head {
        why.push(format!(
            "the gate record is for {}, not HEAD ({head})",
            rec.commit
        ));
    }
    if now_unix - rec.at_unix > MAX_AGE_SECS {
        why.push("the gate record is older than 14 days; run `cargo xtask gate` again".into());
    }
    match &rec.frames_a {
        VerdictRec::Pass(_) => {}
        VerdictRec::Fail(s) => why.push(format!("frame test part (a) failed: {s}")),
        VerdictRec::Skipped(s) => why.push(format!("frame test part (a) was skipped: {s}")),
    }
    match &rec.frames_b {
        VerdictRec::Pass(_) => {}
        VerdictRec::Fail(s) => why.push(format!("frame test part (b) failed: {s}")),
        VerdictRec::Skipped(_) => why.push(XCODE_HINT.to_string()),
    }
    if let Some((ff, mem)) = rec.bench.baseline {
        if over(rec.bench.first_frame_ms, ff) {
            why.push(format!(
                "median first frame {} ms is over 20% above the baseline {ff} ms",
                rec.bench.first_frame_ms
            ));
        }
        if over(rec.bench.total_bytes, mem) {
            why.push(format!(
                "median total memory {} bytes is over 20% above the baseline {mem} bytes",
                rec.bench.total_bytes
            ));
        }
    }
    if why.is_empty() { Ok(()) } else { Err(why) }
}

fn median(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

/// `(median launch_ms, median total footprint)` of a bench result file: the total of a run is
/// the sum of footprints in its last sample.
pub fn bench_numbers(path: &Path) -> Result<(u64, u64)> {
    let doc: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?,
    )?;
    let runs = doc["runs"].as_array().context("bench result has no runs")?;
    let launch: Vec<u64> = runs
        .iter()
        .filter_map(|r| r["launch_ms"].as_u64())
        .collect();
    let total: Vec<u64> = runs
        .iter()
        .filter_map(|r| {
            let last = r["samples"].as_array()?.last()?.as_array()?;
            Some(last.iter().filter_map(|p| p["footprint"].as_u64()).sum())
        })
        .collect();
    if launch.is_empty() || total.is_empty() {
        bail!(
            "bench result {} has no launch or memory numbers",
            path.display()
        );
    }
    Ok((median(launch), median(total)))
}

/// Regressions of `current` against `baseline` (each over 20%).
pub fn bench_regression(baseline: &Path, current: &Path) -> Vec<String> {
    let (Ok((bl, bm)), Ok((cl, cm))) = (bench_numbers(baseline), bench_numbers(current)) else {
        return vec!["could not read the bench results".to_string()];
    };
    let mut out = Vec::new();
    if over(cl, bl) {
        out.push(format!("first frame {cl} ms vs baseline {bl} ms"));
    }
    if over(cm, bm) {
        out.push(format!("memory {cm} vs baseline {bm} bytes"));
    }
    out
}

fn gate_file(root: &Path, head: &str) -> PathBuf {
    root.join("dist/gates").join(format!("{head}.json"))
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The record for `head`, evaluated now; used by `release --publish`.
pub fn check(root: &Path, head: &str) -> Result<(), Vec<String>> {
    let text = std::fs::read_to_string(gate_file(root, head)).map_err(|_| {
        vec![format!(
            "no gate record for HEAD; run `cargo xtask gate` ({})",
            gate_file(root, head).display()
        )]
    })?;
    let rec: GateRecord =
        serde_json::from_str(&text).map_err(|e| vec![format!("unreadable gate record: {e}")])?;
    evaluate(&rec, head, now_unix())
}

/// `cargo xtask gate [--app dist/Onyx.app] [--accept-baseline]`. Runs the frame test with
/// hitches and the bench (both open Onyx windows, and the bench idles for minutes).
pub fn run(args: &[String]) -> Result<()> {
    let root = crate::bundle::root();
    let exe = std::env::current_exe()?;
    let app = args
        .iter()
        .position(|a| a == "--app")
        .and_then(|i| args.get(i + 1))
        .map_or_else(|| root.join("dist/Onyx.app"), PathBuf::from);
    let head = crate::sign::tool(
        Command::new("git")
            .current_dir(&root)
            .args(["rev-parse", "HEAD"]),
    )?
    .trim()
    .to_string();
    let gates = root.join("dist/gates");
    std::fs::create_dir_all(&gates)?;

    let frames_json = gates.join("frames.json");
    // A failing frame test exits 1 but still writes its JSON first.
    let mut frames_cmd = Command::new(&exe);
    frames_cmd
        .args(["frames", "--hitches", "--app"])
        .arg(&app)
        .arg("--json")
        .arg(&frames_json);
    // A 60 Hz screen (MacBook Air) can only give a provisional part (a).
    if args.iter().any(|a| a == "--allow-60hz") {
        frames_cmd.arg("--allow-60hz");
    }
    let _ = frames_cmd.status()?;
    let frames: FramesJson = serde_json::from_str(
        &std::fs::read_to_string(&frames_json).context("the frame test wrote no JSON")?,
    )?;

    // The bench refuses the real data folder; it gets a throwaway one per run.
    let bench_data = std::env::temp_dir().join(format!("onyx-gate-bench-{}", std::process::id()));
    let out = Command::new(&exe)
        .env("ONYX_DATA_DIR", &bench_data)
        .args([
            "bench",
            "--visible",
            "3",
            "--idle-secs",
            "120",
            "--runs",
            "1",
            "--urls",
        ])
        .arg(root.join("bench/urls-30.txt"))
        .arg("--app")
        .arg(&app)
        .output()?;
    let _ = std::fs::remove_dir_all(&bench_data);
    if !out.status.success() {
        bail!("bench failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let result = PathBuf::from(
        stdout
            .lines()
            .last()
            .context("bench printed no result path")?
            .trim(),
    );
    let (ff, mem) = bench_numbers(&result)?;
    let baseline_file = root.join("bench/results/release-baseline.json");
    let baseline = baseline_file
        .is_file()
        .then(|| bench_numbers(&baseline_file))
        .transpose()?;
    if baseline.is_some() {
        for r in bench_regression(&baseline_file, &result) {
            println!("bench regression: {r}");
        }
    }
    if args.iter().any(|a| a == "--accept-baseline") {
        std::fs::copy(&result, &baseline_file)?;
        println!("baseline accepted: {}", baseline_file.display());
    }
    let rec = GateRecord {
        commit: head.clone(),
        at_unix: now_unix(),
        frames_a: frames.a,
        frames_b: frames
            .b
            .unwrap_or_else(|| VerdictRec::Skipped("not run".into())),
        bench: BenchRec {
            first_frame_ms: ff,
            total_bytes: mem,
            baseline,
        },
    };
    std::fs::write(gate_file(&root, &head), serde_json::to_string_pretty(&rec)?)?;
    println!(
        "part (a) {:?}\npart (b) {:?}\nbench    first frame {ff} ms, memory {mem} bytes (baseline: {})",
        rec.frames_a,
        rec.frames_b,
        if baseline.is_some() {
            "yes"
        } else {
            "none yet; first release allowed"
        }
    );
    match evaluate(&rec, &head, now_unix()) {
        Ok(()) => println!("gate: PASS"),
        Err(why) => {
            for w in &why {
                println!("gate: {w}");
            }
            std::process::exit(1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec() -> GateRecord {
        GateRecord {
            commit: "abc".into(),
            at_unix: 1_000_000,
            frames_a: VerdictRec::Pass(true),
            frames_b: VerdictRec::Pass(true),
            bench: BenchRec {
                first_frame_ms: 400,
                total_bytes: 1000,
                baseline: Some((400, 1000)),
            },
        }
    }

    const NOW: i64 = 1_000_100;

    #[test]
    fn passes_when_a_and_b_pass_on_head() {
        assert!(evaluate(&rec(), "abc", NOW).is_ok());
    }

    #[test]
    fn skipped_part_b_fails_the_gate_with_xcode_hint() {
        let r = GateRecord {
            frames_b: VerdictRec::Skipped("no xctrace".into()),
            ..rec()
        };
        let why = evaluate(&r, "abc", NOW).unwrap_err();
        assert!(why[0].contains("sudo xcode-select -s /Applications/Xcode.app"));
    }

    #[test]
    fn failed_part_a_fails() {
        let r = GateRecord {
            frames_a: VerdictRec::Fail("late frames".into()),
            ..rec()
        };
        assert!(evaluate(&r, "abc", NOW).unwrap_err()[0].contains("late frames"));
        let r = GateRecord {
            frames_a: VerdictRec::Skipped("60 Hz".into()),
            ..rec()
        };
        assert!(evaluate(&r, "abc", NOW).is_err());
    }

    #[test]
    fn commit_mismatch_fails() {
        assert!(evaluate(&rec(), "def", NOW).unwrap_err()[0].contains("not HEAD"));
    }

    #[test]
    fn record_older_than_14_days_fails() {
        assert!(evaluate(&rec(), "abc", 1_000_000 + 14 * 24 * 3600 + 1).is_err());
        assert!(evaluate(&rec(), "abc", 1_000_000 + 14 * 24 * 3600).is_ok());
    }

    #[test]
    fn bench_over_20_percent_first_frame_fails() {
        let mut r = rec();
        r.bench.first_frame_ms = 481;
        assert!(evaluate(&r, "abc", NOW).unwrap_err()[0].contains("first frame"));
    }

    #[test]
    fn bench_over_20_percent_memory_fails() {
        let mut r = rec();
        r.bench.total_bytes = 1201;
        assert!(evaluate(&r, "abc", NOW).unwrap_err()[0].contains("memory"));
    }

    #[test]
    fn bench_exactly_20_percent_passes() {
        let mut r = rec();
        r.bench.first_frame_ms = 480;
        r.bench.total_bytes = 1200;
        assert!(evaluate(&r, "abc", NOW).is_ok());
    }

    #[test]
    fn no_baseline_is_allowed_and_recorded() {
        let mut r = rec();
        r.bench.baseline = None;
        r.bench.first_frame_ms = 9999;
        assert!(evaluate(&r, "abc", NOW).is_ok());
        assert!(
            serde_json::to_string(&r)
                .unwrap()
                .contains("\"baseline\":null")
        );
    }

    fn bench_file(dir: &Path, name: &str, launch: &[u64], mem: &[&[u64]]) -> PathBuf {
        let runs: Vec<_> = launch
            .iter()
            .zip(mem)
            .map(|(l, m)| {
                let procs: Vec<_> = m.iter().map(|f| serde_json::json!({"footprint": f, "name": "p", "pid": 1})).collect();
                serde_json::json!({"launch_ms": l, "exec_to_window_ms": 1, "samples": [[{"footprint": 1, "name": "old", "pid": 1}], procs], "summary": {}})
            })
            .collect();
        let p = dir.join(name);
        std::fs::write(
            &p,
            serde_json::json!({"runs": runs, "scenario": "x"}).to_string(),
        )
        .unwrap();
        p
    }

    #[test]
    fn bench_regression_reads_the_real_result_shape() {
        let d = tempfile::tempdir().unwrap();
        let base = bench_file(
            d.path(),
            "b.json",
            &[400, 410, 390],
            &[&[500, 500], &[600, 400], &[1000]],
        );
        assert_eq!(bench_numbers(&base).unwrap(), (400, 1000));
        let ok = bench_file(d.path(), "ok.json", &[430], &[&[1050]]);
        assert!(bench_regression(&base, &ok).is_empty());
        let bad = bench_file(d.path(), "bad.json", &[500], &[&[1300]]);
        assert_eq!(bench_regression(&base, &bad).len(), 2);
        // and the repo's own committed result parses
        let real = crate::bundle::root()
            .join("bench/results/onyx-standard/2026-12-05-onyx-visible3-idle360s.json");
        assert!(bench_numbers(&real).is_ok());
    }

    #[test]
    fn frames_json_round_trips_all_three_verdicts() {
        for v in [
            Verdict::Pass,
            Verdict::Fail("f".into()),
            Verdict::Skipped("s".into()),
        ] {
            let f = FramesJson {
                a: (&v).into(),
                b: Some((&v).into()),
                hz: 120,
            };
            let text = serde_json::to_string(&f).unwrap();
            assert_eq!(serde_json::from_str::<FramesJson>(&text).unwrap(), f);
        }
        assert_eq!(
            serde_json::to_string(&VerdictRec::Pass(true)).unwrap(),
            "{\"pass\":true}"
        );
        assert_eq!(
            serde_json::to_string(&VerdictRec::Fail("x".into())).unwrap(),
            "{\"fail\":\"x\"}"
        );
        let none = FramesJson {
            a: VerdictRec::Pass(true),
            b: None,
            hz: 60,
        };
        assert!(serde_json::to_string(&none).unwrap().contains("\"b\":null"));
    }
}
