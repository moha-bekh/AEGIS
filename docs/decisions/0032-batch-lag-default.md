# ADR 0032 — Lag preemption for fan-out tasks, by default

- Status: accepted (2026-11-20), under the user's standing mandate ("implémente tout ce qui
  pourrait améliorer le scheduler […] choisi le meilleur choix").

## Context
GAMING-03 left one Aegis weakness: the 0 A.D. replay under load (the main thread is
`cpu_bound` and waits behind BATCH slices of co-runners). `--batch-lag-preempt` gated to fan-out
tasks (GAMING-04, `--batch-lag-mode 5`) fixed the replay under CPU hogs but made it 11–13% slower
beside a kernel build. Diagnosis (`docs/gaming-03.md`, "G4 diagnosis"): the compiler job preempted
by the main thread was kept in its CPU's local DSQ with a fresh 20 ms slice (`--victim-local`), and
the main thread, preempted in turn by its own workers, waited behind it. Bit 5 of
`--batch-lag-mode` returns a lag-preemption victim to the vtime order.

## Evidence (mode 37 = wakeup side + fan-out gate + bit 5)
- Quick screening `20261120T092046Z-quick` (3 rounds): Q8 replay + 48 hogs 24.0 → 18.2 s (EEVDF
  17.8); everything else within noise (Q4 hackbench +8%, below the bar, not repeated at level 3).
- GAMING-03 `--short` `20261120T094422Z-gaming03` (3 rounds, disjoint ranges): G3 replay 13.8 →
  9.6 s, G4 19.7 → 17.5 s, G6 24.5 → 18.3 s; render 1%-low G3 58 → 65, G6 55 → 61, G4 ≈.
- Level 3, 3 rounds with EEVDF: phase06 `20261120T100654Z`, phase09 `20261120T102015Z`, G1
  `20261120T104826Z-gaming03`: within noise of the previous default (R5 hackbench 18.9 → 18.8 s,
  R1–R9 throughput ±2%), except **R3 (`xz -T24`) probe p99.9 29 → 124 µs** (EEVDF 93; xz's main
  thread is itself a fan-out task), S1 2N probe p99.9 12.9 → 20.2 µs (overlapping ranges), R6
  SQLite p99 +5%, G1 replay alone +1.6%.
- Gate A, new default and `--no-batch-lag-preempt`: 0 failures (`20261120T105825Z`..`105957Z`).

## Decision
Under the p10 profile, `--batch-lag-preempt` is on with `--batch-lag-mode 37`;
`--no-batch-lag-preempt` restores the previous behaviour. The probe-tail costs above are accepted
for the game-under-load gain (the replay under load was Aegis's largest gap to EEVDF, now closed).

## Consequences
- An explicit `--batch-lag-preempt` without `--batch-lag-mode` now means mode 37 (was 3).
- To watch: probe tails beside multi-threaded compressors/encoders (fan-out processes).
