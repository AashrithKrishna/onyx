# Nook baseline (step 0)

Measured 2026-12-04 on an Apple M4 with macOS 27.3, Nook 1.7.0 (`/Applications/Nook.app`), using `cargo xtask bench`.

Scenario: 30 public sites (`bench/urls-30.txt`) opened with `open -a Nook <url>`, then 6 minutes idle, then 5 samples 2 s apart. Three runs per mode. Warm launches only: `sudo purge` wasn't available, so there are no cold numbers.

Memory is the total `phys_footprint` of Nook plus every process macOS charges to it (WebKit WebContent, Networking, GPU and media helpers). MB here means MiB.

## Results

| Nook mode | Launch to first window (warm) | Total memory | Nook app process | Web pages (WebContent) | GPU | Networking | Spread across runs |
|---|---|---|---|---|---|---|---|
| Performance (the user's setting) | 0.77–1.07 s | **9,179 MB** | 611 MB | 8,161 MB | 268 MB | 97 MB | 5.1% |
| Power Saving | 0.85 s (outliers: 5.2 s, 11.7 s) | **9,235 MB** | 521 MB | 8,496 MB | 142 MB | 63 MB | 14.8% |

Raw data: `bench/results/performance/` and `bench/results/power-saving/`.

## What it shows

- **Web pages are about 90% of the memory.** Nook's own process is 0.5–0.6 GB. The rest is the pages.
- **Power Saving made no difference in this test.** About 37–40 processes were alive after 6 idle minutes, even though Power Saving promises "sleep after 5 minutes, at most 8 tabs awake".
  - *Likely reason, not verified:* links opened from another app may go through Nook's "external link" mini-window path, so its tab sleeper never manages them.
  - Either way, a user who opens links from other apps gets no savings.
- **Run-to-run noise:** the Power Saving runs spread 14.8%, above the 5% bar in the plan. Two of its launches were slow (5 s and 12 s). They're treated as outliers here; the medians are reported.

## Targets for Onyx (same scenario, same tool)

| Measure | Nook (Performance) | Onyx target |
|---|---|---|
| Total memory, 30 tabs, 6 min idle | 9,179 MB | **≤ 4,590 MB** (50%) |
| App process alone | 611 MB | **≤ 305 MB** (50%) |
| Launch to first window, warm | ~0.9 s | **≤ 150 ms** |

## Decision (step 0 checkpoint)

**Question:** does Power Saving Nook get within 20% of the memory target (≤ 5,508 MB)?

**Answer: no.** Power Saving Nook used 9,235 MB, about twice the target. Tuning Nook's existing sleeper wouldn't meet the goal for tabs opened this way. **The rewrite continues.** Onyx's sleeper (step 3) must cover every tab, however it was opened, and step 3's gate re-runs this exact benchmark against Onyx.

Open follow-up: re-measure Nook with tabs opened from inside Nook (Cmd-T and type) to confirm whether its sleeper works there. This is a fairness check, not a blocker.
