# Phase 23 — Sojourn time control (CoDel) on the LAT queue: report

> 2026-11-16, night, autonomously. Host `test-host`, partial mode.

## Hypothesis
From network queue management (CoDel, fq_codel): monitor the time spent in the queue, not its
length. When the **minimum** wait time over a window exceeds a target, the queue has a
standing backlog: act. Target: the probe p99.9 under hackbench (12 ms vs 7.8 ms for EEVDF).

## Design (`--codel`, `--codel-target-us` 1000, `--codel-interval-ms` 100, `--codel-ecpu-pm` 50)
- Each CPU keeps, within its window, the minimum wakeup → run wait of the latency-class
  tasks it starts (`codel_sample()` in `running()`, `run_rec.codel_min`). When the window
  closes: `codel_on = min > target` (global verdict, counters `codel_on/off`).
- Action: while `codel_on`, a latency-class task that uses more than `codel_ecpu_pm` ‰
  of its time on CPU is put in the BATCH queue (neither preemption nor queue jumping, `codel_demote`).

## Results (quick screenings, B = default + option)

| metric | EEVDF | target 1 ms (`235959Z`, 2 rounds) A → B | target 200 µs (`001057Z`, 2 rounds) | target 200 µs (`003816Z`, 3 rounds) |
|---|---|---|---|---|
| Q4 hackbench: probe p99 (µs) | 2,813 | 2,299 → 2,195 (±) | 2,730 → 1,611 (−41%) | 979 → 1,697 (**+15%**, worse) |
| Q4 hackbench: duration (s) | 6.51 | 7.26 → 7.34 | 7.32 → 7.31 | 7.47 → 7.28 |
| Q3 compilation: probe p99.9 (µs) | 2,749 | ≈ | 50 → 71 (+43%) | 58 → 61 (±) |
| others | | ≈ | ≈ | ≈ |

Counters: at 1 ms, 6 "on" windows out of 6,000 (41 demotions); at 200 µs, CoDel still
rarely activates (full campaign R1–R7: 48 windows out of 47,000, 6,941 demotions).

Reading: under hackbench, **the LAT queue has no standing backlog** at the 100 ms scale: each
CPU sees at least one quickly served wakeup in every window. The 12 ms of p99.9 are isolated
waits (a few unlucky wakeups), not a queue that never drains: CoDel's signal
does not see them. The gaps between triages are noise (the sign flips from one triage to another).

## Verdict
**Null result.** Exit criterion (probe p99.9 under hackbench ≤ EEVDF) not met. The CoDel
signal is reused by Phase 26.

## Checklist
- [x] Design, Gate A 0/12/48. [x] Level 1 (3 triages). [ ] Level 3 alone: not launched (see Phase 26
  for the full campaign with `--codel --codel-target-us 200 --realloc 4`).
