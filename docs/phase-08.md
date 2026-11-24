# P08 — Consolidated configuration and local victim: report

> 2026-11-13. Continuation of Phase 07. Data: campaign `20261113T214643Z-phase06`
> (EEVDF, P04, P08, P08v × 3 rounds × S1–S6, 96 runs, rotated order, all exits clean).
> Gate A (0/12/48 hogs, 0 failures) for P08 (`20261113T2140*`/`2141*`/`2142*`) and P08v
> (`20261113T2145*`/`2146*`).

## Configurations

- **P08** = P04 `--no-class-slices --fast-select` (recommendation of Phase 07).
- **P08v** = P08 + `--victim-local`: the `cpu_bound` task preempted by a wakeup is put back into
  the **local queue of its own CPU** (behind the woken task) instead of the shared `BATCH`
  queue. Detection: `stopping(runnable)` on a CPU whose preemption reservation is set
  and whose slice was set to 0 → `victim_pid`; the `enqueue` without `WAKEUP` that follows
  (`put_prev_task_scx`, `ext.c:3174`) inserts it into `SCX_DSQ_LOCAL`. A waiting `LAT` task
  always ends its slice at the next tick (E). Invariant: `victim_local ≤ preempt_wake`.
  Measurement: 99.8–99.95% of preemptions yield a local victim.

## Results (median [min..max] over 3 rounds)

| metric | EEVDF | P04 | P08 | **P08v** |
|---|---|---|---|---|
| probe p50, N | **4.81** | 6.32 | 5.80 | 5.40 [5.40..5.42] |
| probe p50, 2N | **5.07** | 6.63 | 6.34 | 5.54 [5.51..5.68] |
| probe p99, 2N | 7.56 | 9.49 | 9.06 | **7.42** |
| probe p99.9, 2N | 2,520 | **13.5** | 18.3 | 14.9 |
| lost periods, 2N | 20 | 0 | 0 | 0 |
| interactive p50 / p99, + N | 6.45 / 1,097 | 7.28 / **445** | 6.81 / 469 | **6.40** / 485 |
| bursts p50 / p99, + N | 6.47 / 1,126 | 7.29 / 446 | 6.93 / 444 | **6.37** / **442** |
| burst work /s | 227,610 | 241,728 | 248,564 | **249,151** |
| disk reads/s, I/O p99 | 40,407 / 1,349 | 51,365 / 90.1 | 51,552 / 89.9 | **52,417 / 88.8** |
| S5 hogs throughput | **31,348** | 30,705 | 30,745 | 30,948 |
| warm cache p50 / p99 | 6.72 / 1,204 | 7.66 / 475 | 7.04 / 451 | **6.52 / 401** |
| 2 MiB traversal (CPU time) | **33.1** | 47.3 | 45.6 | 36.5 |
| Jain fairness, 2N | 0.991 | 1.000 | 1.000 | 0.996 |
| hogs throughput (N/2, N, 2N, S2, S3, S6) | — | — | — | all within noise |

## Reading

- **P08 vs P04**: `fast-select` confirms its median gain (−5 to −8%); removing C
  changes nothing; p99.9 a bit more scattered (14–30 µs, still −99% vs EEVDF).
- **P08v vs P08**: the local victim **almost closes the median gap with EEVDF** (probe at 2N
  6.34 → 5.54 µs, disjoint ranges; +9% vs EEVDF, within noise), **matches EEVDF at p99**
  (7.4 vs 7.6 µs) while keeping the p99.9 tail at ~15 µs (EEVDF: 2.5 ms), warms the cache
  (traversal 45.6 → 36.5 µs, +10% from EEVDF) and slightly improves I/O. Cost: fairness 0.996 instead
  of 1.000 (still ≥ EEVDF), interactive p99 within noise (485 vs 469).
- Interpretation: under P04/P08, each preemption sent the victim back to `BATCH`, from where it
  was picked up by another CPU — migration, cold cache, and an extra pass through
  `dispatch` (BPF callbacks) on the path of each wakeup. Keeping the victim on its CPU removes
  both.

## Conclusion

**P08v is the best measured configuration**: it keeps all of P04's tail gains and
removes most of its only defect (the median). Recommendation: make it the default
(user decision; the current default remains P04).
