# Phase 21 — Learned synchronous wakeup hint: report

> 2026-11-16, night, autonomously (the user authorized full campaigns without
> supervision). Host `test-host`, kernel 7.2.11, partial mode, 0 ejections.

## Hypothesis
`SCX_WAKE_SYNC` ("the waker is going to sleep") is a good hint when it is true (direct handoff,
L4 / Binder) and a trap when it is false (R8: 21 ms, Phase 13e). The current guard
(`--sync-guard`, ADR 0015) only trusts it if the waker is latency class; `--sync-strip`
(scx_flash's rule) never trusts it. Learn, per waker, whether it really blocks.

## Design (`--sync-learn`, `--sync-learn-us` 50 by default; off by default)
- On each sync wakeup, the waker (current task) records the time (`tw_state.sync_stamp`).
- The waker's `stopping()`: if it blocks within 50 µs, success; if it is preempted after 50 µs,
  or if it does another sync wakeup without having blocked, failure. Moving average 1/8 over 0..1024
  (`sync_score`), counters `sync_hit`, `sync_miss`.
- The hint is kept if the score ≥ 768 (75%) after at least 4 samples (`sync_honour`);
  before that, or for a waker without state (outside sched_ext in partial mode), the guard's rule applies.

## Results
Quick screenings (B = default + `--sync-learn`): `20261115T235128Z-quick` (2 rounds) and
`20261116T005103Z-quick` (3 rounds): Q6 rpc chain +3% throughput and p99 −10% over the 5 rounds;
hackbench −3% duration; the rest ≈ (the probe under hackbench varies from 1 to 3 ms from one triage to another).

Full campaign, 3 rounds, EEVDF / default / `aegis-x` = `--sync-learn`:
`20261116T011111Z-phase06` (S1–S5), `20261116T012858Z-phase09` (R1–R7),
`20261116T020139Z-phase09` (R8, R9).

| metric | EEVDF | default | `--sync-learn` |
|---|---|---|---|
| R9 rpc chain: req/s | 82,484 | 75,109 [75,108..75,146] | **77,620** [77,616..77,653] (+3.3%) |
| R9 p99 (µs) | 217 | 274 | **245** (−11%) |
| R9 p99.9 (µs) | 287 | 341 | **310** (−9%) |
| R8 client/server: req/s | 159,220 | 146,335 | 145,732 (−0.4%) |
| R8 p99.9 (µs) | 287 | 331 [285..334] | 288 [286..334] |
| R5 hackbench (s) | 19.5 | 21.5 | 21.5 |
| R1 probe p99.9 (µs) | 2,735 | 74.5 | 57.2 (overlapping ranges) |
| R3 probe p99.9 (µs) | 26.9 | 35.2 | 47.5 (overlapping ranges) |
| S1–S5, R2, R4, R6, R7 | | | ≈ default |

Counters on R8/R9: 6.4 M successes, 23.1 M failures, 0.5 M hints kept (the rest follow the guard).
The R8 trap did not come back (p99.9 288 µs, no 21 ms).

## Verdict
Net gain with no regression on its target (R9 +3.3%, tails −10%); R8 intact. Exit criterion
partially met: R9 is at −6% from EEVDF (within the report's 10% band, but not at
parity), hackbench stays at +10%. **Candidate for promotion (Gate J)**: decision left to
the user. **Promoted on 2026-11-16 (ADR 0019).**

## Checklist
- [x] Design, Gate A 0/12/48. [x] Level 1 (5 rounds). [x] Level 3 (S1–S5, R1–R9).
- [ ] S6 (`--s6`) not rerun. [x] Promotion: accepted (ADR 0019), Gate A 0 failures on the promoted binary.
