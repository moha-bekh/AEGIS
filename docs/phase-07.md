# Phase 07 — Research branches: report

> 2026-11-13. Gate D: the predictive/ML branch is ruled out by the data (Phase 05). Three
> branches justified by Phase 06 (ADR 0012). Data: campaign
> `20261113T192403Z-phase06` (5 configurations × 3 rounds × S1–S6, 120 runs) and targeted experiments
> `*-phase07-locality/` (placement, BPF cost, fast selection).

## Branch 1 — Latency median (+1.5 µs vs EEVDF)

- **Initial hypothesis** (ADR 0012): the overhead comes from *remote* preemption (IPI); looking for
  the victim first on the CPU running the wakeup (`--victim-order here`) would remove it.
- **Refuted, even before measuring, by a kernel code review** (sub-agent): P04 already looks
  first on `task_cpu(p)`, which is the rq where the task is enqueued; this is the non-deferred
  local path (`direct_dispatch`, `ext.c:1836-1880`); `here` can only be claimed if the waking
  CPU is itself running a `cpu_bound` task, which almost never happens for
  timer wakeups. **Measurement**: `here` ≈ P04 on all metrics (within noise).
- **Corrected hypothesis, measured**: `bpf_stats` on the path of a wakeup at 2N gives
  `select_cpu` 753 ns + `runnable` 208 + `enqueue` 482 + `stopping` (victim) 351 + `running` 368
  ≈ **2.2 µs of BPF**, more than the observed gap. The most expensive, `select_cpu`, searches under
  saturation for an idle CPU that does not exist. Variant `--fast-select` (if no CPU is idle,
  keep `prev_cpu`): probe p50 at N 6.22–6.43 → **5.73–5.91 µs** (−8%), at 2N 6.80–7.03 →
  **6.32–6.41 µs** (−7%), 3/3 rounds, disjoint ranges.
- **Conclusion**: the median overhead is the cost of the BPF callbacks, not the IPI. `--fast-select`
  removes ~0.5 µs of it (remaining gap ~1.1 µs). A real gain but below the 10% floor of the study's
  verdict rule: **option, not enabled by default**; to be adopted after a Gate A and a
  full campaign.

## Branch 2 — Cache locality

- **Hypothesis**: a victim close to the woken task's CPU (same SMT core, then same
  LLC/CCX) keeps its cache warmer. Variant `--victim-order locality`.
- **First measurement inconclusive**: wall-clock duration of a sequential 2 MiB traversal, noise
  band ±48–56% (the review identified the causes: preemptions within the timed window,
  hardware prefetchers, page faults of the first traversal). Metric redone: **placement**
  (CPU before sleep / after wakeup) and traversal timed in **thread CPU time**,
  pre-touched buffer.
- **Measurement** (8 interactive tasks at 2 MiB + 24 hogs, 3 rounds, rotated order):

| | EEVDF | P04 | P07 locality |
|---|---|---|---|
| wakeup on the same CPU | 99.8% | 94.8% | **97.4%** |
| same LLC (other core) | ~0% | 3.3% | 0.5% |
| other LLC | ~0% | 1.9% | 1.8% |
| 2 MiB traversal (CPU time, median of rounds) | **30 µs** | 62 µs | **42 µs** (< P04 in all 3 rounds) |
| latency p99 | 1,588 µs | **404 µs** | 468 µs |

- **Conclusion**: locality brings wakeups back onto the same CPU and reduces the cache cost
  (~−30%), at the price of ~+15% p99. **Trade-off, not adopted by default.** EEVDF keeps the
  warmest cache: in Aegis, the preempted CPU-bound task goes through the shared queue and resumes on
  another CPU, which pollutes the caches — next direction (return the victim to its local queue).
  The ~1.8% of wakeups toward another LLC are the cases without a victim (`LAT` queue then tick).

## Branch 3 — Simplification (mechanism C)

- **Hypothesis**: per-class slices (C) are useless (ablation: no effect).
- **Measurement**: `--no-class-slices`, 3 rounds (in addition to the 2 of the ablation): **all metrics
  within noise** relative to P04.
- **Conclusion**: **confirmed**; C can be removed without measurable regression (gain: one rule
  less). Kept for now behind its option so as not to change the validated
  configuration without a new Gate A.

## Summary

| branch | hypothesis | result |
|---|---|---|
| 1 median | remote IPI | refuted; actual cause = BPF cost; `--fast-select` −7/−8% median |
| 2 locality | local victim = warm cache | partially confirmed: cache −30%, p99 +15% (trade-off) |
| 3 simplification | C useless | confirmed |

Recommendation: a "P08" configuration = P04 without C + `--fast-select`, to be validated by Gate A and
a full Phase 06 campaign before making it the default.
