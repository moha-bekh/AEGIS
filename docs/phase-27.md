# Phase 27 — QoS classes (interactive / utility / background): report

> 2026-11-16, night, autonomously. Host `test-host`, partial mode, 0 ejections.

## Hypothesis
Extend Phases 16–17: each role gets its own set of cores. Interactive (audio,
render, fg) on the preferred cores (Phase 25), background grouped on one CCX (Phase 17,
`--pack`), whatever the load.

## Design (`--qos`, with `--roles`, `--pack N`, `--prefcore N`; off by default)
In `select_cpu()`, before the usual path: role `bg` → a free CPU from the `--pack` set
(without Phase 17's low-load condition, counter `qos_bg`); roles `audio`, `render`,
`fg` → `prefcore_pick()` (counter `qos_fg`). Placement only: nothing prevents a
`bg` task from running elsewhere when the set is full. Classes and slices stay those of the
roles (Phase 16).

## Results
Quick screening `20261116T003309Z-quick` (`--media`, A = default + `--roles phase16.roles`, B = A +
`--qos --pack 8 --prefcore 8`): xruns 5 → 0, frame p99 ≈, Q1 probe p99.9 −38%, Q6 rpc −4%.

Full campaigns, 3 rounds, `aegis-x` = `--roles phase16.roles --qos --pack 8 --prefcore 8`:

**Media** (`20261116T020804Z-phase16`)

| metric | EEVDF | P10 | P10 + roles (`p16`) | QoS |
|---|---|---|---|---|
| M1 (+ compilation -j48): audio xruns | 143 | 1 | 3 | 2 |
| M1: late frames (out of ~1,200) | 278 | 308 | 1 | 0 |
| M1: frame interval p99 (ms) | 39.9 | 106.4 | 22.0 | 22.0 |
| M1: frame interval max (ms) | 51.5 | 153.7 | 31.2 [23..117] | **22.6** [22.5..30.4] |
| M1: compilation (s) | 29.1 | 27.9 | 27.6 | 27.6 |
| M2 (+ 48 hogs): xruns / late frames | 108 / 252 | 0 / 298 | 3 / 2 | 3 / 4 |
| M2: hog throughput (bogo/s) | 32,158 | 32,088 | 32,004 | 31,970 |

**Energy** (`20261116T022436Z-phase17`, package RAPL, 20 s)

| metric | EEVDF | P10 | P10 + `--pack 12` | QoS |
|---|---|---|---|---|
| E1 interactive: power above idle (W) | 10.6 | 11.7 | 9.87 | **9.75** |
| E1: wakeup p50 (µs) | 4.25 | 6.03 | 4.43 | 4.40 |
| E2 rpc 4/1: energy per request (µJ) | 990 | 1,215 | 1,149 | 1,151 |
| E2: requests/s | 40,641 | 36,786 | 36,074 | 36,123 |
| E3 media: power above idle (W) | 12.5 | 11.5 | 11.0 | 11.7 |

Reading:
1. Media: QoS **equals** P10 + roles (already 20 times better than EEVDF on late frames); the
   only gain of its own is the maximum frame interval under compilation (31 → 22.6 ms, wide
   ranges). The background loses nothing (compilation, hogs ≈).
2. Energy: at low load, QoS uses 17% less than P10 above idle (E1) and 5%
   less per request (E2), but **exactly like `--pack 12` alone**: the gain comes from
   grouping, not from the roles. EEVDF remains the most frugal per rpc request (−14% vs QoS).

## Verdict
Exit criterion met **relative to P10** (xruns and frame p99 ≤ P10 + roles, background intact,
lower energy at low load), but with no gain over its components
(`--roles` + `--pack`). No promotion: a "desktop" profile (`--roles` + `--pack 12`) is the
simplest version that gives the same result.

## Checklist
- [x] Design, Gate A 0/12/48. [x] Level 1. [x] phase16 and phase17 campaigns (3 rounds).
