# ADR 0018 — `--fair-keep` integrated into the P10 profile

- Status: accepted by the user (2026-11-16, Phase 20b).

## Context
The conformance audit of Phase 20b (`benchmarks/scripts/phase20b.sh`, CPU share measured over
a fixed window through utime+stime) shows that Aegis ignores `nice` between two tasks on the same CPU:
nice 0 versus nice 19 gives 50 % instead of 98.6 % (`20261115T211836Z-phase20b`). Cause:
`dispatch()` consumed the head of the queue before the previous task, slice expired, was
reinserted; the two tasks therefore alternated whatever their vtime.

## Decision
`--profile p10` (default) enables `feat_fair_keep`: a non-latency previous task whose
slice has expired stays on its CPU if its charged vtime is not after that of the head of the queue
(counter `fair_keep`, counted in the invariant `dispatch_split`).

## Evidence
- Audit `20261115T213413Z-phase20b`: nice 0/5 75.1 % (expected 75.3), nice 0/19 98.9 % (98.6),
  24+24 unpinned 93.3 % (98.6; before 72.4).
- Quick screening `20261115T214428Z-quick`: everything ≈.
- Full campaign in partial mode, 3 rounds, 0 ejections: `20261115T215319Z-phase06` and
  `20261115T220332Z-phase09` (aegis versus aegis-fk). Identical throughputs; tails within the noise
  band (R1 probe p99.9 72.9 → 91 µs, overlapping ranges; R7 and xz p99.9 better).
  VMs were running in parallel (sub-agent): possible noise, shared by both configurations.
- Gate A: 0 failures at 0/12/48 hogs with the option; then on the promoted binary.

## Consequences
- Still non-conformant: cgroup `cpu.weight` and `cpu.max` (no `cgroup_*` operations),
  `SCHED_IDLE` in partial mode (a property of partial mode).
- Campaign scripts: `aegis-fk` = default (now identical to `aegis`).
