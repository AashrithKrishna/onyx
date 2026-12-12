//! `cargo xtask tabsim <trace.jsonl>` replays a usage trace; `cargo xtask tabsim --synthetic
//! [--out file.md]` runs the built-in synthetic profiles and writes the results as markdown;
//! `--wake` compares the real coordinator before and after each 1.3.6 wake change.

use onyx_browser::tabsim::{
    BUDGETS_MB, CoordSim, PROFILES, PolicyKind, Trace, average, average_coord, faults_at,
    predictor_hit_rate, ranking_hit_rates, run,
};
use onyx_browser::usage_trace::parse;

fn cell(o: &onyx_browser::tabsim::Outcome) -> String {
    format!(
        "{:.1} · {:.0}/{:.0}",
        o.faults_per_hour, o.avg_mb, o.peak_mb
    )
}

fn header(out: &mut String) {
    out.push_str("| Policy |");
    for b in BUDGETS_MB {
        out.push_str(&format!(" {} GB |", b / 1024.0));
    }
    out.push_str("\n|---|");
    for _ in BUDGETS_MB {
        out.push_str("---|");
    }
    out.push('\n');
}

fn pct(x: (f64, f64)) -> String {
    format!("{:.1}% | {:.1}%", x.0 * 100.0, x.1 * 100.0)
}

fn ranking_table(p: Option<onyx_browser::tabsim::Profile>, seeds: &[u64]) -> String {
    let mut sum = [(0.0, 0.0); 3];
    for s in seeds {
        let recs = match p {
            Some(p) => onyx_browser::tabsim::synthetic_records(p, *s),
            None => onyx_browser::tabsim::routine_records(*s),
        };
        let r = ranking_hit_rates(&Trace::from_records(&recs));
        for (a, b) in sum.iter_mut().zip([r.recent, r.markov, r.habits]) {
            *a = (
                a.0 + b.0 / seeds.len() as f64,
                a.1 + b.1 / seeds.len() as f64,
            );
        }
    }
    format!(
        "Next-tab ranking, hit rate (mean of {} seeds):\n\n| Ranker | top-1 | top-2 |\n|---|---|---|\n| Most recent | {} |\n| Markov (per space) | {} |\n| Habits (learned) | {} |\n\n",
        seeds.len(),
        pct(sum[0]),
        pct(sum[1]),
        pct(sum[2])
    )
}

fn synthetic() -> String {
    let seeds: Vec<u64> = (1..=8).collect();
    let mut out = String::new();
    for p in PROFILES {
        let hit = seeds
            .iter()
            .map(|s| {
                predictor_hit_rate(&Trace::from_records(
                    &onyx_browser::tabsim::synthetic_records(p, *s),
                ))
            })
            .fold((0.0, 0.0), |a, h| {
                (
                    a.0 + h.0 / seeds.len() as f64,
                    a.1 + h.1 / seeds.len() as f64,
                )
            });
        out.push_str(&format!(
            "### {}\n\nMarkov next-tab predictor, per space: top-1 hit rate {:.0}%, top-2 {:.0}%.\n\nEach cell: tab faults per hour · average/peak modelled website MB (mean of {} seeds, peak is the maximum).\n\n",
            p.name, hit.0 * 100.0, hit.1 * 100.0, seeds.len()
        ));
        out.push_str(&ranking_table(Some(p), &seeds));
        header(&mut out);
        for kind in PolicyKind::ALL {
            out.push_str(&format!("| {} |", kind.name()));
            for b in BUDGETS_MB {
                // Today's rules ignore the budget: show the same figure in every column.
                out.push_str(&format!(" {} |", cell(&average(p, kind, b, &seeds))));
            }
            out.push('\n');
        }
        out.push_str("\nTab faults per hour at the same average memory (interpolated along each policy's budget curve; Today is one point, shown at its own average):\n\n| Policy | 0.75 GB | 1 GB | 1.25 GB | 1.5 GB | 2 GB |\n|---|---|---|---|---|---|\n");
        for kind in PolicyKind::ALL {
            out.push_str(&format!("| {} |", kind.name()));
            let pts: Vec<(f64, f64)> = BUDGETS_MB
                .iter()
                .map(|b| {
                    let o = average(p, kind, *b, &seeds);
                    (o.avg_mb, o.faults_per_hour)
                })
                .collect();
            for at in [768.0, 1024.0, 1280.0, 1536.0, 2048.0] {
                if kind == PolicyKind::Today {
                    let (mb, f) = pts[0];
                    out.push_str(&format!(
                        " {} |",
                        if (mb - at).abs() < 128.0 {
                            format!("{f:.1} (avg {mb:.0})")
                        } else {
                            "-".into()
                        }
                    ));
                } else {
                    out.push_str(&format!(
                        " {} |",
                        faults_at(&pts, at).map_or("-".into(), |f| format!("{f:.1}"))
                    ));
                }
            }
            out.push('\n');
        }
        out.push_str("\nFaults a top-1 prewarm would catch, and wait seconds per hour, at 1 GB:\n\n| Policy | faults/h | wait s/h | caught by prewarm |\n|---|---|---|---|\n");
        for kind in PolicyKind::ALL {
            let o = average(p, kind, 1024.0, &seeds);
            out.push_str(&format!(
                "| {} | {:.1} | {:.0} | {:.0}% |\n",
                kind.name(),
                o.faults_per_hour,
                o.wait_secs_per_hour,
                o.caught * 100.0
            ));
        }
        out.push('\n');
    }
    out.push_str("### Routine person (14 tabs, 6 weeks; assumed structure: morning, midday and evening tab blocks, weekends differ)\n\n");
    out.push_str(&ranking_table(None, &seeds));
    out
}

