# Aegis — performance study (Phase 06)

> 2026-11-13. Machine `test-host`: Ryzen 9 3900X (12 cores / 24 threads, 4 CCXs), kernel
> 7.2.11-arch1-1, HZ = 1000, amd-pstate-epp `powersave` governor. All sched_ext schedulers
> in **partial mode** (only the measured tasks are `SCHED_EXT`).
> Raw data, versions and generated reports: `benchmarks/results/20261113T183136Z-phase06/`
> (comparison) and `20261113T185501Z-phase06/` (ablation); `fig-*.svg` figures in those directories.

## 1. Summary

Against the default scheduler (EEVDF), under the same workloads, Aegis's adaptive policy
(Phase 04):
- **reduces the wakeup latency tail under saturation by ~99%** (probe p99.9 at 2N:
  2,568 → 15 µs) and the p99 of interactive tasks mixed with 24 CPU-bound tasks by 61%
  (1,139 → 443 µs);
- **serves disk I/O 28% faster** under CPU load (40,131 → 51,300 reads/s; I/O latency
  p99 1,349 → 90 µs), at the cost of −2.3% throughput for CPU-bound tasks;
- **preserves throughput and fairness** (Jain index 1.000 against 0.994);
- **degrades the median by ~1.5 µs** under saturation (4.8 → 6.3 µs) — this is where EEVDF remains
  better.

The predictive version (Phase 05) brings nothing and degrades bursts; `scx_lavd` in partial
mode is clearly worse than EEVDF and Aegis on these workloads.

## 2. Method

- **Schedulers**: EEVDF (`SCHED_OTHER` tasks); Aegis P01 (`simple` policy, no
  classifier = Phase 01); Aegis P04 (`adaptive`, ADR 0010 r1); Aegis P05 (`adaptive --predict`,
  ADR 0011); `scx_lavd --partial` (scx 1.1.4). `scx_layered` is not included: it was not
  built and requires a site-specific layer configuration, with no neutral equivalent.
- **Scenarios** (10 s each; load tasks = `stress-ng --cpu`, same policy as the measured
  task): S1 periodic probe (1 ms + random jitter ≤ 1 ms) with 0, N/2, N, 2N CPU-bound
  tasks; S2 8 interactive tasks + N; S3 8 bursty tasks (5% bursts of 10 ms) + N;
  S5 4 `O_DIRECT` disk I/O tasks + N (N = 24).
- **Repetitions**: 3 rounds, **scheduler order rotated** each round (a drift of the
  machine does not always favor the same one). Values: median [min..max].
- **Verdicts**: "lower / higher" only if the gap exceeds the noise band
  max(10%, spread of the baseline, spread of the candidate), otherwise "within noise".
- **Independent verification**: a sub-agent recomputed the key figures from the raw
  files with its own code (without reading the report script): **7/7 agree within < 1%**,
  full integrity (105 runs, correct rotation, all exits clean) —
  `independent-verification/`.

## 3. Main results (comparison, 105 runs)

| metric | EEVDF | P01 | **P04** | P05 | lavd |
|---|---|---|---|---|---|
| probe p50, idle | 118.8 µs | 119.0 | 119.2 | 119.2 | 122.2 |
| probe p50, N/2 | 6.3 µs | 5.6 | 5.8 | 5.9 | 20.1 |
| probe p50, N | **4.8 µs** | 780 | 6.3 | 6.2 | 770 |
| probe p50, 2N | **5.1 µs** | 834 | 6.7 | 6.7 | 985 |
| probe p99, 2N | **7.2 µs** | 8,742 | 9.4 | 9.7 | 8,240 |
| probe p99.9, 2N | 2,568 µs | 9,966* | **15.2** | 16.8 | 9,786* |
| lost probe periods, 2N | 20 | 3,106 | **0** | 0 | 2,566 |
| CPU-bound throughput, N/2 | 21,149 | 20,824 | **21,164** | 21,147 | 19,889 |
| CPU-bound throughput, N / 2N | 32,613 / 32,896 | 32,970 / 32,827 | 32,907 / 32,802 | 32,784 / 32,773 | 32,816 / 32,887 |
| fairness (Jain), 2N | 0.994 | 1.000 | **1.000** | 1.000 | 0.909 |
| interactive p50 / p99, + N | 6.4 / 1,139 µs | 3,998 / 15,535 | 7.3 / **443** | 7.2 / 443 | 839 / 4,398 |
| bursts p50 / p99, + N | 6.4 / 1,418 µs | 2,199 / 11,471 | 7.4 / **430** | 7.4 / 859 | 732 / 4,275 |
| burst work | 226,424 /s | 200,964 | **243,825** | 242,637 | 229,083 |
| disk: reads/s, + N | 40,131 | 4,944 | **51,300** | 51,167 | 3,926 |
| disk: I/O latency p99 | 1,349 µs | 11,977 | **90.2** | 90.4 | 3,098 |
| CPU-bound throughput during S5 | **31,434** | 32,629 | 30,702 | 30,643 | 32,605 |

