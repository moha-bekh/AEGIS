# Phase 04 — Per-class adaptive policy: report

> 2026-11-13. Decision: ADR 0010. Journal: `docs/experiments.md`. Full comparative study
> (all schedulers, all scenarios): Phase 06 (`docs/results.md`).

## 1. Verdict

**Exit criterion met**: functional adaptive scheduler, trade-offs measured. Against
EEVDF, under the same workloads (ABA):
- **latency tail under saturation ~100× better** (probe p99.9: 931 → 12 µs at N,
  2,378 → 13.9 µs at 2N; 1,707 → 9.1 µs at 2N on a single CCX);
- **slightly worse median** (+1.5 to 2 µs: 4.8 → 6.4 µs at N);
- **identical throughput** at all loads, including N/2 where Phase 01 lost 7 to 10%.

Against Phase 01 (same scheduler, `simple` policy): median under saturation divided by
~70 (≈ 460–500 µs → 6–7 µs), p99.9 divided by ~80–100.

## 2. Mechanisms (ADR 0010) and what each one fixes

| | Mechanism | Measured problem it addresses |
|---|---|---|
| A | Wakeup preemption: an `interactive`/`sleepy_or_io_like` task with no free CPU takes the place of a `cpu_bound` task (`SCX_DSQ_LOCAL_ON` + `SCX_ENQ_PREEMPT`), one victim at a time | one-tick floor (no wakeup preemption) |
| B | `LAT` / `BATCH` queues, anti-starvation (1 `BATCH` pick after 4 `LAT` picks if `BATCH` is waiting) | bounded priority for latency-sensitive tasks |
| C | Per-class slices: 3 ms (latency), 20 ms (`cpu_bound`) | fewer context switches for computation, with preemption protecting latency |
| D | Kick of an idle CPU (free core first) on each shared insertion; migration of a task alone on a shared SMT core to a free core (`ENQ_LAST` + explicit kick) | drift toward SMT pairs (−7% at N/2); waits for a sleeping CPU |

Each mechanism can be disabled (`--no-preempt`, `--no-dsqs`, `--no-class-slices`, `--no-smt`)
for ablation; `--policy simple` restores Phase 01.

## 3. Checks

- Gate A (adaptive mode, default): 0 FAIL at N/2 and 2N; hogs CPU share 0.99;
  `run_ns` = stress-ng rusage (1.000); exact invariants held, including two new ones
  (`preempt_le_wakeups`, `dsq_inserts_le_enqueue`).
- Counters: at 2N, one preemption per probe wakeup (19,682); at N/2, 25 SMT migrations.
- **Independent code review** (sub-agent, read-only, kernel citations): one bug of the
  R1 family (task *exiting* or *with migration disabled*: `ops.enqueue` bypassed, hence no
  kick on the SMT path), one functional defect (CPU class not refreshed on
  `keep_prev`), two risks and four remarks — all fixed before the Phase 06 campaign.

## 4. Trade-offs and limits

- The median increases by ~1.5–2 µs: sched_ext path + remote insertion; EEVDF remains better
  at the median, clearly worse in the tail.
- The advantage relies on classification: a task wrongly classified `interactive` that computes
  for a long time can preempt (short slice, continuous re-evaluation; predictive barrier in
  Phase 05).
- The probe is the only latency-sensitive task in the ABA; several interactive tasks,
  bursts and I/O are covered by Phase 06.
- Gate A at 2N (probe without jitter): p99.9 ≈ 1 ms in both passes with 48 hogs starting at
  the same time as the probe (startup phase); the ABA (probe with jitter, hogs already at steady state)
  gives 13.9 µs. To be cross-checked in Phase 06.

## 5. Checklist (roadmap Phase 04)

- [x] Several DSQs / per-class policies, per-class configuration.
- [x] Fairness and anti-starvation (vtime, guaranteed `BATCH` pick, victims only `cpu_bound`).
- [x] Affinity respected (victims and free cores filtered by `cpus_ptr`), limited migrations.
- [x] Exposed settings and safe fallback (`--policy simple`, ablations).
- [x] Comparison with Phase 01 and EEVDF under identical workloads.
