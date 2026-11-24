# ADR 0016 — `--victim-drain` and `--prev-idle` integrated into the P10 profile

- Status: accepted (2026-11-15, Phases 13f and 18). Gate A on the promoted binary, without options:
  0 failures at 0 and 48 hogs; before promotion, `--victim-drain --prev-idle`: 0 failures at 0, 12 and
  48 hogs. Stall case with the new default: 0/2 ejections (`20261115T153208Z-p18-host-stall`).
## Context
- **Stall (Phase 18)**: `--victim-local` (in P10) puts the victim of a preemption back in the local
  DSQ of its CPU with a fresh slice. When all CPUs are preempted more than once per
  slice, the local DSQs no longer drain, `dispatch()` is almost never called and the shared
  DSQs are starved: `SCX_EXIT_ERROR_STALL` (6 ejections in VM, 2/2 on the host with 4 pinned
  CPUs, `stall-host.sh`).
- **R9 (Phase 13f)**: the rpc chain migrated 53 % of wakeups (12 % under EEVDF); the default
  idle-core search left an idle `prev_cpu`.

## Decision
`--profile p10` (default) enables:
1. `feat_victim_drain`: the victim goes to the shared DSQs only if its CPU has not
   called `dispatch()` for 100 ms (`VICTIM_DRAIN_GAP_NS`) and a shared DSQ that it serves
   is not empty. Counter `victim_drain`.
2. `feat_prev_idle`: a wakeup takes its `prev_cpu` if it is idle, before the idle-core
   search. Counter `prev_idle`.

The `p04` profile keeps the old behavior.

## Criteria rejected for draining (measured)
| criterion | effect |
|---|---|
| shared DSQ not empty | hackbench 10× slower (`20261115T123506Z-phase09`, R5 21 → 202 s) |
| 4 local re-insertions without `dispatch()` | hackbench 4× (31 M preemptions versus 0.9 M, `20261115T140653Z-quick`) |
| 10 ms without `dispatch()` | probe p99 under 2N hogs +18 % (`20261115T141428Z-quick`): 20 ms slices are enough to trigger it |
| **100 ms without `dispatch()`** | Q1/Q4 ≈ (`20261115T142816Z-quick`), stall 0/2 (`20261115T142546Z-p18-host-stall`) |

## Evidence (default p13s versus p13s + victim-drain + prev-idle, 3 rounds, 0 ejections)
- S1–S6 `20261115T150018Z-phase06`: everything ≈ (probe p99 2N 7.05 → 7.63 µs, +8 %; Jain fairness
  0.988 → 1.00; S6 walk 42.5 → 42.7 µs).
- R1–R7 `20261115T151031Z-phase09`: ≈ everywhere within the 10 % band. Notable: R2 encoding
  18.2 → 19.6 s (+8 %, already seen in `20261115T123506Z`: 18.2 → 19.7, so probably real) with
  R2 probe p50 8.6 → 6.8 µs and p99 34 → 22 µs; R7 probe p99.9 94 → 211 µs [59..297] (noise);
  R7 encoding 12.6 → 11.9 s.
- R8/R9 `20261115T152650Z-phase09`: R9 68,180 → 75,306 req/s (+10 %), p99 328 → 272 µs,
  p99.9 403 → 340 µs; R8 145 k → 147 k req/s.
- Screenings `20261115T141844Z-quick` (prev-idle: Q6 +10 %, p99 −17 %) and paired S1–S6
  `20261115T142946Z-phase06`.
- Stall: `stall-host.sh`, P10 2/2 ejections, with draining 0/2 (three times, `20261115T1404`,
  `1410`, `1425`).

## Consequences
- Campaign scripts: `p13s` = old default (ADR 0015), `p18dp` = new default.
- The +8 % of R2 comes from `--prev-idle`: in `20261115T123506Z-phase09`, draining alone (`p18d`)
  18.2 s like `p13s`, draining + prev-idle (`p18dp`) 19.7 s.
- Caution: in `20261115T121442Z-phase06` and `20261115T123506Z-phase09`, `p18d`/`p18dp`
  used draining v1 (abandoned); only `p18dp` of the campaigns `1500*`–`1526*` is the current
  default. These promotion campaigns did not contain EEVDF: the gaps to EEVDF come from
  `123506Z`.
- Still open: R2 encoding +8 % (prev-idle); rpc throughput still below EEVDF (R9 −10 %, R8 −8 %).
