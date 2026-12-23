# ADR 0015 — `--sync-guard` integrated into the P10 profile

- Status: accepted (2026-11-15, Phase 13e). Gate A on the new default: `20261115T1035*` 0 failures (0 and 48 hogs, hogs CPU share 0.991); a run during concurrent VMs (`20261115T102130Z`) had failed on the CPU share (0.627), external load.

## Context
R8 (rpc 24 clients / 4 servers) had under P10 a p99.9 of 21 ms versus 0.39 ms under EEVDF.
Root cause (docs/phase-13.md §13e): on a sync wakeup, `scx_bpf_select_cpu_dfl()` returns the
waker's CPU with `is_idle = true` while the waker is still running (`ext/idle.c:525-559`,
`:1026`). Aegis inserted the client there directly, behind a `cpu_bound` server that keeps its
20 ms slice.

## Decision
`--profile p10` (default) enables `feat_sync_guard`: the `SCX_WAKE_SYNC` flag is kept
only if the waker is an Aegis task of a latency class. The `p04` profile keeps the old
behavior; the `--sync-guard` option remains available for the other combinations.

## Evidence
- Gate A with `--sync-guard`, 0 and 48 hogs: 0 failures.
- Short A/B `20261115T084359Z-phase09` (R1, R5, R8, R9; 3 rounds): R8 p99.9 21,091 → 285 µs
  (EEVDF 388), R8 p99 242 → 282 µs, the rest ≈.
- Full campaign `20261115T091745Z-phase06` (S1–S6) and `20261115T093313Z-phase09` (R1–R7),
  3 rounds, eevdf/p10/p13s, no ejection: everything is ≈ P10 within the noise band (S probe
  p99.9 2N 12.1 → 9.7 µs; R7 probe p99.9 174 → 132 µs; R4 probe p99.9 303 → 334 µs, +10 %).

## Consequences
Cost: one task storage read per sync wakeup (counter `sync_guard`). The campaign
scripts describe their configurations by explicit options: `p10` there remains the old P10,
`p13s` is the new default. Still open: rpc throughput (−9 % R8, −18 % R9).
