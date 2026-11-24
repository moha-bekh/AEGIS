# Phase 24 — Per-LLC queues with work stealing and a "cache-hot" test: report

> 2026-11-16, night, autonomously. Host `test-host` (4 CCX of 3 cores, 4 L3 of 16 MiB), partial
> mode. Level 1 only.

## Hypothesis
Successor of Phase 12 (`--llc-batch`, per-LLC BATCH queues, migrations halved without
measured gain): only steal cold tasks from another LLC (FreeBSD ULE, Go), to keep
cache lines where they are.

## Design (`--steal-cold-us N`, with `--llc-batch`, off by default)
- When a CPU steals from another LLC's queue (its own queue is empty, no "aged" task),
  it walks the first 8 tasks and takes the first one that has not run for N µs
  (`now - p->se.exec_start`, updated by `update_curr_scx`). Otherwise, the head (Phase 12
  behavior). Counters `steal_cold`, `steal_hot_only`.
- Side fix: with a longer `enqueue()`, clang reloads the CPU index from the stack
  after the bounds check and the verifier rejects `llc_idx[cpu]` ("unbounded memory access",
  `--llc-batch` no longer loaded); an opaque mask (`asm volatile`) is reapplied just
  before the access (commit `697d002`).

## Results (quick screening `20261116T010654Z-quick`, A = default + `--llc-batch`, B = A + `--steal-cold-us 2000`)

| metric | EEVDF | A | B | verdict |
|---|---|---|---|---|
| Q1 probe p99.9 under 2N hogs (µs) | 2,662 | 21.7 | 15.0 | −31% (p99.9 at ~8 samples) |
| Q3 compilation: probe p99.9 (µs) | 2,749 | 52.5 | 62.4 | +21%, to be confirmed |
| Q4 hackbench: duration (s) | 6.51 | 7.23 | 7.18 | ≈ |
| Q5, Q6 rpc: throughput, tails | | | | ≈ |

Counters (round 1 / round 2): `llc_own` 109,163 / 119,017, `llc_steal` 437 / 418, of which
`steal_cold` 133 / 119 and `steal_hot_only` 146 / 103.

Reading: **steals between LLCs are extremely rare** (0.4% of BATCH picks). Per-LLC queues
are enough to keep tasks on their LLC; the hotness test almost never applies and
cannot change anything measurable. The gaps in the table are within the noise of p99.9 at 8 samples.

## Verdict
**Null result** (mechanism that almost never triggers on this bench). Exit criterion
(migrations at 2–3× EEVDF and measured cache or throughput gain) not met: P10's migration
overhead does not come from BATCH steals between LLCs but from wakeups (`select_cpu`, Phase 13f).
The `omn` measurement (LLC, IPC) was not launched, for lack of an effect to explain.

## Checklist
- [x] Design, verifier fix, Gate A 0/12/48. [x] Level 1. [ ] omn, levels 2/3: not launched.
