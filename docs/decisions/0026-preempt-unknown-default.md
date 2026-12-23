# ADR 0026 — `--preempt-unknown` by default

- Status: accepted (2026-11-18), standing mandate from the user ("implement everything that
  could improve the scheduler […] go without hesitation"; original: « implémente tout ce qui
  pourrait améliorer le scheduler […] go sans hésitation »).

## Context
The classifier (ADR 0009) keeps every task `unknown` until it has been observed for 3 windows
(300 ms). `unknown` tasks go to the LAT queue, but wakeup preemption (ADR 0010 A) was reserved
to latency classes, so their wakeups waited for the 250 µs LAT timer (ADR 0013). Over a 10 s
measurement the first 300 ms are 3% of the wakeups: this set the ~266 µs interactive p99 floor
seen on every topology and kernel since Phase 10 (Phase 37, `docs/phase-37.md`). The Phase 06
journal already counted 114 of 189 non-preempting wakeups during the minimum observation.

## Measurements (host, partial mode, 0 ejections, final state `disabled`)
- Gate A of the option: 0 failures at 0, 12, 48 hogs (`20261118T173434Z`, `173515Z`, `173556Z`).
- Full campaign, 3 rounds, EEVDF / default / `aegis-x` = default + `--preempt-unknown`:
  `20261118T173636Z-phase06` (S1–S6) and `20261118T175205Z-phase09` (R1–R9).
  - S2 interactive p99 (24 hogs): 1,227 / 267 / **9.1 µs**; S3 bursts p99 1,438 / 267 / 9.3 µs;
    S6 cache-warm p99 1,254 / 267 / 10.3 µs; S5 I/O latency p99 1,422 / 168 / 143 µs.
  - R1 interactive p99 during the kernel build: 3,888 / 179 / **43 µs**; R7 loaded desktop
    interactive p99: 3,902 / 191 / **40 µs**; R1 probe p99.9 79 → 61 µs.
  - Throughput (hogs, R1–R9 durations, SQLite, R8, R9) and fairness within noise.
  - Three probe tails moved up with overlapping ranges: R2 p99.9 277 → 380 µs, R4 335 → 371 µs,
    R5 25.4 → 31.7 µs.
- Confirmation of those three, 5 rounds (`20261118T182028Z-phase09`, default vs option):
  R2 p99.9 309 → 334 µs, R4 334 → 337 µs, R5 25.5 → 21.1 µs, durations equal: within noise.
- Counters (S1–S6 campaign, per round): `preempt_unknown` ≈ 11,000, LAT timer arms 2,950 →
  ~375, `lat_novictim` 25–30.
- Gate A of the new default binary, no option: 0 failures at 0, 12, 48 hogs
  (`20261118T183056Z`, `183137Z`, `183218Z`).

## Decision
`--preempt-unknown` is implied by `--profile p10`; `--no-preempt-unknown` removes it.

## Consequences
- Victims are still only `cpu_bound` tasks, so the advantage stays bounded: a new task can
  preempt a hog during its first 300 ms, never an interactive, I/O or mixed task.
- The LAT timer remains as a safety net (non-wakeup LAT inserts, no victim available).
- A storm of new tasks (fork bombs, hackbench) can preempt hogs more often; hackbench duration
  and its probe stayed within noise.
