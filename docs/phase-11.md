# Phase 11 — Consolidation and live tuning: report

> 2026-11-14. ADR 0014. Validation: Gate A (0/12/48 hogs, 0 failures, `20261114T1535*`/`1536*`),
> live tuning test, three EEVDF/P10 campaigns (`20261114T153734Z`, `20261114T154911Z`,
> `20261114T160833Z`, 3 rounds each, no ejection).

## What changed
- 7 options without measured benefit removed (ADR 0014). `aegis.bpf.c`: 1,065 → 964 lines (+ 9 of
  padding), after integrating `--local-dispatch` (Codex).
- Settings modifiable live: `struct aegis_tunables tun` (`.data`); `aegis-sched tune`.

## Live tuning (test on the running scheduler)
- Before: `lat_timer 250 µs, lat_burst 4`; `aegis-sched tune --lat-timer-us 1000 --lat-burst 8`
  → applied in < 2.5 s (`stats.json`: `tunables_applied` updated, `tunables_changes` = 1,
  log `aegis: tunables applied …`). `--lat-burst 0` refused by the command (bound [1, 64]).

## Identical behavior? A cache trap found
| P10, median [min..max] | before (084401) | before (141517) | after, without padding (153734 / 154911) | **after, `cpu_ctx` on 64 B (160833)** |
|---|---|---|---|---|
| S6 traversal (µs) | 39.6 [31.8..42.6] | 38.6 [38.4..39.5] | 58.1 [55.0..72.3] / 58.1 [44.7..67.1] | **43.3 [39.3..51.3]** |
| probe 2N p50 (µs) | 5.35 | 5.41 | 5.35 / 5.55 | 5.45 |
| probe 2N p99.9 (µs) | 9.9 | 10.1 | 12.3 / 14.3 | 13.5 |
| interactive p99 S2 (µs) | 266 | 266 | 266 / 266 | 266 |
| fairness 2N | 0.987 | 0.995 | 0.997 / 0.997 | 0.996 |

- After the cleanup, **the internal counters were identical** (same preemptions, local
  victims, LAT/BATCH insertions, timer) but P10's S6 cache traversal rose from ~39 to
  45–72 µs, over two campaigns, with EEVDF stable (35–37 µs). Cause: removing `run_start` shrank
  `struct cpu_ctx` (written by each CPU at each context switch) from 32 to 20 bytes; the
  entries of neighboring CPUs shared and overlapped cache lines (false sharing).
  Padding to 64 bytes: the traversal returns to 43 µs (ranges overlapping the earlier ones).
- A slight gap remains in the probe p99.9 at 2N (13.5 versus ~10 µs, still 150× better
  than EEVDF); to be watched in the next campaigns.

## Gate E
P10 cleaned up and tunable live, behavior within the noise of the validated P10 except the S1 p99.9 noted
above. **Gate E passed with this reservation.**

## Lesson
A per-CPU structure written on the hot path must occupy its own cache line: a
size change invisible to the logic cost +50% on a cache measurement.
