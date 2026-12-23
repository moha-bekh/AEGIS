# ADR 0014 — Consolidation and live-modifiable settings (Phase 11)

- Status: accepted (2026-11-14, Phase 11 of the roadmap, Part II)

## Context
Phases 05 to 10 added one option per experiment. Several showed no measured benefit
and cluttered the BPF policy (≈ 30 settings). The following phases (online
autotuning, Phase 14) need settings that can be changed without reloading the scheduler.

## Decision
**Removed** (data and analyses kept in `benchmarks/results/` and the reports):

| option | phase | reason |
|---|---|---|
| `--predict` (use of the prediction on the hot path) | 05 | no gain, bursts ×2 (ADR 0011); the predictor is still computed for the traces |
| `--deadline` | 09 | no effect on the hackbench tail |
| `--vtime-avg` | 09 | no effect |
| `--no-jump` | 09 | no effect |
| `--tick-bound-all-us` | 10 | makes it worse (18 ms versus 15) |
| `--preempt-min-us` | 09 | fixes hackbench throughput but not the tail; replaced by local victim + timer |
| `--victim-local-guard` | 09 | unfavorable trade-off (hackbench 109 s) |

Kept: mechanisms A–E and their ablations, profiles `p10`/`p04`, `--fast-select`,
`--victim-local`, `--victim-order`, `--lat-timer-us`, `--clamp-head-pm`, `--local-dispatch`,
`--migration-stats`. The `p05` configuration is removed from the campaigns; to reproduce a
removed configuration, use the tag `p10-default`.

**Live-modifiable settings**: `struct aegis_tunables tun` in BPF `.data` (intf.h) —
`lat_timer_ns`, `slice_lat_ns`, `slice_batch_ns`, `clamp_head_pm`, `lat_burst`.
- Initial values from the command line (`--lat-timer-us`, `--clamp-head-pm`,
  `--lat-burst`, `--slice-lat-us`, `--slice-batch-us`).
- While running: `aegis-sched tune [--lat-timer-us N] …` writes `<run-dir>/tunables.json`
  (atomically); the loader rereads it at each statistics interval, **validates the bounds**
  (same rules as at startup), writes the `.data` section (mmapped) and publishes
  `tunables_applied`, `tunables_changes`, `tunables_error` in `stats.json`. A refused file
  changes nothing. A file left over from a previous run is deleted at startup.
- On the BPF side, each field is read independently and any value that is valid on its own is safe (a half-seen
  update creates no dangerous state); the LAT timer is always initialized in
  adaptive mode, and does not rearm if `lat_timer_ns` goes to 0.

## Consequences
- `aegis.bpf.c`: 964 lines (1,065 before Phase 11, while having integrated `--local-dispatch`).
- Prerequisite of Phase 14 (user-space controller) in place.
- Validation: Gate A, live tuning test, P10 campaign compared to the earlier P10
  (`docs/phase-11.md`).
