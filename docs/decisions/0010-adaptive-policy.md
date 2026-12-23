# ADR 0010 — Adaptive per-class policy (Phase 04)

- Status: accepted (2026-11-13, start of Phase 04) — r1: mechanism E (Phase 06)

## Context (measurements of Phases 01–03)
1. Under saturation, the `scx_simple` policy has **no wakeup preemption**: a woken task
   waits for the next slice expiry, detected at the tick → floor ≈ U[0, 1 ms],
   median ~100× worse than EEVDF; shortening the slice no longer improves it below ~5 ms.
2. At N/2 with short slices, CPU tasks drift onto **SMT pairs** (nothing moves them back
   to an idle core outside wakeups): −7 to −10 % throughput.
3. The classifier (ADR 0009 r3) gives a reliable class per task, inside the scheduler.

## Decision
An `adaptive` mode (default) next to the `simple` mode (Phase 01 behavior, kept for the
Phase 06 comparisons), chosen at load time (`--policy`). In adaptive mode:

**A. Wakeup preemption, bounded by class.** A *latency-sensitive* task (`interactive`,
`sleepy_or_io_like`) that wakes up with no idle CPU is inserted at the head of the local queue of a CPU
that runs a `cpu_bound` task, with `SCX_ENQ_PREEMPT` (the victim's slice goes to 0, the CPU
is kicked). Victim: preferably the task's previous CPU, otherwise the first allowed CPU
whose current task is `cpu_bound`. Only one preemption per victim as long as it has not
rescheduled (the CPU is "reserved"). Never a preemption of an `interactive`,
`sleepy_or_io_like`, `mixed` or `unknown` task: the advantage granted is bounded.

**B. Two queues.** `LAT` (latency-sensitive classes and `unknown`) and `BATCH` (`cpu_bound`,
`mixed`), ordered by weighted vtime. `dispatch` serves `LAT` first, **but** after
`LAT_BURST = 4` consecutive picks from `LAT` while `BATCH` is waiting, it serves `BATCH` (anti-
starvation); the vtime already bounds the sleep credit to one slice.

**C. Per-class slices.** `interactive` and `sleepy_or_io_like`: 3 ms; `cpu_bound`: 20 ms
(wakeup preemption protects latency, a long slice limits context switches);
`mixed`/`unknown`: the configured slice.

**D. SMT-aware placement.** (1) Any insertion into a shared queue kicks an idle
CPU, preferably on a fully idle core (`SCX_PICK_IDLE_CORE`), so that it serves it
immediately (also removes any wait on a sleeping CPU). (2) At the slice expiry of a
lone task: if its core is shared (the sibling CPU is busy) and a fully idle core
exists, the slice is **not** granted again; the task goes back through `enqueue` (`SCX_OPS_ENQ_LAST`)
and is inserted on the idle core, which is kicked. Otherwise the slice is granted again (`keep_prev`).
`ENQ_LAST` is this time always followed by an explicit kick (lesson R1).

## Safeguards
- Partial mode, the invariants, the watchdog and all the Gate A checks stay
  identical; new counters: wakeup preemptions, reservations, idle CPU kicks,
  SMT migrations, anti-starvation picks.
- Each mechanism can be enabled separately (rodata) for the Phase 06 ablation.

## Consequences
- `cpu_bound` tasks undergo preemptions (throughput cost to be measured, expected to be low).
- A task misclassified as `interactive` that consumes a lot of CPU could preempt often:
  bounded by its short slice and by the classifier's continuous re-evaluation.

## Revision r1 (2026-11-13, Phase 06 campaign)
With 8 interactive tasks and 24 hogs, the p99 latency of Aegis (4.1 ms) exceeded that of EEVDF
(1.3 ms) while the median was good (7 µs). Trace and counters: 98 % of wakeups do
preempt; the remaining ~2 % (class `unknown` during the classifier's 300 ms of observation, or
no free victim at that instant) went into `LAT` and waited for a `cpu_bound` slice expiry
(up to 20 ms). **E**: at each tick, if `LAT` is not empty and the current task
is not latency-sensitive, its slice is ended (`ops.tick`,
`ext.c:3704-3709`) → wait bounded to ~1 tick. Can be disabled (`--no-tick-bound`).
