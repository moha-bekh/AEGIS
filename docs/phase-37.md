# Phase 37 — Where does the 266 µs floor come from? (a lead opened by the O(1) model)

On the host, the O(1) model of Phase 35 brings the interactive p99 latency (S2) down to 20.8 µs,
versus 266 µs for Aegis. §5 of Phase 35 ruled out a first explanation (`--victim-lat-yield`).

## 1. `--victim-any` (opt-in): negative, but it rules out a hypothesis

Design: a LAT wakeup that finds no `cpu_bound` victim preempts a CPU running a `mixed` task,
the way O(1) preempts the lowest-priority task. The scan also counts why each CPU is refused:
affinity, already reserved, wake group, idle CPU or unclassified task, latency task, race. The
counter `lat_novictim` (LAT wakeup without a victim) is always counted; it costs one increment on
a rare path.

Gate A: 0 failures (0, 12 and 48 hogs). Host A/B, 3 rounds: `20261118T165838Z-phase06` (with
S6) and `20261118T171407Z-phase09` (R1, R5 to R9).

| measurement | EEVDF | Aegis | `--victim-any` |
|---|---:|---:|---:|
| S2 interactive p99 (µs) | 1,148 | 266.5 | 266.7 |
| S3 bursts p99 (µs) | 1,293 | 265.9 | 266.7 |
| S1 probe p99.9, 2N (µs) | 2,102 | 13.8 | 12.4 |
| R7 interactive p99 (µs) | 4,040 | 190 | 168 |
| R9 requests/s | 83,674 | 80,366 | 80,221 |

Everything else is within noise. **`lat_novictim` = 0 in all three rounds**: no latency-class
wakeup lacked a victim, and the option never fired. Yet the LAT timer is armed about 2,950 times
per round. The tasks waiting for it are therefore not LAT wakeups. Only `UNKNOWN` tasks go
through the LAT queue without the right to preempt.

## 2. Cause: the first 300 milliseconds of every task

The classifier (`taskwin.bpf.h`) keeps every task `UNKNOWN` while it has been observed for fewer
than 3 windows of 100 ms. An `UNKNOWN` task goes to the LAT queue, but wakeup preemption was
reserved to `lat_class()`. Its wakeups therefore waited for the 250 µs timer. Over a 10 s
measurement, 300 ms are 3% of the wakeups, which puts the p99 right on the floor (250 µs +
~16 µs). Outside the bench, every application just launched paid this delay during its first
fraction of a second. The Phase 06 journal (`docs/experiments.md`, 2026-11-13 19:40) had already
counted 114 of 189 non-preempting wakeups "during the classifier's minimum observation".

Option `--preempt-unknown` (Phase 37b): an `UNKNOWN` wakeup may preempt a `cpu_bound` task like a
latency-class wakeup (counter `preempt_unknown`). Victims are still only CPU-bound tasks.

## 3. `--preempt-unknown`: results, promoted (ADR 0026)

Gate A: 0 failures (0, 12, 48 hogs). Full campaign, 3 rounds: `20261118T173636Z-phase06`
(S1–S6) and `20261118T175205Z-phase09` (R1–R9).

| measurement (median) | EEVDF | Aegis | `--preempt-unknown` |
|---|---:|---:|---:|
| S2 interactive p99, 24 hogs (µs) | 1,227 | 267 | **9.1** |
| S3 bursts p99 (µs) | 1,438 | 267 | **9.3** |
| S6 cache-warm p99 (µs) | 1,254 | 267 | **10.3** |
| S5 I/O latency p99 (µs) | 1,422 | 168 | **143** |
| S1 probe p99.9, 2N (µs) | 2,731 | 13.3 | 12.4 |
| R1 interactive p99, kernel build (µs) | 3,888 | 179 | **43** |
| R7 interactive p99, loaded desktop (µs) | 3,902 | 191 | **40** |
| R5 hackbench (s) | 19.4 | 18.5 | 18.7 |
| R6 SQLite tx/s | 617 | 845 | 849 |
| R8 requests/s | 159,588 | 155,549 | 155,934 |
| R9 requests/s | 83,664 | 80,381 | 80,362 |

Hog throughput, fairness and medians are within noise. Three probe tails rose with overlapping
ranges (R2 p99.9 277 → 380 µs, R4 335 → 371 µs, R5 25.4 → 31.7 µs). A 5-round confirmation
(`20261118T182028Z-phase09`) puts them within noise: R2 309 → 334 µs, R4 334 → 337 µs, R5 25.5
→ 21.1 µs.

Counters per round (S1–S6): `preempt_unknown` ≈ 11,000; LAT timer arms 2,950 → ~375;
`lat_novictim` 25–30.

Aegis now beats the O(1) model of Phase 35 on interactive latency (9.1 versus 20.8 µs) while
keeping its tail lead.

Promoted by ADR 0026. Gate A of the new default binary: 0 failures at 0, 12 and 48 hogs
(`20261118T183056Z`, `183137Z`, `183218Z`).

## Acceptance checklist
- [x] `--victim-any`: Gate A, host A/B, negative (never fired), left off.
- [x] Diagnosis: `lat_novictim` = 0.
- [x] `--preempt-unknown`: Gate A, full campaign phase06 --s6 and phase09 R1–R9, 5-round
  confirmation of R2/R4/R5, promoted (ADR 0026), Gate A of the new default.
