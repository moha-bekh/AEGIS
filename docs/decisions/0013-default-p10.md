# ADR 0013 — Default configuration: P10

- Status: accepted (2026-11-14, user's decision on the agent's recommendation)

## Context
Until now, `aegis-sched start` with no option gave P04 (ADR 0010 r1). Phases 07 to 10
measured better configurations, all as options. P10 (`docs/phase-10.md`) is the best
measured configuration: interactive tails ≈ 266 µs (P04 ≈ 440, EEVDF ≈ 1,100), no preemption
storm under hackbench (P04 is 10× slower there), probe under hackbench at the level of EEVDF,
latency independent of HZ, workaround for the 6.12 bug. Gate A (0/12/48 hogs) and two full
campaigns without ejection.

## Decision
- New option `--profile p10|p04`, default **p10** (adaptive policy only; no effect
  with `--policy simple`):
  - `p10`: no per-class slices (C removed), `fast-select`, local victim, 250 µs LAT
    timer, head of queue for light tasks (≤ 30 ‰);
  - `p04`: Phase 04/06 behavior unchanged.
- The other options add to the profile; `--lat-timer-us 0` and `--clamp-head-pm 0` disable
  these two mechanisms under `p10`.
- The campaign scripts (`phase06.sh`, `phase09.sh`, `phase10-omn.sh`, VM scripts) now pass
  `--profile p04` explicitly for P04/P08v, in order to measure exactly the same
  configurations as before. The scripts archived in `benchmarks/results/*` describe the
  behavior of their time (default P04) and are not modified.
- `phase01-aba.sh` and `gate-a.sh` use the default (now P10) unless told otherwise
  (`--aegis-arg --profile=p04` for Gate A).

## Consequences
- Known trade-offs of P10 (measured): fairness 0.987 (EEVDF 0.993), I/O p99 97 µs (P08v 89),
  hackbench +10 % duration and probe p99.9 12 ms (EEVDF 8.4 ms).
- Test `profiles_p10_default_and_p04` (tests/cli.rs) pins both profiles.
