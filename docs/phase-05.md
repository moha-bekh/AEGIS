# Phase 05 — Predictive version: report

> 2026-11-13. Decision: ADR 0011. Tool: `aegis-analyze predict-eval` (`docs/phase-05-predeval.md`).
> Data: `benchmarks/results/*-phase05-pred-eevdf/` (accuracy) and the Phase 06 campaign
> `20261113T183136Z-phase06` (effect on scheduling, P05 vs P04).

## 1. Verdict

**Exit criterion met, with a negative/neutral result** (explicitly accepted by the
roadmap): the prediction is reproducible and its effect is measured. It **improves no
scheduling metric** and **degrades** the service of bursty tasks. The mode remains optional
(`--predict`, disabled by default), in line with the roadmap.

## 2. Predictor accuracy (no leakage)

Each completed burst is scored against the prediction made **before** observing it. 3.4 million
bursts, 7 workloads × 2 repetitions, EEVDF (`predict-eval`):

| workload | mean burst | MAE % EWMA 250 | MAE % EWMA 500 | MAE % last value | best (MAE) |
|---|---|---|---|---|---|
| interactive | 280 µs | **41** | 44 | 52 | EWMA 250 |
| io-pipe | 282 µs | **41** | 44 | 53 | EWMA 250 |
| sleepy | 283 µs | **41** | 43 | 50 | EWMA 250 |
| io-disk | 22.5 µs | **18** | 19 | 23 | EWMA 250 |
| pingpong | 3.3 µs | 1.6 | 1.4 | **1.4** | last value |
| bursty (5% of 10 ms bursts) | 764 µs | **128** | 132 | 139 | EWMA 250 (none is useful) |
| mixed (1 s phases) | 8.7 ms | 195 | 195 | 195 | none |

- On regular workloads, the slow EWMA (α = 0.25) beats the last value by 10–12 points of MAE %
  — the error stays ~40% because the work is drawn uniformly in [50, 500] µs: an
  i.i.d. burst is not predictable beyond its mean.
- On heavy tails (bursty) and phase changes (mixed), **no** predictor
  anticipates the long burst: the error exceeds the value to predict.
- The MAPE (capped at 10×) is published in the raw outputs; it is dominated by very
  short bursts and sometimes ranks differently (see `docs/phase-05-predeval.md`).

## 3. Effect on scheduling (A/B in the Phase 06 campaign, 3 rounds)

| metric | P04 (without predictor) | P05 (with) | verdict |
|---|---|---|---|
| probe p50 / p99.9, 2N | 6.74 / 15.2 µs | 6.72 / 16.8 µs | within noise |
| interactive p99 + 24 hogs | 443 µs | 443 µs | identical |
| **bursts p99 + 24 hogs** | **430 µs** | **859 µs** | **degraded ×2** |
| burst work | 243,825 /s | 242,637 /s | within noise |
| disk: reads/s, I/O p99 | 51,300 /s, 90.2 µs | 51,167 /s, 90.4 µs | identical |
| hogs throughput | — | — | within noise |

Mechanism of the degradation: after a 10 ms burst, the prediction (α = 0.5) rises to ~5 ms; the
preemption barrier (> 2 ms) then refuses preemption at the next wakeups of this thread,
even though its bursts are short again; these wakeups wait until the next tick
(mechanism E) → p99 ≈ 1 tick instead of ~0.4 ms. This is exactly the case the barrier was meant to
handle ("interactive task that computes for a long time"): predicting a long burst *after* having seen it
penalizes the short bursts that follow, and protects no one since the long burst is already over.
The predicted slice (4 × burst) has no measurable effect: the 3 ms slice was already rarely
consumed.

## 4. Conclusion for Gate D

With workloads whose bursts are i.i.d. or heavy-tailed, a per-task EWMA brings no
usable information beyond the class; the classifier (Phase 03) already captures what
matters (short/long, wakeup frequency, state D). **The predictive/ML branch is not justified
by these data**; see `docs/results.md` §6.

## 5. Limits

- Per-window aggregates: no per-burst error distribution nor "class
  mean" reference (individual bursts would need to be exported).
- Synthetic workloads only; real applications with autocorrelated bursts (e.g. a
  server whose requests have persistent costs) might lend themselves better to prediction.
- Only one use of the prediction was tested (barrier + slice).

## 6. Checklist (roadmap Phase 05)

- [x] EWMA burst predictor, MAE/MAPE evaluation, no leakage.
- [x] Bounded cost (3 × u64 per task, updated as events arrive).
- [x] A/B adaptive policy without/with predictor; effect published (neutral / negative).
- [x] Mode kept as an experimental option.