const WAKE_ROWS: [(&str, CoordSim); 2] = [
    ("Before (1.3.5)", CoordSim::BEFORE),
    ("A space you just left stays frozen", CoordSim::AFTER),
];

fn wake_cell(o: &onyx_browser::tabsim::Outcome) -> String {
    format!(
        "{:.1} f/h, {:.0} s/h wait, {:.0}/{:.0} MB",
        o.faults_per_hour, o.wait_secs_per_hour, o.avg_mb, o.peak_mb
    )
}

/// The real coordinator before and after each 1.3.6 wake change, on the synthetic profiles.
fn wake() -> String {
    let seeds: Vec<u64> = (1..=8).collect();
    let mut out = String::new();
    for p in PROFILES {
        out.push_str(&format!(
            "### {}\n\nCell: tab faults per hour, seconds waited per hour, average/peak modelled website MB (mean of {} seeds).\n\n| Change | 1 GB start | 1.5 GB start |\n|---|---|---|\n",
            p.name,
            seeds.len()
        ));
        for (name, o) in WAKE_ROWS {
            out.push_str(&format!(
                "| {name} | {} | {} |\n",
                wake_cell(&average_coord(p, 1024.0, o, &seeds)),
                wake_cell(&average_coord(p, 1536.0, o, &seeds))
            ));
        }
        out.push('\n');
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--wake") {
        print!("{}", wake());
        return;
    }
    if args.first().map(String::as_str) == Some("--synthetic") {
        let text = synthetic();
        match args
            .iter()
            .position(|a| a == "--out")
            .and_then(|i| args.get(i + 1))
        {
            Some(path) => std::fs::write(path, text).expect("write the results"),
            None => print!("{text}"),
        }
        return;
    }
    let Some(path) = args.first() else {
        eprintln!("usage: tabsim <trace.jsonl> | --synthetic [--out file.md]");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(path).expect("read the trace");
    let tr = Trace::from_records(&parse(&text));
    let (h1, h2) = predictor_hit_rate(&tr);
    println!(
        "{} selections over {:.1} h, {} tabs; Markov top-1 {:.0}%, top-2 {:.0}%",
        tr.accesses.len(),
        tr.hours(),
        tr.mb.len(),
        h1 * 100.0,
        h2 * 100.0
    );
    let r = ranking_hit_rates(&tr);
    println!(
        "next-tab top-1/top-2: most recent {}, Markov {}, Habits {}",
        pct(r.recent).replace(" | ", " / "),
        pct(r.markov).replace(" | ", " / "),
        pct(r.habits).replace(" | ", " / ")
    );
    println!("cell: faults/h · avg/peak MB");
    let mut out = String::new();
    header(&mut out);
    for kind in PolicyKind::ALL {
        out.push_str(&format!("| {} |", kind.name()));
        for b in BUDGETS_MB {
            out.push_str(&format!(" {} |", cell(&run(&tr, kind, b))));
        }
        out.push('\n');
    }
    print!("{out}");
}
