# ADR 0019 — `--sync-learn` integrated into the P10 profile

- Status: accepted by the user (2026-11-16, Gate J).

## Context
The sync guard (ADR 0015) trusts `SCX_WAKE_SYNC` only if the waker is of a latency class. It
avoids the R8 trap (21 ms, Phase 13e) but also refuses the hint to wakers that really
block (rpc chain R9). Phase 21 learns, per waker, whether it blocks within the 50 µs that
follow its sync wakeups (moving average 1/8, threshold 75 % after 4 samples); otherwise, the guard rule applies.

## Decision
`--profile p10` (default) enables `feat_sync_learn` (window `--sync-learn-us`, 50 µs by default).
The guard stays active and serves as a fallback for wakers without enough history.

## Evidence (`docs/phase-21.md`)
- Quick screenings `20261115T235128Z-quick`, `20261116T005103Z-quick`: rpc +3 %, p99 −10 %, rest ≈.
- Full campaign in partial mode, 3 rounds, 0 ejections: `20261116T011111Z-phase06`,
  `20261116T012858Z-phase09`, `20261116T020139Z-phase09`. R9 75,109 → 77,620 req/s (+3.3 %),
  p99 274 → 245 µs, p99.9 341 → 310 µs; R8 intact (p99.9 288 µs, no return of the 21 ms);
  S1–S5 and R1–R7 within the noise band.
- Gate A: 0 failures at 0/12/48 hogs with the option; then on the promoted binary.

## Consequences
- Remaining gap to EEVDF on rpc: R8 −8 %, R9 −6 %.
- Not measured with the option: S6 (`--s6`) and switch-all mode (to be done with the user present).
- Campaign scripts: `aegis-x` = `--sync-learn` is now identical to the default.
