# ADR 0007 — Deliberate divergences from scx_simple: ENQ_LAST and exact accounting

- Status: accepted (Phase 01 audit, 2026-11-13) — **point 1 revised on 2026-11-13** after the
  contention tests (see "Revision" at the end of the document)

## Context
The audit (docs/phase-01-audit.md §D) showed two defects of `scx_simple` v7.2.11 for our goals:
1. Without `SCX_OPS_ENQ_LAST`, a lone task whose slice expires is kept on the CPU with a
   slice reloaded to `slice_dfl` = 20 ms **fixed** (ext.c:7054, 2985-2991). The configurable
   slice was therefore not applied, and a task woken afterwards could wait 20 ms.
2. `used = SLICE − p->scx.slice` double-charges the time after a preemption by a higher
   class (the task restarts with its remaining slice without going through `enqueue`).

## Decision
- `.flags = SCX_OPS_SWITCH_PARTIAL | SCX_OPS_ENQ_LAST`; `enqueue` with `SCX_ENQ_LAST` re-inserts
  into the **local** DSQ with our slice (an insertion into the shared DSQ could leave the
  task stranded while the CPU goes idle). The loader checks the BTF value of both flags.
- Accounting: per-CPU slot filled at `running()` (pid, slice, timestamp) and consumed at
  `stopping()`: exact `run_ns` (excluding IRQ), wall-clock `oncpu_ns`, `acct_mismatch` as a check.

## Consequences
- One `enqueue` + local insertion per slice expiry even without contention (minimal cost at
  the ms scale). `scx_simple.bpf.c.upstream` remains the reference for the diff.
- The vtime is charged correctly, which slightly changes fairness compared to scx_simple.

## Revision (2026-11-13, after Gate A under contention and the first ABA)

**The `SCX_OPS_ENQ_LAST` solution was wrong.** `enqueue(SCX_ENQ_LAST)` is called from
`put_prev_task_scx()` *after* the CPU has chosen to switch to the idle class (`ext.c:3159-3172`).
An insertion into the local DSQ at that point triggers no reschedule: the task stays
runnable on a sleeping CPU, until the next unrelated scheduling event (IRQ,
wakeup of another task). The kernel says so ("should trigger an explicit follow-up scheduling
event") and `scx_eevdf` follows its `SCX_ENQ_LAST` with a `scx_bpf_kick_cid(...)`.

Measurements (`benchmarks/results/`): 12 SCHED_EXT hogs on 24 CPUs got **6.7 %** of the expected
CPU time (`20261113T100502Z-gate-a-aegis-hogs12`); in the ABA at 20 ms, load 12 → 3 % of the
bogo-ops of EEVDF and 2 % system utilization; load 24 → probe at p50 = 20.5 ms (it was
inserted behind a hog stuck in the local DSQ of an "idle" CPU). The Gate A checks
only verified counters > 0, not throughput: this is fixed (`aegis.hogs_cpu_share`).

**New decision**: `.flags = SCX_OPS_SWITCH_PARTIAL` alone. In `dispatch`, if the shared
DSQ is empty and `prev` (sched_ext task whose slice just expired) is still
runnable (`SCX_TASK_QUEUED`), `scx_bpf_task_set_slice(prev, our slice)`: the kernel keeps it
(`SCX_DSP_PREV`, `ext.c:2985-2991`) and does not reload 20 ms since the slice is non-zero
(`ext.c:3378-3382`). This is the `scx_bpfland` idiom (`keep_running`). Counter `keep_prev`,
exact invariant `keep_prev <= dispatch_miss`. No trip through idle, no IPI.
