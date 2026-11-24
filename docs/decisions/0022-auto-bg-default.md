# ADR 0022 — `--auto-bg` by default

- Status: accepted (2026-11-16), standing mandate from the user ("implement everything that
  could improve the scheduler […] go without hesitation"; original: « implémente tout ce qui
  pourrait améliorer le scheduler […] go sans hésitation »).

## Context
EXP-00 (ADR 0021) measured that a perfect "background work" tag protects the probe under
hackbench (p99 ÷60) at no cost elsewhere. EXP-01 (`docs/exp-01.md`) obtains it with a
statistical rule in the loader: group of ≥ 32 threads with the same `comm`, ≥ 4 CPUs consumed,
mean burst ≤ 500 µs.

## Measurements (partial mode, 3 rounds, 0 ejections, final state `disabled`)
- Gate A of the new default: 0 failures at 0, 12, 48 hogs (`20261116T170539Z`, `170609Z`,
  `170640Z`).
- S1–S6: `20261116T170711Z-phase06`; R1–R7: `20261116T172229Z-phase09`; R8–R9:
  `20261116T174853Z-phase09`. Comparison EEVDF / new default / `--no-auto-bg`.

| metric | EEVDF | default (`auto-bg`) | `--no-auto-bg` |
|---|---|---|---|
| R5 probe p50 / p99 / p99.9 (µs) | 14.2 / 2,820 / 7,345 | **7.57 / 23.4 / 49.3** | 17.5 / 1,247 / 11,430 |
| R5 hackbench (s) | 19.6 | 21.7 | 21.5 |
| S1 probe p50 N / 2N (µs) | 4.78 / 5.06 | 5.60 / 5.71 | 5.49 / 5.63 |
| R8 / R9 req/s | 159,422 / 82,310 | 155,821 / 80,973 | 155,916 / 81,027 |
| R1, R2, R3, R4, R6, R7, S2–S6 | | ≈ `--no-auto-bg` | |

## Decision
`--auto-bg` is implied by `--profile p10`. `--no-auto-bg` removes it. The thresholds remain
tunable (`--auto-bg-min-tasks`, `--auto-bg-min-cpus`, `--auto-bg-max-slice-us`) and
`--auto-bg-shadow` computes without publishing.

## Consequences
- The loader scans `/proc` at each interval (≤ 70 ms at worst under 960 tasks, a few ms
  usually), in user space, outside the scheduling path.
- The `role_map` is active by default (`feat_roles`): S1 p50 +0.1 µs, within noise.
- An explicit `--roles` rule always keeps priority.
