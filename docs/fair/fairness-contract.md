# Fairness contract (draft, FAIR-00)

> 2026-11-22. What a `--fair` profile (or the default) would have to guarantee, stated as
> measurable quantities. Tolerances are **placeholders**: FAIR-01 measures EEVDF's own values,
> and the final tolerances are set from that noise before any prototype is measured.

## Scope
- Applies among **SCHED_EXT tasks** only. In partial mode, fair-class tasks run first; RT, DL, stop
  class, IRQ and softirq time sit above both classes. Measurements subtract them or use quiet CPUs.
- CPU time only. Cache, memory-bandwidth or SMT-sibling fairness is not claimed (LFOC is another property).
- Excludes bypass windows (load, unload, error), where the kernel runs global FIFO without weights.
- Statistical guarantees over the measured scenarios, not proofs.

## Definitions
For a set of always-runnable entities on a CPU set of capacity C (CPUs), the **expected service**
`e_i` is generalised processor sharing (GPS): hierarchical weighted water-filling.
- Weight of a task: the fair-class weight of its nice (nice 0 = 1024, 5 = 335, 19 = 15).
- Weight of a group: `cpu.weight` × 1024 / 100.
- Demand caps: a task can use at most 1 CPU; a group at most the sum of its tasks and its `cpu.max` quota.

Implementation: `benchmarks/fair/fair01-report.py`, `expected()`. Observed service `s_i(t)` is the
task's `sum_exec_runtime` (from `/proc/PID/schedstat`).

| quantity | formula | window |
|---|---|---|
| share error | max over entity groups of \|Σs / Σe − 1\| | whole run (10 s) |
| normalised Jain | J(s_i / e_i) | whole run |
| window error | p99 over tasks × windows of \|s_i(W) / (e_i·W) − 1\| | W = 100 ms, 1 s |
| lag | max over tasks and t of \|s_i(t) − e_i·t\| (ms of CPU) | run |
| longest wait | largest increase of one task's run-queue wait (`run_delay`) between two samples: about the longest single wait (run_delay is updated when the task gets the CPU) | 100 ms samples |
| work conservation | Σs / min(C, Σ demand) | run |

## Targets (to be calibrated on EEVDF in FAIR-01)
- **T1 weighted share:** share error ≤ max(2 × EEVDF's, 3%) for nice pairs and cgroup weights.
  Exception, written down in advance: nice 19 and `SCHED_IDLE`, which sched_ext quantises (weight 1/100;
  0.99% instead of 1.44% against nice 0).
- **T2 lag:** max lag ≤ 2 × EEVDF's in the same scenario, and below 2 BATCH slices (40 ms) for equal hogs.
- **T3 progress:** longest wait ≤ 2 × EEVDF's in the same scenario. A low-weight task waits about slice / share
  (nice 19 under sched_ext: 20 ms / 0.99% ≈ 2 s), which is the slice choice, not starvation; it is reported per scenario.
- **T4 hierarchy and quota:** group share error ≤ 5%. A `cpu.max` group stays at or under its quota + 2%.
- **T5 work conservation:** ≥ 98% when runnable work exists.
- **T6 latency trade-off:** reported separately (probe p99 / p99.9, SERVER and game rows). Fairness does
  not mean equal latency.

## What `--fair` would not guarantee
- Fairness against fair-class, RT or DL tasks, or inside bypass windows.
- Exact nice-19 / `SCHED_IDLE` weights (sched_ext quantisation).
- Any bound tighter than one tick (1 ms at HZ 1000): sched_ext enforces slices at the tick, with no hrtick.
- Cross-CPU fairness with a proof: per-runqueue bounds (Stoica, EEVDF) do not extend to SMP. It is measured only.
