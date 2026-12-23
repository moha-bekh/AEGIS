# ADR 0012 — Phase 07: three research branches

- Status: accepted (2026-11-13, Gate D: predictive/ML branch ruled out by the Phase 05 data)

One hypothesis, one controlled experiment, one measured conclusion per branch (roadmap §3 Phase 07).
Common experiment: `phase06.sh --s6` (EEVDF, P04 and variants, 3 rounds, rotated order).

1. **Median** — *Hypothesis*: Aegis's +1.5 µs median under saturation comes from
   remote preemption (insertion deferred by irq_work + IPI). *Variant* `--victim-order here`:
   the victim is searched first on the CPU that runs the wakeup (local insertion, no IPI).
   *Measurement*: probe p50 at N and 2N, interactive p50 (S2).
2. **Cache locality** — *Hypothesis*: a victim close to the woken task's previous CPU
   (same SMT core, then same LLC/CCX) keeps its cache warm. *Variant* `--victim-order locality`
   (previous, waker CPU, SMT sibling, same LLC, then any; LLC ids read from
   `/sys/devices/system/cpu/cpuN/cache/index3/id`). *Measurement*: S6 — 8 interactive tasks that
   walk a private 2 MiB buffer after each burst (> L2 512 KiB, ≪ L3 16 MiB per CCX):
   walk duration (lower = warmer) and latency.
3. **Simplification** — *Hypothesis*: mechanism C (per-class slices) is useless (ablation:
   no effect). *Variant* `--no-class-slices`. *Measurement*: all metrics, no
   regression beyond noise.

Defaults unchanged (P04) as long as a variant has not shown a gain beyond noise.

## Results and correction (2026-11-13) — see `docs/phase-07.md`
- Branch 1: the assumed mechanism ("insertion deferred by irq_work + IPI") was **wrong** —
  code review: P04 already searches first on `task_cpu(p)` (non-deferred local path; during a
  wakeup, any deferral goes through `task_woken_scx`, not through irq_work). Measured cause of the
  median overhead: ~2.2 µs of BPF callbacks per wakeup; option `--fast-select`.
- Branch 2: metric corrected (placement + CPU time); trade-off cache −30 % / p99 +15 %.
  The "locality" order no longer goes through the waker CPU (prev, SMT sibling, same LLC, any).
- Branch 3: confirmed.
