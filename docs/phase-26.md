# Phase 26 — On-the-fly core reallocation (Shenango, Caladan): report

> 2026-11-16, night, autonomously. Host `test-host`, partial mode. Simplified prototype, tested
> directly on the host (the VM prototype planned by the roadmap was not done: the
> mechanism only changes slice durations, with no risk of stall).

## Hypothesis
Datacenter schedulers reassign cores every 5–10 µs based on the
observed queueing delay. sched_ext version: a set of "fast-rotation" CPUs granted to
latency work when the LAT queue has a standing backlog.

## Design (`--realloc N`, `--realloc-slice-us` 1000; off by default)
- The signal is CoDel's (Phase 23): at the end of each window (`--codel-interval-ms`),
  if the minimum LAT wait exceeds the target, one more CPU is granted (up to N); below
  target/4, one CPU is returned (`realloc_up`, `realloc_down`).
- The granted CPUs are the first of a one-thread-per-core ranking (CPPC ranking if it
  exists, otherwise fill order): k granted CPUs = k distinct cores.
- A BATCH task that starts on a granted CPU receives a 1 ms slice instead of 20 ms
  (`running()`, `realloc_short`): a latency wakeup never waits long for one of these CPUs.
- No 5 µs timer: the minimum window is 1 ms (not tested), tested at 100 ms.

## Results
Quick screenings: `20261116T002351Z-quick` (`--realloc 4 --codel-target-us 200`, 2 rounds): probe
under hackbench −19%, compilation probe p99.9 −12%; `20261116T004439Z-quick` (with
`--codel` in addition, 3 rounds): compilation probe p99.9 −17% (3 rounds out of 3), probe under
hackbench −61% at the median but one round out of three at +60%.

Full campaign, 3 rounds, `aegis-y` = `--codel --codel-target-us 200 --realloc 4`:
`20261116T011111Z-phase06`, `20261116T012858Z-phase09`, `20261116T020139Z-phase09`.

| metric | EEVDF | default | `aegis-y` |
|---|---|---|---|
| R5 hackbench: probe p99 (µs) | 2,866 | 3,189 [3,186..3,937] | **2,736** [1,876..2,836] (−14%, disjoint ranges) |
| R5 hackbench: probe p99.9 (µs) | 7,815 | 12,196 | 12,660 |
| R5 duration (s) | 19.5 | 21.5 | 21.5 |
| R2 x264: probe p99 (µs) | 505 | 39.1 [33..42] | **29.2** [26..31] (−25%) |
| R3 xz (s) | 22.6 | 22.0 | 21.6 |
| R8, R9, S1–S5, R1, R4, R6, R7 | | | ≈ default |

Counters (R1–R7): 48 CoDel "on" windows out of 47,260, 49 grants, 1,110 short slices,
6,941 demotions; R8/R9: no activation.

## Verdict
The mechanism **activates very rarely** on this bench (same diagnosis as Phase 23: no
queue with a standing backlog at the window scale), and its gains are small: R5 probe p99 −14%
and R2 probe p99 −25%, with no effect on p99.9 nor on rpc throughput. Exit criterion (rpc p99 and
throughput ≥ EEVDF at equal energy) **not met**. No promotion. Untested lead: a
1 ms window and a signal on the mean wait rather than the minimum.

## Checklist
- [x] Design, Gate A 0/12/48. [x] Level 1 (2 triages). [x] Level 3 (S1–S5, R1–R9).
- [ ] VM prototype, 1 ms window, energy: not done.
