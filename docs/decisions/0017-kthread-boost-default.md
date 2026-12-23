# ADR 0017 — `--kthread-boost` integrated into the P10 profile

- Status: accepted by the user (2026-11-15, Gate I, Phase 20).

## Context
In switch-all mode, kernel threads go through Aegis. Those pinned to
a single CPU (kworker, disk write helpers) cannot go elsewhere: behind a
`cpu_bound` task that holds a 20 ms slice, they delay everyone waiting for them. SQLite
under 24 hogs: 504 tx/s versus 606 under EEVDF, p50 1,990 versus 1,131 µs, p99.9 43 versus 18 ms
(`20261115T180921Z-phase09`).

## Decision
`--profile p10` (default) enables `feat_kthread_boost`: a kernel thread (`PF_KTHREAD`) pinned
to a single CPU that wakes up is inserted into the local DSQ of its CPU with `SCX_ENQ_PREEMPT`
(counter `kthread_boost`). A rule close to `local_kthreads` of scx_bpfland, plus preemption.

## Evidence
- Full campaign in switch-all mode, 3 rounds, 0 ejections: `20261115T182107Z-phase06` (S1–S6) and
  `20261115T183625Z-phase09` (R1–R9), EEVDF / aegis / aegis-kb. R6 SQLite 504 → 706 tx/s
  (EEVDF 606), p50 1,990 → 1,248 µs, p99.9 43.0 → 21.2 ms; everything else within the noise band.
- Gate A (partial mode) with the option: 0 failures at 0 and 48 hogs; then on the promoted binary.

## Consequences
- No effect in partial mode: kernel threads are never `SCHED_EXT` there.
- Risk: a very active kernel thread preempts the tasks of its CPU without limit. Not observed
  (≈ 16,500 insertions per R6 campaign); to be watched in the conformance audit (Phase 20b).
- Campaign scripts: `aegis-kb` = old default + the option; `aegis` = new default.
