# ADR 0027 — Near-zero idle cost: in-kernel partial-mode check and dispatch fast exits

- Status: accepted (2026-11-19), standing mandate from the user ("implement everything that
  could improve the scheduler […] go without hesitation"; original: « implémente tout ce qui
  pourrait améliorer le scheduler […] go sans hésitation »), request "ok go lancer les deux".

## Context
The 2026-11-19 remeasurement found +2.8 W of package power on an idle machine with Aegis loaded
(partial mode, no `SCHED_EXT` task). Phase 41 traced it to the loader's per-second `/proc`
census (21 ms of CPU per pass, 2.6% of one CPU) and to `ops.dispatch()` running at every idle
transition (~2,300 calls/s at 1.1 µs). In the rpc scenario, 99.99% of `dispatch()` calls found
every DSQ empty and still cost 723 ns per wakeup.

## Decision
1. Partial-mode safety check in `ops.enable()` (counter `policy_violation`); the loader detaches
   when it moves. The `/proc` census runs every 30 stats intervals, or at once on a violation.
2. `ops.dispatch()` returns at once when no task is on sched_ext (`nr_ext_tasks`).
3. `ops.dispatch()` returns at once when there is no prev to keep and every DSQ it serves is
   empty (`fast_dispatch`, counter `dispatch_empty`; `--no-fast-dispatch` removes it).

## Measurements
- Idle: loader 2.6% → 0.63% of a CPU; `aegis_dispatch` 1,101 → 117 ns per call; E0 power
  +2.76 W → −0.6 W against EEVDF (`20261119T063132Z-phase32-energy`).
- rpc Q5: BPF 59.7% → 51.0% of a CPU; throughput unchanged (`phase28-cost`, 2 runs).
- Gate A: 0 failures at 0, 12, 48 hogs (`20261119T075007Z`, `075038Z`, `075109Z`), after adding
  `dispatch_empty` to the loader's `dispatch_split` invariant.
- Full campaign `20261119T070453Z-phase06`, `20261119T072022Z-phase09`, default against
  `--no-fast-dispatch`: within noise everywhere.

## Consequences
- An idle Aegis costs about what EEVDF does. The census is less frequent, but the check it
  backed is now exact and immediate.
- The fast exit reads `nr_queued` without the DSQ lock, as the full path already did: no new
  race. It does not close the R8/R9 gap, which Phase 41 attributes to the sched_ext mechanism.