\* underestimated: the probe loses half of its periods, the worst wakeups are missing.

Reading:
- **Median**: EEVDF wins by ~1.5 µs under saturation (sched_ext path + remote preemption).
- **Tail**: Aegis P04 wins by one to two orders of magnitude; it loses no period.
- **Throughput and fairness**: indistinguishable from EEVDF, except −2.3% for CPU-bound work when I/O tasks
  are served first (S5) — this is the expected trade-off of the `sleepy_or_io_like` class.
- **P01** (no wakeup preemption) and **lavd in partial mode** suffer the tick floor.

## 4. Ablation (P04 minus one mechanism, 84 runs, 2 rounds)

| mechanism removed | main measured effect | conclusion |
|---|---|---|
| A — wakeup preemption | p50 under saturation 6 → 480–520 µs; interactive p99 465 → 994 µs; disk reads 51,174 → 5,202 /s | essential |
| B — LAT/BATCH queues | probe at 2N p99 9.4 → 25 µs, p99.9 15.5 → 36 µs; 2N throughput −2.8% | useful |
| C — per-class slices | no measurable effect | useless here (candidate for simplification) |
| D — SMT / idle CPU kick | N/2 throughput −2% (high spread); probe p50 N/2 ×2 | useful, moderate effect |
| E — LAT wait bounded by the tick | interactive p99 465 → 3,081 µs; bursts 452 → 2,370 µs | essential for tails |

## 5. Costs

| cost | measurement |
|---|---|
| Classifier in Aegis | not detectable above noise (pingpong, ABA) |
| `tp_btf` observer (Phase 02 instrumentation) | ≈ 130 ns/event; −8.6% on the worst case (470,000 context switches/s), negligible elsewhere |
| Near-idle power (4 `sleepy` tasks, `turbostat`, ABA) | EEVDF 24.05 / 23.89 W, Aegis 24.34 W: ~1%, on the order of the A/B drift |
| Latency median under saturation | +1.5 µs vs EEVDF |

## 6. Where Aegis helps, where it hurts, limitations

**Helps**: latency tails under saturation; interactive and I/O tasks mixed with CPU-bound work;
SMT placement at N/2 (vs Phase 01).
**Hurts**: median by a few µs; −2% CPU-bound throughput when I/O is served first;
the 300 ms observation period of a new task (bounded by the tick through E).
**Inconclusive / not measured**: real applications (browser, compilation, databases);
NUMA (single-node machine); energy under load; robustness with thousands of `SCHED_EXT` tasks;
other `scx_lavd` settings (tested with its defaults, in partial mode, where it has no hold on
the competing fair tasks — the comparison is therefore unfavorable to it by construction).
**Measurement limits**: one machine, one session, 3 rounds (2 for the ablation); synthetic
workloads; the idle probe measures exit from C-states; percentiles underestimated when
periods are lost (flagged in the tables).

## 7. Recommendation for Gate D (user decision)

- **Predictive / ML branch: not justified by the data** (Phase 05: prediction ~40%
  error on i.i.d. bursts, useless on heavy tails, neutral to negative effect).
- **Research branches the data justify** (one hypothesis, one experiment each):
  1. *median*: does **remote** preemption (IPI) explain the +1.5 µs? Hypothesis:
     preferring a victim on the waking CPU or its SMT/CCX sibling reduces the median;
  2. *cache locality*: does a victim in the same CCX as the woken task's previous CPU
     improve the throughput of cache-hot interactive tasks;
  3. *simplification*: remove C (no effect) and check there is no regression.

## 8. Follow-up: Phase 07 (2026-11-13)

Gate D: predictive branch rejected. Three branches (`docs/phase-07.md`): (1) the median
overhead is the cost of the BPF callbacks (~2.2 µs per wakeup), not the IPI; `--fast-select` reduces it
by ~0.5 µs; (2) a local victim warms the cache (−30%) at the cost of +15% p99;
(3) mechanism C can be removed without regression.

## 9. Follow-up: P08 (2026-11-13)

Consolidated configuration and preempted victim kept on its CPU (`docs/phase-08.md`): **P08v**
(`--no-class-slices --fast-select --victim-local`) brings the median under saturation to +9% over EEVDF
(5.5 vs 5.1 µs at 2N, against 6.6 for P04), matches EEVDF at p99, keeps p99.9 at ~15 µs (EEVDF
2.5 ms) and the cache almost as warm as EEVDF; identical throughputs, fairness 0.996.
